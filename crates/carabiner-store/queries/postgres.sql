-- name: InsertAccount :exec
INSERT INTO accounts
    (id, username, host, display_name, bio, bio_spans, approves_followers, origin_url)
VALUES (
    sqlc.arg(id),
    sqlc.arg(username),
    sqlc.narg(host),
    sqlc.arg(display_name),
    sqlc.arg(bio),
    sqlc.arg(bio_spans),
    sqlc.arg(approves_followers),
    sqlc.narg(origin_url)
)
ON CONFLICT (lower(username)) WHERE host IS NULL DO NOTHING;

-- name: InsertUser :exec
INSERT INTO users (account_id, role, password_hash)
VALUES (sqlc.arg(account_id), sqlc.arg(role), sqlc.arg(password_hash));

-- name: SetRole :exec
UPDATE users SET role = sqlc.arg(role) WHERE account_id = sqlc.arg(account_id);

-- name: SetPasswordHash :exec
UPDATE users SET password_hash = sqlc.arg(password_hash) WHERE account_id = sqlc.arg(account_id);

-- name: FindAccounts :many
SELECT * FROM accounts WHERE id = ANY(sqlc.arg(ids)::bigint[]);

-- name: FindAccountIDByHandle :one
SELECT id FROM accounts
WHERE lower(username) = lower(sqlc.arg(username)) AND host IS NOT DISTINCT FROM sqlc.narg(host)
ORDER BY id DESC
LIMIT 1;

-- name: FindFollow :one
SELECT * FROM follows
WHERE follower_id = sqlc.arg(follower_id) AND followee_id = sqlc.arg(followee_id);

-- name: FindFollowByID :one
SELECT * FROM follows WHERE id = sqlc.arg(id);

-- name: InsertFollow :exec
INSERT INTO follows (id, follower_id, followee_id, state)
VALUES (sqlc.arg(id), sqlc.arg(follower_id), sqlc.arg(followee_id), sqlc.arg(state))
ON CONFLICT (follower_id, followee_id) DO NOTHING;

-- name: AcceptFollow :exec
UPDATE follows SET state = 'accepted' WHERE id = sqlc.arg(id);

-- name: DeleteFollow :exec
DELETE FROM follows WHERE id = sqlc.arg(id);

-- name: InsertPost :exec
INSERT INTO posts
    (id, author_id, body, body_spans, visibility, in_reply_to, published_at, origin_url)
VALUES (
    sqlc.arg(id),
    sqlc.arg(author_id),
    sqlc.arg(body),
    sqlc.arg(body_spans),
    sqlc.arg(visibility),
    sqlc.narg(in_reply_to),
    sqlc.arg(published_at),
    sqlc.narg(origin_url)
)
ON CONFLICT (id) DO NOTHING;

-- name: InsertMentions :exec
INSERT INTO post_mentions (post_id, account_id)
SELECT sqlc.arg(post_id)::bigint, mentioned.id
FROM unnest(sqlc.arg(account_ids)::bigint[]) AS mentioned (id)
ON CONFLICT DO NOTHING;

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
    ) AS viewer_follows_author
FROM posts AS post
WHERE post.id = ANY(sqlc.arg(ids)::bigint[])
ORDER BY post.id DESC;

-- name: ThreadPostIDs :many
WITH RECURSIVE ancestors AS (
    SELECT post.id, post.in_reply_to FROM posts AS post WHERE post.id = sqlc.arg(id)
    UNION
    SELECT parent.id, parent.in_reply_to FROM posts AS parent
    INNER JOIN ancestors ON parent.id = ancestors.in_reply_to
),

thread AS (
    SELECT ancestors.id FROM ancestors
    UNION
    SELECT reply.id FROM posts AS reply
    INNER JOIN thread ON reply.in_reply_to = thread.id
)

SELECT thread.id FROM thread;

-- name: HomeTimelinePostIDs :many
SELECT post.id FROM posts AS post
WHERE post.id < sqlc.arg(before)
    AND (
        post.author_id = sqlc.arg(viewer_id)
        OR post.author_id IN (
            SELECT follows.followee_id FROM follows
            WHERE follows.follower_id = sqlc.arg(viewer_id) AND follows.state = 'accepted'
        )
    )
ORDER BY post.id DESC
LIMIT sqlc.arg(max_posts)::bigint;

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
    approves_followers = sqlc.arg(approves_followers),
    origin_url = sqlc.narg(origin_url)
WHERE id = sqlc.arg(id);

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

-- name: SaveFollowURI :exec
INSERT INTO follow_uris (follower_id, followee_id, uri)
VALUES (sqlc.arg(follower_id), sqlc.arg(followee_id), sqlc.arg(uri))
ON CONFLICT (follower_id, followee_id) DO UPDATE SET uri = excluded.uri;

-- name: FindFollowURI :one
SELECT uri FROM follow_uris
WHERE follower_id = sqlc.arg(follower_id) AND followee_id = sqlc.arg(followee_id);
