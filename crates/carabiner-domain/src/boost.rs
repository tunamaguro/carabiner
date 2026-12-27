use crate::{
    AccountId, Effects, Error, Event, NotificationKind, Post, PostId, Rejection, Visibility,
};

crate::define_id! {
    /// ブーストの ID。取り消してブーストし直すと新しくなる。
    BoostId
}

/// `account` が、`post` を自分のフォロワーに広める
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Boost {
    pub id: BoostId,
    pub account: AccountId,
    pub post: PostId,
}

impl crate::Instance {
    /// このインスタンスの `account` が、投稿をブーストする。すでにブーストしていれば何もしない。
    pub async fn boost(&self, account: AccountId, post: PostId) -> Result<(), Error> {
        let view = self.view_post(post, Some(account)).await?;
        if view.post.visibility == Visibility::Followers {
            return Err(Rejection::CannotBoost.into());
        }
        let boost = Boost {
            id: BoostId::new(self.ports.clock.now(), &*self.ports.random),
            account,
            post,
        };
        let effects = Effects {
            events: vec![Event::Boosted(boost)],
            notifications: vec![self.notification(
                view.post.author,
                account,
                NotificationKind::Boosted(post),
            )],
        };
        self.ports.store.insert_boost(&boost, effects).await?;
        Ok(())
    }

    /// このインスタンスの `account` が、ブーストを取り消す
    pub async fn cancel_boost(&self, account: AccountId, post: PostId) -> Result<(), Error> {
        if let Some(boost) = self.ports.store.find_boost(account, post).await? {
            let effects = Effects {
                events: vec![Event::BoostCancelled(boost)],
                ..Effects::default()
            };
            self.ports.store.delete_boost(boost.id, effects).await?;
        }
        Ok(())
    }

    /// 他のサーバーの `account` が、保存されている投稿をブーストした
    ///
    /// 投稿が保存されていなければ、何もせずに `false` を返す。そのときは投稿を取得して
    /// [`receive_boosted_post`](Self::receive_boosted_post) を呼ぶ。
    pub async fn receive_boost(&self, account: AccountId, post: PostId) -> Result<bool, Error> {
        let Some(view) = self.ports.store.find_post(post, Some(account)).await? else {
            return Ok(false);
        };
        if view.post.visibility == Visibility::Followers || !view.is_visible_to(Some(account)) {
            return Ok(true);
        }
        let boost = Boost {
            id: BoostId::new(self.ports.clock.now(), &*self.ports.random),
            account,
            post,
        };
        let effects = Effects {
            notifications: vec![self.notification(
                view.post.author,
                account,
                NotificationKind::Boosted(post),
            )],
            ..Effects::default()
        };
        self.ports.store.insert_boost(&boost, effects).await?;
        Ok(true)
    }

    /// 他のサーバーの `account` が、まだ保存していない投稿をブーストした
    ///
    /// `account` にこのインスタンスのフォロワーがいなければ、投稿もブーストも保存しない。
    pub async fn receive_boosted_post(&self, account: AccountId, post: &Post) -> Result<(), Error> {
        if self.ports.store.has_local_followers(account).await?
            && post.visibility != Visibility::Followers
        {
            let effects = Effects {
                notifications: self.notify_mentioned(post),
                ..Effects::default()
            };
            self.ports.store.insert_post(post, effects).await?;
            self.receive_boost(account, post.id).await?;
        }
        Ok(())
    }

    /// 他のサーバーの `account` が、ブーストを取り消した
    pub async fn receive_cancelled_boost(
        &self,
        account: AccountId,
        post: PostId,
    ) -> Result<(), Error> {
        if let Some(boost) = self.ports.store.find_boost(account, post).await? {
            self.ports
                .store
                .delete_boost(boost.id, Effects::default())
                .await?;
        }
        Ok(())
    }
}
