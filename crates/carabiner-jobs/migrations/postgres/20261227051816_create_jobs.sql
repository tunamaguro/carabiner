-- Create "carabiner_jobs" table
CREATE TABLE "carabiner_jobs" ("id" bigint NOT NULL GENERATED ALWAYS AS IDENTITY, "kind" text NOT NULL, "payload" text NOT NULL, "visible_at" timestamptz NOT NULL, "attempts" bigint NOT NULL DEFAULT 0, "failed_at" timestamptz NULL, "last_error" text NULL, PRIMARY KEY ("id"));
-- Create index "carabiner_jobs_visible" to table: "carabiner_jobs"
CREATE INDEX "carabiner_jobs_visible" ON "carabiner_jobs" ("kind", "visible_at") WHERE (failed_at IS NULL);
