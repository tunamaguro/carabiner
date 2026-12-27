use carabiner_activitypub::{RemoteActor, Signer};
use carabiner_domain::{
    Account, AccountId, Event, Failure, Follow, FollowId, Post, PostId, PostView,
};
use carabiner_migrator::AsyncMigrator;
use deadpool_postgres::GenericClient;

use crate::{AnnounceEvent, BoxError, BoxFuture, FollowRecord};

#[rustfmt::skip]
#[allow(dead_code, clippy::complexity, clippy::style)]
mod queries;

const MIGRATIONS: &[carabiner_migrator::Migration] =
    carabiner_migrator::embed_migrations!("migrations/postgres");

/// PostgreSQL に保存する
#[derive(Debug, Clone)]
pub struct PgStore {
    pool: deadpool_postgres::Pool,
}

impl PgStore {
    pub fn new(pool: deadpool_postgres::Pool) -> Self {
        Self { pool }
    }

    /// ジョブキューのものも含め、必要なテーブルを作り、最新の形にする。適用済みなら何もしない。
    pub async fn migrate(&self) -> Result<(), Failure> {
        carabiner_job_queue::PgQueue::new(self.pool.clone())
            .migrate()
            .await
            .map_err(Failure::new)?;
        let client = self.pool.get().await.map_err(Failure::new)?;
        let mut closed_on_drop = deadpool_postgres::Object::take(client);
        carabiner_migrator::PgMigrator::new(&mut closed_on_drop)
            .run_migrate(MIGRATIONS)
            .await
            .map_err(Failure::new)
    }

    /// 保存した出来事を `federation` に渡すワーカーを作る
    pub fn event_worker(
        &self,
        federation: std::sync::Arc<dyn carabiner_domain::port::Federation>,
    ) -> carabiner_job_queue::Worker<std::sync::Arc<dyn carabiner_domain::port::Federation>> {
        let queue = carabiner_job_queue::PgQueue::new(self.pool.clone());
        carabiner_job_queue::Worker::new(std::sync::Arc::new(queue), federation)
            .register::<carabiner_job_queue::Json<AnnounceEvent>>(crate::MAX_CONCURRENT_EVENTS)
    }
}

fn run<'a, T: 'a>(
    operation: impl Future<Output = Result<T, BoxError>> + Send + 'a,
) -> BoxFuture<'a, Result<T, Failure>> {
    Box::pin(async { operation.await.map_err(Failure::new) })
}

async fn insert_account(client: &impl GenericClient, account: &Account) -> Result<bool, BoxError> {
    let inserted = queries::InsertAccount::builder()
        .id(account.id.as_i64())
        .username(&account.handle.username)
        .host(account.handle.host.as_ref().map(|host| host.as_str()))
        .display_name(&account.display_name)
        .bio(account.bio.text())
        .bio_spans(&crate::encode_spans(&account.bio)?)
        .approves_followers(account.approves_followers)
        .origin_url(account.origin_url.as_ref().map(|url| url.as_str()))
        .build()
        .execute(client)
        .await?;
    Ok(inserted > 0)
}

async fn enqueue_event(
    tx: &deadpool_postgres::Transaction<'_>,
    event: Option<Event>,
) -> Result<(), BoxError> {
    if let Some(event) = event {
        let job = carabiner_job_queue::Json(AnnounceEvent::from(event));
        carabiner_job_queue::PgQueue::enqueue_tx(tx, carabiner_job_queue::NewJob::new(job)?)
            .await?;
    }
    Ok(())
}

async fn find_accounts(client: &impl GenericClient, ids: &[i64]) -> Result<Vec<Account>, BoxError> {
    queries::FindAccounts::builder()
        .ids(ids)
        .build()
        .query_many(client)
        .await?
        .into_iter()
        .map(|row| {
            crate::AccountRecord {
                id: row.id,
                username: row.username,
                host: row.host,
                display_name: row.display_name,
                bio: row.bio,
                bio_spans: row.bio_spans,
                approves_followers: row.approves_followers,
                origin_url: row.origin_url,
            }
            .try_into()
        })
        .collect()
}

/// ID の大きい順に返す
async fn find_posts(
    client: &impl GenericClient,
    ids: &[i64],
    viewer: Option<AccountId>,
) -> Result<Vec<PostView>, BoxError> {
    let posts: Vec<_> = queries::FindPosts::builder()
        .ids(ids)
        .viewer_id(viewer.map(AccountId::as_i64))
        .build()
        .query_many(client)
        .await?
        .into_iter()
        .map(|row| crate::PostRecord {
            id: row.id,
            author_id: row.author_id,
            body: row.body,
            body_spans: row.body_spans,
            visibility: row.visibility,
            in_reply_to: row.in_reply_to,
            mentions: row.mentions,
            published_at: row.published_at,
            origin_url: row.origin_url,
            viewer_follows_author: row.viewer_follows_author,
        })
        .collect();
    let author_ids: Vec<_> = posts.iter().map(|post| post.author_id).collect();
    let authors = find_accounts(client, &author_ids).await?;
    crate::post_views(posts, authors)
}

impl carabiner_domain::port::Accounts for PgStore {
    fn insert_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a carabiner_domain::User,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if !insert_account(&tx, account).await? {
                return Ok(false);
            }
            queries::InsertUser::builder()
                .account_id(user.account_id.as_i64())
                .role(crate::encode_role(user.role))
                .password_hash(&user.password_hash)
                .build()
                .execute(&tx)
                .await?;
            tx.commit().await?;
            Ok(true)
        })
    }

    fn set_role(
        &self,
        id: AccountId,
        role: carabiner_domain::Role,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            queries::SetRole::builder()
                .role(crate::encode_role(role))
                .account_id(id.as_i64())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn set_password_hash<'a>(
        &'a self,
        id: AccountId,
        hash: &'a str,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::SetPasswordHash::builder()
                .password_hash(hash)
                .account_id(id.as_i64())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn find_account(&self, id: AccountId) -> BoxFuture<'_, Result<Option<Account>, Failure>> {
        run(async move {
            let accounts = find_accounts(&self.pool.get().await?, &[id.as_i64()]).await?;
            Ok(accounts.into_iter().next())
        })
    }

    fn find_account_by_handle<'a>(
        &'a self,
        handle: &'a carabiner_domain::Handle,
    ) -> BoxFuture<'a, Result<Option<Account>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let found = queries::FindAccountIdByHandle::builder()
                .username(&handle.username)
                .host(handle.host.as_ref().map(|host| host.as_str()))
                .build()
                .query_opt(&client)
                .await?;
            let Some(row) = found else {
                return Ok(None);
            };
            let accounts = find_accounts(&client, &[row.id]).await?;
            Ok(accounts.into_iter().next())
        })
    }
}

impl carabiner_domain::port::Follows for PgStore {
    fn find_follow(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> BoxFuture<'_, Result<Option<Follow>, Failure>> {
        run(async move {
            queries::FindFollow::builder()
                .follower_id(follower.as_i64())
                .followee_id(followee.as_i64())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?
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
        run(async move {
            queries::FindFollowById::builder()
                .id(id.as_i64())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?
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
        run(async move {
            let record = FollowRecord::from(*follow);
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let inserted = queries::InsertFollow::builder()
                .id(record.id)
                .follower_id(record.follower_id)
                .followee_id(record.followee_id)
                .state(&record.state)
                .build()
                .execute(&tx)
                .await?;
            if inserted == 0 {
                return Ok(false);
            }
            enqueue_event(&tx, event).await?;
            tx.commit().await?;
            Ok(true)
        })
    }

    fn accept_follow(
        &self,
        id: FollowId,
        event: Option<Event>,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let accepted = queries::AcceptFollow::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if accepted > 0 {
                enqueue_event(&tx, event).await?;
            }
            tx.commit().await?;
            Ok(())
        })
    }

    fn delete_follow(
        &self,
        id: FollowId,
        event: Option<Event>,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let deleted = queries::DeleteFollow::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if deleted > 0 {
                enqueue_event(&tx, event).await?;
            }
            tx.commit().await?;
            Ok(())
        })
    }
}

impl carabiner_domain::port::Posts for PgStore {
    fn insert_post<'a>(
        &'a self,
        post: &'a Post,
        event: Option<Event>,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let mentions: Vec<_> = post.mentions.iter().map(|id| id.as_i64()).collect();
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let inserted = queries::InsertPost::builder()
                .id(post.id.as_i64())
                .author_id(post.author.as_i64())
                .body(post.body.text())
                .body_spans(&crate::encode_spans(&post.body)?)
                .visibility(crate::encode_visibility(post.visibility))
                .in_reply_to(post.in_reply_to.map(PostId::as_i64))
                .published_at(&post.published_at)
                .origin_url(post.origin_url.as_ref().map(|url| url.as_str()))
                .build()
                .execute(&tx)
                .await?;
            if inserted == 0 {
                return Ok(false);
            }
            queries::InsertMentions::builder()
                .post_id(post.id.as_i64())
                .account_ids(&mentions)
                .build()
                .execute(&tx)
                .await?;
            enqueue_event(&tx, event).await?;
            tx.commit().await?;
            Ok(true)
        })
    }

    fn is_relevant<'a>(&'a self, post: &'a Post) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let mentions: Vec<_> = post.mentions.iter().map(|id| id.as_i64()).collect();
            let row = queries::IsRelevant::builder()
                .author_id(post.author.as_i64())
                .in_reply_to(post.in_reply_to.map(PostId::as_i64))
                .id(Some(post.id.as_i64()))
                .mentions(&mentions)
                .build()
                .query_one(&self.pool.get().await?)
                .await?;
            Ok(row.is_relevant)
        })
    }

    fn find_post(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Option<PostView>, Failure>> {
        run(async move {
            let posts = find_posts(&self.pool.get().await?, &[id.as_i64()], viewer).await?;
            Ok(posts.into_iter().next())
        })
    }

    fn find_thread(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Vec<PostView>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let rows = queries::ThreadPostIDs::builder()
                .id(id.as_i64())
                .build()
                .query_many(&client)
                .await?;
            let ids: Vec<_> = rows.into_iter().map(|row| row.id).collect();
            find_posts(&client, &ids, viewer).await
        })
    }

    fn home_timeline(
        &self,
        viewer: AccountId,
        before: Option<PostId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<PostView>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let rows = queries::HomeTimelinePostIDs::builder()
                .before(before.map_or(i64::MAX, PostId::as_i64))
                .viewer_id(viewer.as_i64())
                .max_posts(limit.into())
                .build()
                .query_many(&client)
                .await?;
            let ids: Vec<_> = rows.into_iter().map(|row| row.id).collect();
            find_posts(&client, &ids, Some(viewer)).await
        })
    }
}

impl carabiner_activitypub::FederationStore for PgStore {
    fn find_signing_key(&self, signer: Signer) -> BoxFuture<'_, Result<Option<Vec<u8>>, Failure>> {
        run(async move {
            let row = queries::FindSigningKey::builder()
                .account_id(crate::signer_id(signer))
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| row.private_key))
        })
    }

    fn save_signing_key(
        &self,
        signer: Signer,
        key: Vec<u8>,
    ) -> BoxFuture<'_, Result<Vec<u8>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            queries::InsertSigningKey::builder()
                .account_id(crate::signer_id(signer))
                .private_key(&key)
                .build()
                .execute(&client)
                .await?;
            let row = queries::FindSigningKey::builder()
                .account_id(crate::signer_id(signer))
                .build()
                .query_one(&client)
                .await?;
            Ok(row.private_key)
        })
    }

    fn save_actor<'a>(
        &'a self,
        account: &'a Account,
        actor: &'a RemoteActor,
    ) -> BoxFuture<'a, Result<AccountId, Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            // 同じアクターを同時に初めて保存しても、アカウントを一つだけ作る
            queries::LockActorUri::builder()
                .uri(&actor.uri)
                .build()
                .execute(&tx)
                .await?;
            let known = queries::FindAccountIdByUri::builder()
                .uri(&actor.uri)
                .build()
                .query_opt(&tx)
                .await?;
            let id = match known {
                Some(row) => {
                    queries::UpdateAccount::builder()
                        .username(&account.handle.username)
                        .host(account.handle.host.as_ref().map(|host| host.as_str()))
                        .display_name(&account.display_name)
                        .bio(account.bio.text())
                        .bio_spans(&crate::encode_spans(&account.bio)?)
                        .approves_followers(account.approves_followers)
                        .origin_url(account.origin_url.as_ref().map(|url| url.as_str()))
                        .id(row.account_id)
                        .build()
                        .execute(&tx)
                        .await?;
                    row.account_id
                }
                None => {
                    insert_account(&tx, account).await?;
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
                .fetched_at(&actor.fetched_at)
                .build()
                .execute(&tx)
                .await?;
            tx.commit().await?;
            Ok(AccountId::from_i64(id))
        })
    }

    fn find_actor(&self, id: AccountId) -> BoxFuture<'_, Result<Option<RemoteActor>, Failure>> {
        run(async move {
            let row = queries::FindRemoteActor::builder()
                .account_id(id.as_i64())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| RemoteActor {
                uri: row.uri,
                inbox: row.inbox,
                shared_inbox: row.shared_inbox,
                followers: row.followers,
                key_id: row.key_id,
                public_key: row.public_key,
                fetched_at: row.fetched_at,
            }))
        })
    }

    fn find_account_id<'a>(
        &'a self,
        actor_uri: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountId>, Failure>> {
        run(async move {
            let row = queries::FindAccountIdByUri::builder()
                .uri(actor_uri)
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| AccountId::from_i64(row.account_id)))
        })
    }

    fn find_account_id_by_key<'a>(
        &'a self,
        key_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<AccountId>, Failure>> {
        run(async move {
            let row = queries::FindAccountIdByKey::builder()
                .key_id(key_id)
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| AccountId::from_i64(row.account_id)))
        })
    }

    fn find_post_id<'a>(&'a self, uri: &'a str) -> BoxFuture<'a, Result<Option<PostId>, Failure>> {
        run(async move {
            let row = queries::FindPostIdByUri::builder()
                .uri(uri)
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| PostId::from_i64(row.post_id)))
        })
    }

    fn reserve_post_id<'a>(
        &'a self,
        uri: &'a str,
        candidate: PostId,
    ) -> BoxFuture<'a, Result<Option<PostId>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            queries::ReservePostId::builder()
                .post_id(candidate.as_i64())
                .uri(uri)
                .build()
                .execute(&client)
                .await?;
            let row = queries::FindPostIdByUri::builder()
                .uri(uri)
                .build()
                .query_opt(&client)
                .await?;
            Ok(row.map(|row| PostId::from_i64(row.post_id)))
        })
    }

    fn find_post_uri(&self, id: PostId) -> BoxFuture<'_, Result<Option<String>, Failure>> {
        run(async move {
            let row = queries::FindPostUri::builder()
                .post_id(id.as_i64())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| row.uri))
        })
    }

    fn follower_inboxes(&self, account: AccountId) -> BoxFuture<'_, Result<Vec<String>, Failure>> {
        run(async move {
            let rows = queries::FollowerInboxes::builder()
                .followee_id(account.as_i64())
                .build()
                .query_many(&self.pool.get().await?)
                .await?;
            Ok(rows.into_iter().map(|row| row.inbox).collect())
        })
    }

    fn save_follow_uri<'a>(
        &'a self,
        follower: AccountId,
        followee: AccountId,
        uri: &'a str,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::SaveFollowUri::builder()
                .follower_id(follower.as_i64())
                .followee_id(followee.as_i64())
                .uri(uri)
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn find_follow_uri(
        &self,
        follower: AccountId,
        followee: AccountId,
    ) -> BoxFuture<'_, Result<Option<String>, Failure>> {
        run(async move {
            let row = queries::FindFollowUri::builder()
                .follower_id(follower.as_i64())
                .followee_id(followee.as_i64())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| row.uri))
        })
    }
}
