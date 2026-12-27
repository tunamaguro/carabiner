-- host が NULL なら、このインスタンスのアカウント
CREATE TABLE accounts (
    id INTEGER PRIMARY KEY,
    username TEXT NOT NULL,
    host TEXT,
    display_name TEXT NOT NULL,
    bio TEXT NOT NULL,
    bio_spans TEXT NOT NULL,
    approves_followers INTEGER NOT NULL,
    origin_url TEXT,
    CONSTRAINT accounts_approves_followers CHECK (approves_followers IN (0, 1))
) STRICT;

CREATE INDEX accounts_username ON accounts (lower(username));

CREATE UNIQUE INDEX accounts_local_username ON accounts (lower(username)) WHERE host IS NULL;

CREATE TABLE users (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    role TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    CONSTRAINT users_role CHECK (role IN ('member', 'admin'))
) STRICT;

CREATE TABLE remote_actors (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
    uri TEXT NOT NULL,
    inbox TEXT NOT NULL,
    shared_inbox TEXT,
    followers TEXT,
    key_id TEXT NOT NULL,
    public_key BLOB NOT NULL,
    fetched_at INTEGER NOT NULL,
    CONSTRAINT remote_actors_uri UNIQUE (uri)
) STRICT;

CREATE INDEX remote_actors_key_id ON remote_actors (key_id);

-- account_id が NULL なら、このインスタンス自身の鍵
CREATE TABLE signing_keys (
    account_id INTEGER REFERENCES accounts (id),
    private_key BLOB NOT NULL,
    CONSTRAINT signing_keys_account_id UNIQUE (account_id)
) STRICT;

CREATE UNIQUE INDEX signing_keys_instance
    ON signing_keys ((account_id IS NULL)) WHERE account_id IS NULL;

CREATE TABLE follows (
    id INTEGER PRIMARY KEY,
    follower_id INTEGER NOT NULL REFERENCES accounts (id),
    followee_id INTEGER NOT NULL REFERENCES accounts (id),
    state TEXT NOT NULL,
    CONSTRAINT follows_accounts UNIQUE (follower_id, followee_id),
    CONSTRAINT follows_state CHECK (state IN ('pending', 'accepted'))
) STRICT;

CREATE INDEX follows_followee_id ON follows (followee_id);

-- フォローを消したあとも、断ったことを伝えるために使う
CREATE TABLE follow_uris (
    follower_id INTEGER NOT NULL REFERENCES accounts (id),
    followee_id INTEGER NOT NULL REFERENCES accounts (id),
    uri TEXT NOT NULL,
    PRIMARY KEY (follower_id, followee_id)
) STRICT;

-- in_reply_to の投稿は、保存されていないことがある
CREATE TABLE posts (
    id INTEGER PRIMARY KEY,
    author_id INTEGER NOT NULL REFERENCES accounts (id),
    body TEXT NOT NULL,
    body_spans TEXT NOT NULL,
    visibility TEXT NOT NULL,
    in_reply_to INTEGER,
    published_at INTEGER NOT NULL,
    origin_url TEXT,
    CONSTRAINT posts_visibility CHECK (visibility IN ('public', 'unlisted', 'followers'))
) STRICT;

CREATE INDEX posts_in_reply_to ON posts (in_reply_to);

CREATE TABLE post_mentions (
    post_id INTEGER NOT NULL REFERENCES posts (id),
    account_id INTEGER NOT NULL REFERENCES accounts (id),
    PRIMARY KEY (post_id, account_id)
) STRICT;

-- post_id の投稿は、保存されていないことがある
CREATE TABLE remote_post_uris (
    post_id INTEGER PRIMARY KEY,
    uri TEXT NOT NULL,
    CONSTRAINT remote_post_uris_uri UNIQUE (uri)
) STRICT;
