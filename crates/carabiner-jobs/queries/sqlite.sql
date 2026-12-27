-- name: InsertJob :exec
INSERT INTO carabiner_jobs (kind, payload, visible_at)
VALUES (
    sqlc.arg(kind),
    sqlc.arg(payload),
    CAST(unixepoch('subsec') * 1000 AS INTEGER) + CAST(sqlc.arg(delay_ms) AS INTEGER)
);

-- name: ClaimJobs :many
UPDATE carabiner_jobs
SET attempts = attempts + 1,
    visible_at = CAST(unixepoch('subsec') * 1000 AS INTEGER) + CAST(sqlc.arg(lease_ms) AS INTEGER)
WHERE id IN (
    SELECT candidate.id FROM carabiner_jobs AS candidate
    WHERE candidate.kind = sqlc.arg(kind)
        AND candidate.failed_at IS NULL
        AND candidate.visible_at <= CAST(unixepoch('subsec') * 1000 AS INTEGER)
    ORDER BY candidate.visible_at
    LIMIT sqlc.arg(max_jobs)
)
RETURNING id, attempts, payload;

-- name: CompleteJob :exec
DELETE FROM carabiner_jobs WHERE id = sqlc.arg(id) AND attempts = sqlc.arg(attempts);

-- name: RetryJob :exec
UPDATE carabiner_jobs
SET visible_at = CAST(unixepoch('subsec') * 1000 AS INTEGER) + CAST(sqlc.arg(delay_ms) AS INTEGER),
    last_error = CAST(sqlc.arg(error) AS TEXT)
WHERE id = sqlc.arg(id) AND attempts = sqlc.arg(attempts);

-- name: FailJob :exec
UPDATE carabiner_jobs
SET failed_at = CAST(unixepoch('subsec') * 1000 AS INTEGER),
    last_error = CAST(sqlc.arg(error) AS TEXT)
WHERE id = sqlc.arg(id) AND attempts = sqlc.arg(attempts);
