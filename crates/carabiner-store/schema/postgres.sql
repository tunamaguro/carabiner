-- host が NULL なら、このインスタンスのアカウント
-- 削除したアカウントの行は、ユーザー名をあとの登録で使えないように残す
CREATE TABLE accounts (
    id BIGINT PRIMARY KEY,
    username TEXT NOT NULL,
    host TEXT,
    display_name TEXT NOT NULL,
    bio TEXT NOT NULL,
    bio_spans TEXT NOT NULL,
    avatar_key TEXT,
    avatar_url TEXT,
    approves_followers BOOLEAN NOT NULL,
    shown_to_visitors TEXT NOT NULL,
    suspended BOOLEAN NOT NULL,
    deleted BOOLEAN NOT NULL,
    origin_url TEXT,
    CONSTRAINT accounts_shown_to_visitors CHECK (shown_to_visitors IN ('public', 'unlisted', 'nothing')),
    CONSTRAINT accounts_avatar CHECK (avatar_key IS NULL OR avatar_url IS NULL)
);

CREATE INDEX accounts_username ON accounts (lower(username));

CREATE UNIQUE INDEX accounts_local_username ON accounts (lower(username)) WHERE host IS NULL;

CREATE TABLE users (
    account_id BIGINT PRIMARY KEY REFERENCES accounts (id),
    role TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    failed_logins INTEGER NOT NULL,
    last_login_at TIMESTAMPTZ,
    read_notification_id BIGINT,
    CONSTRAINT users_role CHECK (role IN ('member', 'moderator', 'admin'))
);

-- token_hash は、トークンの SHA-256
CREATE TABLE sessions (
    token_hash BYTEA PRIMARY KEY,
    account_id BIGINT NOT NULL REFERENCES users (account_id),
    expires_at TIMESTAMPTZ NOT NULL
);

-- 使用済みの招待は消す
CREATE TABLE invites (
    token_hash BYTEA PRIMARY KEY,
    invited_by BIGINT NOT NULL REFERENCES users (account_id),
    expires_at TIMESTAMPTZ NOT NULL
);

-- 答えた申請は消す
CREATE TABLE applications (
    id BIGINT PRIMARY KEY,
    username TEXT NOT NULL,
    email TEXT NOT NULL,
    message TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    token_hash BYTEA NOT NULL,
    confirmed BOOLEAN NOT NULL
);

CREATE UNIQUE INDEX applications_email ON applications (lower(email));

CREATE TABLE media (
    key TEXT PRIMARY KEY,
    owner_id BIGINT NOT NULL REFERENCES accounts (id),
    format TEXT NOT NULL,
    size BIGINT NOT NULL,
    uploaded_at TIMESTAMPTZ NOT NULL,
    CONSTRAINT media_format CHECK (
        format IN ('jpeg', 'png', 'gif', 'webp', 'mp4', 'webm', 'mp3', 'm4a', 'ogg')
    )
);

ALTER TABLE accounts ADD CONSTRAINT accounts_avatar_key FOREIGN KEY (avatar_key) REFERENCES media (key);

CREATE TABLE remote_actors (
    account_id BIGINT PRIMARY KEY REFERENCES accounts (id),
    uri TEXT NOT NULL,
    inbox TEXT NOT NULL,
    shared_inbox TEXT,
    followers TEXT,
    key_id TEXT NOT NULL,
    public_key BYTEA NOT NULL,
    fetched_at TIMESTAMPTZ NOT NULL,
    CONSTRAINT remote_actors_uri UNIQUE (uri)
);

CREATE INDEX remote_actors_key_id ON remote_actors (key_id);

-- account_id が NULL なら、このインスタンス自身の鍵
CREATE TABLE signing_keys (
    account_id BIGINT REFERENCES accounts (id),
    private_key BYTEA NOT NULL,
    CONSTRAINT signing_keys_account_id UNIQUE NULLS NOT DISTINCT (account_id)
);

CREATE TABLE follows (
    id BIGINT PRIMARY KEY,
    follower_id BIGINT NOT NULL REFERENCES accounts (id),
    followee_id BIGINT NOT NULL REFERENCES accounts (id),
    state TEXT NOT NULL,
    CONSTRAINT follows_accounts UNIQUE (follower_id, followee_id),
    CONSTRAINT follows_state CHECK (state IN ('pending', 'accepted'))
);

CREATE INDEX follows_followee_id ON follows (followee_id);

-- フォローを消したあとも、断ったことを伝えるために使う
CREATE TABLE follow_uris (
    follower_id BIGINT NOT NULL REFERENCES accounts (id),
    followee_id BIGINT NOT NULL REFERENCES accounts (id),
    uri TEXT NOT NULL,
    PRIMARY KEY (follower_id, followee_id)
);

-- in_reply_to の投稿は、保存されていないことがある
CREATE TABLE posts (
    id BIGINT PRIMARY KEY,
    author_id BIGINT NOT NULL REFERENCES accounts (id),
    warning TEXT,
    body TEXT NOT NULL,
    body_spans TEXT NOT NULL,
    visibility TEXT NOT NULL,
    in_reply_to BIGINT,
    is_partial BOOLEAN NOT NULL,
    published_at TIMESTAMPTZ NOT NULL,
    edited_at TIMESTAMPTZ,
    origin_url TEXT,
    CONSTRAINT posts_visibility CHECK (visibility IN ('public', 'unlisted', 'followers', 'direct'))
);

CREATE INDEX posts_author_id ON posts (author_id, id);

CREATE INDEX posts_in_reply_to ON posts (in_reply_to);

CREATE TABLE post_mentions (
    post_id BIGINT NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    PRIMARY KEY (post_id, account_id)
);

-- media_key のファイルか、他のサーバーの url のファイルのどちらか
CREATE TABLE post_attachments (
    post_id BIGINT NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    media_key TEXT REFERENCES media (key),
    url TEXT,
    kind TEXT,
    description TEXT NOT NULL,
    PRIMARY KEY (post_id, position),
    CONSTRAINT post_attachments_file CHECK (
        (media_key IS NULL) <> (url IS NULL) AND (url IS NULL) = (kind IS NULL)
    ),
    CONSTRAINT post_attachments_kind CHECK (kind IN ('image', 'video', 'audio', 'other'))
);

CREATE INDEX post_attachments_media_key ON post_attachments (media_key)
WHERE media_key IS NOT NULL;

-- 削除が投稿よりも先に届いたときに、あとから届く投稿を保存しないために使う
CREATE TABLE deleted_posts (
    post_id BIGINT NOT NULL,
    author_id BIGINT NOT NULL REFERENCES accounts (id),
    PRIMARY KEY (post_id, author_id)
);

-- post_id の投稿は、保存されていないことがある
CREATE TABLE remote_post_uris (
    post_id BIGINT PRIMARY KEY,
    uri TEXT NOT NULL,
    CONSTRAINT remote_post_uris_uri UNIQUE (uri)
);

-- emoji が空なら、いいね
CREATE TABLE reactions (
    id BIGINT PRIMARY KEY,
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    post_id BIGINT NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    emoji TEXT NOT NULL,
    CONSTRAINT reactions_post_id UNIQUE (post_id, account_id, emoji)
);

CREATE TABLE boosts (
    id BIGINT PRIMARY KEY,
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    post_id BIGINT NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    CONSTRAINT boosts_post_id UNIQUE (post_id, account_id)
);

CREATE INDEX boosts_account_id ON boosts (account_id, id);

CREATE TABLE bookmarks (
    id BIGINT PRIMARY KEY,
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    post_id BIGINT NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    CONSTRAINT bookmarks_post_id UNIQUE (post_id, account_id)
);

-- 一つの投稿から同じ時刻に多くの通知ができるので、ID は recipient_id ごとに区別する
CREATE TABLE notifications (
    recipient_id BIGINT NOT NULL REFERENCES accounts (id),
    id BIGINT NOT NULL,
    actor_id BIGINT NOT NULL REFERENCES accounts (id),
    kind TEXT NOT NULL,
    post_id BIGINT REFERENCES posts (id) ON DELETE CASCADE,
    emoji TEXT,
    PRIMARY KEY (recipient_id, id),
    CONSTRAINT notifications_kind CHECK (kind IN ('followed', 'mentioned', 'reacted', 'boosted')),
    CONSTRAINT notifications_post_id CHECK ((kind = 'followed') = (post_id IS NULL)),
    CONSTRAINT notifications_emoji CHECK ((kind = 'reacted') = (emoji IS NOT NULL))
);

CREATE INDEX notifications_post_id ON notifications (post_id);

CREATE TABLE account_restrictions (
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    target_id BIGINT NOT NULL REFERENCES accounts (id),
    kind TEXT NOT NULL,
    PRIMARY KEY (account_id, target_id, kind),
    CONSTRAINT account_restrictions_kind CHECK (kind IN ('mute', 'block'))
);

CREATE TABLE host_restrictions (
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    host TEXT NOT NULL,
    kind TEXT NOT NULL,
    PRIMARY KEY (account_id, host, kind),
    CONSTRAINT host_restrictions_kind CHECK (kind IN ('mute', 'block'))
);

CREATE TABLE muted_words (
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    word TEXT NOT NULL,
    PRIMARY KEY (account_id, word)
);

-- 管理者が連合を遮断したホスト
CREATE TABLE blocked_hosts (
    host TEXT PRIMARY KEY
);

-- 許可したホストとだけ連合するときに使う
CREATE TABLE allowed_hosts (
    host TEXT PRIMARY KEY
);

-- 1 行だけを持つ
CREATE TABLE settings (
    id INTEGER PRIMARY KEY,
    max_upload_bytes BIGINT NOT NULL,
    max_total_upload_bytes BIGINT,
    registration TEXT NOT NULL,
    only_allowed_hosts BOOLEAN NOT NULL,
    description TEXT NOT NULL,
    rules TEXT NOT NULL,
    CONSTRAINT settings_registration CHECK (registration IN ('invite', 'approval', 'open', 'closed')),
    CONSTRAINT settings_id CHECK (id = 1)
);

-- まだ届いていないアクティビティが取り消されたら、activity は NULL になる
CREATE TABLE received_activities (
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    uri TEXT NOT NULL,
    activity TEXT,
    cancelled_at TIMESTAMPTZ,
    PRIMARY KEY (account_id, uri),
    CONSTRAINT received_activities_activity CHECK (
        activity IS NOT NULL OR cancelled_at IS NOT NULL
    )
);
