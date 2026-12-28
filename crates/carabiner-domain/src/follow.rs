use crate::{AccountId, Effects, Error, Event, NotificationKind, Rejection};

crate::define_id! {
    /// フォローの ID。フォローし直すと新しくなる。
    FollowId
}

/// `follower` が `followee` をフォローする関係
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Follow {
    pub id: FollowId,
    pub follower: AccountId,
    pub followee: AccountId,
    pub state: FollowState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowState {
    /// 相手の承認を待っている。まだフォロワーではない。
    Pending,
    Accepted,
}

/// フォローの一覧の 1 項目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowEntry {
    pub id: FollowId,
    /// フォロワーの一覧ではフォローしている側、フォローの一覧ではフォローされている側
    pub account: crate::Account,
}

/// 新しい順に並ぶフォローの、ひと続きの部分
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowList {
    pub entries: Vec<FollowEntry>,
    /// より古い項目が残っていれば、続きを求めるときに `before` に渡す ID
    pub next: Option<FollowId>,
}

impl FollowList {
    /// 求められた `limit` より 1 件多く調べた結果から作る
    fn new(mut entries: Vec<FollowEntry>, limit: u32) -> Self {
        let has_older = entries.len() > limit as usize;
        entries.truncate(limit as usize);
        let last = entries.last().filter(|_| has_older);
        Self {
            next: last.map(|entry| entry.id),
            entries,
        }
    }
}

impl crate::Instance {
    /// このインスタンスの `follower` が、`followee` をフォローする
    ///
    /// 他のサーバーのアカウントは、相手が承認するまで承認待ちになる。すでにフォローしているか承認待ちなら、何もしない。
    pub async fn follow(&self, follower: AccountId, followee: AccountId) -> Result<(), Error> {
        if follower == followee {
            return Err(Rejection::CannotFollowSelf.into());
        }
        let target = self.account(followee).await?;
        if let Some(host) = &target.handle.host
            && !self.federates_with(host).await?
        {
            return Err(Rejection::AccountNotFound.into());
        }
        if self
            .ports
            .store
            .is_blocked_between(follower, followee)
            .await?
        {
            return Err(Rejection::CannotFollowBlocked.into());
        }
        let state = if target.is_local() && !target.approves_followers {
            FollowState::Accepted
        } else {
            FollowState::Pending
        };
        let follow = self.new_follow(follower, followee, state);
        let mut effects = Effects {
            events: vec![Event::FollowRequested(follow)],
            ..Effects::default()
        };
        if state == FollowState::Accepted {
            effects.notifications.push(self.notification(
                followee,
                follower,
                NotificationKind::Followed,
            ));
        }
        self.ports.store.insert_follow(&follow, effects).await?;
        Ok(())
    }

    /// このインスタンスの `follower` が、フォローまたは承認待ちの申請を取り消す
    pub async fn unfollow(&self, follower: AccountId, followee: AccountId) -> Result<(), Error> {
        if let Some(follow) = self.ports.store.find_follow(follower, followee).await? {
            self.ports
                .store
                .delete_follow(
                    follow.id,
                    Effects {
                        events: vec![Event::FollowCancelled(follow)],
                        ..Effects::default()
                    },
                )
                .await?;
        }
        Ok(())
    }

    /// 他のサーバーの `follower` が、このインスタンスの `followee` のフォローを申請した
    ///
    /// すでにフォロワーなら、相手が承認を受け取り損ねたとみなし、承認を伝え直す。
    pub async fn receive_follow(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> Result<(), Error> {
        let target = match self.account(followee).await {
            Err(Error::Rejected(_)) => return Ok(()),
            target => target?,
        };
        let state = if target.approves_followers {
            FollowState::Pending
        } else {
            FollowState::Accepted
        };
        let follow = self.new_follow(follower, followee, state);
        if self
            .ports
            .store
            .is_blocked_between(follower, followee)
            .await?
        {
            let rejected = Event::FollowRejected(follow);
            return Ok(self.ports.store.save_event(rejected).await?);
        }
        let mut effects = Effects::default();
        if state == FollowState::Accepted {
            effects.events.push(Event::FollowAccepted(follow));
            effects.notifications.push(self.notification(
                followee,
                follower,
                NotificationKind::Followed,
            ));
        }
        if self.ports.store.insert_follow(&follow, effects).await? {
            return Ok(());
        }
        if let Some(follow) = self.ports.store.find_follow(follower, followee).await?
            && follow.state == FollowState::Accepted
        {
            let accepted = Event::FollowAccepted(follow);
            self.ports.store.save_event(accepted).await?;
        }
        Ok(())
    }

    /// 他のサーバーの `follower` が、フォローまたは申請を取り消した
    pub async fn receive_unfollow(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> Result<(), Error> {
        if let Some(follow) = self.ports.store.find_follow(follower, followee).await? {
            self.ports
                .store
                .delete_follow(follow.id, Effects::default())
                .await?;
        }
        Ok(())
    }

    /// 他のサーバーの `followee` が、このインスタンスからの申請 `id` を承認した
    ///
    /// 取り消したあとに届いた承認や、`followee` に宛てていない申請への承認は無視する。
    pub async fn receive_accept(&self, id: FollowId, followee: AccountId) -> Result<(), Error> {
        if let Some(follow) = self.ports.store.find_follow_by_id(id).await?
            && follow.followee == followee
        {
            let effects = Effects::default();
            self.ports.store.accept_follow(id, effects).await?;
        }
        Ok(())
    }

    /// 他のサーバーの `followee` が、このインスタンスからの申請 `id` を断ったか、フォロワーから外した
    pub async fn receive_reject(&self, id: FollowId, followee: AccountId) -> Result<(), Error> {
        if let Some(follow) = self.ports.store.find_follow_by_id(id).await?
            && follow.followee == followee
        {
            self.ports
                .store
                .delete_follow(id, Effects::default())
                .await?;
        }
        Ok(())
    }

    /// `account` へのフォローの申請のうち、承認を待っているものを、古い順に `limit` 件まで返す
    pub async fn follow_requests(
        &self,
        account: AccountId,
        limit: u32,
    ) -> Result<Vec<FollowEntry>, Error> {
        let store = &self.ports.store;
        Ok(store.list_follow_requests(account, limit).await?)
    }

    /// `account` が、自分へのフォローの申請を承認する。申請がもうなければ何もしない。
    pub async fn accept_follow_request(
        &self,
        account: AccountId,
        id: FollowId,
    ) -> Result<(), Error> {
        if let Some(follow) = self.ports.store.find_follow_by_id(id).await?
            && follow.followee == account
        {
            let effects = Effects {
                events: vec![Event::FollowAccepted(follow)],
                ..Effects::default()
            };
            self.ports.store.accept_follow(id, effects).await?;
        }
        Ok(())
    }

    /// `account` が、自分へのフォローの申請を断る。すでに承認していれば、フォロワーから外す。
    pub async fn reject_follow_request(
        &self,
        account: AccountId,
        id: FollowId,
    ) -> Result<(), Error> {
        if let Some(follow) = self.ports.store.find_follow_by_id(id).await?
            && follow.followee == account
        {
            let effects = Effects {
                events: vec![Event::FollowRejected(follow)],
                ..Effects::default()
            };
            self.ports.store.delete_follow(id, effects).await?;
        }
        Ok(())
    }

    /// `account` のフォロワーを、フォローされた時刻の新しい順に返す
    ///
    /// 他のサーバーのアカウントでは、このサーバーが知っている人だけを返す。
    pub async fn followers(
        &self,
        account: AccountId,
        before: Option<FollowId>,
        limit: u32,
    ) -> Result<FollowList, Error> {
        self.account(account).await?;
        let store = &self.ports.store;
        let entries = store.list_followers(account, before, limit + 1).await?;
        Ok(FollowList::new(entries, limit))
    }

    /// `account` がフォローしているアカウントを、フォローした時刻の新しい順に返す
    ///
    /// 他のサーバーのアカウントでは、このサーバーが知っている人だけを返す。
    pub async fn following(
        &self,
        account: AccountId,
        before: Option<FollowId>,
        limit: u32,
    ) -> Result<FollowList, Error> {
        self.account(account).await?;
        let store = &self.ports.store;
        let entries = store.list_following(account, before, limit + 1).await?;
        Ok(FollowList::new(entries, limit))
    }

    fn new_follow(&self, follower: AccountId, followee: AccountId, state: FollowState) -> Follow {
        Follow {
            id: FollowId::new(self.ports.clock.now(), &*self.ports.random),
            follower,
            followee,
            state,
        }
    }
}
