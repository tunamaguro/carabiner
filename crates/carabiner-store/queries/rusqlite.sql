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
    shown_to_visitors,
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
    sqlc.arg(shown_to_visitors),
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
    account.shown_to_visitors,
    account.suspended,
    account.origin_url
FROM accounts AS account
LEFT JOIN media AS avatar ON avatar.key = account.avatar_key
WHERE account.id IN (
    SELECT ids.value FROM json_each(CAST(sqlc.arg(ids) AS TEXT)) AS ids
)
    AND NOT account.deleted;

-- name: FindAccountIDByHandle :one
SELECT id FROM accounts
WHERE lower(username) = lower(sqlc.arg(username))
    AND host IS sqlc.narg(host)
    AND NOT deleted
ORDER BY id DESC
LIMIT 1;

-- name: ListUsers :many
SELECT account_id, role FROM users;

-- name: CountForAccount :one
SELECT
    (
        SELECT count(*) FROM posts
        WHERE posts.author_id = sqlc.arg(id) AND posts.visibility <> 'direct'
    ) AS posts,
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
    approves_followers = sqlc.arg(approves_followers),
    shown_to_visitors = sqlc.arg(shown_to_visitors)
WHERE id = sqlc.arg(id) AND NOT deleted;

-- name: SetSuspended :exec
UPDATE accounts SET suspended = sqlc.arg(suspended) WHERE id = sqlc.arg(id);

-- name: MarkAccountDeleted :exec
UPDATE accounts SET deleted = TRUE WHERE id = sqlc.arg(id) AND NOT deleted;

-- name: UndeletedAccountIDs :many
SELECT id FROM accounts
WHERE id IN (
    SELECT ids.value FROM json_each(CAST(sqlc.arg(ids) AS TEXT)) AS ids
)
    AND NOT deleted
ORDER BY id;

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

-- name: PurgeBookmarks :exec
DELETE FROM bookmarks WHERE account_id = sqlc.arg(account_id);

-- name: PurgeMutedWords :exec
DELETE FROM muted_words WHERE account_id = sqlc.arg(account_id);

-- name: PurgeAccountRestrictions :exec
DELETE FROM account_restrictions
WHERE account_id = sqlc.arg(account_id) OR target_id = sqlc.arg(account_id);

-- name: PurgeHostRestrictions :exec
DELETE FROM host_restrictions WHERE account_id = sqlc.arg(account_id);

-- name: PurgeReceivedActivities :exec
DELETE FROM received_activities WHERE account_id = sqlc.arg(account_id);

-- name: InsertUser :exec
INSERT INTO users (account_id, role, password_hash, failed_logins)
VALUES (sqlc.arg(account_id), sqlc.arg(role), sqlc.arg(password_hash), 0);

-- name: FindUser :one
SELECT * FROM users WHERE account_id = sqlc.arg(account_id);

-- name: SetRole :exec
UPDATE users SET role = sqlc.arg(role) WHERE account_id = sqlc.arg(account_id);

-- name: SetPasswordHash :exec
UPDATE users SET password_hash = sqlc.arg(password_hash), failed_logins = 0
WHERE account_id = sqlc.arg(account_id);

-- name: CountFailedLogin :exec
UPDATE users SET failed_logins = failed_logins + 1, last_login_at = CAST(sqlc.arg(now) AS INTEGER)
WHERE account_id = sqlc.arg(account_id) AND failed_logins = sqlc.arg(failed_logins);

-- name: ClearFailedLogins :exec
UPDATE users SET failed_logins = 0 WHERE account_id = sqlc.arg(account_id);

-- name: MarkNotificationsRead :exec
UPDATE users SET read_notification_id = CAST(sqlc.arg(latest) AS INTEGER)
WHERE account_id = sqlc.arg(account_id)
    AND coalesce(read_notification_id, 0) < CAST(sqlc.arg(latest) AS INTEGER);

-- name: IsUsernameUsed :one
SELECT CAST((
    EXISTS (
        SELECT 1 FROM accounts
        WHERE lower(accounts.username) = lower(sqlc.arg(username)) AND accounts.host IS NULL
    )
    OR EXISTS (
        SELECT 1 FROM applications
        WHERE lower(applications.username) = lower(sqlc.arg(username)) AND applications.confirmed
    )
) AS INTEGER) AS is_used;

-- name: InsertApplication :exec
INSERT INTO applications (id, username, email, message, password_hash, token_hash, confirmed)
VALUES (
    sqlc.arg(id),
    sqlc.arg(username),
    sqlc.arg(email),
    sqlc.arg(message),
    sqlc.arg(password_hash),
    sqlc.arg(token_hash),
    FALSE
)
ON CONFLICT DO NOTHING;

-- name: FindApplicationByToken :one
SELECT id, username, email, message, password_hash FROM applications
WHERE token_hash = sqlc.arg(token_hash);

-- name: ConfirmApplication :exec
UPDATE applications SET confirmed = TRUE WHERE id = sqlc.arg(id);

-- name: ListApplications :many
SELECT id, username, email, message, password_hash FROM applications
WHERE confirmed
ORDER BY id;

-- name: DeleteApplication :exec
DELETE FROM applications WHERE id = sqlc.arg(id);

-- name: DeleteUnconfirmedApplications :exec
DELETE FROM applications WHERE id < sqlc.arg(before) AND NOT confirmed;

-- name: DeleteUser :exec
DELETE FROM users WHERE account_id = sqlc.arg(account_id);

-- name: InsertSession :exec
INSERT INTO sessions (token_hash, account_id, expires_at)
SELECT
    CAST(sqlc.arg(token_hash) AS BLOB),
    users.account_id,
    CAST(sqlc.arg(expires_at) AS INTEGER)
FROM accounts
INNER JOIN users ON users.account_id = accounts.id
WHERE accounts.id = sqlc.arg(account_id)
    AND NOT accounts.suspended
    AND users.password_hash = sqlc.arg(password_hash);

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
    CAST(sqlc.arg(token_hash) AS BLOB),
    accounts.id,
    CAST(sqlc.arg(expires_at) AS INTEGER)
FROM accounts
WHERE accounts.id = sqlc.arg(invited_by) AND NOT accounts.suspended AND NOT accounts.deleted;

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
    AND instr('.' || followee.host || ':', '.' || CAST(sqlc.arg(host) AS TEXT) || ':') > 0
)
OR (
    follows.followee_id = sqlc.arg(account_id)
    AND instr('.' || follower.host || ':', '.' || CAST(sqlc.arg(host) AS TEXT) || ':') > 0
);

-- name: FollowIDsOfHost :many
SELECT follows.id FROM follows
INNER JOIN accounts AS follower ON follower.id = follows.follower_id
INNER JOIN accounts AS followee ON followee.id = follows.followee_id
WHERE instr('.' || follower.host || ':', '.' || CAST(sqlc.arg(host) AS TEXT) || ':') > 0
    OR instr('.' || followee.host || ':', '.' || CAST(sqlc.arg(host) AS TEXT) || ':') > 0;

-- name: HasLocalFollowers :one
SELECT CAST(EXISTS (
    SELECT 1 FROM follows
    INNER JOIN accounts AS follower ON follower.id = follows.follower_id
    WHERE follows.followee_id = sqlc.arg(followee_id)
        AND follows.state = 'accepted'
        AND follower.host IS NULL
) AS INTEGER) AS has_local_followers;

-- name: InsertFollow :exec
INSERT INTO follows (id, follower_id, followee_id, state)
VALUES (sqlc.arg(id), sqlc.arg(follower_id), sqlc.arg(followee_id), sqlc.arg(state))
ON CONFLICT (follower_id, followee_id) DO NOTHING;

-- name: AcceptFollow :exec
UPDATE follows SET state = 'accepted' WHERE id = sqlc.arg(id) AND state = 'pending';

-- name: ListFollowRequests :many
SELECT follows.id, follows.follower_id AS account_id FROM follows
INNER JOIN accounts AS account ON account.id = follows.follower_id
WHERE follows.followee_id = sqlc.arg(account_id)
    AND follows.state = 'pending'
    AND NOT account.suspended
    AND NOT account.deleted
    AND NOT EXISTS (
        SELECT 1 FROM blocked_hosts AS blocked
        WHERE instr('.' || account.host || ':', '.' || blocked.host || ':') > 0
    )
ORDER BY follows.id
LIMIT sqlc.arg(max_entries);

-- name: ListFollowers :many
SELECT follows.id, follows.follower_id AS account_id FROM follows
INNER JOIN accounts AS account ON account.id = follows.follower_id
WHERE follows.followee_id = sqlc.arg(account_id)
    AND follows.state = 'accepted'
    AND follows.id < sqlc.arg(before)
    AND NOT account.suspended
    AND NOT account.deleted
    AND NOT EXISTS (
        SELECT 1 FROM blocked_hosts AS blocked
        WHERE instr('.' || account.host || ':', '.' || blocked.host || ':') > 0
    )
ORDER BY follows.id DESC
LIMIT sqlc.arg(max_entries);

-- name: ListFollowing :many
SELECT follows.id, follows.followee_id AS account_id FROM follows
INNER JOIN accounts AS account ON account.id = follows.followee_id
WHERE follows.follower_id = sqlc.arg(account_id)
    AND follows.state = 'accepted'
    AND follows.id < sqlc.arg(before)
    AND NOT account.suspended
    AND NOT account.deleted
    AND NOT EXISTS (
        SELECT 1 FROM blocked_hosts AS blocked
        WHERE instr('.' || account.host || ':', '.' || blocked.host || ':') > 0
    )
ORDER BY follows.id DESC
LIMIT sqlc.arg(max_entries);

-- name: DeleteFollowNotifications :exec
DELETE FROM notifications
WHERE kind = 'followed' AND (recipient_id, actor_id) IN (
    SELECT follows.followee_id, follows.follower_id FROM follows
    WHERE follows.id IN (
        SELECT follow_ids.value FROM json_each(CAST(sqlc.arg(follow_ids) AS TEXT)) AS follow_ids
    )
);

-- name: DeleteFollows :exec
DELETE FROM follows WHERE id IN (
    SELECT ids.value FROM json_each(CAST(sqlc.arg(ids) AS TEXT)) AS ids
);

-- name: InsertPost :exec
INSERT INTO posts (
    id,
    author_id,
    warning,
    body,
    body_spans,
    visibility,
    in_reply_to,
    is_partial,
    published_at,
    edited_at,
    origin_url
)
SELECT
    CAST(sqlc.arg(id) AS INTEGER),
    CAST(sqlc.arg(author_id) AS INTEGER),
    CAST(sqlc.narg(warning) AS TEXT),
    CAST(sqlc.arg(body) AS TEXT),
    CAST(sqlc.arg(body_spans) AS TEXT),
    CAST(sqlc.arg(visibility) AS TEXT),
    CAST(sqlc.narg(in_reply_to) AS INTEGER),
    CAST(sqlc.arg(is_partial) AS INTEGER),
    CAST(sqlc.arg(published_at) AS INTEGER),
    CAST(sqlc.narg(edited_at) AS INTEGER),
    CAST(sqlc.narg(origin_url) AS TEXT)
WHERE NOT EXISTS (
    SELECT 1 FROM deleted_posts
    WHERE deleted_posts.post_id = sqlc.arg(id) AND deleted_posts.author_id = sqlc.arg(author_id)
)
ON CONFLICT (id) DO NOTHING;

-- name: InsertMention :exec
INSERT INTO post_mentions (post_id, account_id)
VALUES (sqlc.arg(post_id), sqlc.arg(account_id))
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

-- name: UpdatePost :exec
UPDATE posts SET
    warning = sqlc.narg(warning),
    body = sqlc.arg(body),
    body_spans = sqlc.arg(body_spans),
    is_partial = sqlc.arg(is_partial),
    edited_at = CAST(sqlc.arg(edited_at) AS INTEGER)
WHERE id = sqlc.arg(id) AND (edited_at IS NULL OR edited_at < CAST(sqlc.arg(edited_at) AS INTEGER));

-- name: DeleteMentions :exec
DELETE FROM post_mentions WHERE post_id = sqlc.arg(post_id);

-- name: DeleteAttachments :exec
DELETE FROM post_attachments WHERE post_id = sqlc.arg(post_id);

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
SELECT CAST((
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
        WHERE mentioned.id IN (
            SELECT mentions.value FROM json_each(CAST(sqlc.arg(mentions) AS TEXT)) AS mentions
        )
            AND mentioned.host IS NULL
    )
) AS INTEGER) AS is_relevant;

-- name: FindPosts :many
SELECT
    post.id,
    post.author_id,
    post.warning,
    post.body,
    post.body_spans,
    post.visibility,
    post.in_reply_to,
    post.is_partial,
    post.published_at,
    post.edited_at,
    post.origin_url,
    CAST((
        SELECT json_group_array(post_mentions.account_id) FROM post_mentions
        WHERE post_mentions.post_id = post.id
    ) AS TEXT) AS mentions,
    CAST(EXISTS (
        SELECT 1 FROM follows
        WHERE follows.follower_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
            AND follows.followee_id = post.author_id
            AND follows.state = 'accepted'
    ) AS INTEGER) AS viewer_follows_author,
    CAST((
        EXISTS (
            SELECT 1 FROM account_restrictions AS restriction
            WHERE restriction.account_id = post.author_id
                AND restriction.target_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
                AND restriction.kind = 'block'
        )
        OR EXISTS (
            SELECT 1 FROM host_restrictions AS restriction
            INNER JOIN accounts AS viewer
                ON instr('.' || viewer.host || ':', '.' || restriction.host || ':') > 0
            WHERE restriction.account_id = post.author_id
                AND viewer.id = CAST(sqlc.narg(viewer_id) AS INTEGER)
                AND restriction.kind = 'block'
        )
    ) AS INTEGER) AS author_blocks_viewer,
    CAST((
        EXISTS (
            SELECT 1 FROM account_restrictions AS restriction
            WHERE restriction.account_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
                AND restriction.target_id = post.author_id
        )
        OR EXISTS (
            SELECT 1 FROM host_restrictions AS restriction
            WHERE restriction.account_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
                AND instr('.' || author.host || ':', '.' || restriction.host || ':') > 0
        )
    ) AS INTEGER) AS viewer_hides_author,
    (SELECT count(*) FROM boosts WHERE boosts.post_id = post.id) AS boosts,
    CAST(EXISTS (
        SELECT 1 FROM boosts
        WHERE boosts.post_id = post.id AND boosts.account_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
    ) AS INTEGER) AS boosted_by_viewer,
    CAST(EXISTS (
        SELECT 1 FROM bookmarks
        WHERE bookmarks.post_id = post.id AND bookmarks.account_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
    ) AS INTEGER) AS bookmarked_by_viewer
FROM posts AS post
INNER JOIN accounts AS author ON author.id = post.author_id
WHERE post.id IN (
    SELECT ids.value FROM json_each(CAST(sqlc.arg(ids) AS TEXT)) AS ids
)
    AND NOT author.suspended
    AND NOT author.deleted
    AND NOT EXISTS (
        SELECT 1 FROM blocked_hosts AS blocked
        WHERE instr('.' || author.host || ':', '.' || blocked.host || ':') > 0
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
WHERE attachment.post_id IN (
    SELECT post_ids.value FROM json_each(CAST(sqlc.arg(post_ids) AS TEXT)) AS post_ids
)
ORDER BY attachment.post_id, attachment.position;

-- name: CountReactions :many
SELECT
    reactions.post_id,
    reactions.emoji,
    count(*) AS count,
    CAST(coalesce(max(reactions.account_id = CAST(sqlc.narg(viewer_id) AS INTEGER)), 0) AS INTEGER)
        AS by_viewer
FROM reactions
WHERE reactions.post_id IN (
    SELECT post_ids.value FROM json_each(CAST(sqlc.arg(post_ids) AS TEXT)) AS post_ids
)
GROUP BY reactions.post_id, reactions.emoji
ORDER BY reactions.post_id, min(reactions.id);

-- name: AncestorIDs :many
WITH RECURSIVE ancestors AS (
    SELECT post.id, post.in_reply_to FROM posts AS post WHERE post.id = sqlc.arg(id)
    UNION
    SELECT parent.id, parent.in_reply_to FROM posts AS parent
    INNER JOIN ancestors ON parent.id = ancestors.in_reply_to
)

SELECT ancestors.id FROM ancestors LIMIT sqlc.arg(max_posts);

-- name: DescendantIDs :many
WITH RECURSIVE descendants AS (
    SELECT post.id FROM posts AS post WHERE post.id = sqlc.arg(id)
    UNION
    SELECT reply.id FROM posts AS reply
    INNER JOIN descendants ON reply.in_reply_to = descendants.id
)

SELECT descendants.id FROM descendants LIMIT sqlc.arg(max_posts);

-- When account_id is NULL, returns the public posts of local accounts if is_local, or else the home
-- timeline of viewer_id.
-- name: TimelineEntries :many
WITH RECURSIVE candidates AS (
    SELECT CAST(sqlc.narg(account_id) AS INTEGER) AS id
    UNION ALL
    SELECT CAST(sqlc.narg(viewer_id) AS INTEGER) WHERE CAST(sqlc.narg(account_id) AS INTEGER) IS NULL AND NOT CAST(sqlc.arg(is_local) AS INTEGER)
    UNION ALL
    SELECT follows.followee_id FROM follows
    WHERE CAST(sqlc.narg(account_id) AS INTEGER) IS NULL
        AND NOT CAST(sqlc.arg(is_local) AS INTEGER)
        AND follows.follower_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
        AND follows.state = 'accepted'
    UNION ALL
    SELECT accounts.id FROM accounts WHERE CAST(sqlc.arg(is_local) AS INTEGER) AND accounts.host IS NULL
),

hidden_accounts AS (
    SELECT restriction.target_id AS id FROM account_restrictions AS restriction
    WHERE CAST(sqlc.narg(account_id) AS INTEGER) IS NULL
        AND restriction.account_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
),

hidden_hosts AS (
    SELECT blocked_hosts.host FROM blocked_hosts
    UNION
    SELECT restriction.host FROM host_restrictions AS restriction
    WHERE CAST(sqlc.narg(account_id) AS INTEGER) IS NULL
        AND restriction.account_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
),

sources AS (
    SELECT account.id FROM candidates
    INNER JOIN accounts AS account ON account.id = candidates.id
    WHERE NOT account.suspended
        AND NOT account.deleted
        AND NOT EXISTS (SELECT 1 FROM hidden_accounts WHERE hidden_accounts.id = account.id)
        AND NOT EXISTS (
            SELECT 1 FROM hidden_hosts
            WHERE instr('.' || account.host || ':', '.' || hidden_hosts.host || ':') > 0
        )
),

-- ORDER BY makes the recursion a merge that yields the newest position first and reads only as many
-- rows as LIMIT needs. Another ORDER BY at the end would read everything.
items AS (
    SELECT
        CASE kinds.is_boost
            WHEN 0 THEN (
                SELECT max(posts.id) FROM posts
                WHERE posts.author_id = sources.id
                    AND posts.id < CAST(sqlc.arg(before) AS INTEGER)
            )
            ELSE (
                SELECT max(boosts.id) FROM boosts
                WHERE boosts.account_id = sources.id
                    AND boosts.id < CAST(sqlc.arg(before) AS INTEGER)
            )
        END AS position,
        sources.id AS source_id,
        kinds.is_boost
    FROM sources
    CROSS JOIN (SELECT 0 AS is_boost UNION ALL SELECT 1 AS is_boost) AS kinds
    WHERE kinds.is_boost = 0
        OR CAST(sqlc.narg(account_id) AS INTEGER) IS NOT NULL
        OR (NOT CAST(sqlc.arg(is_local) AS INTEGER) AND sources.id <> CAST(sqlc.narg(viewer_id) AS INTEGER))
    UNION ALL
    SELECT
        CASE items.is_boost
            WHEN 0 THEN (
                SELECT max(posts.id) FROM posts
                WHERE posts.author_id = items.source_id AND posts.id < items.position
            )
            ELSE (
                SELECT max(boosts.id) FROM boosts
                WHERE boosts.account_id = items.source_id AND boosts.id < items.position
            )
        END AS position,
        items.source_id,
        items.is_boost
    FROM items
    WHERE items.position IS NOT NULL
    ORDER BY 1 DESC
)

SELECT
    CAST(items.position AS INTEGER) AS position,
    post.id AS post_id,
    CAST(items.source_id AS INTEGER) AS source_id,
    CAST(items.is_boost AS INTEGER) AS is_boost
FROM items
CROSS JOIN posts AS post
    ON post.id = CASE items.is_boost
        WHEN 0 THEN items.position
        ELSE (SELECT boosts.post_id FROM boosts WHERE boosts.id = items.position)
    END
CROSS JOIN accounts AS author ON author.id = post.author_id
WHERE NOT author.suspended
    AND NOT author.deleted
    AND NOT EXISTS (SELECT 1 FROM hidden_accounts WHERE hidden_accounts.id = author.id)
    AND NOT EXISTS (
        SELECT 1 FROM hidden_hosts
        WHERE instr('.' || author.host || ':', '.' || hidden_hosts.host || ':') > 0
    )
    AND NOT EXISTS (
        SELECT 1 FROM account_restrictions AS restriction
        WHERE restriction.account_id = author.id
            AND restriction.target_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
            AND restriction.kind = 'block'
    )
    AND NOT EXISTS (
        SELECT 1 FROM host_restrictions AS restriction
        INNER JOIN accounts AS viewer
            ON instr('.' || viewer.host || ':', '.' || restriction.host || ':') > 0
        WHERE restriction.account_id = author.id
            AND viewer.id = CAST(sqlc.narg(viewer_id) AS INTEGER)
            AND restriction.kind = 'block'
    )
    AND (
        post.visibility IN ('public', 'unlisted')
        OR author.id = CAST(sqlc.narg(viewer_id) AS INTEGER)
        OR (
            post.visibility = 'followers'
            AND EXISTS (
                SELECT 1 FROM follows
                WHERE follows.follower_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
                    AND follows.followee_id = author.id
                    AND follows.state = 'accepted'
            )
        )
        OR EXISTS (
            SELECT 1 FROM post_mentions
            WHERE post_mentions.post_id = post.id
                AND post_mentions.account_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
        )
    )
    AND (post.visibility = 'public' OR NOT CAST(sqlc.arg(is_local) AS INTEGER))
LIMIT sqlc.arg(max_entries);

-- name: InsertBookmark :exec
INSERT INTO bookmarks (id, account_id, post_id)
SELECT CAST(sqlc.arg(id) AS INTEGER), CAST(sqlc.arg(account_id) AS INTEGER), posts.id FROM posts
WHERE posts.id = sqlc.arg(post_id)
ON CONFLICT (post_id, account_id) DO NOTHING;

-- name: DeleteBookmark :exec
DELETE FROM bookmarks
WHERE post_id = sqlc.arg(post_id) AND account_id = sqlc.arg(account_id);

-- name: ListBookmarks :many
SELECT bookmarks.id, bookmarks.post_id FROM bookmarks
INNER JOIN posts AS post ON post.id = bookmarks.post_id
INNER JOIN accounts AS author ON author.id = post.author_id
WHERE bookmarks.account_id = sqlc.arg(account_id)
    AND bookmarks.id < sqlc.arg(before)
    AND NOT author.suspended
    AND NOT author.deleted
    AND NOT EXISTS (
        SELECT 1 FROM blocked_hosts AS blocked
        WHERE instr('.' || author.host || ':', '.' || blocked.host || ':') > 0
    )
    AND NOT EXISTS (
        SELECT 1 FROM account_restrictions AS restriction
        WHERE restriction.account_id = author.id
            AND restriction.target_id = sqlc.arg(account_id)
            AND restriction.kind = 'block'
    )
    AND (
        post.visibility IN ('public', 'unlisted')
        OR author.id = sqlc.arg(account_id)
        OR (
            post.visibility = 'followers'
            AND EXISTS (
                SELECT 1 FROM follows
                WHERE follows.follower_id = sqlc.arg(account_id)
                    AND follows.followee_id = author.id
                    AND follows.state = 'accepted'
            )
        )
        OR EXISTS (
            SELECT 1 FROM post_mentions
            WHERE post_mentions.post_id = post.id AND post_mentions.account_id = sqlc.arg(account_id)
        )
    )
ORDER BY bookmarks.id DESC
LIMIT sqlc.arg(max_entries);

-- name: FindReaction :one
SELECT * FROM reactions
WHERE post_id = sqlc.arg(post_id)
    AND account_id = sqlc.arg(account_id)
    AND emoji = sqlc.arg(emoji);

-- name: InsertReaction :exec
INSERT INTO reactions (id, account_id, post_id, emoji)
SELECT CAST(sqlc.arg(id) AS INTEGER), CAST(sqlc.arg(account_id) AS INTEGER), posts.id, CAST(sqlc.arg(emoji) AS TEXT)
FROM posts
WHERE posts.id = sqlc.arg(post_id)
ON CONFLICT (post_id, account_id, emoji) DO NOTHING;

-- name: DeleteReaction :one
DELETE FROM reactions WHERE id = sqlc.arg(id) RETURNING *;

-- name: FindBoost :one
SELECT * FROM boosts
WHERE post_id = sqlc.arg(post_id) AND account_id = sqlc.arg(account_id);

-- name: InsertBoost :exec
INSERT INTO boosts (id, account_id, post_id)
SELECT CAST(sqlc.arg(id) AS INTEGER), CAST(sqlc.arg(account_id) AS INTEGER), posts.id
FROM posts
WHERE posts.id = sqlc.arg(post_id)
ON CONFLICT (post_id, account_id) DO NOTHING;

-- name: DeleteBoost :one
DELETE FROM boosts WHERE id = sqlc.arg(id) RETURNING *;

-- name: InsertNotification :exec
INSERT INTO notifications (recipient_id, id, actor_id, kind, post_id, emoji)
SELECT
    accounts.id,
    CAST(sqlc.arg(id) AS INTEGER),
    CAST(sqlc.arg(actor_id) AS INTEGER),
    CAST(sqlc.arg(kind) AS TEXT),
    CAST(sqlc.narg(post_id) AS INTEGER),
    CAST(sqlc.narg(emoji) AS TEXT)
FROM accounts
WHERE accounts.id = sqlc.arg(recipient_id)
    AND accounts.id <> sqlc.arg(actor_id)
    AND accounts.host IS NULL
    AND NOT accounts.deleted;

-- name: DeletePostNotifications :exec
DELETE FROM notifications
WHERE post_id = sqlc.arg(post_id)
    AND actor_id = sqlc.arg(actor_id)
    AND kind = sqlc.arg(kind)
    AND emoji IS sqlc.narg(emoji);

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
            AND instr('.' || actor.host || ':', '.' || restriction.host || ':') > 0
    )
    AND NOT EXISTS (
        SELECT 1 FROM blocked_hosts AS blocked
        WHERE instr('.' || actor.host || ':', '.' || blocked.host || ':') > 0
            OR instr('.' || author.host || ':', '.' || blocked.host || ':') > 0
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
                post.visibility IN ('public', 'unlisted')
                OR author.id = sqlc.arg(recipient_id)
                OR (
                    post.visibility = 'followers'
                    AND EXISTS (
                        SELECT 1 FROM follows
                        WHERE follows.follower_id = sqlc.arg(recipient_id)
                            AND follows.followee_id = author.id
                            AND follows.state = 'accepted'
                    )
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
LIMIT sqlc.arg(max_notifications);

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

-- name: InsertMutedWord :exec
INSERT INTO muted_words (account_id, word) VALUES (sqlc.arg(account_id), sqlc.arg(word))
ON CONFLICT DO NOTHING;

-- name: DeleteMutedWord :exec
DELETE FROM muted_words WHERE account_id = sqlc.arg(account_id) AND word = sqlc.arg(word);

-- name: ListMutedWords :many
SELECT word FROM muted_words WHERE account_id = sqlc.arg(account_id) ORDER BY word;

-- name: FindRestrictionsBetween :one
SELECT
    CAST(coalesce(max(found.kind = 'mute'), 0) AS INTEGER) AS mutes,
    CAST(coalesce(max(found.kind = 'block'), 0) AS INTEGER) AS blocks
FROM (
    SELECT on_account.kind FROM account_restrictions AS on_account
    WHERE on_account.account_id = sqlc.arg(account_id)
        AND on_account.target_id = sqlc.arg(target_id)
    UNION ALL
    SELECT on_host.kind FROM host_restrictions AS on_host
    INNER JOIN accounts AS target
        ON instr('.' || target.host || ':', '.' || on_host.host || ':') > 0
    WHERE on_host.account_id = sqlc.arg(account_id) AND target.id = sqlc.arg(target_id)
) AS found;

-- name: InsertMedia :exec
INSERT INTO media (key, owner_id, format, size, uploaded_at)
SELECT
    CAST(sqlc.arg(key) AS TEXT),
    CAST(sqlc.arg(owner_id) AS INTEGER),
    CAST(sqlc.arg(format) AS TEXT),
    CAST(sqlc.arg(size) AS INTEGER),
    CAST(sqlc.arg(uploaded_at) AS INTEGER)
FROM (
    SELECT CAST(coalesce(sum(media.size), 0) AS INTEGER) AS total FROM media
    WHERE media.owner_id = CAST(sqlc.arg(owner_id) AS INTEGER)
) AS uploaded
WHERE CAST(sqlc.narg(max_total) AS INTEGER) IS NULL OR uploaded.total + CAST(sqlc.arg(size) AS INTEGER) <= CAST(sqlc.narg(max_total) AS INTEGER);

-- name: TotalMediaSize :one
SELECT CAST(coalesce(sum(media.size), 0) AS INTEGER) AS total FROM media WHERE media.owner_id = sqlc.arg(owner_id);

-- name: FindMedia :one
SELECT * FROM media
WHERE media.key = sqlc.arg(key)
    AND (
        media.owner_id = CAST(sqlc.narg(viewer_id) AS INTEGER)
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
INSERT INTO settings (
    id,
    max_upload_bytes,
    max_total_upload_bytes,
    registration,
    only_allowed_hosts,
    description,
    rules
)
VALUES (
    1,
    sqlc.arg(max_upload_bytes),
    sqlc.narg(max_total_upload_bytes),
    sqlc.arg(registration),
    sqlc.arg(only_allowed_hosts),
    sqlc.arg(description),
    sqlc.arg(rules)
)
ON CONFLICT (id) DO UPDATE SET
    max_upload_bytes = excluded.max_upload_bytes,
    max_total_upload_bytes = excluded.max_total_upload_bytes,
    registration = excluded.registration,
    only_allowed_hosts = excluded.only_allowed_hosts,
    description = excluded.description,
    rules = excluded.rules;

-- name: InsertAllowedHost :exec
INSERT INTO allowed_hosts (host) VALUES (sqlc.arg(host)) ON CONFLICT DO NOTHING;

-- name: DeleteAllowedHost :exec
DELETE FROM allowed_hosts WHERE host = sqlc.arg(host);

-- name: ListAllowedHosts :many
SELECT host FROM allowed_hosts ORDER BY host;

-- name: InsertBlockedHost :exec
INSERT INTO blocked_hosts (host) VALUES (sqlc.arg(host)) ON CONFLICT DO NOTHING;

-- name: DeleteBlockedHost :exec
DELETE FROM blocked_hosts WHERE host = sqlc.arg(host);

-- name: ListBlockedHosts :many
SELECT host FROM blocked_hosts ORDER BY host;

-- name: FindSigningKey :one
SELECT private_key FROM signing_keys WHERE account_id IS sqlc.narg(account_id);

-- name: InsertSigningKey :exec
INSERT INTO signing_keys (account_id, private_key)
VALUES (sqlc.narg(account_id), sqlc.arg(private_key))
ON CONFLICT DO NOTHING;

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
    shown_to_visitors = sqlc.arg(shown_to_visitors),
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
SELECT CAST(sqlc.arg(post_id) AS INTEGER), CAST(sqlc.arg(uri) AS TEXT)
WHERE NOT EXISTS (SELECT 1 FROM posts WHERE posts.id = CAST(sqlc.arg(post_id) AS INTEGER))
ON CONFLICT DO NOTHING;

-- name: FindPostIDByURI :one
SELECT post_id FROM remote_post_uris WHERE uri = sqlc.arg(uri);

-- name: FindPostURI :one
SELECT uri FROM remote_post_uris WHERE post_id = sqlc.arg(post_id);

-- name: FollowerInboxes :many
SELECT DISTINCT CAST(coalesce(actor.shared_inbox, actor.inbox) AS TEXT) AS inbox
FROM follows
INNER JOIN remote_actors AS actor ON actor.account_id = follows.follower_id
WHERE follows.followee_id = sqlc.arg(followee_id) AND follows.state = 'accepted';

-- name: RelatedInboxes :many
SELECT DISTINCT CAST(coalesce(actor.shared_inbox, actor.inbox) AS TEXT) AS inbox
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
VALUES (sqlc.arg(account_id), sqlc.arg(uri), CAST(sqlc.arg(activity) AS TEXT))
ON CONFLICT (account_id, uri) DO UPDATE SET
    activity = coalesce(received_activities.activity, excluded.activity)
RETURNING cancelled_at;

-- name: IsActivityCancelled :one
SELECT CAST(cancelled_at IS NOT NULL AS INTEGER) AS is_cancelled FROM received_activities
WHERE account_id = sqlc.arg(account_id) AND uri = sqlc.arg(uri);

-- name: CancelActivity :one
INSERT INTO received_activities (account_id, uri, cancelled_at)
VALUES (sqlc.arg(account_id), sqlc.arg(uri), CAST(sqlc.arg(now) AS INTEGER))
ON CONFLICT (account_id, uri) DO UPDATE SET
    cancelled_at = coalesce(received_activities.cancelled_at, excluded.cancelled_at)
RETURNING activity;

-- name: IsActivityRepeated :one
SELECT CAST(EXISTS (
    SELECT 1 FROM received_activities
    WHERE account_id = sqlc.arg(account_id)
        AND activity = CAST(sqlc.arg(activity) AS TEXT)
        AND cancelled_at IS NULL
) AS INTEGER) AS is_repeated;

-- name: DeleteCancelledActivities :exec
DELETE FROM received_activities WHERE cancelled_at < CAST(sqlc.arg(cancelled_before) AS INTEGER);
