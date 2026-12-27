-- name: LockWaitingJobByKey :one
SELECT id FROM carabiner_job_queue_jobs
WHERE unique_key = sqlc.arg(unique_key)::text AND state = 'waiting'
LIMIT 1
FOR SHARE;

-- name: InsertJob :exec
INSERT INTO carabiner_job_queue_jobs
    (queue_name, payload, unique_key, max_attempts, timeout_ms, claimable_at)
VALUES (
    sqlc.arg(queue_name),
    sqlc.arg(payload),
    sqlc.narg(unique_key),
    sqlc.arg(max_attempts),
    sqlc.arg(timeout_ms),
    clock_timestamp() + sqlc.arg(delay_ms)::bigint * interval '1 millisecond'
)
ON CONFLICT (unique_key) WHERE claim_count = 0 DO NOTHING;

-- name: ListFailedJobs :many
SELECT id, queue_name, payload, attempts, cause::text AS cause, failed_at::timestamptz AS failed_at
FROM carabiner_job_queue_jobs
WHERE state = 'failed'
ORDER BY failed_at DESC, id DESC
LIMIT sqlc.arg(max_jobs)::bigint;

-- name: RetryFailedJob :exec
UPDATE carabiner_job_queue_jobs
SET state = 'waiting',
    attempts = 0,
    claimable_at = clock_timestamp(),
    failed_at = NULL,
    cause = NULL
WHERE id = sqlc.arg(id) AND state = 'failed';

-- name: DeleteFailedJobs :exec
DELETE FROM carabiner_job_queue_jobs
WHERE state = 'failed'
    AND failed_at <= now() - sqlc.arg(age_ms)::bigint * interval '1 millisecond';

-- name: FailLostAndClaimNextJob :one
WITH lost AS (
    UPDATE carabiner_job_queue_jobs
    SET state = 'failed', failed_at = clock_timestamp(), cause = sqlc.arg(lost_cause)::text
    WHERE id IN (
        SELECT id FROM carabiner_job_queue_jobs
        WHERE state = 'running'
            AND claimable_at <= now()
            AND attempts >= max_attempts
            AND queue_name = ANY(sqlc.arg(queue_names)::text [])
        FOR UPDATE SKIP LOCKED
    )
),

next AS (
    SELECT id FROM carabiner_job_queue_jobs
    WHERE state <> 'failed'
        AND claimable_at <= now()
        AND attempts < max_attempts
        AND queue_name = ANY(sqlc.arg(queue_names)::text [])
    ORDER BY claimable_at, id
    LIMIT 1
    FOR UPDATE SKIP LOCKED
)

UPDATE carabiner_job_queue_jobs AS job
SET state = 'running',
    attempts = job.attempts + 1,
    claim_count = job.claim_count + 1,
    claimable_at = clock_timestamp()
        + (job.timeout_ms + sqlc.arg(reclaim_delay_ms)::bigint) * interval '1 millisecond'
FROM next
WHERE job.id = next.id
RETURNING job.id, job.claim_count, job.queue_name, job.payload, job.attempts, job.max_attempts, job.timeout_ms;

-- name: ExtendRun :exec
UPDATE carabiner_job_queue_jobs
SET claimable_at = clock_timestamp()
    + (timeout_ms + sqlc.arg(reclaim_delay_ms)::bigint) * interval '1 millisecond'
WHERE id = sqlc.arg(id) AND claim_count = sqlc.arg(claim_count) AND state = 'running';

-- name: CompleteRun :exec
DELETE FROM carabiner_job_queue_jobs
WHERE id = sqlc.arg(id) AND claim_count = sqlc.arg(claim_count) AND state = 'running';

-- name: RetryRun :exec
UPDATE carabiner_job_queue_jobs
SET state = 'waiting',
    claimable_at = clock_timestamp() + sqlc.arg(delay_ms)::bigint * interval '1 millisecond'
WHERE id = sqlc.arg(id) AND claim_count = sqlc.arg(claim_count) AND state = 'running';

-- name: FailRun :exec
UPDATE carabiner_job_queue_jobs
SET state = 'failed', failed_at = clock_timestamp(), cause = sqlc.arg(cause)::text
WHERE id = sqlc.arg(id) AND claim_count = sqlc.arg(claim_count) AND state = 'running';

-- name: NextClaimableAt :one
SELECT claimable_at FROM carabiner_job_queue_jobs
WHERE state <> 'failed' AND queue_name = ANY(sqlc.arg(queue_names)::text [])
ORDER BY claimable_at
LIMIT 1;
