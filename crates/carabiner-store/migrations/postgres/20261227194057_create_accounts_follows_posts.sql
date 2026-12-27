-- Create "accounts" table
CREATE TABLE "accounts" (
    "id" bigint NOT NULL,
    "username" text NOT NULL,
    "host" text NULL,
    "display_name" text NOT NULL,
    "bio" text NOT NULL,
    "bio_spans" text NOT NULL,
    "approves_followers" boolean NOT NULL,
    "origin_url" text NULL,
    PRIMARY KEY ("id")
);
-- Create index "accounts_local_username" to table: "accounts"
CREATE UNIQUE INDEX "accounts_local_username" ON "accounts" ((lower(username))) WHERE (host IS NULL);
-- Create index "accounts_username" to table: "accounts"
CREATE INDEX "accounts_username" ON "accounts" ((lower(username)));
-- Create "remote_post_uris" table
CREATE TABLE "remote_post_uris" (
    "post_id" bigint NOT NULL,
    "uri" text NOT NULL,
    PRIMARY KEY ("post_id"),
    CONSTRAINT "remote_post_uris_uri" UNIQUE ("uri")
);
-- Create "follow_uris" table
CREATE TABLE "follow_uris" (
    "follower_id" bigint NOT NULL,
    "followee_id" bigint NOT NULL,
    "uri" text NOT NULL,
    PRIMARY KEY ("follower_id", "followee_id"),
    CONSTRAINT "follow_uris_followee_id_fkey" FOREIGN KEY ("followee_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT "follow_uris_follower_id_fkey" FOREIGN KEY ("follower_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION
);
-- Create "follows" table
CREATE TABLE "follows" (
    "id" bigint NOT NULL,
    "follower_id" bigint NOT NULL,
    "followee_id" bigint NOT NULL,
    "state" text NOT NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "follows_accounts" UNIQUE ("follower_id", "followee_id"),
    CONSTRAINT "follows_followee_id_fkey" FOREIGN KEY ("followee_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT "follows_follower_id_fkey" FOREIGN KEY ("follower_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT "follows_state" CHECK (state = ANY (ARRAY['pending'::text, 'accepted'::text]))
);
-- Create index "follows_followee_id" to table: "follows"
CREATE INDEX "follows_followee_id" ON "follows" ("followee_id");
-- Create "posts" table
CREATE TABLE "posts" (
    "id" bigint NOT NULL,
    "author_id" bigint NOT NULL,
    "body" text NOT NULL,
    "body_spans" text NOT NULL,
    "visibility" text NOT NULL,
    "in_reply_to" bigint NULL,
    "published_at" timestamptz NOT NULL,
    "origin_url" text NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "posts_author_id_fkey" FOREIGN KEY ("author_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT "posts_visibility" CHECK (visibility = ANY (ARRAY['public'::text, 'unlisted'::text, 'followers'::text]))
);
-- Create index "posts_in_reply_to" to table: "posts"
CREATE INDEX "posts_in_reply_to" ON "posts" ("in_reply_to");
-- Create "post_mentions" table
CREATE TABLE "post_mentions" (
    "post_id" bigint NOT NULL,
    "account_id" bigint NOT NULL,
    PRIMARY KEY ("post_id", "account_id"),
    CONSTRAINT "post_mentions_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT "post_mentions_post_id_fkey" FOREIGN KEY ("post_id") REFERENCES "posts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION
);
-- Create "remote_actors" table
CREATE TABLE "remote_actors" (
    "account_id" bigint NOT NULL,
    "uri" text NOT NULL,
    "inbox" text NOT NULL,
    "shared_inbox" text NULL,
    "followers" text NULL,
    "key_id" text NOT NULL,
    "public_key" bytea NOT NULL,
    "fetched_at" timestamptz NOT NULL,
    PRIMARY KEY ("account_id"),
    CONSTRAINT "remote_actors_uri" UNIQUE ("uri"),
    CONSTRAINT "remote_actors_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION
);
-- Create index "remote_actors_key_id" to table: "remote_actors"
CREATE INDEX "remote_actors_key_id" ON "remote_actors" ("key_id");
-- Create "signing_keys" table
CREATE TABLE "signing_keys" (
    "account_id" bigint NULL,
    "private_key" bytea NOT NULL,
    CONSTRAINT "signing_keys_account_id" UNIQUE NULLS NOT DISTINCT ("account_id"),
    CONSTRAINT "signing_keys_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION
);
-- Create "users" table
CREATE TABLE "users" (
    "account_id" bigint NOT NULL,
    "role" text NOT NULL,
    "password_hash" text NOT NULL,
    PRIMARY KEY ("account_id"),
    CONSTRAINT "users_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT "users_role" CHECK (role = ANY (ARRAY['member'::text, 'admin'::text]))
);
