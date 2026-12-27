-- Create "carabiner_jobs" table
CREATE TABLE "carabiner_jobs" (
    "id" bigint NOT NULL GENERATED ALWAYS AS IDENTITY,
    "queue_name" text NOT NULL,
    "payload" bytea NOT NULL,
    "unique_key" text NULL,
    "max_attempts" bigint NOT NULL,
    "timeout_ms" bigint NOT NULL,
    "state" text NOT NULL,
    "attempts" bigint NOT NULL,
    "claimable_at" timestamptz NULL,
    "failed_at" timestamptz NULL,
    "cause" text NULL,
    PRIMARY KEY ("id"),
    CONSTRAINT "carabiner_jobs_state" CHECK (((state = 'waiting'::text) AND ((attempts >= 0) AND (attempts <= (max_attempts - 1))) AND (claimable_at IS NOT NULL) AND (failed_at IS NULL) AND (cause IS NULL)) OR ((state = 'running'::text) AND ((attempts >= 1) AND (attempts <= max_attempts)) AND (claimable_at IS NOT NULL) AND (failed_at IS NULL) AND (cause IS NULL)) OR ((state = 'failed'::text) AND ((attempts >= 1) AND (attempts <= max_attempts)) AND (claimable_at IS NULL) AND (failed_at IS NOT NULL) AND (cause IS NOT NULL)))
);
-- Create index "carabiner_jobs_claimable_at" to table: "carabiner_jobs"
CREATE INDEX "carabiner_jobs_claimable_at" ON "carabiner_jobs" ("queue_name", "claimable_at", "id");
-- Create index "carabiner_jobs_waiting_unique_key" to table: "carabiner_jobs"
CREATE UNIQUE INDEX "carabiner_jobs_waiting_unique_key" ON "carabiner_jobs" ("unique_key") WHERE (state = 'waiting'::text);
