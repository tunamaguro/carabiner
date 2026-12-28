-- name: InsertAccount :exec
INSERT INTO accounts (
    id,
    username,
    host,
    display_name,
    bio,
    bio_spans,
    avatar_key,
    avatar_url,
    approves_followers,
    suspended,
    deleted,
    origin_url
)
VALUES (
    sqlc.arg(id),
    sqlc.arg(username),
    sqlc.narg(host),
    sqlc.arg(display_name),
    sqlc.arg(bio),
    sqlc.arg(bio_spans),
    sqlc.narg(avatar_key),
    sqlc.narg(avatar_url),
    sqlc.arg(approves_followers),
    sqlc.arg(suspended),
    FALSE,
    sqlc.narg(origin_url)
)
ON CONFLICT (lower(username)) WHERE host IS NULL DO NOTHING;

-- name: FindAccounts :many
SELECT
    account.id,
    account.username,
    account.host,
    account.display_name,
    account.bio,
    account.bio_spans,
    account.avatar_key,
    avatar.format AS avatar_format,
    account.avatar_url,
    account.approves_followers,
    account.suspended,
    account.origin_url
FROM accounts AS account
LEFT JOIN media AS avatar ON avatar.key = account.avatar_key
WHERE account.id = ANY(sqlc.arg(ids)::bigint[]) AND NOT account.deleted;

-- name: FindAccountIDByHandle :one
SELECT id FROM accounts
WHERE lower(username) = lower(sqlc.arg(username))
    AND host IS NOT DISTINCT FROM sqlc.narg(host)
    AND NOT deleted
ORDER BY id DESC
LIMIT 1;

-- name: LocalAccountIDs :many
SELECT id FROM accounts WHERE host IS NULL;

-- name: CountForAccount :one
SELECT
    (SELECT count(*) FROM posts WHERE posts.author_id = sqlc.arg(id)) AS posts,
    (
        SELECT count(*) FROM follows
        WHERE follows.followee_id = sqlc.arg(id) AND follows.state = 'accepted'
    ) AS followers,
    (
        SELECT count(*) FROM follows
        WHERE follows.follower_id = sqlc.arg(id) AND follows.state = 'accepted'
    ) AS followees;

-- name: UpdateProfile :exec
UPDATE accounts SET
    display_name = sqlc.arg(display_name),
    bio = sqlc.arg(bio),
    bio_spans = sqlc.arg(bio_spans),
    avatar_key = sqlc.narg(avatar_key),
    avatar_url = sqlc.narg(avatar_url),
    approves_followers = sqlc.arg(approves_followers)
WHERE id = sqlc.arg(id) AND NOT deleted;

-- name: SetSuspended :exec
UPDATE accounts SET suspended = sqlc.arg(suspended) WHERE id = sqlc.arg(id);

-- name: MarkAccountDeleted :exec
UPDATE accounts SET deleted = TRUE WHERE id = sqlc.arg(id) AND NOT deleted;

-- name: UndeletedAccountIDs :many
SELECT id FROM accounts
WHERE id = ANY(sqlc.arg(ids)::bigint[]) AND NOT deleted
ORDER BY id
FOR SHARE;

-- name: ClearProfile :exec
UPDATE accounts SET
    display_name = '',
    bio = '',
    bio_spans = '[]',
    avatar_key = NULL,
    avatar_url = NULL,
    origin_url = NULL
WHERE id = sqlc.arg(id);

-- name: PurgePosts :exec
DELETE FROM posts WHERE author_id = sqlc.arg(account_id);

-- name: PurgeReactions :exec
DELETE FROM reactions WHERE account_id = sqlc.arg(account_id);

-- name: PurgeBoosts :exec
DELETE FROM boosts WHERE account_id = sqlc.arg(account_id);

-- name: PurgeNotifications :exec
DELETE FROM notifications
WHERE recipient_id = sqlc.arg(account_id) OR actor_id = sqlc.arg(account_id);

-- name: PurgeFollows :exec
DELETE FROM follows
WHERE follower_id = sqlc.arg(account_id) OR followee_id = sqlc.arg(account_id);

-- name: PurgeFollowURIs :exec
DELETE FROM follow_uris
WHERE follower_id = sqlc.arg(account_id) OR followee_id = sqlc.arg(account_id);

-- name: PurgeAccountRestrictions :exec
DELETE FROM account_restrictions
WHERE account_id = sqlc.arg(account_id) OR target_id = sqlc.arg(account_id);

-- name: PurgeHostRestrictions :exec
DELETE FROM host_restrictions WHERE account_id = sqlc.arg(account_id);

-- name: PurgeReceivedActivities :exec
DELETE FROM received_activities WHERE account_id = sqlc.arg(account_id);

-- name: InsertUser :exec
INSERT INTO users (account_id, role, password_hash)
VALUES (sqlc.arg(account_id), sqlc.arg(role), sqlc.arg(password_hash));

-- name: FindUser :one
SELECT * FROM users WHERE account_id = sqlc.arg(account_id);

-- name: SetRole :exec
UPDATE users SET role = sqlc.arg(role) WHERE account_id = sqlc.arg(account_id);

-- name: SetPasswordHash :exec
UPDATE users SET password_hash = sqlc.arg(password_hash) WHERE account_id = sqlc.arg(account_id);

-- name: DeleteUser :exec
DELETE FROM users WHERE account_id = sqlc.arg(account_id);

-- name: InsertSession :exec
INSERT INTO sessions (token_hash, account_id, expires_at)
SELECT
    sqlc.arg(token_hash)::bytea,
    users.account_id,
    sqlc.arg(expires_at)::timestamptz
FROM accounts
INNER JOIN users ON users.account_id = accounts.id
WHERE accounts.id = sqlc.arg(account_id)
    AND NOT accounts.suspended
    AND users.password_hash = sqlc.arg(password_hash)
FOR SHARE;

-- name: FindSession :one
SELECT * FROM sessions WHERE token_hash = sqlc.arg(token_hash);

-- name: ExtendSession :exec
UPDATE sessions SET expires_at = sqlc.arg(expires_at) WHERE token_hash = sqlc.arg(token_hash);

-- name: DeleteSession :exec
DELETE FROM sessions WHERE token_hash = sqlc.arg(token_hash);

-- name: DeleteSessionsOf :exec
DELETE FROM sessions WHERE account_id = sqlc.arg(account_id);

-- name: DeleteExpiredSessions :exec
DELETE FROM sessions WHERE expires_at <= sqlc.arg(now);

-- name: InsertInvite :exec
INSERT INTO invites (token_hash, invited_by, expires_at)
SELECT
    sqlc.arg(token_hash)::bytea,
    accounts.id,
    sqlc.arg(expires_at)::timestamptz
FROM accounts
WHERE accounts.id = sqlc.arg(invited_by) AND NOT accounts.suspended AND NOT accounts.deleted
FOR SHARE;

-- name: FindInvite :one
SELECT * FROM invites WHERE token_hash = sqlc.arg(token_hash);

-- name: DeleteInvite :exec
DELETE FROM invites WHERE token_hash = sqlc.arg(token_hash);

-- name: DeleteInvitesOf :exec
DELETE FROM invites WHERE invited_by = sqlc.arg(account_id);

-- name: DeleteExpiredInvites :exec
DELETE FROM invites WHERE expires_at <= sqlc.arg(now);

-- name: FindFollow :one
SELECT * FROM follows
WHERE follower_id = sqlc.arg(follower_id) AND followee_id = sqlc.arg(followee_id);

-- name: FindFollowByID :one
SELECT * FROM follows WHERE id = sqlc.arg(id);

-- name: FindFollowsBetweenAccounts :many
SELECT * FROM follows
WHERE (follower_id = sqlc.arg(account_id) AND followee_id = sqlc.arg(target_id))
    OR (follower_id = sqlc.arg(target_id) AND followee_id = sqlc.arg(account_id));

-- name: FindFollowsWithHost :many
SELECT follows.* FROM follows
INNER JOIN accounts AS follower ON follower.id = follows.follower_id
INNER JOIN accounts AS followee ON followee.id = follows.followee_id
WHERE (
    follows.follower_id = sqlc.arg(account_id)
    AND strpos('.' || followee.host || ':', '.' || sqlc.arg(host)::text || ':') > 0
)
OR (
    follows.followee_id = sqlc.arg(account_id)
    AND strpos('.' || follower.host || ':', '.' || sqlc.arg(host)::text || ':') > 0
);

-- name: FollowIDsOfHost :many
SELECT follows.id FROM follows
INNER JOIN accounts AS follower ON follower.id = follows.follower_id
INNER JOIN accounts AS followee ON followee.id = follows.followee_id
WHERE strpos('.' || follower.host || ':', '.' || sqlc.arg(host)::text || ':') > 0
    OR strpos('.' || followee.host || ':', '.' || sqlc.arg(host)::text || ':') > 0;

-- name: HasLocalFollowers :one
SELECT EXISTS (
    SELECT 1 FROM follows
    INNER JOIN accounts AS follower ON follower.id = follows.follower_id
    WHERE follows.followee_id = sqlc.arg(followee_id)
        AND follows.state = 'accepted'
        AND follower.host IS NULL
)::boolean AS has_local_followers;

-- name: InsertFollow :exec
INSERT INTO follows (id, follower_id, followee_id, state)
VALUES (sqlc.arg(id), sqlc.arg(follower_id), sqlc.arg(followee_id), sqlc.arg(state))
ON CONFLICT (follower_id, followee_id) DO NOTHING;

-- name: AcceptFollow :exec
UPDATE follows SET state = 'accepted' WHERE id = sqlc.arg(id);

-- name: DeleteFollowNotifications :exec
DELETE FROM notifications USING follows
WHERE follows.id = ANY(sqlc.arg(follow_ids)::bigint[])
    AND notifications.recipient_id = follows.followee_id
    AND notifications.actor_id = follows.follower_id
    AND notifications.kind = 'followed';

-- name: DeleteFollows :exec
DELETE FROM follows WHERE id = ANY(sqlc.arg(ids)::bigint[]);

-- name: LockPostID :exec
SELECT TRUE FROM pg_advisory_xact_lock(sqlc.arg(id));

-- name: InsertPost :exec
INSERT INTO posts (
    id,
    author_id,
    body,
    body_spans,
    visibility,
    in_reply_to,
    is_partial,
    published_at,
    origin_url
)
SELECT
    sqlc.arg(id)::bigint,
    sqlc.arg(author_id)::bigint,
    sqlc.arg(body)::text,
    sqlc.arg(body_spans)::text,
    sqlc.arg(visibility)::text,
    sqlc.narg(in_reply_to)::bigint,
    sqlc.arg(is_partial)::boolean,
    sqlc.arg(published_at)::timestamptz,
    sqlc.narg(origin_url)::text
WHERE NOT EXISTS (
    SELECT 1 FROM deleted_posts
    WHERE deleted_posts.post_id = sqlc.arg(id) AND deleted_posts.author_id = sqlc.arg(author_id)
)
ON CONFLICT (id) DO NOTHING;

-- name: InsertMentions :exec
INSERT INTO post_mentions (post_id, account_id)
SELECT sqlc.arg(post_id)::bigint, mentioned.id
FROM unnest(sqlc.arg(account_ids)::bigint[]) AS mentioned (id)
ON CONFLICT DO NOTHING;

-- name: InsertAttachment :exec
INSERT INTO post_attachments (post_id, position, media_key, url, kind, description)
VALUES (
    sqlc.arg(post_id),
    sqlc.arg(position),
    sqlc.narg(media_key),
    sqlc.narg(url),
    sqlc.narg(kind),
    sqlc.arg(description)
);

-- name: DeletePost :exec
DELETE FROM posts WHERE id = sqlc.arg(id);

-- name: FindPostAuthor :one
SELECT author_id FROM posts WHERE id = sqlc.arg(id);

-- name: RememberDeletedPost :exec
INSERT INTO deleted_posts (post_id, author_id)
VALUES (sqlc.arg(post_id), sqlc.arg(author_id))
ON CONFLICT DO NOTHING;

-- name: InvolvedAccountIDs :many
SELECT post_mentions.account_id FROM post_mentions WHERE post_mentions.post_id = sqlc.arg(post_id)
UNION
SELECT reply.author_id FROM posts AS reply WHERE reply.in_reply_to = sqlc.arg(post_id)
UNION
SELECT reactions.account_id FROM reactions WHERE reactions.post_id = sqlc.arg(post_id)
UNION
SELECT boosts.account_id FROM boosts WHERE boosts.post_id = sqlc.arg(post_id);

-- name: IsRelevant :one
SELECT (
    EXISTS (
        SELECT 1 FROM follows
        INNER JOIN accounts AS follower ON follower.id = follows.follower_id
        WHERE follows.followee_id = sqlc.arg(author_id)
            AND follows.state = 'accepted'
            AND follower.host IS NULL
    )
    OR EXISTS (SELECT 1 FROM posts AS parent WHERE parent.id = sqlc.narg(in_reply_to))
    OR EXISTS (SELECT 1 FROM posts AS reply WHERE reply.in_reply_to = sqlc.arg(id))
    OR EXISTS (
        SELECT 1 FROM accounts AS mentioned
        WHERE mentioned.id = ANY(sqlc.arg(mentions)::bigint[]) AND mentioned.host IS NULL
    )
)::boolean AS is_relevant;

-- name: FindPosts :many
SELECT
    post.id,
    post.author_id,
    post.body,
    post.body_spans,
    post.visibility,
    post.in_reply_to,
    post.is_partial,
    post.published_at,
    post.origin_url,
    ARRAY(
        SELECT post_mentions.account_id FROM post_mentions
        WHERE post_mentions.post_id = post.id
        ORDER BY post_mentions.account_id
    )::bigint[] AS mentions,
    EXISTS (
        SELECT 1 FROM follows
        WHERE follows.follower_id = sqlc.narg(viewer_id)::bigint
            AND follows.followee_id = post.author_id
            AND follows.state = 'accepted'
    ) AS viewer_follows_author,
    (
        EXISTS (
            SELECT 1 FROM account_restrictions AS restriction
            WHERE restriction.account_id = post.author_id
                AND restriction.target_id = sqlc.narg(viewer_id)::bigint
                AND restriction.kind = 'block'
        )
        OR EXISTS (
            SELECT 1 FROM host_restrictions AS restriction
            INNER JOIN accounts AS viewer
                ON strpos('.' || viewer.host || ':', '.' || restriction.host || ':') > 0
            WHERE restriction.account_id = post.author_id
                AND viewer.id = sqlc.narg(viewer_id)::bigint
                AND restriction.kind = 'block'
        )
    )::boolean AS author_blocks_viewer,
    (
        EXISTS (
            SELECT 1 FROM account_restrictions AS restriction
            WHERE restriction.account_id = sqlc.narg(viewer_id)::bigint
                AND restriction.target_id = post.author_id
        )
        OR EXISTS (
            SELECT 1 FROM host_restrictions AS restriction
            WHERE restriction.account_id = sqlc.narg(viewer_id)::bigint
                AND strpos('.' || author.host || ':', '.' || restriction.host || ':') > 0
        )
    )::boolean AS viewer_hides_author,
    (SELECT count(*) FROM boosts WHERE boosts.post_id = post.id) AS boosts,
    EXISTS (
        SELECT 1 FROM boosts
        WHERE boosts.post_id = post.id AND boosts.account_id = sqlc.narg(viewer_id)::bigint
    ) AS boosted_by_viewer
FROM posts AS post
INNER JOIN accounts AS author ON author.id = post.author_id
WHERE post.id = ANY(sqlc.arg(ids)::bigint[])
    AND NOT author.suspended
    AND NOT author.deleted
    AND NOT EXISTS (
        SELECT 1 FROM blocked_hosts AS blocked
        WHERE strpos('.' || author.host || ':', '.' || blocked.host || ':') > 0
    );

-- name: FindAttachments :many
SELECT
    attachment.post_id,
    attachment.media_key,
    media.format AS media_format,
    attachment.url,
    attachment.kind,
    attachment.description
FROM post_attachments AS attachment
LEFT JOIN media ON media.key = attachment.media_key
WHERE attachment.post_id = ANY(sqlc.arg(post_ids)::bigint[])
ORDER BY attachment.post_id, attachment.position;

-- name: CountReactions :many
SELECT
    reactions.post_id,
    reactions.emoji,
    count(*) AS count,
    coalesce(bool_or(reactions.account_id = sqlc.narg(viewer_id)::bigint), FALSE)::boolean
        AS by_viewer
FROM reactions
WHERE reactions.post_id = ANY(sqlc.arg(post_ids)::bigint[])
GROUP BY reactions.post_id, reactions.emoji
ORDER BY reactions.post_id, min(reactions.id);

-- name: AncestorIDs :many
WITH RECURSIVE ancestors AS (
    SELECT post.id, post.in_reply_to FROM posts AS post WHERE post.id = sqlc.arg(id)
    UNION
    SELECT parent.id, parent.in_reply_to FROM posts AS parent
    INNER JOIN ancestors ON parent.id = ancestors.in_reply_to
)

SELECT ancestors.id FROM ancestors LIMIT sqlc.arg(max_posts)::bigint;

-- name: DescendantIDs :many
WITH RECURSIVE descendants AS (
    SELECT post.id FROM posts AS post WHERE post.id = sqlc.arg(id)
    UNION
    SELECT reply.id FROM posts AS reply
    INNER JOIN descendants ON reply.in_reply_to = descendants.id
)

SELECT descendants.id FROM descendants LIMIT sqlc.arg(max_posts)::bigint;

-- Returns the home timeline of viewer_id when account_id is NULL.
-- name: TimelineEntries :many
WITH candidates AS (
    SELECT sqlc.narg(account_id)::bigint AS id
    UNION ALL
    SELECT sqlc.narg(viewer_id)::bigint WHERE sqlc.narg(account_id)::bigint IS NULL
    UNION ALL
    SELECT follows.followee_id FROM follows
    WHERE sqlc.narg(account_id)::bigint IS NULL
        AND follows.follower_id = sqlc.narg(viewer_id)::bigint
        AND follows.state = 'accepted'
),

hidden_accounts AS (
    SELECT restriction.target_id AS id FROM account_restrictions AS restriction
    WHERE sqlc.narg(account_id)::bigint IS NULL
        AND restriction.account_id = sqlc.narg(viewer_id)::bigint
),

hidden_hosts AS (
    SELECT blocked_hosts.host FROM blocked_hosts
    UNION
    SELECT restriction.host FROM host_restrictions AS restriction
    WHERE sqlc.narg(account_id)::bigint IS NULL
        AND restriction.account_id = sqlc.narg(viewer_id)::bigint
),

sources AS MATERIALIZED (
    SELECT
        account.id,
        (
            EXISTS (
                SELECT 1 FROM account_restrictions AS restriction
                WHERE restriction.account_id = account.id
                    AND restriction.target_id = sqlc.narg(viewer_id)::bigint
                    AND restriction.kind = 'block'
            )
            OR EXISTS (
                SELECT 1 FROM host_restrictions AS restriction
                INNER JOIN accounts AS viewer
                    ON strpos('.' || viewer.host || ':', '.' || restriction.host || ':') > 0
                WHERE restriction.account_id = account.id
                    AND viewer.id = sqlc.narg(viewer_id)::bigint
                    AND restriction.kind = 'block'
            )
        ) AS blocks_viewer,
        (
            account.id = sqlc.narg(viewer_id)::bigint
            OR EXISTS (
                SELECT 1 FROM follows
                WHERE follows.follower_id = sqlc.narg(viewer_id)::bigint
                    AND follows.followee_id = account.id
                    AND follows.state = 'accepted'
            )
        ) AS is_followed
    FROM candidates
    INNER JOIN accounts AS account ON account.id = candidates.id
    WHERE NOT account.suspended
        AND NOT account.deleted
        AND NOT EXISTS (SELECT 1 FROM hidden_accounts WHERE hidden_accounts.id = account.id)
        AND NOT EXISTS (
            SELECT 1 FROM hidden_hosts
            WHERE strpos('.' || account.host || ':', '.' || hidden_hosts.host || ':') > 0
        )
),

-- The newest post of every source of a home timeline is visible, so a full page cannot reach below
-- the max_entries-th newest of them. A viewer with many follows then reads a few rows per source.
oldest AS (
    SELECT CASE WHEN count(*) = sqlc.arg(max_entries)::bigint THEN min(newest.position) ELSE 0 END
        AS position
    FROM (
        SELECT latest.position FROM sources
        CROSS JOIN LATERAL (
            SELECT max(posts.id) AS position FROM posts
            WHERE posts.author_id = sources.id AND posts.id < sqlc.arg(before)::bigint
        ) AS latest
        WHERE sqlc.narg(account_id)::bigint IS NULL
            AND NOT sources.blocks_viewer
            AND latest.position IS NOT NULL
        ORDER BY latest.position DESC
        LIMIT sqlc.arg(max_entries)::bigint
    ) AS newest
)

SELECT
    entry.position::bigint AS position,
    entry.post_id::bigint AS post_id,
    sources.id AS source_id,
    entry.is_boost::boolean AS is_boost
FROM sources
CROSS JOIN LATERAL (
    (
        SELECT posts.id AS position, posts.id AS post_id, FALSE AS is_boost FROM posts
        WHERE posts.author_id = sources.id
            AND posts.id < sqlc.arg(before)::bigint
            AND posts.id >= (SELECT oldest.position FROM oldest)
            AND NOT sources.blocks_viewer
            AND (
                posts.visibility <> 'followers'
                OR sources.is_followed
                OR EXISTS (
                    SELECT 1 FROM post_mentions
                    WHERE post_mentions.post_id = posts.id
                        AND post_mentions.account_id = sqlc.narg(viewer_id)::bigint
                )
            )
        ORDER BY posts.id DESC
        LIMIT sqlc.arg(max_entries)::bigint
    )
    UNION ALL
    (
        SELECT boosts.id AS position, boosts.post_id, TRUE AS is_boost FROM boosts
        INNER JOIN posts AS post ON post.id = boosts.post_id
        INNER JOIN accounts AS author ON author.id = post.author_id
        WHERE boosts.account_id = sources.id
            AND (
                sqlc.narg(account_id)::bigint IS NOT NULL
                OR sources.id <> sqlc.narg(viewer_id)::bigint
            )
            AND boosts.id < sqlc.arg(before)::bigint
            AND boosts.id >= (SELECT oldest.position FROM oldest)
            AND NOT author.suspended
            AND NOT author.deleted
            AND NOT EXISTS (SELECT 1 FROM hidden_accounts WHERE hidden_accounts.id = author.id)
            AND NOT EXISTS (
                SELECT 1 FROM hidden_hosts
                WHERE strpos('.' || author.host || ':', '.' || hidden_hosts.host || ':') > 0
            )
            AND NOT EXISTS (
                SELECT 1 FROM account_restrictions AS restriction
                WHERE restriction.account_id = author.id
                    AND restriction.target_id = sqlc.narg(viewer_id)::bigint
                    AND restriction.kind = 'block'
            )
            AND NOT EXISTS (
                SELECT 1 FROM host_restrictions AS restriction
                INNER JOIN accounts AS viewer
                    ON strpos('.' || viewer.host || ':', '.' || restriction.host || ':') > 0
                WHERE restriction.account_id = author.id
                    AND viewer.id = sqlc.narg(viewer_id)::bigint
                    AND restriction.kind = 'block'
            )
            AND (
                post.visibility <> 'followers'
                OR author.id = sqlc.narg(viewer_id)::bigint
                OR EXISTS (
                    SELECT 1 FROM follows
                    WHERE follows.follower_id = sqlc.narg(viewer_id)::bigint
                        AND follows.followee_id = author.id
                        AND follows.state = 'accepted'
                )
                OR EXISTS (
                    SELECT 1 FROM post_mentions
                    WHERE post_mentions.post_id = post.id
                        AND post_mentions.account_id = sqlc.narg(viewer_id)::bigint
                )
            )
        ORDER BY boosts.id DESC
        LIMIT sqlc.arg(max_entries)::bigint
    )
) AS entry
ORDER BY entry.position DESC
LIMIT sqlc.arg(max_entries)::bigint;

-- name: FindReaction :one
SELECT * FROM reactions
WHERE post_id = sqlc.arg(post_id)
    AND account_id = sqlc.arg(account_id)
    AND emoji = sqlc.arg(emoji);

-- name: InsertReaction :exec
INSERT INTO reactions (id, account_id, post_id, emoji)
SELECT sqlc.arg(id)::bigint, sqlc.arg(account_id)::bigint, posts.id, sqlc.arg(emoji)::text
FROM posts
WHERE posts.id = sqlc.arg(post_id)
FOR KEY SHARE
ON CONFLICT (post_id, account_id, emoji) DO NOTHING;

-- name: DeleteReaction :one
DELETE FROM reactions WHERE id = sqlc.arg(id) RETURNING *;

-- name: FindBoost :one
SELECT * FROM boosts
WHERE post_id = sqlc.arg(post_id) AND account_id = sqlc.arg(account_id);

-- name: InsertBoost :exec
INSERT INTO boosts (id, account_id, post_id)
SELECT sqlc.arg(id)::bigint, sqlc.arg(account_id)::bigint, posts.id
FROM posts
WHERE posts.id = sqlc.arg(post_id)
FOR KEY SHARE
ON CONFLICT (post_id, account_id) DO NOTHING;

-- name: DeleteBoost :one
DELETE FROM boosts WHERE id = sqlc.arg(id) RETURNING *;

-- name: InsertNotification :exec
INSERT INTO notifications (recipient_id, id, actor_id, kind, post_id, emoji)
SELECT
    accounts.id,
    sqlc.arg(id)::bigint,
    sqlc.arg(actor_id)::bigint,
    sqlc.arg(kind)::text,
    sqlc.narg(post_id)::bigint,
    sqlc.narg(emoji)::text
FROM accounts
WHERE accounts.id = sqlc.arg(recipient_id)
    AND accounts.id <> sqlc.arg(actor_id)
    AND accounts.host IS NULL
    AND NOT accounts.deleted
FOR SHARE;

-- name: DeletePostNotifications :exec
DELETE FROM notifications
WHERE post_id = sqlc.arg(post_id)
    AND actor_id = sqlc.arg(actor_id)
    AND kind = sqlc.arg(kind)
    AND emoji IS NOT DISTINCT FROM sqlc.narg(emoji);

-- name: ListNotifications :many
SELECT notification.* FROM notifications AS notification
INNER JOIN accounts AS actor ON actor.id = notification.actor_id
LEFT JOIN posts AS post ON post.id = notification.post_id
LEFT JOIN accounts AS author ON author.id = post.author_id
WHERE notification.recipient_id = sqlc.arg(recipient_id)
    AND notification.id < sqlc.arg(before)
    AND NOT actor.suspended
    AND NOT actor.deleted
    AND NOT EXISTS (
        SELECT 1 FROM account_restrictions AS restriction
        WHERE restriction.account_id = sqlc.arg(recipient_id)
            AND restriction.target_id = actor.id
    )
    AND NOT EXISTS (
        SELECT 1 FROM host_restrictions AS restriction
        WHERE restriction.account_id = sqlc.arg(recipient_id)
            AND strpos('.' || actor.host || ':', '.' || restriction.host || ':') > 0
    )
    AND NOT EXISTS (
        SELECT 1 FROM blocked_hosts AS blocked
        WHERE strpos('.' || actor.host || ':', '.' || blocked.host || ':') > 0
            OR strpos('.' || author.host || ':', '.' || blocked.host || ':') > 0
    )
    AND (
        post.id IS NULL
        OR (
            NOT author.suspended
            AND NOT author.deleted
            AND NOT EXISTS (
                SELECT 1 FROM account_restrictions AS restriction
                WHERE restriction.account_id = author.id
                    AND restriction.target_id = sqlc.arg(recipient_id)
                    AND restriction.kind = 'block'
            )
            AND (
                post.visibility <> 'followers'
                OR author.id = sqlc.arg(recipient_id)
                OR EXISTS (
                    SELECT 1 FROM follows
                    WHERE follows.follower_id = sqlc.arg(recipient_id)
                        AND follows.followee_id = author.id
                        AND follows.state = 'accepted'
                )
                OR EXISTS (
                    SELECT 1 FROM post_mentions
                    WHERE post_mentions.post_id = post.id
                        AND post_mentions.account_id = sqlc.arg(recipient_id)
                )
            )
        )
    )
ORDER BY notification.id DESC
LIMIT sqlc.arg(max_notifications)::bigint;

-- name: InsertAccountRestriction :exec
INSERT INTO account_restrictions (account_id, target_id, kind)
VALUES (sqlc.arg(account_id), sqlc.arg(target_id), sqlc.arg(kind))
ON CONFLICT DO NOTHING;

-- name: InsertHostRestriction :exec
INSERT INTO host_restrictions (account_id, host, kind)
VALUES (sqlc.arg(account_id), sqlc.arg(host), sqlc.arg(kind))
ON CONFLICT DO NOTHING;

-- name: DeleteAccountRestriction :exec
DELETE FROM account_restrictions
WHERE account_id = sqlc.arg(account_id)
    AND target_id = sqlc.arg(target_id)
    AND kind = sqlc.arg(kind);

-- name: DeleteHostRestriction :exec
DELETE FROM host_restrictions
WHERE account_id = sqlc.arg(account_id) AND host = sqlc.arg(host) AND kind = sqlc.arg(kind);

-- name: ListAccountRestrictions :many
SELECT * FROM account_restrictions
WHERE account_id = sqlc.arg(account_id)
ORDER BY target_id, kind;

-- name: ListHostRestrictions :many
SELECT * FROM host_restrictions WHERE account_id = sqlc.arg(account_id) ORDER BY host, kind;

-- name: FindRestrictionsBetween :one
SELECT
    coalesce(bool_or(found.kind = 'mute'), FALSE)::boolean AS mutes,
    coalesce(bool_or(found.kind = 'block'), FALSE)::boolean AS blocks
FROM (
    SELECT on_account.kind FROM account_restrictions AS on_account
    WHERE on_account.account_id = sqlc.arg(account_id)
        AND on_account.target_id = sqlc.arg(target_id)
    UNION ALL
    SELECT on_host.kind FROM host_restrictions AS on_host
    INNER JOIN accounts AS target
        ON strpos('.' || target.host || ':', '.' || on_host.host || ':') > 0
    WHERE on_host.account_id = sqlc.arg(account_id) AND target.id = sqlc.arg(target_id)
) AS found;

-- name: InsertMedia :exec
INSERT INTO media (key, owner_id, format, size, uploaded_at)
VALUES (
    sqlc.arg(key),
    sqlc.arg(owner_id),
    sqlc.arg(format),
    sqlc.arg(size),
    sqlc.arg(uploaded_at)
);

-- name: FindMedia :one
SELECT * FROM media
WHERE media.key = sqlc.arg(key)
    AND (
        media.owner_id = sqlc.narg(viewer_id)::bigint
        OR EXISTS (SELECT 1 FROM post_attachments WHERE post_attachments.media_key = media.key)
        OR EXISTS (
            SELECT 1 FROM accounts
            WHERE accounts.id = media.owner_id AND accounts.avatar_key = media.key
        )
    );

-- name: UnusedMediaKeys :many
SELECT media.key FROM media
WHERE media.uploaded_at < sqlc.arg(uploaded_before)
    AND media.key NOT IN (
        SELECT post_attachments.media_key FROM post_attachments
        WHERE post_attachments.media_key IS NOT NULL
        UNION ALL
        SELECT accounts.avatar_key FROM accounts
        WHERE accounts.avatar_key IS NOT NULL
    );

-- name: DeleteMedia :exec
DELETE FROM media WHERE key = sqlc.arg(key);

-- name: FindSettings :one
SELECT * FROM settings;

-- name: SaveSettings :exec
INSERT INTO settings (id, max_upload_bytes)
VALUES (1, sqlc.arg(max_upload_bytes))
ON CONFLICT (id) DO UPDATE SET max_upload_bytes = excluded.max_upload_bytes;

-- name: InsertBlockedHost :exec
INSERT INTO blocked_hosts (host) VALUES (sqlc.arg(host)) ON CONFLICT DO NOTHING;

-- name: DeleteBlockedHost :exec
DELETE FROM blocked_hosts WHERE host = sqlc.arg(host);

-- name: ListBlockedHosts :many
SELECT host FROM blocked_hosts ORDER BY host;

-- name: FindSigningKey :one
SELECT private_key FROM signing_keys WHERE account_id IS NOT DISTINCT FROM sqlc.narg(account_id);

-- name: InsertSigningKey :exec
INSERT INTO signing_keys (account_id, private_key)
VALUES (sqlc.narg(account_id), sqlc.arg(private_key))
ON CONFLICT (account_id) DO NOTHING;

-- name: LockActorURI :exec
SELECT TRUE FROM pg_advisory_xact_lock(hashtextextended(sqlc.arg(uri), 0));

-- name: UpdateAccount :exec
UPDATE accounts SET
    username = sqlc.arg(username),
    host = sqlc.narg(host),
    display_name = sqlc.arg(display_name),
    bio = sqlc.arg(bio),
    bio_spans = sqlc.arg(bio_spans),
    avatar_key = sqlc.narg(avatar_key),
    avatar_url = sqlc.narg(avatar_url),
    approves_followers = sqlc.arg(approves_followers),
    origin_url = sqlc.narg(origin_url)
WHERE id = sqlc.arg(id) AND NOT deleted;

-- name: UpsertRemoteActor :exec
INSERT INTO remote_actors
    (account_id, uri, inbox, shared_inbox, followers, key_id, public_key, fetched_at)
VALUES (
    sqlc.arg(account_id),
    sqlc.arg(uri),
    sqlc.arg(inbox),
    sqlc.narg(shared_inbox),
    sqlc.narg(followers),
    sqlc.arg(key_id),
    sqlc.arg(public_key),
    sqlc.arg(fetched_at)
)
ON CONFLICT (uri) DO UPDATE SET
    inbox = excluded.inbox,
    shared_inbox = excluded.shared_inbox,
    followers = excluded.followers,
    key_id = excluded.key_id,
    public_key = excluded.public_key,
    fetched_at = excluded.fetched_at;

-- name: FindRemoteActor :one
SELECT * FROM remote_actors WHERE account_id = sqlc.arg(account_id);

-- name: FindAccountIDByURI :one
SELECT account_id FROM remote_actors WHERE uri = sqlc.arg(uri);

-- name: FindAccountIDByKey :one
SELECT account_id FROM remote_actors
WHERE key_id = sqlc.arg(key_id)
ORDER BY fetched_at DESC
LIMIT 1;

-- name: ReservePostID :exec
INSERT INTO remote_post_uris (post_id, uri)
SELECT sqlc.arg(post_id)::bigint, sqlc.arg(uri)::text
WHERE NOT EXISTS (SELECT 1 FROM posts WHERE posts.id = sqlc.arg(post_id)::bigint)
ON CONFLICT DO NOTHING;

-- name: FindPostIDByURI :one
SELECT post_id FROM remote_post_uris WHERE uri = sqlc.arg(uri);

-- name: FindPostURI :one
SELECT uri FROM remote_post_uris WHERE post_id = sqlc.arg(post_id);

-- name: FollowerInboxes :many
SELECT DISTINCT coalesce(actor.shared_inbox, actor.inbox)::text AS inbox
FROM follows
INNER JOIN remote_actors AS actor ON actor.account_id = follows.follower_id
WHERE follows.followee_id = sqlc.arg(followee_id) AND follows.state = 'accepted';

-- name: RelatedInboxes :many
SELECT DISTINCT coalesce(actor.shared_inbox, actor.inbox)::text AS inbox
FROM remote_actors AS actor
WHERE actor.account_id IN (
    SELECT follows.follower_id FROM follows WHERE follows.followee_id = sqlc.arg(account_id)
    UNION ALL
    SELECT follows.followee_id FROM follows WHERE follows.follower_id = sqlc.arg(account_id)
    UNION ALL
    SELECT mentions.account_id FROM posts
    INNER JOIN post_mentions AS mentions ON mentions.post_id = posts.id
    WHERE posts.author_id = sqlc.arg(account_id)
    UNION ALL
    SELECT replies.author_id FROM posts
    INNER JOIN posts AS replies ON replies.in_reply_to = posts.id
    WHERE posts.author_id = sqlc.arg(account_id)
    UNION ALL
    SELECT reactions.account_id FROM posts
    INNER JOIN reactions ON reactions.post_id = posts.id
    WHERE posts.author_id = sqlc.arg(account_id)
    UNION ALL
    SELECT boosts.account_id FROM posts
    INNER JOIN boosts ON boosts.post_id = posts.id
    WHERE posts.author_id = sqlc.arg(account_id)
    UNION ALL
    SELECT posts.author_id FROM reactions
    INNER JOIN posts ON posts.id = reactions.post_id
    WHERE reactions.account_id = sqlc.arg(account_id)
    UNION ALL
    SELECT posts.author_id FROM boosts
    INNER JOIN posts ON posts.id = boosts.post_id
    WHERE boosts.account_id = sqlc.arg(account_id)
);

-- name: SaveFollowURI :exec
INSERT INTO follow_uris (follower_id, followee_id, uri)
VALUES (sqlc.arg(follower_id), sqlc.arg(followee_id), sqlc.arg(uri))
ON CONFLICT (follower_id, followee_id) DO UPDATE SET uri = excluded.uri;

-- name: FindFollowURI :one
SELECT uri FROM follow_uris
WHERE follower_id = sqlc.arg(follower_id) AND followee_id = sqlc.arg(followee_id);

-- name: ReviveActivity :exec
UPDATE received_activities SET cancelled_at = NULL
WHERE account_id = sqlc.arg(account_id) AND uri = sqlc.arg(uri) AND activity IS NOT NULL;

-- name: SaveActivity :one
INSERT INTO received_activities (account_id, uri, activity)
VALUES (sqlc.arg(account_id), sqlc.arg(uri), sqlc.arg(activity)::text)
ON CONFLICT (account_id, uri) DO UPDATE SET
    activity = coalesce(received_activities.activity, excluded.activity)
RETURNING cancelled_at;

-- name: IsActivityCancelled :one
SELECT (cancelled_at IS NOT NULL)::boolean AS is_cancelled FROM received_activities
WHERE account_id = sqlc.arg(account_id) AND uri = sqlc.arg(uri);

-- name: CancelActivity :one
INSERT INTO received_activities (account_id, uri, cancelled_at)
VALUES (sqlc.arg(account_id), sqlc.arg(uri), sqlc.arg(now)::timestamptz)
ON CONFLICT (account_id, uri) DO UPDATE SET
    cancelled_at = coalesce(received_activities.cancelled_at, excluded.cancelled_at)
RETURNING activity;

-- name: IsActivityRepeated :one
SELECT EXISTS (
    SELECT 1 FROM received_activities
    WHERE account_id = sqlc.arg(account_id)
        AND activity = sqlc.arg(activity)::text
        AND cancelled_at IS NULL
) AS is_repeated;

-- name: DeleteCancelledActivities :exec
DELETE FROM received_activities WHERE cancelled_at < sqlc.arg(cancelled_before)::timestamptz;
