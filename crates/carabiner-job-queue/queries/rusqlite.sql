-- name: EnqueueJob :exec
INSERT INTO carabiner_jobs
    (queue_name, payload, unique_key, max_attempts, timeout_ms, state, attempts, claimable_at)
VALUES (
    sqlc.arg(queue_name),
    sqlc.arg(payload),
    sqlc.narg(unique_key),
    sqlc.arg(max_attempts),
    sqlc.arg(timeout_ms),
    'waiting',
    0,
    CAST(sqlc.arg(claimable_at) AS INTEGER)
)
ON CONFLICT (unique_key) WHERE state = 'waiting' DO NOTHING;

-- name: HasClaimableJob :one
SELECT EXISTS (
    SELECT 1 FROM carabiner_jobs
    WHERE queue_name = sqlc.arg(queue_name) AND claimable_at <= CAST(sqlc.arg(now) AS INTEGER)
) AS has_claimable_job;

-- name: ClaimJobs :many
UPDATE carabiner_jobs SET
    state = CASE WHEN attempts < max_attempts THEN 'running' ELSE 'failed' END,
    attempts = min(attempts + 1, max_attempts),
    claimable_at = CASE
        WHEN attempts < max_attempts
            THEN CAST(sqlc.arg(now) AS INTEGER)
                + timeout_ms + CAST(sqlc.arg(reclaim_delay_ms) AS INTEGER)
    END,
    failed_at = CASE WHEN attempts = max_attempts THEN CAST(sqlc.arg(now) AS INTEGER) END,
    cause = CASE WHEN attempts = max_attempts THEN CAST(sqlc.arg(lost_run_cause) AS TEXT) END
WHERE id IN (
    SELECT next.id FROM carabiner_jobs AS next
    WHERE next.queue_name = sqlc.arg(queue_name)
        AND next.claimable_at <= CAST(sqlc.arg(now) AS INTEGER)
    ORDER BY next.claimable_at, next.id
    LIMIT sqlc.arg(max_jobs)
)
RETURNING id, state, attempts, max_attempts, timeout_ms, payload;

-- name: ExtendRun :exec
UPDATE carabiner_jobs SET
    claimable_at = CAST(sqlc.arg(now) AS INTEGER)
        + timeout_ms + CAST(sqlc.arg(reclaim_delay_ms) AS INTEGER)
WHERE id = sqlc.arg(id) AND attempts = sqlc.arg(attempt) AND state = 'running';

-- name: CompleteRun :exec
DELETE FROM carabiner_jobs
WHERE id = sqlc.arg(id) AND attempts = sqlc.arg(attempt) AND state = 'running';

-- name: RetryRun :exec
UPDATE carabiner_jobs SET
    state = 'waiting',
    unique_key = CASE
        WHEN NOT EXISTS (
            SELECT 1 FROM carabiner_jobs AS other
            WHERE other.unique_key = carabiner_jobs.unique_key AND other.state = 'waiting'
        ) THEN carabiner_jobs.unique_key
    END,
    claimable_at = CAST(sqlc.arg(now) AS INTEGER) + CAST(sqlc.arg(delay_ms) AS INTEGER)
WHERE carabiner_jobs.id = sqlc.arg(id)
    AND carabiner_jobs.attempts = sqlc.arg(attempt)
    AND carabiner_jobs.state = 'running';

-- name: FailRun :exec
UPDATE carabiner_jobs SET
    state = 'failed',
    claimable_at = NULL,
    failed_at = CAST(sqlc.arg(now) AS INTEGER),
    cause = CAST(sqlc.arg(cause) AS TEXT)
WHERE id = sqlc.arg(id) AND attempts = sqlc.arg(attempt) AND state = 'running';

-- name: ListFailedJobs :many
SELECT
    id,
    queue_name,
    payload,
    attempts,
    CAST(cause AS TEXT) AS cause,
    CAST(failed_at AS INTEGER) AS failed_at
FROM carabiner_jobs
WHERE state = 'failed'
ORDER BY carabiner_jobs.failed_at DESC, id DESC
LIMIT sqlc.arg(max_jobs);

-- name: EnqueueFailedJob :exec
INSERT INTO carabiner_jobs
    (queue_name, payload, unique_key, max_attempts, timeout_ms, state, attempts, claimable_at)
SELECT
    job.queue_name,
    job.payload,
    CASE
        WHEN NOT EXISTS (
            SELECT 1 FROM carabiner_jobs AS other
            WHERE other.unique_key = job.unique_key AND other.state = 'waiting'
        ) THEN job.unique_key
    END,
    job.max_attempts,
    job.timeout_ms,
    'waiting',
    0,
    CAST(sqlc.arg(now) AS INTEGER)
FROM carabiner_jobs AS job
WHERE job.id = sqlc.arg(id) AND job.state = 'failed';

-- name: DeleteFailedJob :exec
DELETE FROM carabiner_jobs WHERE id = sqlc.arg(id) AND state = 'failed';

-- name: DeleteOldFailedJobs :exec
DELETE FROM carabiner_jobs
WHERE state = 'failed' AND failed_at <= CAST(sqlc.arg(failed_until) AS INTEGER);
