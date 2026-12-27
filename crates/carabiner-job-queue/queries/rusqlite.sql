-- name: InsertJob :exec
INSERT INTO carabiner_job_queue_jobs
    (queue_name, payload, unique_key, max_attempts, timeout_ms, claimable_at)
SELECT
    CAST(sqlc.arg(queue_name) AS TEXT),
    CAST(sqlc.arg(payload) AS BLOB),
    sqlc.narg(unique_key),
    CAST(sqlc.arg(max_attempts) AS INTEGER),
    CAST(sqlc.arg(timeout_ms) AS INTEGER),
    CAST(sqlc.arg(claimable_at) AS INTEGER)
WHERE sqlc.narg(unique_key) IS NULL OR NOT EXISTS (
    SELECT 1 FROM carabiner_job_queue_jobs
    WHERE unique_key = sqlc.narg(unique_key) AND state = 'waiting'
);

-- name: ListFailedJobs :many
SELECT
    id,
    queue_name,
    payload,
    attempts,
    CAST(cause AS TEXT) AS cause,
    CAST(failed_at AS INTEGER) AS failed_at
FROM carabiner_job_queue_jobs
WHERE state = 'failed'
ORDER BY failed_at DESC, id DESC
LIMIT sqlc.arg(max_jobs);

-- name: RetryFailedJob :exec
UPDATE carabiner_job_queue_jobs
SET state = 'waiting', attempts = 0, claimable_at = sqlc.arg(now), failed_at = NULL, cause = NULL
WHERE id = sqlc.arg(id) AND state = 'failed';

-- name: DeleteFailedJobs :exec
DELETE FROM carabiner_job_queue_jobs
WHERE state = 'failed' AND failed_at <= CAST(sqlc.arg(failed_until) AS INTEGER);

-- name: HasClaimableJob :one
SELECT EXISTS (
    SELECT 1 FROM carabiner_job_queue_jobs
    WHERE queue_name = sqlc.arg(queue_name)
        AND state <> 'failed'
        AND claimable_at <= sqlc.arg(now)
        AND attempts < max_attempts
) AS has_claimable_job;

-- name: HasLostJob :one
SELECT EXISTS (
    SELECT 1 FROM carabiner_job_queue_jobs
    WHERE claimable_at <= sqlc.arg(now)
        AND queue_name IN (sqlc.slice(queue_names))
        AND state <> 'failed'
        AND attempts >= max_attempts
) AS has_lost_job;

-- name: FailLostJobs :exec
UPDATE carabiner_job_queue_jobs
SET state = 'failed', failed_at = CAST(sqlc.arg(now) AS INTEGER), cause = CAST(sqlc.arg(cause) AS TEXT)
WHERE claimable_at <= sqlc.arg(now)
    AND queue_name IN (sqlc.slice(queue_names))
    AND state <> 'failed'
    AND attempts >= max_attempts;

-- name: ClaimJobs :many
UPDATE carabiner_job_queue_jobs
SET state = 'running',
    attempts = attempts + 1,
    claim_count = claim_count + 1,
    claimable_at = CAST(sqlc.arg(now) AS INTEGER) + timeout_ms + CAST(sqlc.arg(reclaim_delay_ms) AS INTEGER)
WHERE id IN (
    SELECT candidate.id FROM carabiner_job_queue_jobs AS candidate
    WHERE candidate.queue_name = sqlc.arg(queue_name)
        AND candidate.state <> 'failed'
        AND candidate.claimable_at <= sqlc.arg(now)
        AND candidate.attempts < candidate.max_attempts
    ORDER BY candidate.claimable_at, candidate.id
    LIMIT sqlc.arg(max_jobs)
)
RETURNING id, claim_count, payload, attempts, max_attempts, timeout_ms;

-- name: ExtendRun :exec
UPDATE carabiner_job_queue_jobs
SET claimable_at = CAST(sqlc.arg(now) AS INTEGER) + timeout_ms + CAST(sqlc.arg(reclaim_delay_ms) AS INTEGER)
WHERE id = sqlc.arg(id) AND claim_count = sqlc.arg(claim_count) AND state = 'running';

-- name: CompleteRun :exec
DELETE FROM carabiner_job_queue_jobs
WHERE id = sqlc.arg(id) AND claim_count = sqlc.arg(claim_count) AND state = 'running';

-- name: RetryRun :exec
UPDATE carabiner_job_queue_jobs
SET state = 'waiting', claimable_at = sqlc.arg(claimable_at)
WHERE id = sqlc.arg(id) AND claim_count = sqlc.arg(claim_count) AND state = 'running';

-- name: FailRun :exec
UPDATE carabiner_job_queue_jobs
SET state = 'failed', failed_at = CAST(sqlc.arg(failed_at) AS INTEGER), cause = CAST(sqlc.arg(cause) AS TEXT)
WHERE id = sqlc.arg(id) AND claim_count = sqlc.arg(claim_count) AND state = 'running';
