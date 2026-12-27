-- Create "carabiner_jobs" table
CREATE TABLE `carabiner_jobs` (`id` integer NULL PRIMARY KEY AUTOINCREMENT, `kind` text NOT NULL, `payload` text NOT NULL, `visible_at` integer NOT NULL, `attempts` integer NOT NULL DEFAULT 0, `failed_at` integer NULL, `last_error` text NULL);
-- Create index "carabiner_jobs_visible" to table: "carabiner_jobs"
CREATE INDEX `carabiner_jobs_visible` ON `carabiner_jobs` (`kind`, `visible_at`) WHERE failed_at IS NULL;
