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
    clock_timestamp() + sqlc.arg(delay_ms)::bigint * interval '1 millisecond'
)
ON CONFLICT (unique_key) WHERE state = 'waiting' DO UPDATE SET unique_key = excluded.unique_key;

-- name: ClaimJobs :many
UPDATE carabiner_jobs AS job SET
    state = CASE WHEN job.attempts < job.max_attempts THEN 'running' ELSE 'failed' END,
    attempts = least(job.attempts + 1, job.max_attempts),
    claimable_at = CASE
        WHEN job.attempts < job.max_attempts
            THEN now() + job.timeout_ms * interval '1 millisecond'
    END,
    failed_at = CASE WHEN job.attempts = job.max_attempts THEN now() END,
    cause = CASE WHEN job.attempts = job.max_attempts THEN sqlc.arg(lost_run_cause)::text END
WHERE job.id = ANY(ARRAY(
    SELECT candidate.id FROM carabiner_jobs AS candidate
    WHERE candidate.queue_name = sqlc.arg(queue_name) AND candidate.claimable_at <= now()
    ORDER BY candidate.claimable_at
    LIMIT sqlc.arg(max_jobs)::bigint
    FOR UPDATE SKIP LOCKED
))
RETURNING job.id, job.state, job.attempts, job.max_attempts, job.payload;

-- name: ExtendRun :exec
UPDATE carabiner_jobs AS job SET
    claimable_at = now() + job.timeout_ms * interval '1 millisecond'
WHERE job.id = sqlc.arg(id) AND job.attempts = sqlc.arg(attempt) AND job.state = 'running';

-- name: CompleteRun :exec
DELETE FROM carabiner_jobs AS job
WHERE job.id = sqlc.arg(id) AND job.attempts = sqlc.arg(attempt) AND job.state = 'running';

-- name: RetryRun :exec
UPDATE carabiner_jobs AS job SET
    state = 'waiting',
    unique_key = CASE
        WHEN NOT EXISTS (
            SELECT 1 FROM carabiner_jobs AS other
            WHERE other.unique_key = job.unique_key AND other.state = 'waiting'
        ) THEN job.unique_key
    END,
    claimable_at = now() + sqlc.arg(delay_ms)::bigint * interval '1 millisecond'
WHERE job.id = sqlc.arg(id) AND job.attempts = sqlc.arg(attempt) AND job.state = 'running';

-- name: FailRun :exec
UPDATE carabiner_jobs AS job SET
    state = 'failed',
    claimable_at = NULL,
    failed_at = now(),
    cause = sqlc.arg(cause)::text
WHERE job.id = sqlc.arg(id) AND job.attempts = sqlc.arg(attempt) AND job.state = 'running';

-- name: ListFailedJobs :many
SELECT id, queue_name, payload, attempts, cause::text AS cause, failed_at::timestamptz AS failed_at
FROM carabiner_jobs
WHERE state = 'failed'
ORDER BY carabiner_jobs.failed_at DESC, id DESC
LIMIT sqlc.arg(max_jobs)::bigint;

-- name: RetryFailedJob :exec
WITH job AS (
    DELETE FROM carabiner_jobs AS failed
    WHERE failed.id = sqlc.arg(id) AND failed.state = 'failed'
    RETURNING
        failed.queue_name, failed.payload, failed.unique_key, failed.max_attempts, failed.timeout_ms
)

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
    now()
FROM job;

-- name: DeleteOldFailedJobs :exec
DELETE FROM carabiner_jobs
WHERE state = 'failed' AND failed_at <= now() - sqlc.arg(age_ms)::bigint * interval '1 millisecond';

-- name: NextClaim :one
SELECT ceil(extract(EPOCH FROM claimable_at - now()) * 1000)::bigint AS after_ms
FROM carabiner_jobs
WHERE queue_name = sqlc.arg(queue_name) AND claimable_at IS NOT NULL
ORDER BY claimable_at
LIMIT 1;
