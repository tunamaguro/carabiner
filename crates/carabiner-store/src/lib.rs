//! carabiner のデータを SQLite と PostgreSQL に保存するアダプター
//!
//! [`SqliteStore`] と [`PgStore`] は、ドメインの保存先と、連合のプロトコルに固有の情報の保存先を兼ねる。
//! 変更と一緒に保存した出来事は、`event_worker` が作るワーカーが
//! [`Federation::announce`](carabiner_domain::port::Federation::announce) に渡す。

use std::collections::HashMap;

use carabiner_activitypub::ReceivedActivity;
use carabiner_domain::{
    Account, AccountId, Application, Attachment, AttachmentKind, Avatar, Boost, EmailAddress,
    Emoji, Event, Follow, FollowEntry, FollowState, Mail, MailContent, MediaFormat, Notification,
    NotificationKind, PostId, PostView, Reaction, RegistrationMode, RestrictionKind, RichText,
    Role, Span, SpanKind, StoredMedia, Username, Visibility, VisitorAccess, WebUrl,
};
use serde::{Deserialize, Serialize};

mod postgres;
pub use postgres::PgStore;
mod rusqlite;
pub use rusqlite::SqliteStore;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const MAX_CONCURRENT_EVENTS: std::num::NonZeroUsize = std::num::NonZeroUsize::new(4).unwrap();

/// 出来事を他のサーバーに伝えるジョブ
#[derive(Serialize, Deserialize)]
enum AnnounceEvent {
    PostPublished {
        post_id: i64,
    },
    PostEdited {
        post_id: i64,
    },
    PostDeleted {
        post_id: i64,
        author_id: i64,
        visibility: String,
        involved_ids: Vec<i64>,
    },
    FollowRequested(FollowRecord),
    FollowAccepted(FollowRecord),
    FollowRejected(FollowRecord),
    FollowCancelled(FollowRecord),
    Reacted(ReactionRecord),
    ReactionCancelled(ReactionRecord),
    Boosted(BoostRecord),
    BoostCancelled(BoostRecord),
    ProfileUpdated {
        account_id: i64,
    },
    AccountDeleted {
        account_id: i64,
    },
}

impl From<Event> for AnnounceEvent {
    fn from(event: Event) -> Self {
        match event {
            Event::PostPublished(id) => Self::PostPublished {
                post_id: id.as_i64(),
            },
            Event::PostEdited(id) => Self::PostEdited {
                post_id: id.as_i64(),
            },
            Event::PostDeleted {
                id,
                author,
                visibility,
                involved,
            } => Self::PostDeleted {
                post_id: id.as_i64(),
                author_id: author.as_i64(),
                visibility: encode_visibility(visibility).to_owned(),
                involved_ids: involved.into_iter().map(AccountId::as_i64).collect(),
            },
            Event::FollowRequested(follow) => Self::FollowRequested(follow.into()),
            Event::FollowAccepted(follow) => Self::FollowAccepted(follow.into()),
            Event::FollowRejected(follow) => Self::FollowRejected(follow.into()),
            Event::FollowCancelled(follow) => Self::FollowCancelled(follow.into()),
            Event::Reacted(reaction) => Self::Reacted(reaction.into()),
            Event::ReactionCancelled(reaction) => Self::ReactionCancelled(reaction.into()),
            Event::Boosted(boost) => Self::Boosted(boost.into()),
            Event::BoostCancelled(boost) => Self::BoostCancelled(boost.into()),
            Event::ProfileUpdated(id) => Self::ProfileUpdated {
                account_id: id.as_i64(),
            },
            Event::AccountDeleted(id) => Self::AccountDeleted {
                account_id: id.as_i64(),
            },
        }
    }
}

impl carabiner_job_queue::Job for AnnounceEvent {
    const QUEUE_NAME: &'static str = "announce_event";
    type Context = std::sync::Arc<dyn carabiner_domain::port::Federation>;

    async fn call(
        self,
        federation: Self::Context,
        _: &dyn carabiner_job_queue::Attempt,
    ) -> Result<(), carabiner_job_queue::JobFailure> {
        let event = match self {
            Self::PostPublished { post_id } => Event::PostPublished(PostId::from_i64(post_id)),
            Self::PostEdited { post_id } => Event::PostEdited(PostId::from_i64(post_id)),
            Self::PostDeleted {
                post_id,
                author_id,
                visibility,
                involved_ids,
            } => Event::PostDeleted {
                id: PostId::from_i64(post_id),
                author: AccountId::from_i64(author_id),
                visibility: decode_visibility(&visibility)?,
                involved: involved_ids.into_iter().map(AccountId::from_i64).collect(),
            },
            Self::FollowRequested(follow) => Event::FollowRequested(follow.try_into()?),
            Self::FollowAccepted(follow) => Event::FollowAccepted(follow.try_into()?),
            Self::FollowRejected(follow) => Event::FollowRejected(follow.try_into()?),
            Self::FollowCancelled(follow) => Event::FollowCancelled(follow.try_into()?),
            Self::Reacted(reaction) => Event::Reacted(reaction.try_into()?),
            Self::ReactionCancelled(reaction) => Event::ReactionCancelled(reaction.try_into()?),
            Self::Boosted(boost) => Event::Boosted(boost.into()),
            Self::BoostCancelled(boost) => Event::BoostCancelled(boost.into()),
            Self::ProfileUpdated { account_id } => {
                Event::ProfileUpdated(AccountId::from_i64(account_id))
            }
            Self::AccountDeleted { account_id } => {
                Event::AccountDeleted(AccountId::from_i64(account_id))
            }
        };
        federation.announce(event).await?;
        Ok(())
    }
}

/// メールを送るジョブ
#[derive(Serialize, Deserialize)]
struct SendMail {
    to: String,
    content: MailRecord,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MailRecord {
    ConfirmAddress { token: String },
    Approved { username: String },
    Rejected { username: String },
}

impl From<Mail> for SendMail {
    fn from(mail: Mail) -> Self {
        Self {
            to: mail.to.as_str().to_owned(),
            content: match mail.content {
                MailContent::ConfirmAddress(token) => MailRecord::ConfirmAddress {
                    token: token.as_str().to_owned(),
                },
                MailContent::Approved(username) => MailRecord::Approved {
                    username: username.as_str().to_owned(),
                },
                MailContent::Rejected(username) => MailRecord::Rejected {
                    username: username.as_str().to_owned(),
                },
            },
        }
    }
}

impl carabiner_job_queue::Job for SendMail {
    const QUEUE_NAME: &'static str = "send_mail";
    type Context = std::sync::Arc<dyn carabiner_domain::port::Mailer>;

    async fn call(
        self,
        mailer: Self::Context,
        _: &dyn carabiner_job_queue::Attempt,
    ) -> Result<(), carabiner_job_queue::JobFailure> {
        let mail = Mail {
            to: EmailAddress::parse(&self.to)?,
            content: match self.content {
                MailRecord::ConfirmAddress { token } => MailContent::ConfirmAddress(
                    carabiner_domain::Token::parse(&token).ok_or("invalid token")?,
                ),
                MailRecord::Approved { username } => {
                    MailContent::Approved(Username::parse(&username)?)
                }
                MailRecord::Rejected { username } => {
                    MailContent::Rejected(Username::parse(&username)?)
                }
            },
        };
        mailer.send(&mail).await?;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct FollowRecord {
    id: i64,
    follower_id: i64,
    followee_id: i64,
    state: String,
}

impl From<Follow> for FollowRecord {
    fn from(follow: Follow) -> Self {
        Self {
            id: follow.id.as_i64(),
            follower_id: follow.follower.as_i64(),
            followee_id: follow.followee.as_i64(),
            state: match follow.state {
                FollowState::Pending => "pending",
                FollowState::Accepted => "accepted",
            }
            .to_owned(),
        }
    }
}

impl TryFrom<FollowRecord> for Follow {
    type Error = BoxError;

    fn try_from(record: FollowRecord) -> Result<Self, BoxError> {
        Ok(Self {
            id: carabiner_domain::FollowId::from_i64(record.id),
            follower: AccountId::from_i64(record.follower_id),
            followee: AccountId::from_i64(record.followee_id),
            state: match &*record.state {
                "pending" => FollowState::Pending,
                "accepted" => FollowState::Accepted,
                state => return Err(format!("unknown follow state `{state}`").into()),
            },
        })
    }
}

#[derive(Serialize, Deserialize)]
struct ReactionRecord {
    id: i64,
    account_id: i64,
    post_id: i64,
    emoji: String,
}

impl From<Reaction> for ReactionRecord {
    fn from(reaction: Reaction) -> Self {
        Self {
            id: reaction.id.as_i64(),
            account_id: reaction.account.as_i64(),
            post_id: reaction.post.as_i64(),
            emoji: encode_emoji(reaction.emoji.as_ref()).to_owned(),
        }
    }
}

impl TryFrom<ReactionRecord> for Reaction {
    type Error = BoxError;

    fn try_from(record: ReactionRecord) -> Result<Self, BoxError> {
        Ok(Self {
            id: carabiner_domain::ReactionId::from_i64(record.id),
            account: AccountId::from_i64(record.account_id),
            post: PostId::from_i64(record.post_id),
            emoji: decode_emoji(&record.emoji)?,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct BoostRecord {
    id: i64,
    account_id: i64,
    post_id: i64,
}

impl From<Boost> for BoostRecord {
    fn from(boost: Boost) -> Self {
        Self {
            id: boost.id.as_i64(),
            account_id: boost.account.as_i64(),
            post_id: boost.post.as_i64(),
        }
    }
}

impl From<BoostRecord> for Boost {
    fn from(record: BoostRecord) -> Self {
        Self {
            id: carabiner_domain::BoostId::from_i64(record.id),
            account: AccountId::from_i64(record.account_id),
            post: PostId::from_i64(record.post_id),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ActivityRecord {
    Follow {
        follower_id: i64,
        followee_id: i64,
    },
    Reaction {
        account_id: i64,
        post_id: i64,
        emoji: String,
    },
    Boost {
        account_id: i64,
        post_id: i64,
    },
}

fn encode_activity(activity: &ReceivedActivity) -> serde_json::Result<String> {
    serde_json::to_string(&match activity {
        ReceivedActivity::Follow { follower, followee } => ActivityRecord::Follow {
            follower_id: follower.as_i64(),
            followee_id: followee.as_i64(),
        },
        ReceivedActivity::Reaction {
            account,
            post,
            emoji,
        } => ActivityRecord::Reaction {
            account_id: account.as_i64(),
            post_id: post.as_i64(),
            emoji: encode_emoji(emoji.as_ref()).to_owned(),
        },
        ReceivedActivity::Boost { account, post } => ActivityRecord::Boost {
            account_id: account.as_i64(),
            post_id: post.as_i64(),
        },
    })
}

fn decode_activity(activity: &str) -> Result<ReceivedActivity, BoxError> {
    Ok(match serde_json::from_str(activity)? {
        ActivityRecord::Follow {
            follower_id,
            followee_id,
        } => ReceivedActivity::Follow {
            follower: AccountId::from_i64(follower_id),
            followee: AccountId::from_i64(followee_id),
        },
        ActivityRecord::Reaction {
            account_id,
            post_id,
            emoji,
        } => ReceivedActivity::Reaction {
            account: AccountId::from_i64(account_id),
            post: PostId::from_i64(post_id),
            emoji: decode_emoji(&emoji)?,
        },
        ActivityRecord::Boost {
            account_id,
            post_id,
        } => ReceivedActivity::Boost {
            account: AccountId::from_i64(account_id),
            post: PostId::from_i64(post_id),
        },
    })
}

/// アクティビティをしたアカウントの ID
fn activity_account_id(activity: &ReceivedActivity) -> i64 {
    match activity {
        ReceivedActivity::Follow { follower, .. } => follower.as_i64(),
        ReceivedActivity::Reaction { account, .. } | ReceivedActivity::Boost { account, .. } => {
            account.as_i64()
        }
    }
}

/// 一つの会話として返す投稿の ID
struct ThreadIds {
    ids: Vec<i64>,
    omits_ancestors: bool,
    omits_replies: bool,
}

impl ThreadIds {
    /// 投稿自身から始まる返信元と、投稿から続く返信を、どちらも投稿に近い順に受け取る
    fn merge(
        mut ancestors: Vec<i64>,
        descendants: impl Iterator<Item = i64>,
        limit: usize,
    ) -> Self {
        let omits_ancestors = ancestors.len() > limit / 2;
        ancestors.truncate(limit / 2);
        let mut thread = Self {
            ids: ancestors,
            omits_ancestors,
            omits_replies: false,
        };
        for id in descendants {
            if thread.ids.contains(&id) {
                continue;
            }
            if thread.ids.len() == limit {
                thread.omits_replies = true;
                break;
            }
            thread.ids.push(id);
        }
        thread
    }
}

/// 読むタイムラインの種類
#[derive(Clone, Copy)]
enum TimelineKind {
    Home,
    Local,
    Account(AccountId),
}

struct ApplicationRecord {
    id: i64,
    username: String,
    email: String,
    message: String,
    password_hash: String,
}

impl TryFrom<ApplicationRecord> for Application {
    type Error = BoxError;

    fn try_from(record: ApplicationRecord) -> Result<Self, BoxError> {
        Ok(Self {
            id: carabiner_domain::ApplicationId::from_i64(record.id),
            username: Username::parse(&record.username)?,
            email: EmailAddress::parse(&record.email)?,
            message: record.message,
            password_hash: record.password_hash,
        })
    }
}

fn follow_entries(follows: &[(i64, i64)], accounts: Vec<Account>) -> Vec<FollowEntry> {
    let mut accounts: HashMap<_, _> = accounts
        .into_iter()
        .map(|account| (account.id.as_i64(), account))
        .collect();
    follows
        .iter()
        .filter_map(|(id, account)| {
            Some(FollowEntry {
                id: carabiner_domain::FollowId::from_i64(*id),
                account: accounts.remove(account)?,
            })
        })
        .collect()
}

struct AccountRecord {
    id: i64,
    username: String,
    host: Option<String>,
    display_name: String,
    bio: String,
    bio_spans: String,
    avatar_key: Option<String>,
    avatar_format: Option<String>,
    avatar_url: Option<String>,
    approves_followers: bool,
    shown_to_visitors: String,
    suspended: bool,
    origin_url: Option<String>,
}

impl TryFrom<AccountRecord> for Account {
    type Error = BoxError;

    fn try_from(record: AccountRecord) -> Result<Self, BoxError> {
        Ok(Self {
            id: AccountId::from_i64(record.id),
            handle: carabiner_domain::Handle {
                username: record.username,
                host: record.host.as_deref().map(decode_host).transpose()?,
            },
            display_name: record.display_name,
            bio: decode_rich_text(record.bio, &record.bio_spans)?,
            avatar: match (record.avatar_key, record.avatar_format, record.avatar_url) {
                (Some(key), Some(format), _) => Some(Avatar::Stored(decode_media(&key, &format)?)),
                (_, _, url) => url
                    .as_deref()
                    .map(decode_url)
                    .transpose()?
                    .map(Avatar::Remote),
            },
            approves_followers: record.approves_followers,
            shown_to_visitors: match &*record.shown_to_visitors {
                "public" => VisitorAccess::PublicOnly,
                "unlisted" => VisitorAccess::PublicAndUnlisted,
                "nothing" => VisitorAccess::Nothing,
                access => return Err(format!("unknown visitor access `{access}`").into()),
            },
            suspended: record.suspended,
            origin_url: record.origin_url.as_deref().map(decode_url).transpose()?,
        })
    }
}

struct AvatarColumns<'a> {
    key: Option<&'a str>,
    url: Option<&'a str>,
}

fn encode_avatar(avatar: Option<&Avatar>) -> AvatarColumns<'_> {
    match avatar {
        None => AvatarColumns {
            key: None,
            url: None,
        },
        Some(Avatar::Stored(file)) => AvatarColumns {
            key: Some(file.key.as_str()),
            url: None,
        },
        Some(Avatar::Remote(url)) => AvatarColumns {
            key: None,
            url: Some(url.as_str()),
        },
    }
}

struct PostRecord {
    id: i64,
    author_id: i64,
    warning: Option<String>,
    body: String,
    body_spans: String,
    visibility: String,
    in_reply_to: Option<i64>,
    is_partial: bool,
    mentions: Vec<i64>,
    published_at: std::time::SystemTime,
    edited_at: Option<std::time::SystemTime>,
    origin_url: Option<String>,
    viewer_follows_author: bool,
    author_blocks_viewer: bool,
    viewer_hides_author: bool,
    boosts: i64,
    boosted_by_viewer: bool,
    bookmarked_by_viewer: bool,
}

struct AttachmentRecord {
    post_id: i64,
    media_key: Option<String>,
    media_format: Option<String>,
    url: Option<String>,
    kind: Option<String>,
    description: String,
}

struct ReactionCountRecord {
    post_id: i64,
    emoji: String,
    count: i64,
    by_viewer: bool,
}

struct EntryRecord {
    position: i64,
    post_id: i64,
    /// ブーストによって現れた項目なら、ブーストしたアカウント
    booster_id: Option<i64>,
}

struct NotificationRecord {
    id: i64,
    recipient_id: i64,
    actor_id: i64,
    kind: String,
    post_id: Option<i64>,
    emoji: Option<String>,
}

impl From<Notification> for NotificationRecord {
    fn from(notification: Notification) -> Self {
        let (kind, post, emoji) = match notification.kind {
            NotificationKind::Followed => ("followed", None, None),
            NotificationKind::Mentioned(post) => ("mentioned", Some(post), None),
            NotificationKind::Reacted(post, emoji) => (
                "reacted",
                Some(post),
                Some(encode_emoji(emoji.as_ref()).to_owned()),
            ),
            NotificationKind::Boosted(post) => ("boosted", Some(post), None),
        };
        Self {
            id: notification.id.as_i64(),
            recipient_id: notification.recipient.as_i64(),
            actor_id: notification.actor.as_i64(),
            kind: kind.to_owned(),
            post_id: post.map(PostId::as_i64),
            emoji,
        }
    }
}

/// 一覧の表示に使う投稿とアカウント
struct Views {
    posts: HashMap<PostId, PostView>,
    accounts: HashMap<AccountId, Account>,
}

impl Views {
    fn new(
        posts: Vec<PostRecord>,
        attachments: Vec<AttachmentRecord>,
        reactions: Vec<ReactionCountRecord>,
        accounts: Vec<Account>,
    ) -> Result<Self, BoxError> {
        let accounts: HashMap<_, _> = accounts
            .into_iter()
            .map(|account| (account.id, account))
            .collect();
        let mut views = HashMap::with_capacity(posts.len());
        for record in posts {
            let id = PostId::from_i64(record.id);
            // 投稿を読んだあとに、投稿者が削除されていることがある
            let Some(author) = accounts.get(&AccountId::from_i64(record.author_id)) else {
                continue;
            };
            let post = carabiner_domain::Post {
                id,
                author: author.id,
                warning: record.warning,
                body: decode_rich_text(record.body, &record.body_spans)?,
                visibility: decode_visibility(&record.visibility)?,
                in_reply_to: record.in_reply_to.map(PostId::from_i64),
                mentions: record
                    .mentions
                    .into_iter()
                    .map(AccountId::from_i64)
                    .collect(),
                attachments: Vec::new(),
                is_partial: record.is_partial,
                published_at: record.published_at,
                edited_at: record.edited_at,
                origin_url: record.origin_url.as_deref().map(decode_url).transpose()?,
            };
            let view = PostView {
                post,
                author: author.clone(),
                relation: carabiner_domain::AuthorRelation {
                    follows: record.viewer_follows_author,
                    blocked_by: record.author_blocks_viewer,
                    hides: record.viewer_hides_author,
                },
                reactions: Vec::new(),
                boosts: record.boosts.try_into()?,
                boosted_by_viewer: record.boosted_by_viewer,
                bookmarked_by_viewer: record.bookmarked_by_viewer,
            };
            views.insert(id, view);
        }
        for record in attachments {
            let Some(view) = views.get_mut(&PostId::from_i64(record.post_id)) else {
                continue;
            };
            view.post.attachments.push(
                match (
                    record.media_key,
                    record.media_format,
                    record.url,
                    record.kind,
                ) {
                    (Some(key), Some(format), None, None) => Attachment::Stored {
                        file: decode_media(&key, &format)?,
                        description: record.description,
                    },
                    (None, None, Some(url), Some(kind)) => Attachment::Remote {
                        url: decode_url(&url)?,
                        kind: match &*kind {
                            "image" => AttachmentKind::Image,
                            "video" => AttachmentKind::Video,
                            "audio" => AttachmentKind::Audio,
                            "other" => AttachmentKind::Other,
                            kind => return Err(format!("unknown attachment kind `{kind}`").into()),
                        },
                        description: record.description,
                    },
                    _ => return Err("an attachment must have either a file or a URL".into()),
                },
            );
        }
        for record in reactions {
            if let Some(view) = views.get_mut(&PostId::from_i64(record.post_id)) {
                view.reactions.push(carabiner_domain::ReactionCount {
                    emoji: decode_emoji(&record.emoji)?,
                    count: record.count.try_into()?,
                    by_viewer: record.by_viewer,
                });
            }
        }
        Ok(Self {
            posts: views,
            accounts,
        })
    }

    /// 読んでいる間に消えた投稿の項目は除く
    fn timeline(&self, entries: &[EntryRecord]) -> Vec<carabiner_domain::TimelineEntry> {
        entries
            .iter()
            .filter_map(|entry| {
                Some(carabiner_domain::TimelineEntry {
                    position: carabiner_domain::Position::from_i64(entry.position),
                    view: self.posts.get(&PostId::from_i64(entry.post_id))?.clone(),
                    boosted_by: match entry.booster_id.map(AccountId::from_i64) {
                        Some(booster) => Some(self.accounts.get(&booster)?.clone()),
                        None => None,
                    },
                })
            })
            .collect()
    }

    /// 読んでいる間に消えた投稿とアカウントの通知は除く
    fn notifications(
        &self,
        records: Vec<NotificationRecord>,
    ) -> Result<Vec<carabiner_domain::NotificationView>, BoxError> {
        let mut views = Vec::with_capacity(records.len());
        for record in records {
            let Some(actor) = self.accounts.get(&AccountId::from_i64(record.actor_id)) else {
                continue;
            };
            let emoji = record.emoji.as_deref().map(decode_emoji).transpose()?;
            let (kind, post) = match (&*record.kind, record.post_id.map(PostId::from_i64)) {
                ("followed", None) => (NotificationKind::Followed, None),
                (kind, Some(id)) => {
                    let Some(view) = self.posts.get(&id) else {
                        continue;
                    };
                    let kind = match (kind, emoji) {
                        ("mentioned", None) => NotificationKind::Mentioned(id),
                        ("reacted", Some(emoji)) => NotificationKind::Reacted(id, emoji),
                        ("boosted", None) => NotificationKind::Boosted(id),
                        _ => return Err(format!("unknown notification kind `{kind}`").into()),
                    };
                    (kind, Some(view.clone()))
                }
                (kind, None) => return Err(format!("unknown notification kind `{kind}`").into()),
            };
            views.push(carabiner_domain::NotificationView {
                notification: Notification {
                    id: carabiner_domain::NotificationId::from_i64(record.id),
                    recipient: AccountId::from_i64(record.recipient_id),
                    actor: actor.id,
                    kind,
                },
                actor: actor.clone(),
                post,
            });
        }
        Ok(views)
    }
}

struct AttachmentColumns<'a> {
    media_key: Option<&'a str>,
    url: Option<&'a str>,
    kind: Option<&'static str>,
    description: &'a str,
}

fn encode_attachment(attachment: &Attachment) -> AttachmentColumns<'_> {
    match attachment {
        Attachment::Stored { file, description } => AttachmentColumns {
            media_key: Some(file.key.as_str()),
            url: None,
            kind: None,
            description,
        },
        Attachment::Remote {
            url,
            kind,
            description,
        } => AttachmentColumns {
            media_key: None,
            url: Some(url.as_str()),
            kind: Some(match kind {
                AttachmentKind::Image => "image",
                AttachmentKind::Video => "video",
                AttachmentKind::Audio => "audio",
                AttachmentKind::Other => "other",
            }),
            description,
        },
    }
}

fn encode_visibility(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Public => "public",
        Visibility::Unlisted => "unlisted",
        Visibility::Followers => "followers",
        Visibility::Direct => "direct",
    }
}

fn decode_visibility(visibility: &str) -> Result<Visibility, BoxError> {
    match visibility {
        "public" => Ok(Visibility::Public),
        "unlisted" => Ok(Visibility::Unlisted),
        "followers" => Ok(Visibility::Followers),
        "direct" => Ok(Visibility::Direct),
        visibility => Err(format!("unknown visibility `{visibility}`").into()),
    }
}

fn encode_visitor_access(access: VisitorAccess) -> &'static str {
    match access {
        VisitorAccess::PublicOnly => "public",
        VisitorAccess::PublicAndUnlisted => "unlisted",
        VisitorAccess::Nothing => "nothing",
    }
}

fn encode_registration(mode: RegistrationMode) -> &'static str {
    match mode {
        RegistrationMode::Invite => "invite",
        RegistrationMode::Approval => "approval",
        RegistrationMode::Open => "open",
        RegistrationMode::Closed => "closed",
    }
}

fn decode_registration(mode: &str) -> Result<RegistrationMode, BoxError> {
    match mode {
        "invite" => Ok(RegistrationMode::Invite),
        "approval" => Ok(RegistrationMode::Approval),
        "open" => Ok(RegistrationMode::Open),
        "closed" => Ok(RegistrationMode::Closed),
        mode => Err(format!("unknown registration mode `{mode}`").into()),
    }
}

/// `time` に作った ID のうち、最も小さいもの
fn first_id_at(time: std::time::SystemTime) -> Result<i64, BoxError> {
    let millis = time.duration_since(std::time::UNIX_EPOCH)?.as_millis();
    Ok(i64::try_from(millis)? << 16)
}

fn encode_role(role: Role) -> &'static str {
    match role {
        Role::Member => "member",
        Role::Moderator => "moderator",
        Role::Admin => "admin",
    }
}

fn decode_role(role: &str) -> Result<Role, BoxError> {
    match role {
        "member" => Ok(Role::Member),
        "moderator" => Ok(Role::Moderator),
        "admin" => Ok(Role::Admin),
        role => Err(format!("unknown role `{role}`").into()),
    }
}

fn encode_restriction_kind(kind: RestrictionKind) -> &'static str {
    match kind {
        RestrictionKind::Mute => "mute",
        RestrictionKind::Block => "block",
    }
}

fn decode_restriction_kind(kind: &str) -> Result<RestrictionKind, BoxError> {
    match kind {
        "mute" => Ok(RestrictionKind::Mute),
        "block" => Ok(RestrictionKind::Block),
        kind => Err(format!("unknown restriction kind `{kind}`").into()),
    }
}

fn encode_media_format(format: MediaFormat) -> &'static str {
    match format {
        MediaFormat::Jpeg => "jpeg",
        MediaFormat::Png => "png",
        MediaFormat::Gif => "gif",
        MediaFormat::WebP => "webp",
        MediaFormat::Mp4 => "mp4",
        MediaFormat::WebM => "webm",
        MediaFormat::Mp3 => "mp3",
        MediaFormat::M4a => "m4a",
        MediaFormat::Ogg => "ogg",
    }
}

fn decode_media(key: &str, format: &str) -> Result<StoredMedia, BoxError> {
    Ok(StoredMedia {
        key: decode_media_key(key)?,
        format: match format {
            "jpeg" => MediaFormat::Jpeg,
            "png" => MediaFormat::Png,
            "gif" => MediaFormat::Gif,
            "webp" => MediaFormat::WebP,
            "mp4" => MediaFormat::Mp4,
            "webm" => MediaFormat::WebM,
            "mp3" => MediaFormat::Mp3,
            "m4a" => MediaFormat::M4a,
            "ogg" => MediaFormat::Ogg,
            format => return Err(format!("unknown media format `{format}`").into()),
        },
    })
}

fn decode_media_key(key: &str) -> Result<carabiner_domain::MediaKey, BoxError> {
    carabiner_domain::MediaKey::parse(key)
        .ok_or_else(|| format!("invalid media key `{key}`").into())
}

/// いいねを空の文字列で表す
fn encode_emoji(emoji: Option<&Emoji>) -> &str {
    emoji.map_or("", Emoji::as_str)
}

fn decode_emoji(emoji: &str) -> Result<Option<Emoji>, BoxError> {
    if emoji.is_empty() {
        return Ok(None);
    }
    match Emoji::parse(emoji) {
        Some(emoji) => Ok(Some(emoji)),
        None => Err(format!("invalid emoji `{emoji}`").into()),
    }
}

fn decode_host(host: &str) -> Result<carabiner_domain::Host, BoxError> {
    carabiner_domain::Host::parse(host).ok_or_else(|| format!("invalid host `{host}`").into())
}

/// トークンは推測できない乱数なので、ソルトなしのハッシュでも元に戻せない
fn token_hash(token: &carabiner_domain::Token) -> aws_lc_rs::digest::Digest {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, token.as_str().as_bytes())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SpanRecord {
    Link {
        start: usize,
        end: usize,
        url: String,
    },
    Mention {
        start: usize,
        end: usize,
        account_id: i64,
    },
}

fn encode_spans(text: &RichText) -> serde_json::Result<String> {
    let records: Vec<SpanRecord> = text
        .spans()
        .iter()
        .map(
            |&Span {
                 start,
                 end,
                 ref kind,
             }| match kind {
                SpanKind::Link(url) => SpanRecord::Link {
                    start,
                    end,
                    url: url.as_str().to_owned(),
                },
                SpanKind::Mention(account) => SpanRecord::Mention {
                    start,
                    end,
                    account_id: account.as_i64(),
                },
            },
        )
        .collect();
    serde_json::to_string(&records)
}

fn decode_rich_text(text: String, spans: &str) -> Result<RichText, BoxError> {
    let spans = serde_json::from_str::<Vec<SpanRecord>>(spans)?
        .into_iter()
        .map(|record| {
            Ok(match record {
                SpanRecord::Link { start, end, url } => Span {
                    start,
                    end,
                    kind: SpanKind::Link(decode_url(&url)?),
                },
                SpanRecord::Mention {
                    start,
                    end,
                    account_id,
                } => Span {
                    start,
                    end,
                    kind: SpanKind::Mention(AccountId::from_i64(account_id)),
                },
            })
        })
        .collect::<Result<_, BoxError>>()?;
    Ok(RichText::new(text, spans))
}

fn decode_url(url: &str) -> Result<WebUrl, BoxError> {
    WebUrl::parse(url).ok_or_else(|| format!("invalid URL `{url}`").into())
}

/// 鍵の持ち主のアカウントの ID。`None` は、このインスタンス自身を表す。
fn signer_id(signer: carabiner_activitypub::Signer) -> Option<i64> {
    match signer {
        carabiner_activitypub::Signer::Instance => None,
        carabiner_activitypub::Signer::Account(id) => Some(id.as_i64()),
    }
}
