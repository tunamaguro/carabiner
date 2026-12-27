CREATE TABLE carabiner_jobs (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    queue_name TEXT NOT NULL,
    payload BYTEA NOT NULL,
    unique_key TEXT,
    max_attempts BIGINT NOT NULL,
    timeout_ms BIGINT NOT NULL,
    state TEXT NOT NULL,
    attempts BIGINT NOT NULL,
    claimable_at TIMESTAMPTZ,
    failed_at TIMESTAMPTZ,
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
);

CREATE INDEX carabiner_jobs_claimable_at ON carabiner_jobs (queue_name, claimable_at, id);

CREATE UNIQUE INDEX carabiner_jobs_waiting_unique_key
    ON carabiner_jobs (unique_key) WHERE state = 'waiting';
