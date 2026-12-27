CREATE TABLE carabiner_jobs (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind TEXT NOT NULL,
    -- JSONBは文字列中の\u0000を受け付けないため、TEXTで持つ
    payload TEXT NOT NULL,
    -- この時刻を過ぎると取り出せる。実行中は、中断とみなす時刻を入れる
    visible_at TIMESTAMPTZ NOT NULL,
    attempts BIGINT NOT NULL DEFAULT 0,
    failed_at TIMESTAMPTZ,
    last_error TEXT
);

CREATE INDEX carabiner_jobs_visible ON carabiner_jobs (kind, visible_at) WHERE failed_at IS NULL;
