CREATE TABLE carabiner_job_queue_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    queue_name TEXT NOT NULL,
    payload BLOB NOT NULL,
    unique_key TEXT,
    max_attempts INTEGER NOT NULL,
    timeout_ms INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'running', 'failed')),
    claimable_at INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    claim_count INTEGER NOT NULL DEFAULT 0,
    failed_at INTEGER,
    cause TEXT,
    CHECK ((state = 'failed') = (failed_at IS NOT NULL AND cause IS NOT NULL))
) STRICT;

CREATE INDEX carabiner_job_queue_jobs_claimable_at
    ON carabiner_job_queue_jobs (queue_name, claimable_at, id) WHERE state <> 'failed';
