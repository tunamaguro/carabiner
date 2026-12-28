use std::collections::HashMap;

use carabiner_activitypub::{ReceivedActivity, RemoteActor, Signer};
use carabiner_domain::{
    Account, AccountId, Application, ApplicationId, Bookmark, Boost, Effects, Failure, Follow,
    FollowEntry, FollowId, Host, Invite, LocalUser, Media, MediaKey, MutedWord, Position, Post,
    PostId, PostView, Reaction, Restriction, RestrictionTarget, Session, Settings, TimelineEntry,
    Token,
};
use carabiner_migrator::AsyncMigrator;
use deadpool_postgres::{GenericClient, Transaction};

use crate::{AnnounceEvent, BoxError, BoxFuture, FollowRecord, NotificationRecord, Views};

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

    /// 保存したメールを `mailer` に渡すワーカーを作る
    pub fn mail_worker(
        &self,
        mailer: std::sync::Arc<dyn carabiner_domain::port::Mailer>,
    ) -> carabiner_job_queue::Worker<std::sync::Arc<dyn carabiner_domain::port::Mailer>> {
        let queue = carabiner_job_queue::PgQueue::new(self.pool.clone());
        carabiner_job_queue::Worker::new(std::sync::Arc::new(queue), mailer)
            .register::<carabiner_job_queue::Json<crate::SendMail>>(std::num::NonZeroUsize::MIN)
    }
}

fn run<'a, T: 'a>(
    operation: impl Future<Output = Result<T, BoxError>> + Send + 'a,
) -> BoxFuture<'a, Result<T, Failure>> {
    Box::pin(async { operation.await.map_err(Failure::new) })
}

async fn insert_account(client: &impl GenericClient, account: &Account) -> Result<bool, BoxError> {
    let avatar = crate::encode_avatar(account.avatar.as_ref());
    let inserted = queries::InsertAccount::builder()
        .id(account.id.as_i64())
        .username(&account.handle.username)
        .host(account.handle.host.as_ref().map(|host| host.as_str()))
        .display_name(&account.display_name)
        .bio(account.bio.text())
        .bio_spans(&crate::encode_spans(&account.bio)?)
        .avatar_key(avatar.key)
        .avatar_url(avatar.url)
        .approves_followers(account.approves_followers)
        .shown_to_visitors(crate::encode_visitor_access(account.shown_to_visitors))
        .suspended(account.suspended)
        .origin_url(account.origin_url.as_ref().map(|url| url.as_str()))
        .build()
        .execute(client)
        .await?;
    Ok(inserted > 0)
}

async fn insert_user(
    client: &impl GenericClient,
    user: &carabiner_domain::User,
) -> Result<(), BoxError> {
    queries::InsertUser::builder()
        .account_id(user.account_id.as_i64())
        .role(crate::encode_role(user.role))
        .password_hash(&user.password_hash)
        .build()
        .execute(client)
        .await?;
    Ok(())
}

async fn save_effects(tx: &Transaction<'_>, effects: Effects) -> Result<(), BoxError> {
    for notification in effects.notifications {
        let record = NotificationRecord::from(notification);
        queries::InsertNotification::builder()
            .id(record.id)
            .actor_id(record.actor_id)
            .kind(&record.kind)
            .post_id(record.post_id)
            .emoji(record.emoji.as_deref())
            .recipient_id(record.recipient_id)
            .build()
            .execute(tx)
            .await?;
    }
    for event in effects.events {
        let job = carabiner_job_queue::Json(AnnounceEvent::from(event));
        carabiner_job_queue::PgQueue::enqueue_tx(tx, carabiner_job_queue::NewJob::new(job)?)
            .await?;
    }
    for mail in effects.mails {
        let job = carabiner_job_queue::Json(crate::SendMail::from(mail));
        carabiner_job_queue::PgQueue::enqueue_tx(tx, carabiner_job_queue::NewJob::new(job)?)
            .await?;
    }
    Ok(())
}

/// どのアカウントも削除されていないか。トランザクションが終わるまで、削除を待たせる。
async fn all_undeleted(tx: &Transaction<'_>, ids: &[i64]) -> Result<bool, BoxError> {
    let undeleted = queries::UndeletedAccountIDs::builder()
        .ids(ids)
        .build()
        .query_many(tx)
        .await?;
    Ok(undeleted.len() == ids.len())
}

async fn delete_follows(tx: &Transaction<'_>, ids: &[i64]) -> Result<u64, BoxError> {
    queries::DeleteFollowNotifications::builder()
        .follow_ids(ids)
        .build()
        .execute(tx)
        .await?;
    Ok(queries::DeleteFollows::builder()
        .ids(ids)
        .build()
        .execute(tx)
        .await?)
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
                avatar_key: row.avatar_key,
                avatar_format: row.avatar_format,
                avatar_url: row.avatar_url,
                approves_followers: row.approves_followers,
                shown_to_visitors: row.shown_to_visitors,
                suspended: row.suspended,
                origin_url: row.origin_url,
            }
            .try_into()
        })
        .collect()
}

/// フォローの ID とアカウントの ID の組から、同じ順の一覧を作る。読んでいる間に消えたアカウントは除く。
async fn load_follow_entries(
    client: &impl GenericClient,
    follows: &[(i64, i64)],
) -> Result<Vec<FollowEntry>, BoxError> {
    let ids: Vec<_> = follows.iter().map(|(_, account)| *account).collect();
    let accounts = find_accounts(client, &ids).await?;
    Ok(crate::follow_entries(follows, accounts))
}

async fn insert_post_parts(tx: &Transaction<'_>, post: &Post) -> Result<(), BoxError> {
    let mentions: Vec<_> = post.mentions.iter().map(|id| id.as_i64()).collect();
    queries::InsertMentions::builder()
        .post_id(post.id.as_i64())
        .account_ids(&mentions)
        .build()
        .execute(tx)
        .await?;
    for (position, attachment) in (0..).zip(&post.attachments) {
        let columns = crate::encode_attachment(attachment);
        queries::InsertAttachment::builder()
            .post_id(post.id.as_i64())
            .position(position)
            .media_key(columns.media_key)
            .url(columns.url)
            .kind(columns.kind)
            .description(columns.description)
            .build()
            .execute(tx)
            .await?;
    }
    Ok(())
}

/// 投稿とその投稿者のほかに、`account_ids` のアカウントも読む
async fn load_views(
    client: &impl GenericClient,
    post_ids: &[i64],
    viewer: Option<AccountId>,
    mut account_ids: Vec<i64>,
) -> Result<Views, BoxError> {
    let viewer = viewer.map(AccountId::as_i64);
    let posts: Vec<_> = queries::FindPosts::builder()
        .viewer_id(viewer)
        .ids(post_ids)
        .build()
        .query_many(client)
        .await?
        .into_iter()
        .map(|row| crate::PostRecord {
            id: row.id,
            author_id: row.author_id,
            warning: row.warning,
            body: row.body,
            body_spans: row.body_spans,
            visibility: row.visibility,
            in_reply_to: row.in_reply_to,
            is_partial: row.is_partial,
            mentions: row.mentions,
            published_at: row.published_at,
            edited_at: row.edited_at,
            origin_url: row.origin_url,
            viewer_follows_author: row.viewer_follows_author,
            author_blocks_viewer: row.author_blocks_viewer,
            viewer_hides_author: row.viewer_hides_author,
            boosts: row.boosts,
            boosted_by_viewer: row.boosted_by_viewer,
            bookmarked_by_viewer: row.bookmarked_by_viewer,
        })
        .collect();
    let attachments = queries::FindAttachments::builder()
        .post_ids(post_ids)
        .build()
        .query_many(client)
        .await?
        .into_iter()
        .map(|row| crate::AttachmentRecord {
            post_id: row.post_id,
            media_key: row.media_key,
            media_format: row.media_format,
            url: row.url,
            kind: row.kind,
            description: row.description,
        })
        .collect();
    let reactions = queries::CountReactions::builder()
        .viewer_id(viewer)
        .post_ids(post_ids)
        .build()
        .query_many(client)
        .await?
        .into_iter()
        .map(|row| crate::ReactionCountRecord {
            post_id: row.post_id,
            emoji: row.emoji,
            count: row.count,
            by_viewer: row.by_viewer,
        })
        .collect();
    account_ids.extend(posts.iter().map(|post| post.author_id));
    let accounts = find_accounts(client, &account_ids).await?;
    Views::new(posts, attachments, reactions, accounts)
}

async fn find_timeline(
    client: &impl GenericClient,
    timeline: crate::TimelineKind,
    viewer: Option<AccountId>,
    before: Option<Position>,
    limit: u32,
) -> Result<Vec<TimelineEntry>, BoxError> {
    let account = match timeline {
        crate::TimelineKind::Account(account) => Some(account.as_i64()),
        crate::TimelineKind::Home | crate::TimelineKind::Local => None,
    };
    let entries: Vec<_> = queries::TimelineEntries::builder()
        .account_id(account)
        .viewer_id(viewer.map(AccountId::as_i64))
        .is_local(matches!(timeline, crate::TimelineKind::Local))
        .before(before.map_or(i64::MAX, Position::as_i64))
        .max_entries(limit.into())
        .build()
        .query_many(client)
        .await?
        .into_iter()
        .map(|row| crate::EntryRecord {
            position: row.position,
            post_id: row.post_id,
            booster_id: (row.is_boost).then_some(row.source_id),
        })
        .collect();
    let post_ids: Vec<_> = entries.iter().map(|entry| entry.post_id).collect();
    let booster_ids = entries
        .iter()
        .filter_map(|entry| entry.booster_id)
        .collect();
    let views = load_views(client, &post_ids, viewer, booster_ids).await?;
    Ok(views.timeline(&entries))
}

/// `account` が `target` に設けた制限。ホストへの制限も含む。
async fn restrictions_between(
    client: &impl GenericClient,
    account: AccountId,
    target: AccountId,
) -> Result<queries::FindRestrictionsBetweenRow, BoxError> {
    Ok(queries::FindRestrictionsBetween::builder()
        .account_id(account.as_i64())
        .target_id(target.as_i64())
        .build()
        .query_one(client)
        .await?)
}

async fn find_follows_between(
    client: &impl GenericClient,
    account: AccountId,
    target: &RestrictionTarget,
) -> Result<Vec<Follow>, BoxError> {
    let records: Vec<_> = match target {
        RestrictionTarget::Account(target) => queries::FindFollowsBetweenAccounts::builder()
            .account_id(account.as_i64())
            .target_id(target.as_i64())
            .build()
            .query_many(client)
            .await?
            .into_iter()
            .map(|row| FollowRecord {
                id: row.id,
                follower_id: row.follower_id,
                followee_id: row.followee_id,
                state: row.state,
            })
            .collect(),
        RestrictionTarget::Host(host) => queries::FindFollowsWithHost::builder()
            .account_id(account.as_i64())
            .host(host.as_str())
            .build()
            .query_many(client)
            .await?
            .into_iter()
            .map(|row| FollowRecord {
                id: row.id,
                follower_id: row.follower_id,
                followee_id: row.followee_id,
                state: row.state,
            })
            .collect(),
    };
    records.into_iter().map(Follow::try_from).collect()
}

impl carabiner_domain::port::Accounts for PgStore {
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

    fn view_account(
        &self,
        id: AccountId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Option<carabiner_domain::AccountView>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let Some(account) = find_accounts(&client, &[id.as_i64()]).await?.pop() else {
                return Ok(None);
            };
            let counts = queries::CountForAccount::builder()
                .id(id.as_i64())
                .build()
                .query_one(&client)
                .await?;
            let mut relationship = carabiner_domain::Relationship::default();
            if let Some(viewer) = viewer {
                let restrictions = restrictions_between(&client, viewer, id).await?;
                relationship.muting = restrictions.mutes;
                relationship.blocking = restrictions.blocks;
                let between = carabiner_domain::RestrictionTarget::Account(id);
                for follow in find_follows_between(&client, viewer, &between).await? {
                    if follow.follower == viewer {
                        relationship.following = Some(follow.state);
                    } else {
                        relationship.followed_by =
                            follow.state == carabiner_domain::FollowState::Accepted;
                    }
                }
            }
            Ok(Some(carabiner_domain::AccountView {
                account,
                posts: counts.posts.try_into()?,
                followers: counts.followers.try_into()?,
                following: counts.followees.try_into()?,
                relationship,
            }))
        })
    }

    fn update_profile<'a>(
        &'a self,
        account: &'a Account,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let avatar = crate::encode_avatar(account.avatar.as_ref());
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let updated = queries::UpdateProfile::builder()
                .display_name(&account.display_name)
                .bio(account.bio.text())
                .bio_spans(&crate::encode_spans(&account.bio)?)
                .avatar_key(avatar.key)
                .avatar_url(avatar.url)
                .approves_followers(account.approves_followers)
                .shown_to_visitors(crate::encode_visitor_access(account.shown_to_visitors))
                .id(account.id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if updated > 0 {
                save_effects(&tx, effects).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }

    fn mark_account_deleted(
        &self,
        id: AccountId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let id = id.as_i64();
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let marked = queries::MarkAccountDeleted::builder()
                .id(id)
                .build()
                .execute(&tx)
                .await?;
            if marked == 0 {
                return Ok(());
            }
            queries::DeleteSessionsOf::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::DeleteInvitesOf::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::DeleteUser::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            save_effects(&tx, effects).await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn purge_account(&self, id: AccountId) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let id = id.as_i64();
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            queries::PurgePosts::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeReactions::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeBoosts::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeNotifications::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeFollows::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeFollowUrIs::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeBookmarks::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeMutedWords::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeAccountRestrictions::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeHostRestrictions::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::PurgeReceivedActivities::builder()
                .account_id(id)
                .build()
                .execute(&tx)
                .await?;
            queries::ClearProfile::builder()
                .id(id)
                .build()
                .execute(&tx)
                .await?;
            tx.commit().await?;
            Ok(())
        })
    }
}

impl carabiner_domain::port::Users for PgStore {
    fn is_username_used<'a>(
        &'a self,
        username: &'a carabiner_domain::Username,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let row = queries::IsUsernameUsed::builder()
                .username(username.as_str())
                .build()
                .query_one(&self.pool.get().await?)
                .await?;
            Ok(row.is_used)
        })
    }

    fn count_failed_login(
        &self,
        id: AccountId,
        failed_logins: u32,
        now: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<bool, Failure>> {
        run(async move {
            let counted = queries::CountFailedLogin::builder()
                .now(&now)
                .account_id(id.as_i64())
                .failed_logins(failed_logins.try_into()?)
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(counted > 0)
        })
    }

    fn clear_failed_logins(&self, id: AccountId) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            queries::ClearFailedLogins::builder()
                .account_id(id.as_i64())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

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
            insert_user(&tx, user).await?;
            tx.commit().await?;
            Ok(true)
        })
    }

    fn insert_invited_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a carabiner_domain::User,
        invite: &'a Token,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if !insert_account(&tx, account).await? {
                return Ok(false);
            }
            let used = queries::DeleteInvite::builder()
                .token_hash(crate::token_hash(invite).as_ref())
                .build()
                .execute(&tx)
                .await?;
            if used == 0 {
                return Ok(false);
            }
            insert_user(&tx, user).await?;
            tx.commit().await?;
            Ok(true)
        })
    }

    fn find_user(
        &self,
        id: AccountId,
    ) -> BoxFuture<'_, Result<Option<carabiner_domain::User>, Failure>> {
        run(async move {
            let row = queries::FindUser::builder()
                .account_id(id.as_i64())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            row.map(|row| {
                Ok(carabiner_domain::User {
                    account_id: id,
                    role: crate::decode_role(&row.role)?,
                    password_hash: row.password_hash,
                    failed_logins: row.failed_logins.try_into()?,
                    last_login_at: row.last_login_at,
                    read_notification: row
                        .read_notification_id
                        .map(carabiner_domain::NotificationId::from_i64),
                })
            })
            .transpose()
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
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            queries::SetPasswordHash::builder()
                .password_hash(hash)
                .account_id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            queries::DeleteSessionsOf::builder()
                .account_id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn insert_session<'a>(
        &'a self,
        token: &'a Token,
        session: &'a Session,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let inserted = queries::InsertSession::builder()
                .token_hash(crate::token_hash(token).as_ref())
                .expires_at(&session.expires_at)
                .account_id(session.account_id.as_i64())
                .password_hash(password_hash)
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(inserted > 0)
        })
    }

    fn extend_session<'a>(
        &'a self,
        token: &'a Token,
        expires_at: std::time::SystemTime,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::ExtendSession::builder()
                .expires_at(&expires_at)
                .token_hash(crate::token_hash(token).as_ref())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn find_session<'a>(
        &'a self,
        token: &'a Token,
    ) -> BoxFuture<'a, Result<Option<Session>, Failure>> {
        run(async move {
            let row = queries::FindSession::builder()
                .token_hash(crate::token_hash(token).as_ref())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| Session {
                account_id: AccountId::from_i64(row.account_id),
                expires_at: row.expires_at,
            }))
        })
    }

    fn delete_session<'a>(&'a self, token: &'a Token) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::DeleteSession::builder()
                .token_hash(crate::token_hash(token).as_ref())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn insert_invite<'a>(&'a self, invite: &'a Invite) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::InsertInvite::builder()
                .token_hash(crate::token_hash(&invite.token).as_ref())
                .expires_at(&invite.expires_at)
                .invited_by(invite.invited_by.as_i64())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn find_invite<'a>(
        &'a self,
        token: &'a Token,
    ) -> BoxFuture<'a, Result<Option<Invite>, Failure>> {
        run(async move {
            let row = queries::FindInvite::builder()
                .token_hash(crate::token_hash(token).as_ref())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| Invite {
                token: token.clone(),
                invited_by: AccountId::from_i64(row.invited_by),
                expires_at: row.expires_at,
            }))
        })
    }

    fn delete_expired(&self, now: std::time::SystemTime) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            queries::DeleteExpiredSessions::builder()
                .now(&now)
                .build()
                .execute(&tx)
                .await?;
            queries::DeleteExpiredInvites::builder()
                .now(&now)
                .build()
                .execute(&tx)
                .await?;
            tx.commit().await?;
            Ok(())
        })
    }
}

impl carabiner_domain::port::Applications for PgStore {
    fn insert_application<'a>(
        &'a self,
        application: &'a Application,
        token: &'a Token,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let inserted = queries::InsertApplication::builder()
                .id(application.id.as_i64())
                .username(application.username.as_str())
                .email(application.email.as_str())
                .message(&application.message)
                .password_hash(&application.password_hash)
                .token_hash(crate::token_hash(token).as_ref())
                .build()
                .execute(&tx)
                .await?;
            if inserted == 0 {
                return Ok(false);
            }
            save_effects(&tx, effects).await?;
            tx.commit().await?;
            Ok(true)
        })
    }

    fn find_application_by_token<'a>(
        &'a self,
        token: &'a Token,
    ) -> BoxFuture<'a, Result<Option<Application>, Failure>> {
        run(async move {
            queries::FindApplicationByToken::builder()
                .token_hash(crate::token_hash(token).as_ref())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?
                .map(|row| {
                    crate::ApplicationRecord {
                        id: row.id,
                        username: row.username,
                        email: row.email,
                        message: row.message,
                        password_hash: row.password_hash,
                    }
                    .try_into()
                })
                .transpose()
        })
    }

    fn confirm_application(&self, id: ApplicationId) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            queries::ConfirmApplication::builder()
                .id(id.as_i64())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn list_applications(&self) -> BoxFuture<'_, Result<Vec<Application>, Failure>> {
        run(async move {
            queries::ListApplications::builder()
                .build()
                .query_many(&self.pool.get().await?)
                .await?
                .into_iter()
                .map(|row| {
                    crate::ApplicationRecord {
                        id: row.id,
                        username: row.username,
                        email: row.email,
                        message: row.message,
                        password_hash: row.password_hash,
                    }
                    .try_into()
                })
                .collect()
        })
    }

    fn insert_applied_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a carabiner_domain::User,
        application: ApplicationId,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if !insert_account(&tx, account).await? {
                return Ok(false);
            }
            let deleted = queries::DeleteApplication::builder()
                .id(application.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if deleted == 0 {
                return Ok(false);
            }
            insert_user(&tx, user).await?;
            save_effects(&tx, effects).await?;
            tx.commit().await?;
            Ok(true)
        })
    }

    fn delete_application(
        &self,
        id: ApplicationId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let deleted = queries::DeleteApplication::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if deleted > 0 {
                save_effects(&tx, effects).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }

    fn delete_unconfirmed_applications(
        &self,
        applied_before: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            queries::DeleteUnconfirmedApplications::builder()
                .before(crate::first_id_at(applied_before)?)
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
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

    fn find_follows_between<'a>(
        &'a self,
        account: AccountId,
        target: &'a RestrictionTarget,
    ) -> BoxFuture<'a, Result<Vec<Follow>, Failure>> {
        run(async move { find_follows_between(&self.pool.get().await?, account, target).await })
    }

    fn has_local_followers(&self, account: AccountId) -> BoxFuture<'_, Result<bool, Failure>> {
        run(async move {
            let row = queries::HasLocalFollowers::builder()
                .followee_id(account.as_i64())
                .build()
                .query_one(&self.pool.get().await?)
                .await?;
            Ok(row.has_local_followers)
        })
    }

    fn insert_follow<'a>(
        &'a self,
        follow: &'a Follow,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let record = FollowRecord::from(*follow);
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if !all_undeleted(&tx, &[record.follower_id, record.followee_id]).await? {
                return Ok(false);
            }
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
            save_effects(&tx, effects).await?;
            tx.commit().await?;
            Ok(true)
        })
    }

    fn accept_follow(&self, id: FollowId, effects: Effects) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let accepted = queries::AcceptFollow::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if accepted > 0 {
                save_effects(&tx, effects).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }

    fn list_follow_requests(
        &self,
        account: AccountId,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<FollowEntry>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let rows = queries::ListFollowRequests::builder()
                .account_id(account.as_i64())
                .max_entries(limit.into())
                .build()
                .query_many(&client)
                .await?;
            let follows: Vec<_> = rows
                .into_iter()
                .map(|row| (row.id, row.account_id))
                .collect();
            load_follow_entries(&client, &follows).await
        })
    }

    fn list_followers(
        &self,
        account: AccountId,
        before: Option<FollowId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<FollowEntry>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let rows = queries::ListFollowers::builder()
                .account_id(account.as_i64())
                .before(before.map_or(i64::MAX, FollowId::as_i64))
                .max_entries(limit.into())
                .build()
                .query_many(&client)
                .await?;
            let follows: Vec<_> = rows
                .into_iter()
                .map(|row| (row.id, row.account_id))
                .collect();
            load_follow_entries(&client, &follows).await
        })
    }

    fn list_following(
        &self,
        account: AccountId,
        before: Option<FollowId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<FollowEntry>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let rows = queries::ListFollowing::builder()
                .account_id(account.as_i64())
                .before(before.map_or(i64::MAX, FollowId::as_i64))
                .max_entries(limit.into())
                .build()
                .query_many(&client)
                .await?;
            let follows: Vec<_> = rows
                .into_iter()
                .map(|row| (row.id, row.account_id))
                .collect();
            load_follow_entries(&client, &follows).await
        })
    }

    fn delete_follow(&self, id: FollowId, effects: Effects) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if delete_follows(&tx, &[id.as_i64()]).await? > 0 {
                save_effects(&tx, effects).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }

    fn save_event(&self, event: carabiner_domain::Event) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let effects = Effects {
                events: vec![event],
                ..Effects::default()
            };
            save_effects(&tx, effects).await?;
            tx.commit().await?;
            Ok(())
        })
    }
}

impl carabiner_domain::port::Posts for PgStore {
    fn insert_post<'a>(
        &'a self,
        post: &'a Post,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            queries::LockPostId::builder()
                .id(post.id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if !all_undeleted(&tx, &[post.author.as_i64()]).await? {
                return Ok(false);
            }
            let inserted = queries::InsertPost::builder()
                .id(post.id.as_i64())
                .author_id(post.author.as_i64())
                .warning(post.warning.as_deref())
                .body(post.body.text())
                .body_spans(&crate::encode_spans(&post.body)?)
                .visibility(crate::encode_visibility(post.visibility))
                .in_reply_to(post.in_reply_to.map(PostId::as_i64))
                .is_partial(post.is_partial)
                .published_at(&post.published_at)
                .edited_at(post.edited_at.as_ref())
                .origin_url(post.origin_url.as_ref().map(|url| url.as_str()))
                .build()
                .execute(&tx)
                .await?;
            if inserted == 0 {
                return Ok(false);
            }
            insert_post_parts(&tx, post).await?;
            save_effects(&tx, effects).await?;
            tx.commit().await?;
            Ok(true)
        })
    }

    fn update_post<'a>(
        &'a self,
        post: &'a Post,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let edited_at = post
                .edited_at
                .ok_or("an edited post must have the time of the edit")?;
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let updated = queries::UpdatePost::builder()
                .warning(post.warning.as_deref())
                .body(post.body.text())
                .body_spans(&crate::encode_spans(&post.body)?)
                .is_partial(post.is_partial)
                .edited_at(&edited_at)
                .id(post.id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if updated == 0 {
                return Ok(());
            }
            queries::DeleteMentions::builder()
                .post_id(post.id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            queries::DeleteAttachments::builder()
                .post_id(post.id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            insert_post_parts(&tx, post).await?;
            save_effects(&tx, effects).await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn delete_post(&self, id: PostId, effects: Effects) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let deleted = queries::DeletePost::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if deleted > 0 {
                save_effects(&tx, effects).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }

    fn delete_received_post(
        &self,
        id: PostId,
        author: AccountId,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            queries::LockPostId::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            let saved = queries::FindPostAuthor::builder()
                .id(id.as_i64())
                .build()
                .query_opt(&tx)
                .await?;
            if saved.is_some_and(|post| post.author_id != author.as_i64()) {
                return Ok(());
            }
            queries::RememberDeletedPost::builder()
                .post_id(id.as_i64())
                .author_id(author.as_i64())
                .build()
                .execute(&tx)
                .await?;
            queries::DeletePost::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn involved_accounts(&self, id: PostId) -> BoxFuture<'_, Result<Vec<AccountId>, Failure>> {
        run(async move {
            let rows = queries::InvolvedAccountIDs::builder()
                .post_id(id.as_i64())
                .build()
                .query_many(&self.pool.get().await?)
                .await?;
            Ok(rows
                .into_iter()
                .map(|row| AccountId::from_i64(row.account_id))
                .collect())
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
            let client = self.pool.get().await?;
            let views = load_views(&client, &[id.as_i64()], viewer, Vec::new()).await?;
            Ok(views.posts.into_values().next())
        })
    }

    fn find_thread(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<carabiner_domain::Thread, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            // 省いたかどうかを知るために、1 件多く調べる
            let ancestors = queries::AncestorIDs::builder()
                .id(id.as_i64())
                .max_posts(i64::from(limit / 2) + 1)
                .build()
                .query_many(&client)
                .await?;
            let descendants = queries::DescendantIDs::builder()
                .id(id.as_i64())
                .max_posts(i64::from(limit) + 1)
                .build()
                .query_many(&client)
                .await?;
            let thread = crate::ThreadIds::merge(
                ancestors.into_iter().map(|row| row.id).collect(),
                descendants.into_iter().map(|row| row.id),
                limit as usize,
            );
            let views = load_views(&client, &thread.ids, viewer, Vec::new()).await?;
            Ok(carabiner_domain::Thread {
                posts: views.posts.into_values().collect(),
                omits_ancestors: thread.omits_ancestors,
                omits_replies: thread.omits_replies,
            })
        })
    }

    fn home_timeline(
        &self,
        viewer: AccountId,
        before: Option<Position>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<TimelineEntry>, Failure>> {
        run(async move {
            find_timeline(
                &self.pool.get().await?,
                crate::TimelineKind::Home,
                Some(viewer),
                before,
                limit,
            )
            .await
        })
    }

    fn local_timeline(
        &self,
        viewer: AccountId,
        before: Option<Position>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<TimelineEntry>, Failure>> {
        run(async move {
            find_timeline(
                &self.pool.get().await?,
                crate::TimelineKind::Local,
                Some(viewer),
                before,
                limit,
            )
            .await
        })
    }

    fn account_timeline(
        &self,
        account: AccountId,
        viewer: Option<AccountId>,
        before: Option<Position>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<TimelineEntry>, Failure>> {
        run(async move {
            find_timeline(
                &self.pool.get().await?,
                crate::TimelineKind::Account(account),
                viewer,
                before,
                limit,
            )
            .await
        })
    }
}

impl carabiner_domain::port::Reactions for PgStore {
    fn find_reaction<'a>(
        &'a self,
        account: AccountId,
        post: PostId,
        emoji: Option<&'a carabiner_domain::Emoji>,
    ) -> BoxFuture<'a, Result<Option<Reaction>, Failure>> {
        run(async move {
            queries::FindReaction::builder()
                .post_id(post.as_i64())
                .account_id(account.as_i64())
                .emoji(crate::encode_emoji(emoji))
                .build()
                .query_opt(&self.pool.get().await?)
                .await?
                .map(|row| {
                    crate::ReactionRecord {
                        id: row.id,
                        account_id: row.account_id,
                        post_id: row.post_id,
                        emoji: row.emoji,
                    }
                    .try_into()
                })
                .transpose()
        })
    }

    fn insert_reaction<'a>(
        &'a self,
        reaction: &'a Reaction,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if !all_undeleted(&tx, &[reaction.account.as_i64()]).await? {
                return Ok(());
            }
            let inserted = queries::InsertReaction::builder()
                .id(reaction.id.as_i64())
                .account_id(reaction.account.as_i64())
                .emoji(crate::encode_emoji(reaction.emoji.as_ref()))
                .post_id(reaction.post.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if inserted > 0 {
                save_effects(&tx, effects).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }

    fn delete_reaction(
        &self,
        id: carabiner_domain::ReactionId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let deleted = queries::DeleteReaction::builder()
                .id(id.as_i64())
                .build()
                .query_opt(&tx)
                .await?;
            if let Some(row) = deleted {
                queries::DeletePostNotifications::builder()
                    .post_id(Some(row.post_id))
                    .actor_id(row.account_id)
                    .kind("reacted")
                    .emoji(Some(&row.emoji))
                    .build()
                    .execute(&tx)
                    .await?;
                save_effects(&tx, effects).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }
}

impl carabiner_domain::port::Boosts for PgStore {
    fn find_boost(
        &self,
        account: AccountId,
        post: PostId,
    ) -> BoxFuture<'_, Result<Option<Boost>, Failure>> {
        run(async move {
            let row = queries::FindBoost::builder()
                .post_id(post.as_i64())
                .account_id(account.as_i64())
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(row.map(|row| {
                crate::BoostRecord {
                    id: row.id,
                    account_id: row.account_id,
                    post_id: row.post_id,
                }
                .into()
            }))
        })
    }

    fn insert_boost<'a>(
        &'a self,
        boost: &'a Boost,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if !all_undeleted(&tx, &[boost.account.as_i64()]).await? {
                return Ok(());
            }
            let inserted = queries::InsertBoost::builder()
                .id(boost.id.as_i64())
                .account_id(boost.account.as_i64())
                .post_id(boost.post.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if inserted > 0 {
                save_effects(&tx, effects).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }

    fn delete_boost(
        &self,
        id: carabiner_domain::BoostId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            let deleted = queries::DeleteBoost::builder()
                .id(id.as_i64())
                .build()
                .query_opt(&tx)
                .await?;
            if let Some(row) = deleted {
                queries::DeletePostNotifications::builder()
                    .post_id(Some(row.post_id))
                    .actor_id(row.account_id)
                    .kind("boosted")
                    .emoji(None)
                    .build()
                    .execute(&tx)
                    .await?;
                save_effects(&tx, effects).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }
}

impl carabiner_domain::port::Bookmarks for PgStore {
    fn insert_bookmark<'a>(&'a self, bookmark: &'a Bookmark) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if all_undeleted(&tx, &[bookmark.account.as_i64()]).await? {
                queries::InsertBookmark::builder()
                    .id(bookmark.id.as_i64())
                    .account_id(bookmark.account.as_i64())
                    .post_id(bookmark.post.as_i64())
                    .build()
                    .execute(&tx)
                    .await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }

    fn delete_bookmark(
        &self,
        account: AccountId,
        post: PostId,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            queries::DeleteBookmark::builder()
                .post_id(post.as_i64())
                .account_id(account.as_i64())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn bookmarks(
        &self,
        account: AccountId,
        before: Option<Position>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<TimelineEntry>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let entries: Vec<_> = queries::ListBookmarks::builder()
                .account_id(account.as_i64())
                .before(before.map_or(i64::MAX, Position::as_i64))
                .max_entries(limit.into())
                .build()
                .query_many(&client)
                .await?
                .into_iter()
                .map(|row| crate::EntryRecord {
                    position: row.id,
                    post_id: row.post_id,
                    booster_id: None,
                })
                .collect();
            let post_ids: Vec<_> = entries.iter().map(|entry| entry.post_id).collect();
            let views = load_views(&client, &post_ids, Some(account), Vec::new()).await?;
            Ok(views.timeline(&entries))
        })
    }
}

impl carabiner_domain::port::Notifications for PgStore {
    fn mark_notifications_read(
        &self,
        recipient: AccountId,
        latest: carabiner_domain::NotificationId,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            queries::MarkNotificationsRead::builder()
                .latest(latest.as_i64())
                .account_id(recipient.as_i64())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn list_notifications(
        &self,
        recipient: AccountId,
        before: Option<carabiner_domain::NotificationId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<carabiner_domain::NotificationView>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let records: Vec<_> = queries::ListNotifications::builder()
                .recipient_id(recipient.as_i64())
                .before(before.map_or(i64::MAX, carabiner_domain::NotificationId::as_i64))
                .max_notifications(limit.into())
                .build()
                .query_many(&client)
                .await?
                .into_iter()
                .map(|row| NotificationRecord {
                    id: row.id,
                    recipient_id: row.recipient_id,
                    actor_id: row.actor_id,
                    kind: row.kind,
                    post_id: row.post_id,
                    emoji: row.emoji,
                })
                .collect();
            let post_ids: Vec<_> = records.iter().filter_map(|record| record.post_id).collect();
            let actor_ids = records.iter().map(|record| record.actor_id).collect();
            let views = load_views(&client, &post_ids, Some(recipient), actor_ids).await?;
            views.notifications(records)
        })
    }
}

impl carabiner_domain::port::Restrictions for PgStore {
    fn insert_restriction<'a>(
        &'a self,
        account: AccountId,
        restriction: &'a Restriction,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let kind = crate::encode_restriction_kind(restriction.kind);
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if !all_undeleted(&tx, &[account.as_i64()]).await? {
                return Ok(());
            }
            let inserted = match &restriction.target {
                RestrictionTarget::Account(target) => {
                    queries::InsertAccountRestriction::builder()
                        .account_id(account.as_i64())
                        .target_id(target.as_i64())
                        .kind(kind)
                        .build()
                        .execute(&tx)
                        .await?
                }
                RestrictionTarget::Host(host) => {
                    queries::InsertHostRestriction::builder()
                        .account_id(account.as_i64())
                        .host(host.as_str())
                        .kind(kind)
                        .build()
                        .execute(&tx)
                        .await?
                }
            };
            if inserted == 0 {
                return Ok(());
            }
            if restriction.kind == carabiner_domain::RestrictionKind::Block {
                let follows = find_follows_between(&tx, account, &restriction.target).await?;
                let ids: Vec<_> = follows.iter().map(|follow| follow.id.as_i64()).collect();
                delete_follows(&tx, &ids).await?;
            }
            save_effects(&tx, effects).await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn delete_restriction<'a>(
        &'a self,
        account: AccountId,
        restriction: &'a Restriction,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let kind = crate::encode_restriction_kind(restriction.kind);
            let client = self.pool.get().await?;
            match &restriction.target {
                RestrictionTarget::Account(target) => {
                    queries::DeleteAccountRestriction::builder()
                        .account_id(account.as_i64())
                        .target_id(target.as_i64())
                        .kind(kind)
                        .build()
                        .execute(&client)
                        .await?;
                }
                RestrictionTarget::Host(host) => {
                    queries::DeleteHostRestriction::builder()
                        .account_id(account.as_i64())
                        .host(host.as_str())
                        .kind(kind)
                        .build()
                        .execute(&client)
                        .await?;
                }
            }
            Ok(())
        })
    }

    fn list_restrictions(
        &self,
        account: AccountId,
    ) -> BoxFuture<'_, Result<Vec<Restriction>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let accounts = queries::ListAccountRestrictions::builder()
                .account_id(account.as_i64())
                .build()
                .query_many(&client)
                .await?
                .into_iter()
                .map(|row| {
                    Ok(Restriction {
                        target: RestrictionTarget::Account(AccountId::from_i64(row.target_id)),
                        kind: crate::decode_restriction_kind(&row.kind)?,
                    })
                });
            let hosts = queries::ListHostRestrictions::builder()
                .account_id(account.as_i64())
                .build()
                .query_many(&client)
                .await?
                .into_iter()
                .map(|row| {
                    Ok(Restriction {
                        target: RestrictionTarget::Host(crate::decode_host(&row.host)?),
                        kind: crate::decode_restriction_kind(&row.kind)?,
                    })
                });
            accounts.chain(hosts).collect()
        })
    }

    fn insert_muted_word<'a>(
        &'a self,
        account: AccountId,
        word: &'a MutedWord,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            if all_undeleted(&tx, &[account.as_i64()]).await? {
                queries::InsertMutedWord::builder()
                    .account_id(account.as_i64())
                    .word(word.as_str())
                    .build()
                    .execute(&tx)
                    .await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }

    fn delete_muted_word<'a>(
        &'a self,
        account: AccountId,
        word: &'a MutedWord,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::DeleteMutedWord::builder()
                .account_id(account.as_i64())
                .word(word.as_str())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn muted_words(&self, account: AccountId) -> BoxFuture<'_, Result<Vec<MutedWord>, Failure>> {
        run(async move {
            queries::ListMutedWords::builder()
                .account_id(account.as_i64())
                .build()
                .query_many(&self.pool.get().await?)
                .await?
                .into_iter()
                .map(|row| Ok(MutedWord::parse(&row.word)?))
                .collect()
        })
    }

    fn is_blocked_between(
        &self,
        one: AccountId,
        other: AccountId,
    ) -> BoxFuture<'_, Result<bool, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            Ok(restrictions_between(&client, one, other).await?.blocks
                || restrictions_between(&client, other, one).await?.blocks)
        })
    }
}

impl carabiner_domain::port::MediaRecords for PgStore {
    fn insert_media<'a>(
        &'a self,
        media: &'a Media,
        max_total: Option<u64>,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            queries::LockMediaOwner::builder()
                .id(media.owner.as_i64())
                .build()
                .execute(&tx)
                .await?;
            let inserted = queries::InsertMedia::builder()
                .key(media.file.key.as_str())
                .owner_id(media.owner.as_i64())
                .format(crate::encode_media_format(media.file.format))
                .size(media.size.try_into()?)
                .uploaded_at(&media.uploaded_at)
                .max_total(max_total.map(i64::try_from).transpose()?)
                .build()
                .execute(&tx)
                .await?;
            tx.commit().await?;
            Ok(inserted > 0)
        })
    }

    fn total_upload_bytes(&self, owner: AccountId) -> BoxFuture<'_, Result<u64, Failure>> {
        run(async move {
            let row = queries::TotalMediaSize::builder()
                .owner_id(owner.as_i64())
                .build()
                .query_one(&self.pool.get().await?)
                .await?;
            Ok(row.total.try_into()?)
        })
    }

    fn find_media<'a>(
        &'a self,
        key: &'a MediaKey,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'a, Result<Option<Media>, Failure>> {
        run(async move {
            let row = queries::FindMedia::builder()
                .key(key.as_str())
                .viewer_id(viewer.map(AccountId::as_i64))
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            row.map(|row| {
                Ok(Media {
                    file: crate::decode_media(&row.key, &row.format)?,
                    owner: AccountId::from_i64(row.owner_id),
                    size: row.size.try_into()?,
                    uploaded_at: row.uploaded_at,
                })
            })
            .transpose()
        })
    }

    fn unused_media(
        &self,
        uploaded_before: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<Vec<MediaKey>, Failure>> {
        run(async move {
            queries::UnusedMediaKeys::builder()
                .uploaded_before(&uploaded_before)
                .build()
                .query_many(&self.pool.get().await?)
                .await?
                .into_iter()
                .map(|row| crate::decode_media_key(&row.key))
                .collect()
        })
    }

    fn delete_media<'a>(&'a self, key: &'a MediaKey) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::DeleteMedia::builder()
                .key(key.as_str())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }
}

impl carabiner_domain::port::Administration for PgStore {
    fn settings(&self) -> BoxFuture<'_, Result<Settings, Failure>> {
        run(async move {
            let row = queries::FindSettings::builder()
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(match row {
                Some(row) => Settings {
                    max_upload_bytes: row.max_upload_bytes.try_into()?,
                    max_total_upload_bytes: row
                        .max_total_upload_bytes
                        .map(u64::try_from)
                        .transpose()?,
                    registration: crate::decode_registration(&row.registration)?,
                    only_allowed_hosts: row.only_allowed_hosts,
                    description: row.description,
                    rules: row.rules,
                },
                None => Settings::default(),
            })
        })
    }

    fn save_settings<'a>(&'a self, settings: &'a Settings) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let max_total = settings.max_total_upload_bytes;
            queries::SaveSettings::builder()
                .max_upload_bytes(settings.max_upload_bytes.try_into()?)
                .max_total_upload_bytes(max_total.map(i64::try_from).transpose()?)
                .registration(crate::encode_registration(settings.registration))
                .only_allowed_hosts(settings.only_allowed_hosts)
                .description(&settings.description)
                .rules(&settings.rules)
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn set_suspended(&self, id: AccountId, suspended: bool) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            queries::SetSuspended::builder()
                .suspended(suspended)
                .id(id.as_i64())
                .build()
                .execute(&tx)
                .await?;
            if suspended {
                queries::DeleteSessionsOf::builder()
                    .account_id(id.as_i64())
                    .build()
                    .execute(&tx)
                    .await?;
                queries::DeleteInvitesOf::builder()
                    .account_id(id.as_i64())
                    .build()
                    .execute(&tx)
                    .await?;
            }
            tx.commit().await?;
            Ok(())
        })
    }

    fn list_local_users(&self) -> BoxFuture<'_, Result<Vec<LocalUser>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let rows = queries::ListUsers::builder()
                .build()
                .query_many(&client)
                .await?;
            let ids: Vec<_> = rows.iter().map(|row| row.account_id).collect();
            let mut roles = HashMap::with_capacity(rows.len());
            for row in rows {
                roles.insert(row.account_id, crate::decode_role(&row.role)?);
            }
            let mut users: Vec<_> = find_accounts(&client, &ids)
                .await?
                .into_iter()
                .filter_map(|account| {
                    let role = roles.get(&account.id.as_i64()).copied()?;
                    Some(LocalUser { account, role })
                })
                .collect();
            users.sort_by(|a, b| a.account.handle.username.cmp(&b.account.handle.username));
            Ok(users)
        })
    }

    fn allow_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::InsertAllowedHost::builder()
                .host(host.as_str())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn disallow_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::DeleteAllowedHost::builder()
                .host(host.as_str())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn allowed_hosts(&self) -> BoxFuture<'_, Result<Vec<Host>, Failure>> {
        run(async move {
            queries::ListAllowedHosts::builder()
                .build()
                .query_many(&self.pool.get().await?)
                .await?
                .into_iter()
                .map(|row| crate::decode_host(&row.host))
                .collect()
        })
    }

    fn block_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            let mut client = self.pool.get().await?;
            let tx = client.transaction().await?;
            queries::InsertBlockedHost::builder()
                .host(host.as_str())
                .build()
                .execute(&tx)
                .await?;
            let rows = queries::FollowIDsOfHost::builder()
                .host(host.as_str())
                .build()
                .query_many(&tx)
                .await?;
            let ids: Vec<_> = rows.into_iter().map(|row| row.id).collect();
            delete_follows(&tx, &ids).await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn unblock_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>> {
        run(async move {
            queries::DeleteBlockedHost::builder()
                .host(host.as_str())
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }

    fn blocked_hosts(&self) -> BoxFuture<'_, Result<Vec<Host>, Failure>> {
        run(async move {
            queries::ListBlockedHosts::builder()
                .build()
                .query_many(&self.pool.get().await?)
                .await?
                .into_iter()
                .map(|row| crate::decode_host(&row.host))
                .collect()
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
                    let avatar = crate::encode_avatar(account.avatar.as_ref());
                    let updated = queries::UpdateAccount::builder()
                        .username(&account.handle.username)
                        .host(account.handle.host.as_ref().map(|host| host.as_str()))
                        .display_name(&account.display_name)
                        .bio(account.bio.text())
                        .bio_spans(&crate::encode_spans(&account.bio)?)
                        .avatar_key(avatar.key)
                        .avatar_url(avatar.url)
                        .approves_followers(account.approves_followers)
                        .shown_to_visitors(crate::encode_visitor_access(account.shown_to_visitors))
                        .origin_url(account.origin_url.as_ref().map(|url| url.as_str()))
                        .id(row.account_id)
                        .build()
                        .execute(&tx)
                        .await?;
                    if updated == 0 {
                        return Ok(AccountId::from_i64(row.account_id));
                    }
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
    fn related_inboxes(&self, account: AccountId) -> BoxFuture<'_, Result<Vec<String>, Failure>> {
        run(async move {
            let rows = queries::RelatedInboxes::builder()
                .account_id(account.as_i64())
                .build()
                .query_many(&self.pool.get().await?)
                .await?;
            Ok(rows.into_iter().map(|row| row.inbox).collect())
        })
    }

    fn save_activity<'a>(
        &'a self,
        uri: &'a str,
        activity: &'a ReceivedActivity,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let account_id = crate::activity_account_id(activity);
            if matches!(activity, ReceivedActivity::Follow { .. }) {
                queries::ReviveActivity::builder()
                    .account_id(account_id)
                    .uri(uri)
                    .build()
                    .execute(&client)
                    .await?;
            }
            let saved = queries::SaveActivity::builder()
                .account_id(account_id)
                .uri(uri)
                .activity(&crate::encode_activity(activity)?)
                .build()
                .query_one(&client)
                .await?;
            Ok(saved.cancelled_at.is_none())
        })
    }

    fn is_activity_cancelled<'a>(
        &'a self,
        uri: &'a str,
        account: AccountId,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        run(async move {
            let saved = queries::IsActivityCancelled::builder()
                .account_id(account.as_i64())
                .uri(uri)
                .build()
                .query_opt(&self.pool.get().await?)
                .await?;
            Ok(saved.is_some_and(|row| row.is_cancelled))
        })
    }

    fn cancel_activity<'a>(
        &'a self,
        uri: &'a str,
        account: AccountId,
        now: std::time::SystemTime,
    ) -> BoxFuture<'a, Result<Option<ReceivedActivity>, Failure>> {
        run(async move {
            let client = self.pool.get().await?;
            let cancelled = queries::CancelActivity::builder()
                .account_id(account.as_i64())
                .uri(uri)
                .now(&now)
                .build()
                .query_one(&client)
                .await?;
            let Some(record) = cancelled.activity else {
                return Ok(None);
            };
            let activity = crate::decode_activity(&record)?;
            let repeated = queries::IsActivityRepeated::builder()
                .account_id(account.as_i64())
                .activity(&record)
                .build()
                .query_one(&client)
                .await?;
            let is_follow = matches!(activity, ReceivedActivity::Follow { .. });
            Ok((is_follow || !repeated.is_repeated).then_some(activity))
        })
    }

    fn forget_cancelled_activities(
        &self,
        cancelled_before: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        run(async move {
            queries::DeleteCancelledActivities::builder()
                .cancelled_before(&cancelled_before)
                .build()
                .execute(&self.pool.get().await?)
                .await?;
            Ok(())
        })
    }
}
