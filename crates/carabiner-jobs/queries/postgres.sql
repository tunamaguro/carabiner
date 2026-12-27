-- name: InsertJob :exec
INSERT INTO carabiner_jobs (kind, payload, visible_at)
VALUES (
    sqlc.arg(kind),
    sqlc.arg(payload),
    clock_timestamp() + sqlc.arg(delay_ms)::BIGINT * INTERVAL '1 millisecond'
);

-- name: ClaimJobs :many
WITH next AS MATERIALIZED (
    SELECT candidate.id FROM carabiner_jobs AS candidate
    WHERE candidate.kind = sqlc.arg(kind)
        AND candidate.failed_at IS NULL
        AND candidate.visible_at <= now()
    ORDER BY candidate.visible_at
    LIMIT sqlc.arg(max_jobs)::BIGINT
    FOR UPDATE SKIP LOCKED
)
UPDATE carabiner_jobs AS job
SET attempts = job.attempts + 1,
    visible_at = now() + sqlc.arg(lease_ms)::BIGINT * INTERVAL '1 millisecond'
FROM next
WHERE job.id = next.id
RETURNING job.id, job.attempts, job.payload;

-- name: CompleteJob :exec
DELETE FROM carabiner_jobs WHERE id = sqlc.arg(id) AND attempts = sqlc.arg(attempts);

-- name: RetryJob :exec
UPDATE carabiner_jobs
SET visible_at = now() + sqlc.arg(delay_ms)::BIGINT * INTERVAL '1 millisecond',
    last_error = sqlc.arg(error)::TEXT
WHERE id = sqlc.arg(id) AND attempts = sqlc.arg(attempts);

-- name: FailJob :exec
UPDATE carabiner_jobs
SET failed_at = now(), last_error = sqlc.arg(error)::TEXT
WHERE id = sqlc.arg(id) AND attempts = sqlc.arg(attempts);
