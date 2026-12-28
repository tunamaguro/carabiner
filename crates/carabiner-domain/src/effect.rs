use crate::{AccountId, Follow, PostId};

/// 変更と一緒に保存するもの
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Effects {
    pub events: Vec<Event>,
    pub notifications: Vec<Notification>,
    /// 送信先に渡せるまで、保存先が責任を持って送り直すメール
    pub mails: Vec<crate::Mail>,
}

/// 他のサーバーに伝えることがあるかもしれない出来事
///
/// 保存した出来事は、あとで必ず [`Federation::announce`](crate::port::Federation::announce) に渡る。
/// 相手がこのインスタンスのアカウントだけなら、伝える先はない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    PostPublished(PostId),
    PostEdited(PostId),
    /// 投稿はもう残っていないので、伝える相手を決めるのに要るものを持つ
    PostDeleted {
        id: PostId,
        author: AccountId,
        visibility: crate::Visibility,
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

/// 新しい順に並ぶ通知の、ひと続きの部分
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationPage {
    /// ミュートした言葉を含む投稿についての通知を除くので、求めた件数より少ないことがある
    pub notifications: Vec<NotificationView>,
    /// より古い通知が残っていれば、続きを求めるときに `before` に渡す ID
    pub next: Option<NotificationId>,
}

impl crate::Instance {
    /// `recipient` への通知を新しい順に返す。`before` を渡すと、それより古い通知だけを返す。
    pub async fn notifications(
        &self,
        recipient: AccountId,
        before: Option<NotificationId>,
        limit: u32,
    ) -> Result<NotificationPage, crate::Error> {
        let store = &self.ports.store;
        let mut notifications = store
            .list_notifications(recipient, before, limit + 1)
            .await?;
        let has_older = notifications.len() > limit as usize;
        notifications.truncate(limit as usize);
        let last = notifications.last().filter(|_| has_older);
        let next = last.map(|view| view.notification.id);
        let muted_words = store.muted_words(recipient).await?;
        notifications.retain(|view| {
            view.post.as_ref().is_none_or(|view| {
                !muted_words
                    .iter()
                    .any(|word| word.hides(recipient, &view.post))
            })
        });
        Ok(NotificationPage {
            notifications,
            next,
        })
    }

    /// `latest` までの通知を、見たことにする
    pub async fn mark_notifications_read(
        &self,
        recipient: AccountId,
        latest: NotificationId,
    ) -> Result<(), crate::Error> {
        let store = &self.ports.store;
        Ok(store.mark_notifications_read(recipient, latest).await?)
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
