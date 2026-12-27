-- Create "carabiner_job_queue_jobs" table
CREATE TABLE "carabiner_job_queue_jobs" (
    "id" bigint NOT NULL GENERATED ALWAYS AS IDENTITY,
    "queue_name" text NOT NULL,
    "payload" bytea NOT NULL,
    "unique_key" text NULL,
    "max_attempts" bigint NOT NULL,
    "timeout_ms" bigint NOT NULL,
    "state" text NOT NULL DEFAULT 'waiting',
    "claimable_at" timestamptz NOT NULL,
    "attempts" bigint NOT NULL DEFAULT 0,
    "claim_count" bigint NOT NULL DEFAULT 0,
    "failed_at" timestamptz NULL,
    "cause" text NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "carabiner_job_queue_jobs_check" CHECK ((state = 'failed'::text) = ((failed_at IS NOT NULL) AND (cause IS NOT NULL))),
    CONSTRAINT "carabiner_job_queue_jobs_state_check" CHECK (state = ANY (ARRAY['waiting'::text, 'running'::text, 'failed'::text]))
);
-- Create index "carabiner_job_queue_jobs_claimable_at" to table: "carabiner_job_queue_jobs"
CREATE INDEX "carabiner_job_queue_jobs_claimable_at" ON "carabiner_job_queue_jobs" ("claimable_at", "id") WHERE (state <> 'failed'::text);
-- Create index "carabiner_job_queue_jobs_failed_at" to table: "carabiner_job_queue_jobs"
CREATE INDEX "carabiner_job_queue_jobs_failed_at" ON "carabiner_job_queue_jobs" ("failed_at", "id") WHERE (state = 'failed'::text);
-- Create index "carabiner_job_queue_jobs_never_claimed_unique_key" to table: "carabiner_job_queue_jobs"
CREATE UNIQUE INDEX "carabiner_job_queue_jobs_never_claimed_unique_key" ON "carabiner_job_queue_jobs" ("unique_key") WHERE (claim_count = 0);
-- Create index "carabiner_job_queue_jobs_unique_key" to table: "carabiner_job_queue_jobs"
CREATE INDEX "carabiner_job_queue_jobs_unique_key" ON "carabiner_job_queue_jobs" ("unique_key") WHERE (state = 'waiting'::text);
