use crate::{AccountId, Error, Event, Rejection};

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
        let state = if target.is_local() && !target.approves_followers {
            FollowState::Accepted
        } else {
            FollowState::Pending
        };
        let follow = self.new_follow(follower, followee, state);
        self.ports
            .store
            .insert_follow(&follow, Some(Event::FollowRequested(follow)))
            .await?;
        Ok(())
    }

    /// このインスタンスの `follower` が、フォローまたは承認待ちの申請を取り消す
    pub async fn unfollow(&self, follower: AccountId, followee: AccountId) -> Result<(), Error> {
        if let Some(follow) = self.ports.store.find_follow(follower, followee).await? {
            self.ports
                .store
                .delete_follow(follow.id, Some(Event::FollowCancelled(follow)))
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
        let state = if self.account(followee).await?.approves_followers {
            FollowState::Pending
        } else {
            FollowState::Accepted
        };
        let follow = self.new_follow(follower, followee, state);
        let event = (state == FollowState::Accepted).then_some(Event::FollowAccepted(follow));
        if self.ports.store.insert_follow(&follow, event).await? {
            return Ok(());
        }
        if let Some(follow) = self.ports.store.find_follow(follower, followee).await?
            && follow.state == FollowState::Accepted
        {
            self.ports
                .store
                .accept_follow(follow.id, Some(Event::FollowAccepted(follow)))
                .await?;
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
            self.ports.store.delete_follow(follow.id, None).await?;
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
            self.ports.store.accept_follow(id, None).await?;
        }
        Ok(())
    }

    /// 他のサーバーの `followee` が、このインスタンスからの申請 `id` を断ったか、フォロワーから外した
    pub async fn receive_reject(&self, id: FollowId, followee: AccountId) -> Result<(), Error> {
        if let Some(follow) = self.ports.store.find_follow_by_id(id).await?
            && follow.followee == followee
        {
            self.ports.store.delete_follow(id, None).await?;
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
