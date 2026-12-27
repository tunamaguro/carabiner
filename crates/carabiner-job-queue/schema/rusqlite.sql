CREATE TABLE carabiner_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    queue_name TEXT NOT NULL,
    payload BLOB NOT NULL,
    unique_key TEXT,
    max_attempts INTEGER NOT NULL,
    timeout_ms INTEGER NOT NULL,
    state TEXT NOT NULL,
    attempts INTEGER NOT NULL,
    claimable_at INTEGER,
    failed_at INTEGER,
    cause TEXT,
    CONSTRAINT carabiner_jobs_state CHECK (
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

CREATE INDEX carabiner_jobs_claimable_at ON carabiner_jobs (queue_name, claimable_at, id);

CREATE UNIQUE INDEX carabiner_jobs_waiting_unique_key
    ON carabiner_jobs (unique_key) WHERE state = 'waiting';
