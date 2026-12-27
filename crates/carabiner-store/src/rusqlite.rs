use std::time::{SystemTime, UNIX_EPOCH};

use carabiner_activitypub::{RemoteActor, Signer};
use carabiner_domain::{
    Account, AccountId, Event, Failure, Follow, FollowId, Post, PostId, PostView,
};
use carabiner_migrator::Migrator;
use rusqlite::Connection;

use crate::{AnnounceEvent, BoxError, BoxFuture, FollowRecord};

#[rustfmt::skip]
#[allow(dead_code, clippy::complexity, clippy::style)]
mod queries;

const MIGRATIONS: &[carabiner_migrator::Migration] =
    carabiner_migrator::embed_migrations!("migrations/rusqlite");

/// SQLite に保存する
///
/// 渡す接続では、外部キー制約を有効にしておく。
#[derive(Debug, Clone)]
pub struct SqliteStore {
    conn: carabiner_rusqlite::AsyncConnection,
}

impl SqliteStore {
    pub fn new(conn: carabiner_rusqlite::AsyncConnection) -> Self {
        Self { conn }
    }

    /// ジョブキューのものも含め、必要なテーブルを作り、最新の形にする。適用済みなら何もしない。
    pub async fn migrate(&self) -> Result<(), Failure> {
        carabiner_job_queue::RusqliteQueue::new(self.conn.clone())
            .migrate()
            .await
            .map_err(Failure::new)?;
        self.call(|conn| {
            Ok(carabiner_migrator::RusqliteMigrator::new(conn).run_migrate(MIGRATIONS)?)
        })
        .await
    }

    /// 保存した出来事を `federation` に渡すワーカーを作る
    pub fn event_worker(
        &self,
        federation: std::sync::Arc<dyn carabiner_domain::port::Federation>,
    ) -> carabiner_job_queue::Worker<std::sync::Arc<dyn carabiner_domain::port::Federation>> {
        let queue = carabiner_job_queue::RusqliteQueue::new(self.conn.clone());
        carabiner_job_queue::Worker::new(std::sync::Arc::new(queue), federation)
            .register::<carabiner_job_queue::Json<AnnounceEvent>>(crate::MAX_CONCURRENT_EVENTS)
    }

    fn call<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Connection) -> Result<T, BoxError> + Send + 'static,
    ) -> BoxFuture<'_, Result<T, Failure>> {
        Box::pin(async move {
            self.conn
                .call(operation)
                .await
                .map_err(Failure::new)?
                .map_err(Failure::new)
        })
    }
}

fn insert_account(conn: &Connection, account: &Account) -> Result<bool, BoxError> {
    let inserted = queries::InsertAccount::builder()
        .id(account.id.as_i64())
        .username(&account.handle.username)
        .host(account.handle.host.as_ref().map(|host| host.as_str()))
        .display_name(&account.display_name)
        .bio(account.bio.text())
        .bio_spans(&crate::encode_spans(&account.bio)?)
        .approves_followers(account.approves_followers.into())
        .origin_url(account.origin_url.as_ref().map(|url| url.as_str()))
        .build()
        .execute(conn)?;
    Ok(inserted > 0)
}

fn enqueue_event(tx: &rusqlite::Transaction<'_>, event: Option<Event>) -> Result<(), BoxError> {
    if let Some(event) = event {
        let job = carabiner_job_queue::Json(AnnounceEvent::from(event));
        carabiner_job_queue::RusqliteQueue::enqueue_tx(tx, carabiner_job_queue::NewJob::new(job)?)?;
    }
    Ok(())
}

fn find_accounts(conn: &Connection, ids: &[i64]) -> Result<Vec<Account>, BoxError> {
    queries::FindAccounts::builder()
        .ids(&serde_json::to_string(ids)?)
        .build()
        .query_many(conn)?
        .into_iter()
        .map(|row| {
            crate::AccountRecord {
                id: row.id,
                username: row.username,
                host: row.host,
                display_name: row.display_name,
                bio: row.bio,
                bio_spans: row.bio_spans,
                approves_followers: row.approves_followers != 0,
                origin_url: row.origin_url,
            }
            .try_into()
        })
        .collect()
}

/// ID の大きい順に返す
fn find_posts(
    conn: &Connection,
    ids: &[i64],
    viewer: Option<AccountId>,
) -> Result<Vec<PostView>, BoxError> {
    let posts = queries::FindPosts::builder()
        .viewer_id(viewer.map(AccountId::as_i64))
        .ids(&serde_json::to_string(ids)?)
        .build()
        .query_many(conn)?
        .into_iter()
        .map(|row| {
            Ok(crate::PostRecord {
                id: row.id,
                author_id: row.author_id,
                body: row.body,
                body_spans: row.body_spans,
                visibility: row.visibility,
                in_reply_to: row.in_reply_to,
                mentions: serde_json::from_str(&row.mentions)?,
                published_at: from_unix_millis(row.published_at),
                origin_url: row.origin_url,
                viewer_follows_author: row.viewer_follows_author != 0,
            })
        })
        .collect::<Result<Vec<_>, BoxError>>()?;
    let author_ids: Vec<_> = posts.iter().map(|post| post.author_id).collect();
    let authors = find_accounts(conn, &author_ids)?;
    crate::post_views(posts, authors)
}

fn to_unix_millis(time: SystemTime) -> Result<i64, BoxError> {
    Ok(match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis())?,
        Err(before) => -i64::try_from(before.duration().as_millis())?,
    })
}

fn from_unix_millis(millis: i64) -> SystemTime {
    let distance = std::time::Duration::from_millis(millis.unsigned_abs());
    if millis < 0 {
        UNIX_EPOCH - distance
    } else {
        UNIX_EPOCH + distance
    }
}

impl carabiner_domain::port::Accounts for SqliteStore {
    fn insert_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a carabiner_domain::User,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let (account, user) = (account.clone(), user.clone());
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if !insert_account(&tx, &account)? {
                return Ok(false);
            }
            queries::InsertUser::builder()
                .account_id(user.account_id.as_i64())
                .role(crate::encode_role(user.role))
                .password_hash(&user.password_hash)
                .build()
                .execute(&tx)?;
            tx.commit()?;
            Ok(true)
        })
    }

    fn set_role(
        &self,
        id: AccountId,
        role: carabiner_domain::Role,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            queries::SetRole::builder()
                .role(crate::encode_role(role))
                .account_id(id.as_i64())
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn set_password_hash<'a>(
        &'a self,
        id: AccountId,
        hash: &'a str,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        let hash = hash.to_owned();
        self.call(move |conn| {
            queries::SetPasswordHash::builder()
                .password_hash(&hash)
                .account_id(id.as_i64())
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn find_account(&self, id: AccountId) -> BoxFuture<'_, Result<Option<Account>, Failure>> {
        self.call(move |conn| Ok(find_accounts(conn, &[id.as_i64()])?.into_iter().next()))
    }

    fn find_account_by_handle<'a>(
        &'a self,
        handle: &'a carabiner_domain::Handle,
    ) -> BoxFuture<'a, Result<Option<Account>, Failure>> {
        let handle = handle.clone();
        self.call(move |conn| {
            let found = queries::FindAccountIdByHandle::builder()
                .username(&handle.username)
                .host(handle.host.as_ref().map(|host| host.as_str()))
                .build()
                .query_opt(conn)?;
            let Some(row) = found else {
                return Ok(None);
            };
            Ok(find_accounts(conn, &[row.id])?.into_iter().next())
        })
    }
}

impl carabiner_domain::port::Follows for SqliteStore {
    fn find_follow(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> BoxFuture<'_, Result<Option<Follow>, Failure>> {
        self.call(move |conn| {
            queries::FindFollow::builder()
                .follower_id(follower.as_i64())
                .followee_id(followee.as_i64())
                .build()
                .query_opt(conn)?
                .map(|row| {
                    FollowRecord {
                        id: row.id,
                        follower_id: row.follower_id,
                        followee_id: row.followee_id,
                        state: row.state,
                    }
                    .try_into()
                })
                .transpose()
        })
    }

    fn find_follow_by_id(&self, id: FollowId) -> BoxFuture<'_, Result<Option<Follow>, Failure>> {
        self.call(move |conn| {
            queries::FindFollowById::builder()
                .id(id.as_i64())
                .build()
                .query_opt(conn)?
                .map(|row| {
                    FollowRecord {
                        id: row.id,
                        follower_id: row.follower_id,
                        followee_id: row.followee_id,
                        state: row.state,
                    }
                    .try_into()
                })
                .transpose()
        })
    }

    fn insert_follow<'a>(
        &'a self,
        follow: &'a Follow,
        event: Option<Event>,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let record = FollowRecord::from(*follow);
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let inserted = queries::InsertFollow::builder()
                .id(record.id)
                .follower_id(record.follower_id)
                .followee_id(record.followee_id)
                .state(&record.state)
                .build()
                .execute(&tx)?;
            if inserted == 0 {
                return Ok(false);
            }
            enqueue_event(&tx, event)?;
            tx.commit()?;
            Ok(true)
        })
    }

    fn accept_follow(
        &self,
        id: FollowId,
        event: Option<Event>,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let accepted = queries::AcceptFollow::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)?;
            if accepted > 0 {
                enqueue_event(&tx, event)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn delete_follow(
        &self,
        id: FollowId,
        event: Option<Event>,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let deleted = queries::DeleteFollow::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)?;
            if deleted > 0 {
                enqueue_event(&tx, event)?;
            }
            tx.commit()?;
            Ok(())
        })
    }
}

impl carabiner_domain::port::Posts for SqliteStore {
    fn insert_post<'a>(
        &'a self,
        post: &'a Post,
        event: Option<Event>,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let post = post.clone();
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let inserted = queries::InsertPost::builder()
                .id(post.id.as_i64())
                .author_id(post.author.as_i64())
                .body(post.body.text())
                .body_spans(&crate::encode_spans(&post.body)?)
                .visibility(crate::encode_visibility(post.visibility))
                .in_reply_to(post.in_reply_to.map(PostId::as_i64))
                .published_at(to_unix_millis(post.published_at)?)
                .origin_url(post.origin_url.as_ref().map(|url| url.as_str()))
                .build()
                .execute(&tx)?;
            if inserted == 0 {
                return Ok(false);
            }
            for mentioned in &post.mentions {
                queries::InsertMention::builder()
                    .post_id(post.id.as_i64())
                    .account_id(mentioned.as_i64())
                    .build()
                    .execute(&tx)?;
            }
            enqueue_event(&tx, event)?;
            tx.commit()?;
            Ok(true)
        })
    }

    fn is_relevant<'a>(&'a self, post: &'a Post) -> BoxFuture<'a, Result<bool, Failure>> {
        let post = post.clone();
        self.call(move |conn| {
            let mentions: Vec<_> = post.mentions.iter().map(|id| id.as_i64()).collect();
            let row = queries::IsRelevant::builder()
                .author_id(post.author.as_i64())
                .in_reply_to(post.in_reply_to.map(PostId::as_i64))
                .id(Some(post.id.as_i64()))
                .mentions(&mentions)
                .build()
                .query_one(conn)?;
            Ok(row.is_relevant != 0)
        })
    }

    fn find_post(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Option<PostView>, Failure>> {
        self.call(move |conn| Ok(find_posts(conn, &[id.as_i64()], viewer)?.into_iter().next()))
    }

    fn find_thread(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Vec<PostView>, Failure>> {
        self.call(move |conn| {
            let rows = queries::ThreadPostIDs::builder()
                .id(id.as_i64())
                .build()
                .query_many(conn)?;
            let ids: Vec<_> = rows.into_iter().map(|row| row.id).collect();
            find_posts(conn, &ids, viewer)
        })
    }

    fn home_timeline(
        &self,
        viewer: AccountId,
        before: Option<PostId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<PostView>, Failure>> {
        self.call(move |conn| {
            let rows = queries::HomeTimelinePostIDs::builder()
                .before(before.map_or(i64::MAX, PostId::as_i64))
                .viewer_id(viewer.as_i64())
                .max_posts(limit.into())
                .build()
                .query_many(conn)?;
            let ids: Vec<_> = rows.into_iter().map(|row| row.id).collect();
            find_posts(conn, &ids, Some(viewer))
        })
    }
}

impl carabiner_activitypub::FederationStore for SqliteStore {
    fn find_signing_key(&self, signer: Signer) -> BoxFuture<'_, Result<Option<Vec<u8>>, Failure>> {
        self.call(move |conn| {
            let row = queries::FindSigningKey::builder()
                .account_id(crate::signer_id(signer))
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| row.private_key))
        })
    }

    fn save_signing_key(
        &self,
        signer: Signer,
        key: Vec<u8>,
    ) -> BoxFuture<'_, Result<Vec<u8>, Failure>> {
        self.call(move |conn| {
            queries::InsertSigningKey::builder()
                .account_id(crate::signer_id(signer))
                .private_key(&key)
                .build()
                .execute(conn)?;
            let row = queries::FindSigningKey::builder()
                .account_id(crate::signer_id(signer))
                .build()
                .query_one(conn)?;
            Ok(row.private_key)
        })
    }

    fn save_actor<'a>(
        &'a self,
        account: &'a Account,
        actor: &'a RemoteActor,
    ) -> BoxFuture<'a, Result<AccountId, Failure>> {
        let (account, actor) = (account.clone(), actor.clone());
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let known = queries::FindAccountIdByUri::builder()
                .uri(&actor.uri)
                .build()
                .query_opt(&tx)?;
            let id = match known {
                Some(row) => {
                    queries::UpdateAccount::builder()
                        .username(&account.handle.username)
                        .host(account.handle.host.as_ref().map(|host| host.as_str()))
                        .display_name(&account.display_name)
                        .bio(account.bio.text())
                        .bio_spans(&crate::encode_spans(&account.bio)?)
                        .approves_followers(account.approves_followers.into())
                        .origin_url(account.origin_url.as_ref().map(|url| url.as_str()))
                        .id(row.account_id)
                        .build()
                        .execute(&tx)?;
                    row.account_id
                }
                None => {
                    insert_account(&tx, &account)?;
                    account.id.as_i64()
                }
            };
            queries::UpsertRemoteActor::builder()
                .account_id(id)
                .uri(&actor.uri)
                .inbox(&actor.inbox)
                .shared_inbox(actor.shared_inbox.as_deref())
                .followers(actor.followers.as_deref())
                .key_id(&actor.key_id)
                .public_key(&actor.public_key)
                .fetched_at(to_unix_millis(actor.fetched_at)?)
                .build()
                .execute(&tx)?;
            tx.commit()?;
            Ok(AccountId::from_i64(id))
        })
    }

    fn find_actor(&self, id: AccountId) -> BoxFuture<'_, Result<Option<RemoteActor>, Failure>> {
        self.call(move |conn| {
            let row = queries::FindRemoteActor::builder()
                .account_id(id.as_i64())
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| RemoteActor {
                uri: row.uri,
                inbox: row.inbox,
                shared_inbox: row.shared_inbox,
                followers: row.followers,
                key_id: row.key_id,
                public_key: row.public_key,
                fetched_at: from_unix_millis(row.fetched_at),
            }))
        })
    }

    fn find_account_id<'a>(
        &'a self,
        actor_uri: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountId>, Failure>> {
        let actor_uri = actor_uri.to_owned();
        self.call(move |conn| {
            let row = queries::FindAccountIdByUri::builder()
                .uri(&actor_uri)
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| AccountId::from_i64(row.account_id)))
        })
    }

    fn find_account_id_by_key<'a>(
        &'a self,
        key_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountId>, Failure>> {
        let key_id = key_id.to_owned();
        self.call(move |conn| {
            let row = queries::FindAccountIdByKey::builder()
                .key_id(&key_id)
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| AccountId::from_i64(row.account_id)))
        })
    }

    fn find_post_id<'a>(&'a self, uri: &'a str) -> BoxFuture<'a, Result<Option<PostId>, Failure>> {
        let uri = uri.to_owned();
        self.call(move |conn| {
            let row = queries::FindPostIdByUri::builder()
                .uri(&uri)
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| PostId::from_i64(row.post_id)))
        })
    }

    fn reserve_post_id<'a>(
        &'a self,
        uri: &'a str,
        candidate: PostId,
    ) -> BoxFuture<'a, Result<Option<PostId>, Failure>> {
        let uri = uri.to_owned();
        self.call(move |conn| {
            queries::ReservePostId::builder()
                .post_id(candidate.as_i64())
                .uri(&uri)
                .build()
                .execute(conn)?;
            let row = queries::FindPostIdByUri::builder()
                .uri(&uri)
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| PostId::from_i64(row.post_id)))
        })
    }

    fn find_post_uri(&self, id: PostId) -> BoxFuture<'_, Result<Option<String>, Failure>> {
        self.call(move |conn| {
            let row = queries::FindPostUri::builder()
                .post_id(id.as_i64())
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| row.uri))
        })
    }

    fn follower_inboxes(&self, account: AccountId) -> BoxFuture<'_, Result<Vec<String>, Failure>> {
        self.call(move |conn| {
            let rows = queries::FollowerInboxes::builder()
                .followee_id(account.as_i64())
                .build()
                .query_many(conn)?;
            Ok(rows.into_iter().map(|row| row.inbox).collect())
        })
    }

    fn save_follow_uri<'a>(
        &'a self,
        follower: AccountId,
        followee: AccountId,
        uri: &'a str,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        let uri = uri.to_owned();
        self.call(move |conn| {
            queries::SaveFollowUri::builder()
                .follower_id(follower.as_i64())
                .followee_id(followee.as_i64())
                .uri(&uri)
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn find_follow_uri(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> BoxFuture<'_, Result<Option<String>, Failure>> {
        self.call(move |conn| {
            let row = queries::FindFollowUri::builder()
                .follower_id(follower.as_i64())
                .followee_id(followee.as_i64())
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| row.uri))
        })
    }
}
