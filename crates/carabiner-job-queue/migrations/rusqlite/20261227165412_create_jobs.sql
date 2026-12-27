-- Create "carabiner_jobs" table
CREATE TABLE `carabiner_jobs` (
    `id` integer NULL PRIMARY KEY AUTOINCREMENT,
    `queue_name` text NOT NULL,
    `payload` blob NOT NULL,
    `unique_key` text NULL,
    `max_attempts` integer NOT NULL,
    `timeout_ms` integer NOT NULL,
    `state` text NOT NULL,
    `attempts` integer NOT NULL,
    `claimable_at` integer NULL,
    `failed_at` integer NULL,
    `cause` text NULL,
    CONSTRAINT `carabiner_jobs_state` CHECK (
        (
            state = 'waiting' AND attempts BETWEEN 0 AND max_attempts - 1
            AND claimable_at IS NOT NULL AND failed_at IS NULL AND cause IS NULL
        ) OR (
            state = 'running' AND attempts BETWEEN 1 AND max_attempts
            AND claimable_at IS NOT NULL AND failed_at IS NULL AND cause IS NULL
        ) OR (
            state = 'failed' AND attempts BETWEEN 1 AND max_attempts
            AND claimable_at IS NULL AND failed_at IS NOT NULL AND cause IS NOT NULL
        )
    )
) STRICT;
-- Create index "carabiner_jobs_claimable_at" to table: "carabiner_jobs"
CREATE INDEX `carabiner_jobs_claimable_at` ON `carabiner_jobs` (`queue_name`, `claimable_at`, `id`);
-- Create index "carabiner_jobs_waiting_unique_key" to table: "carabiner_jobs"
CREATE UNIQUE INDEX `carabiner_jobs_waiting_unique_key` ON `carabiner_jobs` (`unique_key`) WHERE state = 'waiting';
