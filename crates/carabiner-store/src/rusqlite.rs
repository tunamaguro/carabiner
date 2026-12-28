use std::time::{SystemTime, UNIX_EPOCH};

use carabiner_activitypub::{ReceivedActivity, RemoteActor, Signer};
use carabiner_domain::{
    Account, AccountId, Boost, Effects, Failure, Follow, FollowId, Host, Invite, Media, MediaKey,
    Position, Post, PostId, PostView, Reaction, Restriction, RestrictionTarget, Session, Settings,
    TimelineEntry, Token,
};
use carabiner_migrator::Migrator;
use rusqlite::Connection;

use crate::{AnnounceEvent, BoxError, BoxFuture, FollowRecord, NotificationRecord, Views};

#[rustfmt::skip]
#[allow(dead_code, clippy::complexity, clippy::style)]
mod queries;

const MIGRATIONS: &[carabiner_migrator::Migration] =
    carabiner_migrator::embed_migrations!("migrations/rusqlite");

/// SQLite に保存する
///
/// 渡す接続では、外部キー制約を有効にしておく。無効にすると、投稿を消しても、付いたものが残る。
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
        .approves_followers(account.approves_followers.into())
        .suspended(account.suspended.into())
        .origin_url(account.origin_url.as_ref().map(|url| url.as_str()))
        .build()
        .execute(conn)?;
    Ok(inserted > 0)
}

fn insert_user(conn: &Connection, user: &carabiner_domain::User) -> Result<(), BoxError> {
    queries::InsertUser::builder()
        .account_id(user.account_id.as_i64())
        .role(crate::encode_role(user.role))
        .password_hash(&user.password_hash)
        .build()
        .execute(conn)?;
    Ok(())
}

fn save_effects(tx: &rusqlite::Transaction<'_>, effects: Effects) -> Result<(), BoxError> {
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
            .execute(tx)?;
    }
    for event in effects.events {
        let job = carabiner_job_queue::Json(AnnounceEvent::from(event));
        carabiner_job_queue::RusqliteQueue::enqueue_tx(tx, carabiner_job_queue::NewJob::new(job)?)?;
    }
    Ok(())
}

/// どのアカウントも削除されていないか
fn all_undeleted(tx: &rusqlite::Transaction<'_>, ids: &[i64]) -> Result<bool, BoxError> {
    let undeleted = queries::UndeletedAccountIDs::builder()
        .ids(&serde_json::to_string(ids)?)
        .build()
        .query_many(tx)?;
    Ok(undeleted.len() == ids.len())
}

fn delete_follows(tx: &rusqlite::Transaction<'_>, ids: &[i64]) -> Result<usize, BoxError> {
    queries::DeleteFollowNotifications::builder()
        .follow_ids(&serde_json::to_string(ids)?)
        .build()
        .execute(tx)?;
    Ok(queries::DeleteFollows::builder()
        .ids(&serde_json::to_string(ids)?)
        .build()
        .execute(tx)?)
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
                avatar_key: row.avatar_key,
                avatar_format: row.avatar_format,
                avatar_url: row.avatar_url,
                approves_followers: row.approves_followers != 0,
                suspended: row.suspended != 0,
                origin_url: row.origin_url,
            }
            .try_into()
        })
        .collect()
}

/// 投稿とその投稿者のほかに、`account_ids` のアカウントも読む
fn load_views(
    conn: &Connection,
    post_ids: &[i64],
    viewer: Option<AccountId>,
    mut account_ids: Vec<i64>,
) -> Result<Views, BoxError> {
    let viewer = viewer.map(AccountId::as_i64);
    let posts = queries::FindPosts::builder()
        .viewer_id(viewer)
        .ids(&serde_json::to_string(post_ids)?)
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
                is_partial: row.is_partial != 0,
                mentions: serde_json::from_str(&row.mentions)?,
                published_at: from_unix_millis(row.published_at),
                origin_url: row.origin_url,
                viewer_follows_author: row.viewer_follows_author != 0,
                author_blocks_viewer: row.author_blocks_viewer != 0,
                viewer_hides_author: row.viewer_hides_author != 0,
                boosts: row.boosts,
                boosted_by_viewer: row.boosted_by_viewer != 0,
            })
        })
        .collect::<Result<Vec<_>, BoxError>>()?;
    let attachments = queries::FindAttachments::builder()
        .post_ids(&serde_json::to_string(post_ids)?)
        .build()
        .query_many(conn)?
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
        .post_ids(&serde_json::to_string(post_ids)?)
        .build()
        .query_many(conn)?
        .into_iter()
        .map(|row| crate::ReactionCountRecord {
            post_id: row.post_id,
            emoji: row.emoji,
            count: row.count,
            by_viewer: row.by_viewer != 0,
        })
        .collect();
    account_ids.extend(posts.iter().map(|post| post.author_id));
    let accounts = find_accounts(conn, &account_ids)?;
    Views::new(posts, attachments, reactions, accounts)
}

/// `account` の投稿とブーストを返す。`account` が `None` なら、`viewer` のホームタイムラインを返す。
fn find_timeline(
    conn: &Connection,
    account: Option<AccountId>,
    viewer: Option<AccountId>,
    before: Option<Position>,
    limit: u32,
) -> Result<Vec<TimelineEntry>, BoxError> {
    let entries: Vec<_> = queries::TimelineEntries::builder()
        .account_id(account.map(AccountId::as_i64))
        .viewer_id(viewer.map(AccountId::as_i64))
        .before(before.map_or(i64::MAX, Position::as_i64))
        .max_entries(limit.into())
        .build()
        .query_many(conn)?
        .into_iter()
        .map(|row| crate::EntryRecord {
            position: row.position,
            post_id: row.post_id,
            source_id: row.source_id,
            is_boost: row.is_boost != 0,
        })
        .collect();
    let post_ids: Vec<_> = entries.iter().map(|entry| entry.post_id).collect();
    let source_ids = entries.iter().map(|entry| entry.source_id).collect();
    let views = load_views(conn, &post_ids, viewer, source_ids)?;
    Ok(views.timeline(&entries))
}

/// `account` が `target` に設けた制限。ホストへの制限も含む。
fn restrictions_between(
    conn: &Connection,
    account: AccountId,
    target: AccountId,
) -> Result<queries::FindRestrictionsBetweenRow, BoxError> {
    Ok(queries::FindRestrictionsBetween::builder()
        .account_id(account.as_i64())
        .target_id(target.as_i64())
        .build()
        .query_one(conn)?)
}

fn find_follows_between(
    conn: &Connection,
    account: AccountId,
    target: &RestrictionTarget,
) -> Result<Vec<Follow>, BoxError> {
    let records: Vec<_> = match target {
        RestrictionTarget::Account(target) => queries::FindFollowsBetweenAccounts::builder()
            .account_id(account.as_i64())
            .target_id(target.as_i64())
            .build()
            .query_many(conn)?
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
            .query_many(conn)?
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
    fn find_account(&self, id: AccountId) -> BoxFuture<'_, Result<Option<Account>, Failure>> {
        self.call(move |conn| {
            let accounts = find_accounts(conn, &[id.as_i64()])?;
            Ok(accounts.into_iter().next())
        })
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
            let accounts = find_accounts(conn, &[row.id])?;
            Ok(accounts.into_iter().next())
        })
    }

    fn view_account(
        &self,
        id: AccountId,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'_, Result<Option<carabiner_domain::AccountView>, Failure>> {
        self.call(move |conn| {
            let Some(account) = find_accounts(conn, &[id.as_i64()])?.pop() else {
                return Ok(None);
            };
            let counts = queries::CountForAccount::builder()
                .id(id.as_i64())
                .build()
                .query_one(conn)?;
            let mut relationship = carabiner_domain::Relationship::default();
            if let Some(viewer) = viewer {
                let restrictions = restrictions_between(conn, viewer, id)?;
                relationship.muting = restrictions.mutes != 0;
                relationship.blocking = restrictions.blocks != 0;
                let between = carabiner_domain::RestrictionTarget::Account(id);
                for follow in find_follows_between(conn, viewer, &between)? {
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
        let account = account.clone();
        self.call(move |conn| {
            let avatar = crate::encode_avatar(account.avatar.as_ref());
            let tx = conn.transaction()?;
            let updated = queries::UpdateProfile::builder()
                .display_name(&account.display_name)
                .bio(account.bio.text())
                .bio_spans(&crate::encode_spans(&account.bio)?)
                .avatar_key(avatar.key)
                .avatar_url(avatar.url)
                .approves_followers(account.approves_followers.into())
                .id(account.id.as_i64())
                .build()
                .execute(&tx)?;
            if updated > 0 {
                save_effects(&tx, effects)?;
                tx.commit()?;
            }
            Ok(())
        })
    }

    fn mark_account_deleted(
        &self,
        id: AccountId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let id = id.as_i64();
            let tx = conn.transaction()?;
            let marked = queries::MarkAccountDeleted::builder()
                .id(id)
                .build()
                .execute(&tx)?;
            if marked == 0 {
                return Ok(());
            }
            queries::DeleteSessionsOf::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::DeleteInvitesOf::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::DeleteUser::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            save_effects(&tx, effects)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn purge_account(&self, id: AccountId) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let id = id.as_i64();
            let tx = conn.transaction()?;
            queries::PurgePosts::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::PurgeReactions::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::PurgeBoosts::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::PurgeNotifications::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::PurgeFollows::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::PurgeFollowUrIs::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::PurgeAccountRestrictions::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::PurgeHostRestrictions::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::PurgeReceivedActivities::builder()
                .account_id(id)
                .build()
                .execute(&tx)?;
            queries::ClearProfile::builder()
                .id(id)
                .build()
                .execute(&tx)?;
            tx.commit()?;
            Ok(())
        })
    }
}

impl carabiner_domain::port::Users for SqliteStore {
    fn insert_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a carabiner_domain::User,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let account = account.clone();
        let user = user.clone();
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if !insert_account(&tx, &account)? {
                return Ok(false);
            }
            insert_user(&tx, &user)?;
            tx.commit()?;
            Ok(true)
        })
    }

    fn insert_invited_user<'a>(
        &'a self,
        account: &'a Account,
        user: &'a carabiner_domain::User,
        invite: &'a Token,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let account = account.clone();
        let user = user.clone();
        let invite = invite.clone();
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if !insert_account(&tx, &account)? {
                return Ok(false);
            }
            let used = queries::DeleteInvite::builder()
                .token_hash(crate::token_hash(&invite).as_ref())
                .build()
                .execute(&tx)?;
            if used == 0 {
                return Ok(false);
            }
            insert_user(&tx, &user)?;
            tx.commit()?;
            Ok(true)
        })
    }

    fn find_user(
        &self,
        id: AccountId,
    ) -> BoxFuture<'_, Result<Option<carabiner_domain::User>, Failure>> {
        self.call(move |conn| {
            let row = queries::FindUser::builder()
                .account_id(id.as_i64())
                .build()
                .query_opt(conn)?;
            row.map(|row| {
                Ok(carabiner_domain::User {
                    account_id: id,
                    role: crate::decode_role(&row.role)?,
                    password_hash: row.password_hash,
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
            let tx = conn.transaction()?;
            queries::SetPasswordHash::builder()
                .password_hash(&hash)
                .account_id(id.as_i64())
                .build()
                .execute(&tx)?;
            queries::DeleteSessionsOf::builder()
                .account_id(id.as_i64())
                .build()
                .execute(&tx)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn insert_session<'a>(
        &'a self,
        token: &'a Token,
        session: &'a Session,
        password_hash: &'a str,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let token = token.clone();
        let session = session.clone();
        let password_hash = password_hash.to_owned();
        self.call(move |conn| {
            let inserted = queries::InsertSession::builder()
                .token_hash(crate::token_hash(&token).as_ref())
                .expires_at(to_unix_millis(session.expires_at)?)
                .account_id(session.account_id.as_i64())
                .password_hash(&password_hash)
                .build()
                .execute(conn)?;
            Ok(inserted > 0)
        })
    }

    fn extend_session<'a>(
        &'a self,
        token: &'a Token,
        expires_at: std::time::SystemTime,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        let token = token.clone();
        self.call(move |conn| {
            queries::ExtendSession::builder()
                .expires_at(to_unix_millis(expires_at)?)
                .token_hash(crate::token_hash(&token).as_ref())
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn find_session<'a>(
        &'a self,
        token: &'a Token,
    ) -> BoxFuture<'a, Result<Option<Session>, Failure>> {
        let token = token.clone();
        self.call(move |conn| {
            let row = queries::FindSession::builder()
                .token_hash(crate::token_hash(&token).as_ref())
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| Session {
                account_id: AccountId::from_i64(row.account_id),
                expires_at: from_unix_millis(row.expires_at),
            }))
        })
    }

    fn delete_session<'a>(&'a self, token: &'a Token) -> BoxFuture<'a, Result<(), Failure>> {
        let token = token.clone();
        self.call(move |conn| {
            queries::DeleteSession::builder()
                .token_hash(crate::token_hash(&token).as_ref())
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn insert_invite<'a>(&'a self, invite: &'a Invite) -> BoxFuture<'a, Result<(), Failure>> {
        let invite = invite.clone();
        self.call(move |conn| {
            queries::InsertInvite::builder()
                .token_hash(crate::token_hash(&invite.token).as_ref())
                .expires_at(to_unix_millis(invite.expires_at)?)
                .invited_by(invite.invited_by.as_i64())
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn find_invite<'a>(
        &'a self,
        token: &'a Token,
    ) -> BoxFuture<'a, Result<Option<Invite>, Failure>> {
        let token = token.clone();
        self.call(move |conn| {
            let row = queries::FindInvite::builder()
                .token_hash(crate::token_hash(&token).as_ref())
                .build()
                .query_opt(conn)?;
            Ok(row.map(|row| Invite {
                token: token.clone(),
                invited_by: AccountId::from_i64(row.invited_by),
                expires_at: from_unix_millis(row.expires_at),
            }))
        })
    }

    fn delete_expired(&self, now: std::time::SystemTime) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            queries::DeleteExpiredSessions::builder()
                .now(to_unix_millis(now)?)
                .build()
                .execute(&tx)?;
            queries::DeleteExpiredInvites::builder()
                .now(to_unix_millis(now)?)
                .build()
                .execute(&tx)?;
            tx.commit()?;
            Ok(())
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

    fn find_follows_between<'a>(
        &'a self,
        account: AccountId,
        target: &'a RestrictionTarget,
    ) -> BoxFuture<'a, Result<Vec<Follow>, Failure>> {
        let target = target.clone();
        self.call(move |conn| find_follows_between(conn, account, &target))
    }

    fn has_local_followers(&self, account: AccountId) -> BoxFuture<'_, Result<bool, Failure>> {
        self.call(move |conn| {
            let row = queries::HasLocalFollowers::builder()
                .followee_id(account.as_i64())
                .build()
                .query_one(conn)?;
            Ok(row.has_local_followers != 0)
        })
    }

    fn insert_follow<'a>(
        &'a self,
        follow: &'a Follow,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let record = FollowRecord::from(*follow);
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if !all_undeleted(&tx, &[record.follower_id, record.followee_id])? {
                return Ok(false);
            }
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
            save_effects(&tx, effects)?;
            tx.commit()?;
            Ok(true)
        })
    }

    fn accept_follow(&self, id: FollowId) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            queries::AcceptFollow::builder()
                .id(id.as_i64())
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn delete_follow(&self, id: FollowId, effects: Effects) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if delete_follows(&tx, &[id.as_i64()])? > 0 {
                save_effects(&tx, effects)?;
                tx.commit()?;
            }
            Ok(())
        })
    }

    fn save_event(&self, event: carabiner_domain::Event) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let effects = Effects {
                events: vec![event],
                ..Effects::default()
            };
            save_effects(&tx, effects)?;
            tx.commit()?;
            Ok(())
        })
    }
}

impl carabiner_domain::port::Posts for SqliteStore {
    fn insert_post<'a>(
        &'a self,
        post: &'a Post,
        effects: Effects,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let post = post.clone();
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if !all_undeleted(&tx, &[post.author.as_i64()])? {
                return Ok(false);
            }
            let inserted = queries::InsertPost::builder()
                .id(post.id.as_i64())
                .author_id(post.author.as_i64())
                .body(post.body.text())
                .body_spans(&crate::encode_spans(&post.body)?)
                .visibility(crate::encode_visibility(post.visibility))
                .in_reply_to(post.in_reply_to.map(PostId::as_i64))
                .is_partial(post.is_partial.into())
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
                    .execute(&tx)?;
            }
            save_effects(&tx, effects)?;
            tx.commit()?;
            Ok(true)
        })
    }

    fn delete_post(&self, id: PostId, effects: Effects) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let deleted = queries::DeletePost::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)?;
            if deleted > 0 {
                save_effects(&tx, effects)?;
                tx.commit()?;
            }
            Ok(())
        })
    }

    fn delete_received_post(
        &self,
        id: PostId,
        author: AccountId,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let saved = queries::FindPostAuthor::builder()
                .id(id.as_i64())
                .build()
                .query_opt(&tx)?;
            if saved.is_some_and(|post| post.author_id != author.as_i64()) {
                return Ok(());
            }
            queries::RememberDeletedPost::builder()
                .post_id(id.as_i64())
                .author_id(author.as_i64())
                .build()
                .execute(&tx)?;
            queries::DeletePost::builder()
                .id(id.as_i64())
                .build()
                .execute(&tx)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn involved_accounts(&self, id: PostId) -> BoxFuture<'_, Result<Vec<AccountId>, Failure>> {
        self.call(move |conn| {
            let rows = queries::InvolvedAccountIDs::builder()
                .post_id(id.as_i64())
                .build()
                .query_many(conn)?;
            Ok(rows
                .into_iter()
                .map(|row| AccountId::from_i64(row.account_id))
                .collect())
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
                .mentions(&serde_json::to_string(&mentions)?)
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
        self.call(move |conn| {
            let views = load_views(conn, &[id.as_i64()], viewer, Vec::new())?;
            Ok(views.posts.into_values().next())
        })
    }

    fn find_thread(
        &self,
        id: PostId,
        viewer: Option<AccountId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<carabiner_domain::Thread, Failure>> {
        self.call(move |conn| {
            // 省いたかどうかを知るために、1 件多く調べる
            let ancestors = queries::AncestorIDs::builder()
                .id(id.as_i64())
                .max_posts(i64::from(limit / 2) + 1)
                .build()
                .query_many(conn)?;
            let descendants = queries::DescendantIDs::builder()
                .id(id.as_i64())
                .max_posts(i64::from(limit) + 1)
                .build()
                .query_many(conn)?;
            let thread = crate::ThreadIds::merge(
                ancestors.into_iter().map(|row| row.id).collect(),
                descendants.into_iter().map(|row| row.id),
                limit as usize,
            );
            let views = load_views(conn, &thread.ids, viewer, Vec::new())?;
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
        self.call(move |conn| find_timeline(conn, None, Some(viewer), before, limit))
    }

    fn account_timeline(
        &self,
        account: AccountId,
        viewer: Option<AccountId>,
        before: Option<Position>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<TimelineEntry>, Failure>> {
        self.call(move |conn| find_timeline(conn, Some(account), viewer, before, limit))
    }
}

impl carabiner_domain::port::Reactions for SqliteStore {
    fn find_reaction<'a>(
        &'a self,
        account: AccountId,
        post: PostId,
        emoji: Option<&'a carabiner_domain::Emoji>,
    ) -> BoxFuture<'a, Result<Option<Reaction>, Failure>> {
        let emoji = emoji.cloned();
        self.call(move |conn| {
            queries::FindReaction::builder()
                .post_id(post.as_i64())
                .account_id(account.as_i64())
                .emoji(crate::encode_emoji(emoji.as_ref()))
                .build()
                .query_opt(conn)?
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
        let reaction = reaction.clone();
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if !all_undeleted(&tx, &[reaction.account.as_i64()])? {
                return Ok(());
            }
            let inserted = queries::InsertReaction::builder()
                .id(reaction.id.as_i64())
                .account_id(reaction.account.as_i64())
                .emoji(crate::encode_emoji(reaction.emoji.as_ref()))
                .post_id(reaction.post.as_i64())
                .build()
                .execute(&tx)?;
            if inserted > 0 {
                save_effects(&tx, effects)?;
                tx.commit()?;
            }
            Ok(())
        })
    }

    fn delete_reaction(
        &self,
        id: carabiner_domain::ReactionId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let deleted = queries::DeleteReaction::builder()
                .id(id.as_i64())
                .build()
                .query_opt(&tx)?;
            if let Some(row) = deleted {
                queries::DeletePostNotifications::builder()
                    .post_id(Some(row.post_id))
                    .actor_id(row.account_id)
                    .kind("reacted")
                    .emoji(Some(&row.emoji))
                    .build()
                    .execute(&tx)?;
                save_effects(&tx, effects)?;
                tx.commit()?;
            }
            Ok(())
        })
    }
}

impl carabiner_domain::port::Boosts for SqliteStore {
    fn find_boost(
        &self,
        account: AccountId,
        post: PostId,
    ) -> BoxFuture<'_, Result<Option<Boost>, Failure>> {
        self.call(move |conn| {
            let row = queries::FindBoost::builder()
                .post_id(post.as_i64())
                .account_id(account.as_i64())
                .build()
                .query_opt(conn)?;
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
        let boost = *boost;
        self.call(move |conn| {
            let tx = conn.transaction()?;
            if !all_undeleted(&tx, &[boost.account.as_i64()])? {
                return Ok(());
            }
            let inserted = queries::InsertBoost::builder()
                .id(boost.id.as_i64())
                .account_id(boost.account.as_i64())
                .post_id(boost.post.as_i64())
                .build()
                .execute(&tx)?;
            if inserted > 0 {
                save_effects(&tx, effects)?;
                tx.commit()?;
            }
            Ok(())
        })
    }

    fn delete_boost(
        &self,
        id: carabiner_domain::BoostId,
        effects: Effects,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let deleted = queries::DeleteBoost::builder()
                .id(id.as_i64())
                .build()
                .query_opt(&tx)?;
            if let Some(row) = deleted {
                queries::DeletePostNotifications::builder()
                    .post_id(Some(row.post_id))
                    .actor_id(row.account_id)
                    .kind("boosted")
                    .emoji(None)
                    .build()
                    .execute(&tx)?;
                save_effects(&tx, effects)?;
                tx.commit()?;
            }
            Ok(())
        })
    }
}

impl carabiner_domain::port::Notifications for SqliteStore {
    fn list_notifications(
        &self,
        recipient: AccountId,
        before: Option<carabiner_domain::NotificationId>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<carabiner_domain::NotificationView>, Failure>> {
        self.call(move |conn| {
            let records: Vec<_> = queries::ListNotifications::builder()
                .recipient_id(recipient.as_i64())
                .before(before.map_or(i64::MAX, carabiner_domain::NotificationId::as_i64))
                .max_notifications(limit.into())
                .build()
                .query_many(conn)?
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
            let views = load_views(conn, &post_ids, Some(recipient), actor_ids)?;
            views.notifications(records)
        })
    }
}

impl carabiner_domain::port::Restrictions for SqliteStore {
    fn insert_restriction<'a>(
        &'a self,
        account: AccountId,
        restriction: &'a Restriction,
        effects: Effects,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        let restriction = restriction.clone();
        self.call(move |conn| {
            let kind = crate::encode_restriction_kind(restriction.kind);
            let tx = conn.transaction()?;
            if !all_undeleted(&tx, &[account.as_i64()])? {
                return Ok(());
            }
            let inserted = match &restriction.target {
                RestrictionTarget::Account(target) => queries::InsertAccountRestriction::builder()
                    .account_id(account.as_i64())
                    .target_id(target.as_i64())
                    .kind(kind)
                    .build()
                    .execute(&tx)?,
                RestrictionTarget::Host(host) => queries::InsertHostRestriction::builder()
                    .account_id(account.as_i64())
                    .host(host.as_str())
                    .kind(kind)
                    .build()
                    .execute(&tx)?,
            };
            if inserted == 0 {
                return Ok(());
            }
            if restriction.kind == carabiner_domain::RestrictionKind::Block {
                let follows = find_follows_between(&tx, account, &restriction.target)?;
                let ids: Vec<_> = follows.iter().map(|follow| follow.id.as_i64()).collect();
                delete_follows(&tx, &ids)?;
            }
            save_effects(&tx, effects)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn delete_restriction<'a>(
        &'a self,
        account: AccountId,
        restriction: &'a Restriction,
    ) -> BoxFuture<'a, Result<(), Failure>> {
        let restriction = restriction.clone();
        self.call(move |conn| {
            let kind = crate::encode_restriction_kind(restriction.kind);
            match &restriction.target {
                RestrictionTarget::Account(target) => {
                    queries::DeleteAccountRestriction::builder()
                        .account_id(account.as_i64())
                        .target_id(target.as_i64())
                        .kind(kind)
                        .build()
                        .execute(conn)?;
                }
                RestrictionTarget::Host(host) => {
                    queries::DeleteHostRestriction::builder()
                        .account_id(account.as_i64())
                        .host(host.as_str())
                        .kind(kind)
                        .build()
                        .execute(conn)?;
                }
            }
            Ok(())
        })
    }

    fn list_restrictions(
        &self,
        account: AccountId,
    ) -> BoxFuture<'_, Result<Vec<Restriction>, Failure>> {
        self.call(move |conn| {
            let accounts = queries::ListAccountRestrictions::builder()
                .account_id(account.as_i64())
                .build()
                .query_many(conn)?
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
                .query_many(conn)?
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

    fn is_blocked_between(
        &self,
        one: AccountId,
        other: AccountId,
    ) -> BoxFuture<'_, Result<bool, Failure>> {
        self.call(move |conn| {
            Ok(restrictions_between(conn, one, other)?.blocks != 0
                || restrictions_between(conn, other, one)?.blocks != 0)
        })
    }
}

impl carabiner_domain::port::MediaRecords for SqliteStore {
    fn insert_media<'a>(&'a self, media: &'a Media) -> BoxFuture<'a, Result<(), Failure>> {
        let media = media.clone();
        self.call(move |conn| {
            queries::InsertMedia::builder()
                .key(media.file.key.as_str())
                .owner_id(media.owner.as_i64())
                .format(crate::encode_media_format(media.file.format))
                .size(media.size.try_into()?)
                .uploaded_at(to_unix_millis(media.uploaded_at)?)
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn find_media<'a>(
        &'a self,
        key: &'a MediaKey,
        viewer: Option<AccountId>,
    ) -> BoxFuture<'a, Result<Option<Media>, Failure>> {
        let key = key.clone();
        self.call(move |conn| {
            let row = queries::FindMedia::builder()
                .key(key.as_str())
                .viewer_id(viewer.map(AccountId::as_i64))
                .build()
                .query_opt(conn)?;
            row.map(|row| {
                Ok(Media {
                    file: crate::decode_media(&row.key, &row.format)?,
                    owner: AccountId::from_i64(row.owner_id),
                    size: row.size.try_into()?,
                    uploaded_at: from_unix_millis(row.uploaded_at),
                })
            })
            .transpose()
        })
    }

    fn unused_media(
        &self,
        uploaded_before: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<Vec<MediaKey>, Failure>> {
        self.call(move |conn| {
            queries::UnusedMediaKeys::builder()
                .uploaded_before(to_unix_millis(uploaded_before)?)
                .build()
                .query_many(conn)?
                .into_iter()
                .map(|row| crate::decode_media_key(&row.key))
                .collect()
        })
    }

    fn delete_media<'a>(&'a self, key: &'a MediaKey) -> BoxFuture<'a, Result<(), Failure>> {
        let key = key.clone();
        self.call(move |conn| {
            queries::DeleteMedia::builder()
                .key(key.as_str())
                .build()
                .execute(conn)?;
            Ok(())
        })
    }
}

impl carabiner_domain::port::Administration for SqliteStore {
    fn settings(&self) -> BoxFuture<'_, Result<Settings, Failure>> {
        self.call(move |conn| {
            let row = queries::FindSettings::builder().build().query_opt(conn)?;
            Ok(match row {
                Some(row) => Settings {
                    max_upload_bytes: row.max_upload_bytes.try_into()?,
                },
                None => Settings::default(),
            })
        })
    }

    fn save_settings(&self, settings: Settings) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            queries::SaveSettings::builder()
                .max_upload_bytes(settings.max_upload_bytes.try_into()?)
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn set_suspended(&self, id: AccountId, suspended: bool) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            queries::SetSuspended::builder()
                .suspended(suspended.into())
                .id(id.as_i64())
                .build()
                .execute(&tx)?;
            if suspended {
                queries::DeleteSessionsOf::builder()
                    .account_id(id.as_i64())
                    .build()
                    .execute(&tx)?;
                queries::DeleteInvitesOf::builder()
                    .account_id(id.as_i64())
                    .build()
                    .execute(&tx)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn list_local_accounts(&self) -> BoxFuture<'_, Result<Vec<Account>, Failure>> {
        self.call(move |conn| {
            let rows = queries::LocalAccountIDs::builder()
                .build()
                .query_many(conn)?;
            let ids: Vec<_> = rows.into_iter().map(|row| row.id).collect();
            let mut accounts = find_accounts(conn, &ids)?;
            accounts.sort_by(|a, b| a.handle.username.cmp(&b.handle.username));
            Ok(accounts)
        })
    }

    fn block_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>> {
        let host = host.clone();
        self.call(move |conn| {
            let tx = conn.transaction()?;
            queries::InsertBlockedHost::builder()
                .host(host.as_str())
                .build()
                .execute(&tx)?;
            let rows = queries::FollowIDsOfHost::builder()
                .host(host.as_str())
                .build()
                .query_many(&tx)?;
            let ids: Vec<_> = rows.into_iter().map(|row| row.id).collect();
            delete_follows(&tx, &ids)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn unblock_host<'a>(&'a self, host: &'a Host) -> BoxFuture<'a, Result<(), Failure>> {
        let host = host.clone();
        self.call(move |conn| {
            queries::DeleteBlockedHost::builder()
                .host(host.as_str())
                .build()
                .execute(conn)?;
            Ok(())
        })
    }

    fn blocked_hosts(&self) -> BoxFuture<'_, Result<Vec<Host>, Failure>> {
        self.call(move |conn| {
            queries::ListBlockedHosts::builder()
                .build()
                .query_many(conn)?
                .into_iter()
                .map(|row| crate::decode_host(&row.host))
                .collect()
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
        let account = account.clone();
        let actor = actor.clone();
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let known = queries::FindAccountIdByUri::builder()
                .uri(&actor.uri)
                .build()
                .query_opt(&tx)?;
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
                        .approves_followers(account.approves_followers.into())
                        .origin_url(account.origin_url.as_ref().map(|url| url.as_str()))
                        .id(row.account_id)
                        .build()
                        .execute(&tx)?;
                    if updated == 0 {
                        return Ok(AccountId::from_i64(row.account_id));
                    }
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
    fn related_inboxes(&self, account: AccountId) -> BoxFuture<'_, Result<Vec<String>, Failure>> {
        self.call(move |conn| {
            let rows = queries::RelatedInboxes::builder()
                .account_id(account.as_i64())
                .build()
                .query_many(conn)?;
            Ok(rows.into_iter().map(|row| row.inbox).collect())
        })
    }

    fn save_activity<'a>(
        &'a self,
        uri: &'a str,
        activity: &'a ReceivedActivity,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let uri = uri.to_owned();
        let activity = activity.clone();
        self.call(move |conn| {
            let account_id = crate::activity_account_id(&activity);
            if matches!(activity, ReceivedActivity::Follow { .. }) {
                queries::ReviveActivity::builder()
                    .account_id(account_id)
                    .uri(&uri)
                    .build()
                    .execute(conn)?;
            }
            let saved = queries::SaveActivity::builder()
                .account_id(account_id)
                .uri(&uri)
                .activity(&crate::encode_activity(&activity)?)
                .build()
                .query_one(conn)?;
            Ok(saved.cancelled_at.is_none())
        })
    }

    fn is_activity_cancelled<'a>(
        &'a self,
        uri: &'a str,
        account: AccountId,
    ) -> BoxFuture<'a, Result<bool, Failure>> {
        let uri = uri.to_owned();
        self.call(move |conn| {
            let saved = queries::IsActivityCancelled::builder()
                .account_id(account.as_i64())
                .uri(&uri)
                .build()
                .query_opt(conn)?;
            Ok(saved.is_some_and(|row| row.is_cancelled != 0))
        })
    }

    fn cancel_activity<'a>(
        &'a self,
        uri: &'a str,
        account: AccountId,
        now: std::time::SystemTime,
    ) -> BoxFuture<'a, Result<Option<ReceivedActivity>, Failure>> {
        let uri = uri.to_owned();
        self.call(move |conn| {
            let cancelled = queries::CancelActivity::builder()
                .account_id(account.as_i64())
                .uri(&uri)
                .now(to_unix_millis(now)?)
                .build()
                .query_one(conn)?;
            let Some(record) = cancelled.activity else {
                return Ok(None);
            };
            let activity = crate::decode_activity(&record)?;
            let is_repeated = queries::IsActivityRepeated::builder()
                .account_id(account.as_i64())
                .activity(&record)
                .build()
                .query_one(conn)?
                .is_repeated
                != 0;
            let is_follow = matches!(activity, ReceivedActivity::Follow { .. });
            Ok((is_follow || !is_repeated).then_some(activity))
        })
    }

    fn forget_cancelled_activities(
        &self,
        cancelled_before: std::time::SystemTime,
    ) -> BoxFuture<'_, Result<(), Failure>> {
        self.call(move |conn| {
            queries::DeleteCancelledActivities::builder()
                .cancelled_before(to_unix_millis(cancelled_before)?)
                .build()
                .execute(conn)?;
            Ok(())
        })
    }
}
