//! carabiner のデータを SQLite と PostgreSQL に保存するアダプター
//!
//! [`SqliteStore`] と [`PgStore`] は、ドメインの保存先と、連合のプロトコルに固有の情報の保存先を兼ねる。
//! 変更と一緒に保存した出来事は、`event_worker` が作るワーカーが
//! [`Federation::announce`](carabiner_domain::port::Federation::announce) に渡す。

use carabiner_domain::{
    Account, AccountId, Event, Follow, FollowState, PostId, PostView, RichText, Role, Span,
    SpanKind, Visibility, WebUrl,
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
    PostPublished { post_id: i64 },
    FollowRequested(FollowRecord),
    FollowAccepted(FollowRecord),
    FollowRejected(FollowRecord),
    FollowCancelled(FollowRecord),
}

impl From<Event> for AnnounceEvent {
    fn from(event: Event) -> Self {
        match event {
            Event::PostPublished(id) => Self::PostPublished {
                post_id: id.as_i64(),
            },
            Event::FollowRequested(follow) => Self::FollowRequested(follow.into()),
            Event::FollowAccepted(follow) => Self::FollowAccepted(follow.into()),
            Event::FollowRejected(follow) => Self::FollowRejected(follow.into()),
            Event::FollowCancelled(follow) => Self::FollowCancelled(follow.into()),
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
            Self::FollowRequested(follow) => Event::FollowRequested(follow.try_into()?),
            Self::FollowAccepted(follow) => Event::FollowAccepted(follow.try_into()?),
            Self::FollowRejected(follow) => Event::FollowRejected(follow.try_into()?),
            Self::FollowCancelled(follow) => Event::FollowCancelled(follow.try_into()?),
        };
        federation.announce(event).await?;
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

struct AccountRecord {
    id: i64,
    username: String,
    host: Option<String>,
    display_name: String,
    bio: String,
    bio_spans: String,
    approves_followers: bool,
    origin_url: Option<String>,
}

impl TryFrom<AccountRecord> for Account {
    type Error = BoxError;

    fn try_from(record: AccountRecord) -> Result<Self, BoxError> {
        Ok(Self {
            id: AccountId::from_i64(record.id),
            handle: carabiner_domain::Handle {
                username: record.username,
                host: record
                    .host
                    .map(|host| {
                        carabiner_domain::Host::parse(&host).ok_or(format!("invalid host `{host}`"))
                    })
                    .transpose()?,
            },
            display_name: record.display_name,
            bio: decode_rich_text(record.bio, &record.bio_spans)?,
            approves_followers: record.approves_followers,
            origin_url: record.origin_url.as_deref().map(decode_url).transpose()?,
        })
    }
}

struct PostRecord {
    id: i64,
    author_id: i64,
    body: String,
    body_spans: String,
    visibility: String,
    in_reply_to: Option<i64>,
    mentions: Vec<i64>,
    published_at: std::time::SystemTime,
    origin_url: Option<String>,
    viewer_follows_author: bool,
}

/// `posts` の順のまま、`authors` から投稿者を探して組み合わせる
fn post_views(posts: Vec<PostRecord>, authors: Vec<Account>) -> Result<Vec<PostView>, BoxError> {
    let authors: std::collections::HashMap<AccountId, Account> = authors
        .into_iter()
        .map(|account| (account.id, account))
        .collect();
    posts
        .into_iter()
        .map(|record| {
            let author = AccountId::from_i64(record.author_id);
            Ok(PostView {
                post: carabiner_domain::Post {
                    id: PostId::from_i64(record.id),
                    author,
                    body: decode_rich_text(record.body, &record.body_spans)?,
                    visibility: match &*record.visibility {
                        "public" => Visibility::Public,
                        "unlisted" => Visibility::Unlisted,
                        "followers" => Visibility::Followers,
                        visibility => {
                            return Err(format!("unknown visibility `{visibility}`").into());
                        }
                    },
                    in_reply_to: record.in_reply_to.map(PostId::from_i64),
                    mentions: record
                        .mentions
                        .into_iter()
                        .map(AccountId::from_i64)
                        .collect(),
                    published_at: record.published_at,
                    origin_url: record.origin_url.as_deref().map(decode_url).transpose()?,
                },
                author: authors
                    .get(&author)
                    .ok_or("the author of a post is missing")?
                    .clone(),
                viewer_follows_author: record.viewer_follows_author,
            })
        })
        .collect()
}

fn encode_visibility(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Public => "public",
        Visibility::Unlisted => "unlisted",
        Visibility::Followers => "followers",
    }
}

fn encode_role(role: Role) -> &'static str {
    match role {
        Role::Member => "member",
        Role::Admin => "admin",
    }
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
