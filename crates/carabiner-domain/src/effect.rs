use crate::{AccountId, Follow, PostId};

/// 変更と一緒に保存するもの
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Effects {
    pub events: Vec<Event>,
    pub notifications: Vec<Notification>,
}

/// 他のサーバーに伝えることがあるかもしれない出来事
///
/// 保存した出来事は、あとで必ず [`Federation::announce`](crate::port::Federation::announce) に渡る。
/// 相手がこのインスタンスのアカウントだけなら、伝える先はない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    PostPublished(PostId),
    /// 投稿はもう残っていないので、伝える相手を決めるのに要るものを持つ
    PostDeleted {
        id: PostId,
        author: AccountId,
        /// メンションされたか、返信、リアクション、ブーストをしたアカウント
        involved: Vec<AccountId>,
    },
    FollowRequested(Follow),
    FollowAccepted(Follow),
    /// 申請を断ったか、フォロワーから外した
    FollowRejected(Follow),
    /// フォローまたはフォローの申請を、申請した側が取り消した
    FollowCancelled(Follow),
    Reacted(crate::Reaction),
    ReactionCancelled(crate::Reaction),
    Boosted(crate::Boost),
    BoostCancelled(crate::Boost),
    ProfileUpdated(AccountId),
    /// アカウントのデータは、伝え終えたあとの [`Instance::purge_account`](crate::Instance::purge_account) まで残っている
    AccountDeleted(AccountId),
}

crate::define_id! {
    /// 通知の ID
    NotificationId
}

/// `recipient` に、`actor` がしたことを知らせる
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub id: NotificationId,
    pub recipient: AccountId,
    pub actor: AccountId,
    pub kind: NotificationKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationKind {
    Followed,
    /// メンションか返信を受けた
    Mentioned(PostId),
    /// `None` は、いいねを表す
    Reacted(PostId, Option<crate::Emoji>),
    Boosted(PostId),
}

/// 表示する通知
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationView {
    pub notification: Notification,
    pub actor: crate::Account,
    pub post: Option<crate::PostView>,
}

impl crate::Instance {
    /// `recipient` への通知を新しい順に返す。`before` を渡すと、それより古い通知だけを返す。
    pub async fn notifications(
        &self,
        recipient: AccountId,
        before: Option<NotificationId>,
        limit: u32,
    ) -> Result<Vec<NotificationView>, crate::Error> {
        Ok(self
            .ports
            .store
            .list_notifications(recipient, before, limit)
            .await?)
    }

    pub(crate) fn notification(
        &self,
        recipient: AccountId,
        actor: AccountId,
        kind: NotificationKind,
    ) -> Notification {
        Notification {
            id: NotificationId::new(self.ports.clock.now(), &*self.ports.random),
            recipient,
            actor,
            kind,
        }
    }
}
