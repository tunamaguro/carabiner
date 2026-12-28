-- Create "account_restrictions" table
CREATE TABLE "account_restrictions" (
    "account_id" bigint NOT NULL,
    "target_id" bigint NOT NULL,
    "kind" text NOT NULL,
    PRIMARY KEY ("account_id", "target_id", "kind"),
    CONSTRAINT "account_restrictions_kind" CHECK (kind = ANY (ARRAY['mute'::text, 'block'::text]))
);
-- Create "accounts" table
CREATE TABLE "accounts" (
    "id" bigint NOT NULL,
    "username" text NOT NULL,
    "host" text NULL,
    "display_name" text NOT NULL,
    "bio" text NOT NULL,
    "bio_spans" text NOT NULL,
    "avatar_key" text NULL,
    "avatar_url" text NULL,
    "approves_followers" boolean NOT NULL,
    "shown_to_visitors" text NOT NULL,
    "suspended" boolean NOT NULL,
    "deleted" boolean NOT NULL,
    "origin_url" text NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "accounts_avatar" CHECK ((avatar_key IS NULL) OR (avatar_url IS NULL)),
    CONSTRAINT "accounts_shown_to_visitors" CHECK (shown_to_visitors = ANY (ARRAY['public'::text, 'unlisted'::text, 'nothing'::text]))
);
-- Create index "accounts_local_username" to table: "accounts"
CREATE UNIQUE INDEX "accounts_local_username" ON "accounts" ((lower(username))) WHERE (host IS NULL);
-- Create index "accounts_username" to table: "accounts"
CREATE INDEX "accounts_username" ON "accounts" ((lower(username)));
-- Create "allowed_hosts" table
CREATE TABLE "allowed_hosts" (
    "host" text NOT NULL,
    PRIMARY KEY ("host")
);
-- Create "applications" table
CREATE TABLE "applications" (
    "id" bigint NOT NULL,
    "username" text NOT NULL,
    "email" text NOT NULL,
    "message" text NOT NULL,
    "password_hash" text NOT NULL,
    "token_hash" bytea NOT NULL,
    "confirmed" boolean NOT NULL,
    PRIMARY KEY ("id")
);
-- Create index "applications_email" to table: "applications"
CREATE UNIQUE INDEX "applications_email" ON "applications" ((lower(email)));
-- Create "blocked_hosts" table
CREATE TABLE "blocked_hosts" (
    "host" text NOT NULL,
    PRIMARY KEY ("host")
);
-- Create "bookmarks" table
CREATE TABLE "bookmarks" (
    "id" bigint NOT NULL,
    "account_id" bigint NOT NULL,
    "post_id" bigint NOT NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "bookmarks_post_id" UNIQUE ("post_id", "account_id")
);
-- Create "boosts" table
CREATE TABLE "boosts" (
    "id" bigint NOT NULL,
    "account_id" bigint NOT NULL,
    "post_id" bigint NOT NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "boosts_post_id" UNIQUE ("post_id", "account_id")
);
-- Create index "boosts_account_id" to table: "boosts"
CREATE INDEX "boosts_account_id" ON "boosts" ("account_id", "id");
-- Create "deleted_posts" table
CREATE TABLE "deleted_posts" (
    "post_id" bigint NOT NULL,
    "author_id" bigint NOT NULL,
    PRIMARY KEY ("post_id", "author_id")
);
-- Create "follow_uris" table
CREATE TABLE "follow_uris" (
    "follower_id" bigint NOT NULL,
    "followee_id" bigint NOT NULL,
    "uri" text NOT NULL,
    PRIMARY KEY ("follower_id", "followee_id")
);
-- Create "follows" table
CREATE TABLE "follows" (
    "id" bigint NOT NULL,
    "follower_id" bigint NOT NULL,
    "followee_id" bigint NOT NULL,
    "state" text NOT NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "follows_accounts" UNIQUE ("follower_id", "followee_id"),
    CONSTRAINT "follows_state" CHECK (state = ANY (ARRAY['pending'::text, 'accepted'::text]))
);
-- Create index "follows_followee_id" to table: "follows"
CREATE INDEX "follows_followee_id" ON "follows" ("followee_id");
-- Create "host_restrictions" table
CREATE TABLE "host_restrictions" (
    "account_id" bigint NOT NULL,
    "host" text NOT NULL,
    "kind" text NOT NULL,
    PRIMARY KEY ("account_id", "host", "kind"),
    CONSTRAINT "host_restrictions_kind" CHECK (kind = ANY (ARRAY['mute'::text, 'block'::text]))
);
-- Create "invites" table
CREATE TABLE "invites" (
    "token_hash" bytea NOT NULL,
    "invited_by" bigint NOT NULL,
    "expires_at" timestamptz NOT NULL,
    PRIMARY KEY ("token_hash")
);
-- Create "media" table
CREATE TABLE "media" (
    "key" text NOT NULL,
    "owner_id" bigint NOT NULL,
    "format" text NOT NULL,
    "size" bigint NOT NULL,
    "uploaded_at" timestamptz NOT NULL,
    PRIMARY KEY ("key"),
    CONSTRAINT "media_format" CHECK (format = ANY (ARRAY['jpeg'::text, 'png'::text, 'gif'::text, 'webp'::text, 'mp4'::text, 'webm'::text, 'mp3'::text, 'm4a'::text, 'ogg'::text]))
);
-- Create "muted_words" table
CREATE TABLE "muted_words" (
    "account_id" bigint NOT NULL,
    "word" text NOT NULL,
    PRIMARY KEY ("account_id", "word")
);
-- Create "notifications" table
CREATE TABLE "notifications" (
    "recipient_id" bigint NOT NULL,
    "id" bigint NOT NULL,
    "actor_id" bigint NOT NULL,
    "kind" text NOT NULL,
    "post_id" bigint NULL,
    "emoji" text NULL,
    PRIMARY KEY ("recipient_id", "id"),
    CONSTRAINT "notifications_emoji" CHECK ((kind = 'reacted'::text) = (emoji IS NOT NULL)),
    CONSTRAINT "notifications_kind" CHECK (kind = ANY (ARRAY['followed'::text, 'mentioned'::text, 'reacted'::text, 'boosted'::text])),
    CONSTRAINT "notifications_post_id" CHECK ((kind = 'followed'::text) = (post_id IS NULL))
);
-- Create index "notifications_post_id" to table: "notifications"
CREATE INDEX "notifications_post_id" ON "notifications" ("post_id");
-- Create "post_attachments" table
CREATE TABLE "post_attachments" (
    "post_id" bigint NOT NULL,
    "position" integer NOT NULL,
    "media_key" text NULL,
    "url" text NULL,
    "kind" text NULL,
    "description" text NOT NULL,
    PRIMARY KEY ("post_id", "position"),
    CONSTRAINT "post_attachments_file" CHECK (((media_key IS NULL) <> (url IS NULL)) AND ((url IS NULL) = (kind IS NULL))),
    CONSTRAINT "post_attachments_kind" CHECK (kind = ANY (ARRAY['image'::text, 'video'::text, 'audio'::text, 'other'::text]))
);
-- Create index "post_attachments_media_key" to table: "post_attachments"
CREATE INDEX "post_attachments_media_key" ON "post_attachments" ("media_key") WHERE (media_key IS NOT NULL);
-- Create "post_mentions" table
CREATE TABLE "post_mentions" (
    "post_id" bigint NOT NULL,
    "account_id" bigint NOT NULL,
    PRIMARY KEY ("post_id", "account_id")
);
-- Create "posts" table
CREATE TABLE "posts" (
    "id" bigint NOT NULL,
    "author_id" bigint NOT NULL,
    "warning" text NULL,
    "body" text NOT NULL,
    "body_spans" text NOT NULL,
    "visibility" text NOT NULL,
    "in_reply_to" bigint NULL,
    "is_partial" boolean NOT NULL,
    "published_at" timestamptz NOT NULL,
    "edited_at" timestamptz NULL,
    "origin_url" text NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "posts_visibility" CHECK (visibility = ANY (ARRAY['public'::text, 'unlisted'::text, 'followers'::text, 'direct'::text]))
);
-- Create index "posts_author_id" to table: "posts"
CREATE INDEX "posts_author_id" ON "posts" ("author_id", "id");
-- Create index "posts_in_reply_to" to table: "posts"
CREATE INDEX "posts_in_reply_to" ON "posts" ("in_reply_to");
-- Create "reactions" table
CREATE TABLE "reactions" (
    "id" bigint NOT NULL,
    "account_id" bigint NOT NULL,
    "post_id" bigint NOT NULL,
    "emoji" text NOT NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "reactions_post_id" UNIQUE ("post_id", "account_id", "emoji")
);
-- Create "received_activities" table
CREATE TABLE "received_activities" (
    "account_id" bigint NOT NULL,
    "uri" text NOT NULL,
    "activity" text NULL,
    "cancelled_at" timestamptz NULL,
    PRIMARY KEY ("account_id", "uri"),
    CONSTRAINT "received_activities_activity" CHECK ((activity IS NOT NULL) OR (cancelled_at IS NOT NULL))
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
    CONSTRAINT "remote_actors_uri" UNIQUE ("uri")
);
-- Create index "remote_actors_key_id" to table: "remote_actors"
CREATE INDEX "remote_actors_key_id" ON "remote_actors" ("key_id");
-- Create "remote_post_uris" table
CREATE TABLE "remote_post_uris" (
    "post_id" bigint NOT NULL,
    "uri" text NOT NULL,
    PRIMARY KEY ("post_id"),
    CONSTRAINT "remote_post_uris_uri" UNIQUE ("uri")
);
-- Create "sessions" table
CREATE TABLE "sessions" (
    "token_hash" bytea NOT NULL,
    "account_id" bigint NOT NULL,
    "expires_at" timestamptz NOT NULL,
    PRIMARY KEY ("token_hash")
);
-- Create "settings" table
CREATE TABLE "settings" (
    "id" integer NOT NULL,
    "max_upload_bytes" bigint NOT NULL,
    "max_total_upload_bytes" bigint NULL,
    "registration" text NOT NULL,
    "only_allowed_hosts" boolean NOT NULL,
    "description" text NOT NULL,
    "rules" text NOT NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "settings_id" CHECK (id = 1),
    CONSTRAINT "settings_registration" CHECK (registration = ANY (ARRAY['invite'::text, 'approval'::text, 'open'::text, 'closed'::text]))
);
-- Create "signing_keys" table
CREATE TABLE "signing_keys" (
    "account_id" bigint NULL,
    "private_key" bytea NOT NULL,
    CONSTRAINT "signing_keys_account_id" UNIQUE NULLS NOT DISTINCT ("account_id")
);
-- Create "users" table
CREATE TABLE "users" (
    "account_id" bigint NOT NULL,
    "role" text NOT NULL,
    "password_hash" text NOT NULL,
    "failed_logins" integer NOT NULL,
    "last_login_at" timestamptz NULL,
    "read_notification_id" bigint NULL,
    PRIMARY KEY ("account_id"),
    CONSTRAINT "users_role" CHECK (role = ANY (ARRAY['member'::text, 'moderator'::text, 'admin'::text]))
);
-- Modify "account_restrictions" table
ALTER TABLE "account_restrictions" ADD
CONSTRAINT "account_restrictions_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION, ADD
CONSTRAINT "account_restrictions_target_id_fkey" FOREIGN KEY ("target_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "accounts" table
ALTER TABLE "accounts" ADD
CONSTRAINT "accounts_avatar_key" FOREIGN KEY ("avatar_key") REFERENCES "media" ("key") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "bookmarks" table
ALTER TABLE "bookmarks" ADD
CONSTRAINT "bookmarks_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION, ADD
CONSTRAINT "bookmarks_post_id_fkey" FOREIGN KEY ("post_id") REFERENCES "posts" ("id") ON UPDATE NO ACTION ON DELETE CASCADE;
-- Modify "boosts" table
ALTER TABLE "boosts" ADD
CONSTRAINT "boosts_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION, ADD
CONSTRAINT "boosts_post_id_fkey" FOREIGN KEY ("post_id") REFERENCES "posts" ("id") ON UPDATE NO ACTION ON DELETE CASCADE;
-- Modify "deleted_posts" table
ALTER TABLE "deleted_posts" ADD
CONSTRAINT "deleted_posts_author_id_fkey" FOREIGN KEY ("author_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "follow_uris" table
ALTER TABLE "follow_uris" ADD
CONSTRAINT "follow_uris_followee_id_fkey" FOREIGN KEY ("followee_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION, ADD
CONSTRAINT "follow_uris_follower_id_fkey" FOREIGN KEY ("follower_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "follows" table
ALTER TABLE "follows" ADD
CONSTRAINT "follows_followee_id_fkey" FOREIGN KEY ("followee_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION, ADD
CONSTRAINT "follows_follower_id_fkey" FOREIGN KEY ("follower_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "host_restrictions" table
ALTER TABLE "host_restrictions" ADD
CONSTRAINT "host_restrictions_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "invites" table
ALTER TABLE "invites" ADD
CONSTRAINT "invites_invited_by_fkey" FOREIGN KEY ("invited_by") REFERENCES "users" ("account_id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "media" table
ALTER TABLE "media" ADD
CONSTRAINT "media_owner_id_fkey" FOREIGN KEY ("owner_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "muted_words" table
ALTER TABLE "muted_words" ADD
CONSTRAINT "muted_words_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "notifications" table
ALTER TABLE "notifications" ADD
CONSTRAINT "notifications_actor_id_fkey" FOREIGN KEY ("actor_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION, ADD
CONSTRAINT "notifications_post_id_fkey" FOREIGN KEY ("post_id") REFERENCES "posts" ("id") ON UPDATE NO ACTION ON DELETE CASCADE, ADD
CONSTRAINT "notifications_recipient_id_fkey" FOREIGN KEY ("recipient_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "post_attachments" table
ALTER TABLE "post_attachments" ADD
CONSTRAINT "post_attachments_media_key_fkey" FOREIGN KEY ("media_key") REFERENCES "media" ("key") ON UPDATE NO ACTION ON DELETE NO ACTION, ADD
CONSTRAINT "post_attachments_post_id_fkey" FOREIGN KEY ("post_id") REFERENCES "posts" ("id") ON UPDATE NO ACTION ON DELETE CASCADE;
-- Modify "post_mentions" table
ALTER TABLE "post_mentions" ADD
CONSTRAINT "post_mentions_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION, ADD
CONSTRAINT "post_mentions_post_id_fkey" FOREIGN KEY ("post_id") REFERENCES "posts" ("id") ON UPDATE NO ACTION ON DELETE CASCADE;
-- Modify "posts" table
ALTER TABLE "posts" ADD
CONSTRAINT "posts_author_id_fkey" FOREIGN KEY ("author_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "reactions" table
ALTER TABLE "reactions" ADD
CONSTRAINT "reactions_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION, ADD
CONSTRAINT "reactions_post_id_fkey" FOREIGN KEY ("post_id") REFERENCES "posts" ("id") ON UPDATE NO ACTION ON DELETE CASCADE;
-- Modify "received_activities" table
ALTER TABLE "received_activities" ADD
CONSTRAINT "received_activities_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "remote_actors" table
ALTER TABLE "remote_actors" ADD
CONSTRAINT "remote_actors_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "sessions" table
ALTER TABLE "sessions" ADD
CONSTRAINT "sessions_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "users" ("account_id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "signing_keys" table
ALTER TABLE "signing_keys" ADD
CONSTRAINT "signing_keys_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
-- Modify "users" table
ALTER TABLE "users" ADD
CONSTRAINT "users_account_id_fkey" FOREIGN KEY ("account_id") REFERENCES "accounts" ("id") ON UPDATE NO ACTION ON DELETE NO ACTION;
