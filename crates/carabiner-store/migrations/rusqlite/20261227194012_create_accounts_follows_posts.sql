-- Create "accounts" table
CREATE TABLE `accounts` (
    `id` integer NULL,
    `username` text NOT NULL,
    `host` text NULL,
    `display_name` text NOT NULL,
    `bio` text NOT NULL,
    `bio_spans` text NOT NULL,
    `approves_followers` integer NOT NULL,
    `origin_url` text NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `accounts_approves_followers` CHECK (approves_followers IN (0, 1))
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
    PRIMARY KEY (`account_id`),
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `users_role` CHECK (role IN ('member', 'admin'))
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
    `body` text NOT NULL,
    `body_spans` text NOT NULL,
    `visibility` text NOT NULL,
    `in_reply_to` integer NULL,
    `published_at` integer NOT NULL,
    `origin_url` text NULL,
    PRIMARY KEY (`id`),
    CONSTRAINT `0` FOREIGN KEY (`author_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `posts_visibility` CHECK (visibility IN ('public', 'unlisted', 'followers'))
) STRICT;
-- Create index "posts_in_reply_to" to table: "posts"
CREATE INDEX `posts_in_reply_to` ON `posts` (`in_reply_to`);
-- Create "post_mentions" table
CREATE TABLE `post_mentions` (
    `post_id` integer NOT NULL,
    `account_id` integer NOT NULL,
    PRIMARY KEY (`post_id`, `account_id`),
    CONSTRAINT `0` FOREIGN KEY (`account_id`) REFERENCES `accounts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION,
    CONSTRAINT `1` FOREIGN KEY (`post_id`) REFERENCES `posts` (`id`) ON UPDATE NO ACTION ON DELETE NO ACTION
) STRICT;
-- Create "remote_post_uris" table
CREATE TABLE `remote_post_uris` (
    `post_id` integer NULL,
    `uri` text NOT NULL,
    PRIMARY KEY (`post_id`)
) STRICT;
-- Create index "remote_post_uris_uri" to table: "remote_post_uris"
CREATE UNIQUE INDEX `remote_post_uris_uri` ON `remote_post_uris` (`uri`);
