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
            self.ports.store.accept_follow(id).await?;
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

    fn new_follow(&self, follower: AccountId, followee: AccountId, state: FollowState) -> Follow {
        Follow {
            id: FollowId::new(self.ports.clock.now(), &*self.ports.random),
            follower,
            followee,
            state,
        }
    }
}
