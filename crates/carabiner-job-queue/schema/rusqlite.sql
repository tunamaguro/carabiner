-- `AUTOINCREMENT` は、消したジョブの id を使い回さないために付ける。
-- 使い回すと、古い実行が別のジョブの結果を書く。
-- このコメントを `id` の直前に移すと、Atlas が生成するマイグレーションから `AUTOINCREMENT` が消える。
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
    ON carabiner_job_queue_jobs (claimable_at, id) WHERE state <> 'failed';

CREATE INDEX carabiner_job_queue_jobs_unique_key
    ON carabiner_job_queue_jobs (unique_key) WHERE state = 'waiting';

CREATE INDEX carabiner_job_queue_jobs_failed_at
    ON carabiner_job_queue_jobs (failed_at, id) WHERE state = 'failed';
