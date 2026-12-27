-- host が NULL なら、このインスタンスのアカウント
CREATE TABLE accounts (
    id BIGINT PRIMARY KEY,
    username TEXT NOT NULL,
    host TEXT,
    display_name TEXT NOT NULL,
    bio TEXT NOT NULL,
    bio_spans TEXT NOT NULL,
    approves_followers BOOLEAN NOT NULL,
    origin_url TEXT
);

CREATE INDEX accounts_username ON accounts (lower(username));

CREATE UNIQUE INDEX accounts_local_username ON accounts (lower(username)) WHERE host IS NULL;

CREATE TABLE users (
    account_id BIGINT PRIMARY KEY REFERENCES accounts (id),
    role TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    CONSTRAINT users_role CHECK (role IN ('member', 'admin'))
);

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
    body TEXT NOT NULL,
    body_spans TEXT NOT NULL,
    visibility TEXT NOT NULL,
    in_reply_to BIGINT,
    published_at TIMESTAMPTZ NOT NULL,
    origin_url TEXT,
    CONSTRAINT posts_visibility CHECK (visibility IN ('public', 'unlisted', 'followers'))
);

CREATE INDEX posts_in_reply_to ON posts (in_reply_to);

CREATE TABLE post_mentions (
    post_id BIGINT NOT NULL REFERENCES posts (id),
    account_id BIGINT NOT NULL REFERENCES accounts (id),
    PRIMARY KEY (post_id, account_id)
);

-- post_id の投稿は、保存されていないことがある
CREATE TABLE remote_post_uris (
    post_id BIGINT PRIMARY KEY,
    uri TEXT NOT NULL,
    CONSTRAINT remote_post_uris_uri UNIQUE (uri)
);
