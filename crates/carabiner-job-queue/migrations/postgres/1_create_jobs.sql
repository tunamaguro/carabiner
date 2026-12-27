CREATE TABLE carabiner_job_queue_jobs (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    queue_name TEXT NOT NULL,
    payload BYTEA NOT NULL,
    unique_key TEXT,
    max_attempts BIGINT NOT NULL,
    timeout_ms BIGINT NOT NULL,
    state TEXT NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'running', 'failed')),
    claimable_at TIMESTAMPTZ NOT NULL,
    attempts BIGINT NOT NULL DEFAULT 0,
    claim_count BIGINT NOT NULL DEFAULT 0,
    failed_at TIMESTAMPTZ,
    cause TEXT,
    CHECK ((state = 'failed') = (failed_at IS NOT NULL AND cause IS NOT NULL))
);

CREATE INDEX carabiner_job_queue_jobs_claimable_at
    ON carabiner_job_queue_jobs (claimable_at, id) WHERE state <> 'failed';

CREATE INDEX carabiner_job_queue_jobs_unique_key
    ON carabiner_job_queue_jobs (unique_key) WHERE state = 'waiting';

CREATE UNIQUE INDEX carabiner_job_queue_jobs_never_claimed_unique_key
    ON carabiner_job_queue_jobs (unique_key) WHERE claim_count = 0;

CREATE INDEX carabiner_job_queue_jobs_failed_at
    ON carabiner_job_queue_jobs (failed_at, id) WHERE state = 'failed';
