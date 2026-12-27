-- 時刻はUNIX時刻のミリ秒で持つ
--
-- 消したジョブのidを使い回さないように、idにAUTOINCREMENTを付ける。
-- idの直前にコメントを書くと、AtlasがAUTOINCREMENTを読み落とす
CREATE TABLE carabiner_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    payload TEXT NOT NULL,
    -- この時刻を過ぎると取り出せる。実行中は、中断とみなす時刻を入れる
    visible_at INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    failed_at INTEGER,
    last_error TEXT
);

CREATE INDEX carabiner_jobs_visible ON carabiner_jobs (kind, visible_at) WHERE failed_at IS NULL;
