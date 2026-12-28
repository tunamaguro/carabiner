-- Create "accounts" table
CREATE TABLE `accounts` (
    `id` integer NULL,
    `username` text NOT NULL,
    `host` text NULL,
    `display_name` text NOT NULL,
    `bio` text NOT NULL,
    `bio_spans` text NOT NULL,
    `avatar_key` text NULL,
    `avatar_url` text NULL,
    `approves_followers` integer NOT NULL,
    `shown_to_visitors` text NOT NULL,
    `suspended` integer NOT NULL,
    `deleted` integer NOT NULL,
    `origin_url` text NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `0` FOREIGN KEY (`avatar_key`) REFERENCES `media` (`key`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `accounts_shown_to_visitors` CHECK (shown_to_visitors IN ('public', 'unlisted', 'nothing')),
    CONSTRAINT `accounts_avatar` CHECK (avatar_key IS NULL OR avatar_url IS NULL),
    CONSTRAINT `accounts_approves_followers` CHECK (approves_followers IN (0, 1)),
    CONSTRAINT `accounts_suspended` CHECK (suspended IN (0, 1)),
    CONSTRAINT `accounts_deleted` CHECK (deleted IN (0, 1))
) STRICT;
-- Create index "accounts_username" to table: "accounts"
CREATE INDEX `accounts_username` ON `accounts` ((lower(username)));
-- Create index "accounts_local_username" to table: "accounts"
CREATE UNIQUE INDEX `accounts_local_username` ON `accounts` ((lower(username))) WHERE host IS NULL;
-- Create "users" table
CREATE TABLE `users` (
    `account_id` integer NULL,
    `role` text NOT NULL,
    `password_hash` text NOT NULL,
    `failed_logins` integer NOT NULL,
    `last_login_at` integer NULL,
    `read_notification_id` integer NULL,
    PRIMARY KEY (`account_id`),
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `users_role` CHECK (role IN ('member', 'moderator', 'admin'))
) STRICT;
-- Create "sessions" table
CREATE TABLE `sessions` (
    `token_hash` blob NOT NULL,
    `account_id` integer NOT NULL,
    `expires_at` integer NOT NULL,
    PRIMARY KEY (`token_hash`),
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `users` (`account_id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create "invites" table
CREATE TABLE `invites` (
    `token_hash` blob NOT NULL,
    `invited_by` integer NOT NULL,
    `expires_at` integer NOT NULL,
    PRIMARY KEY (`token_hash`),
    CONSTRAINT `0` FOREIGN KEY (`invited_by`) REFERENCES `users` (`account_id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create "applications" table
CREATE TABLE `applications` (
    `id` integer NULL,
    `username` text NOT NULL,
    `email` text NOT NULL,
    `message` text NOT NULL,
    `password_hash` text NOT NULL,
    `token_hash` blob NOT NULL,
    `confirmed` integer NOT NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `applications_confirmed` CHECK (confirmed IN (0, 1))
) STRICT;
-- Create index "applications_email" to table: "applications"
CREATE UNIQUE INDEX `applications_email` ON `applications` ((lower(email)));
-- Create "media" table
CREATE TABLE `media` (
    `key` text NOT NULL,
    `owner_id` integer NOT NULL,
    `format` text NOT NULL,
    `size` integer NOT NULL,
    `uploaded_at` integer NOT NULL,
    PRIMARY KEY (`key`),
    CONSTRAINT `0` FOREIGN KEY (`owner_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `media_format` CHECK (
        format IN ('jpeg', 'png', 'gif', 'webp', 'mp4', 'webm', 'mp3', 'm4a', 'ogg')
    )
) STRICT;
-- Create "remote_actors" table
CREATE TABLE `remote_actors` (
    `account_id` integer NULL,
    `uri` text NOT NULL,
    `inbox` text NOT NULL,
    `shared_inbox` text NULL,
    `followers` text NULL,
    `key_id` text NOT NULL,
    `public_key` blob NOT NULL,
    `fetched_at` integer NOT NULL,
    PRIMARY KEY (`account_id`),
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create index "remote_actors_uri" to table: "remote_actors"
CREATE UNIQUE INDEX `remote_actors_uri` ON `remote_actors` (`uri`);
-- Create index "remote_actors_key_id" to table: "remote_actors"
CREATE INDEX `remote_actors_key_id` ON `remote_actors` (`key_id`);
-- Create "signing_keys" table
CREATE TABLE `signing_keys` (
    `account_id` integer NULL,
    `private_key` blob NOT NULL,
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create index "signing_keys_account_id" to table: "signing_keys"
CREATE UNIQUE INDEX `signing_keys_account_id` ON `signing_keys` (`account_id`);
-- Create index "signing_keys_instance" to table: "signing_keys"
CREATE UNIQUE INDEX `signing_keys_instance` ON `signing_keys` ((account_id IS NULL)) WHERE account_id IS NULL;
-- Create "follows" table
CREATE TABLE `follows` (
    `id` integer NULL,
    `follower_id` integer NOT NULL,
    `followee_id` integer NOT NULL,
    `state` text NOT NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `0` FOREIGN KEY (`followee_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `1` FOREIGN KEY (`follower_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `follows_state` CHECK (state IN ('pending', 'accepted'))
) STRICT;
-- Create index "follows_follower_id_followee_id" to table: "follows"
CREATE UNIQUE INDEX `follows_follower_id_followee_id` ON `follows` (`follower_id`, `followee_id`);
-- Create index "follows_followee_id" to table: "follows"
CREATE INDEX `follows_followee_id` ON `follows` (`followee_id`);
-- Create "follow_uris" table
CREATE TABLE `follow_uris` (
    `follower_id` integer NOT NULL,
    `followee_id` integer NOT NULL,
    `uri` text NOT NULL,
    PRIMARY KEY (`follower_id`, `followee_id`),
    CONSTRAINT `0` FOREIGN KEY (`followee_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `1` FOREIGN KEY (`follower_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create "posts" table
CREATE TABLE `posts` (
    `id` integer NULL,
    `author_id` integer NOT NULL,
    `warning` text NULL,
    `body` text NOT NULL,
    `body_spans` text NOT NULL,
    `visibility` text NOT NULL,
    `in_reply_to` integer NULL,
    `is_partial` integer NOT NULL,
    `published_at` integer NOT NULL,
    `edited_at` integer NULL,
    `origin_url` text NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `0` FOREIGN KEY (`author_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `posts_visibility` CHECK (visibility IN ('public', 'unlisted', 'followers', 'direct')),
    CONSTRAINT `posts_is_partial` CHECK (is_partial IN (0, 1))
) STRICT;
-- Create index "posts_author_id" to table: "posts"
CREATE INDEX `posts_author_id` ON `posts` (`author_id`, `id`);
-- Create index "posts_in_reply_to" to table: "posts"
CREATE INDEX `posts_in_reply_to` ON `posts` (`in_reply_to`);
-- Create "post_mentions" table
CREATE TABLE `post_mentions` (
    `post_id` integer NOT NULL,
    `account_id` integer NOT NULL,
    PRIMARY KEY (`post_id`, `account_id`),
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `1` FOREIGN KEY (`post_id`) REFERENCES `posts` (`id`) ON UPDATE NO ACTION ON DELETE CASCADE
) STRICT;
-- Create "post_attachments" table
CREATE TABLE `post_attachments` (
    `post_id` integer NOT NULL,
    `position` integer NOT NULL,
    `media_key` text NULL,
    `url` text NULL,
    `kind` text NULL,
    `description` text NOT NULL,
    PRIMARY KEY (`post_id`, `position`),
    CONSTRAINT `0` FOREIGN KEY (`media_key`) REFERENCES `media` (`key`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `1` FOREIGN KEY (`post_id`) REFERENCES `posts` (`id`) ON UPDATE NO ACTION ON DELETE CASCADE,
    CONSTRAINT `post_attachments_file` CHECK (
        (media_key IS NULL) <> (url IS NULL) AND (url IS NULL) = (kind IS NULL)
    ),
    CONSTRAINT `post_attachments_kind` CHECK (kind IN ('image', 'video', 'audio', 'other'))
) STRICT;
-- Create index "post_attachments_media_key" to table: "post_attachments"
CREATE INDEX `post_attachments_media_key` ON `post_attachments` (`media_key`) WHERE media_key IS NOT NULL;
-- Create "deleted_posts" table
CREATE TABLE `deleted_posts` (
    `post_id` integer NOT NULL,
    `author_id` integer NOT NULL,
    PRIMARY KEY (`post_id`, `author_id`),
    CONSTRAINT `0` FOREIGN KEY (`author_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create "remote_post_uris" table
CREATE TABLE `remote_post_uris` (
    `post_id` integer NULL,
    `uri` text NOT NULL,
    PRIMARY KEY (`post_id`)
) STRICT;
-- Create index "remote_post_uris_uri" to table: "remote_post_uris"
CREATE UNIQUE INDEX `remote_post_uris_uri` ON `remote_post_uris` (`uri`);
-- Create "reactions" table
CREATE TABLE `reactions` (
    `id` integer NULL,
    `account_id` integer NOT NULL,
    `post_id` integer NOT NULL,
    `emoji` text NOT NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `0` FOREIGN KEY (`post_id`) REFERENCES `posts` (`id`) ON UPDATE NO ACTION ON DELETE CASCADE,
    CONSTRAINT `1` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create index "reactions_post_id_account_id_emoji" to table: "reactions"
CREATE UNIQUE INDEX `reactions_post_id_account_id_emoji` ON `reactions` (`post_id`, `account_id`, `emoji`);
-- Create "boosts" table
CREATE TABLE `boosts` (
    `id` integer NULL,
    `account_id` integer NOT NULL,
    `post_id` integer NOT NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `0` FOREIGN KEY (`post_id`) REFERENCES `posts` (`id`) ON UPDATE NO ACTION ON DELETE CASCADE,
    CONSTRAINT `1` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create index "boosts_post_id_account_id" to table: "boosts"
CREATE UNIQUE INDEX `boosts_post_id_account_id` ON `boosts` (`post_id`, `account_id`);
-- Create index "boosts_account_id" to table: "boosts"
CREATE INDEX `boosts_account_id` ON `boosts` (`account_id`, `id`);
-- Create "bookmarks" table
CREATE TABLE `bookmarks` (
    `id` integer NULL,
    `account_id` integer NOT NULL,
    `post_id` integer NOT NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `0` FOREIGN KEY (`post_id`) REFERENCES `posts` (`id`) ON UPDATE NO ACTION ON DELETE CASCADE,
    CONSTRAINT `1` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create index "bookmarks_post_id_account_id" to table: "bookmarks"
CREATE UNIQUE INDEX `bookmarks_post_id_account_id` ON `bookmarks` (`post_id`, `account_id`);
-- Create "notifications" table
CREATE TABLE `notifications` (
    `recipient_id` integer NOT NULL,
    `id` integer NOT NULL,
    `actor_id` integer NOT NULL,
    `kind` text NOT NULL,
    `post_id` integer NULL,
    `emoji` text NULL,
    PRIMARY KEY (`recipient_id`, `id`),
    CONSTRAINT `0` FOREIGN KEY (`post_id`) REFERENCES `posts` (`id`) ON UPDATE NO ACTION ON DELETE CASCADE,
    CONSTRAINT `1` FOREIGN KEY (`actor_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `2` FOREIGN KEY (`recipient_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `notifications_kind` CHECK (kind IN ('followed', 'mentioned', 'reacted', 'boosted')),
    CONSTRAINT `notifications_post_id` CHECK ((kind = 'followed') = (post_id IS NULL)),
    CONSTRAINT `notifications_emoji` CHECK ((kind = 'reacted') = (emoji IS NOT NULL))
) STRICT;
-- Create index "notifications_post_id" to table: "notifications"
CREATE INDEX `notifications_post_id` ON `notifications` (`post_id`);
-- Create "account_restrictions" table
CREATE TABLE `account_restrictions` (
    `account_id` integer NOT NULL,
    `target_id` integer NOT NULL,
    `kind` text NOT NULL,
    PRIMARY KEY (`account_id`, `target_id`, `kind`),
    CONSTRAINT `0` FOREIGN KEY (`target_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `1` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `account_restrictions_kind` CHECK (kind IN ('mute', 'block'))
) STRICT;
-- Create "host_restrictions" table
CREATE TABLE `host_restrictions` (
    `account_id` integer NOT NULL,
    `host` text NOT NULL,
    `kind` text NOT NULL,
    PRIMARY KEY (`account_id`, `host`, `kind`),
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `host_restrictions_kind` CHECK (kind IN ('mute', 'block'))
) STRICT;
-- Create "muted_words" table
CREATE TABLE `muted_words` (
    `account_id` integer NOT NULL,
    `word` text NOT NULL,
    PRIMARY KEY (`account_id`, `word`),
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create "blocked_hosts" table
CREATE TABLE `blocked_hosts` (
    `host` text NOT NULL,
    PRIMARY KEY (`host`)
) STRICT;
-- Create "allowed_hosts" table
CREATE TABLE `allowed_hosts` (
    `host` text NOT NULL,
    PRIMARY KEY (`host`)
) STRICT;
-- Create "settings" table
CREATE TABLE `settings` (
    `id` integer NULL,
    `max_upload_bytes` integer NOT NULL,
    `max_total_upload_bytes` integer NULL,
    `registration` text NOT NULL,
    `only_allowed_hosts` integer NOT NULL,
    `description` text NOT NULL,
    `rules` text NOT NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `settings_registration` CHECK (registration IN ('invite', 'approval', 'open', 'closed')),
    CONSTRAINT `settings_only_allowed_hosts` CHECK (only_allowed_hosts IN (0, 1)),
    CONSTRAINT `settings_id` CHECK (id = 1)
) STRICT;
-- Create "received_activities" table
CREATE TABLE `received_activities` (
    `account_id` integer NOT NULL,
    `uri` text NOT NULL,
    `activity` text NULL,
    `cancelled_at` integer NULL,
    PRIMARY KEY (`account_id`, `uri`),
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `received_activities_activity` CHECK (
        activity IS NOT NULL OR cancelled_at IS NOT NULL
    )
) STRICT;
