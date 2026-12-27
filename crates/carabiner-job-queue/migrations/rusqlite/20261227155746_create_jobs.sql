-- Create "carabiner_job_queue_jobs" table
CREATE TABLE `carabiner_job_queue_jobs` (
    `id` integer NULL PRIMARY KEY AUTOINCREMENT,
    `queue_name` text NOT NULL,
    `payload` blob NOT NULL,
    `unique_key` text NULL,
    `max_attempts` integer NOT NULL,
    `timeout_ms` integer NOT NULL,
    `state` text NOT NULL DEFAULT 'waiting',
    `claimable_at` integer NOT NULL,
    `attempts` integer NOT NULL DEFAULT 0,
    `claim_count` integer NOT NULL DEFAULT 0,
    `failed_at` integer NULL,
    `cause` text NULL,
    CHECK (state IN ('waiting', 'running', 'failed')),
    CHECK ((state = 'failed') = (failed_at IS NOT NULL AND cause IS NOT NULL))
) STRICT;
-- Create index "carabiner_job_queue_jobs_claimable_at" to table: "carabiner_job_queue_jobs"
CREATE INDEX `carabiner_job_queue_jobs_claimable_at` ON `carabiner_job_queue_jobs` (`queue_name`, `claimable_at`, `id`) WHERE state <> 'failed';
