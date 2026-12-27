use carabiner_migrator::AsyncMigrator;

use crate::{
    BoxFuture, ClaimedJob, Error, Kind, NewJob, Outcome, Ownership, Run, saturating_ceil_millis,
};

const MIGRATIONS: &[carabiner_migrator::Migration] =
    carabiner_migrator::embed_migrations!("migrations/postgres");

/// PostgreSQL に保存するキュー
#[derive(Debug, Clone)]
pub struct PgQueue {
    pool: deadpool_postgres::Pool,
}

impl PgQueue {
    pub fn new(pool: deadpool_postgres::Pool) -> Self {
        Self { pool }
    }

    /// ジョブを保存するテーブルを作り、最新の形にする。適用済みなら何もしない。
    pub async fn migrate(&self) -> Result<(), Error> {
        // 途中で drop されるとロックを持ったままになるので、接続をプールに返さずに閉じる
        let mut client = deadpool_postgres::Object::take(self.client().await?);
        carabiner_migrator::PgMigrator::new(&mut client)
            .table_name(crate::MIGRATION_TABLE)
            .run_migrate(MIGRATIONS)
            .await
            .map_err(|e| Error(Kind::Migration(Box::new(e))))
    }

    /// アプリのトランザクションの中でジョブを登録する。`tx` をコミットしたときだけ登録される。
    ///
    /// 同じ [`NewJob::unique_key`] のジョブが待っていれば、そのジョブは `tx` が終わるまで始まらない。
    /// ほかのトランザクションが同じキーを登録していれば、それが終わるまで待つ。
    pub async fn enqueue_tx(
        tx: &tokio_postgres::Transaction<'_>,
        job: NewJob,
    ) -> Result<(), Error> {
        insert(tx, job).await
    }

    async fn client(&self) -> Result<deadpool_postgres::Object, Error> {
        self.pool.get().await.map_err(Error::database)
    }
}

async fn insert(client: &impl tokio_postgres::GenericClient, job: NewJob) -> Result<(), Error> {
    job.check_supported()?;
    loop {
        if job.unique_key.is_some() {
            let locked_until_commit = client
                .query_opt(
                    "SELECT id FROM carabiner_job_queue_jobs
                     WHERE unique_key = $1 AND state = 'waiting'
                     LIMIT 1
                     FOR SHARE",
                    &[&job.unique_key],
                )
                .await
                .map_err(Error::database)?;
            if locked_until_commit.is_some() {
                return Ok(());
            }
        }
        // 同じキーの登録がまだコミットされていなければ、コミットかロールバックを待つ。
        // コミットされたら 0 行になるので、上の検索からやり直してそのジョブをロックする。
        let inserted = client
            .execute(
                "INSERT INTO carabiner_job_queue_jobs
                     (queue_name, payload, unique_key, max_attempts, timeout_ms, claimable_at)
                 VALUES ($1, $2, $3, $4, $5,
                     clock_timestamp() + $6::bigint * interval '1 millisecond')
                 ON CONFLICT (unique_key) WHERE claim_count = 0 DO NOTHING",
                &[
                    &job.queue_name,
                    &job.payload,
                    &job.unique_key,
                    &i64::from(job.max_attempts),
                    &saturating_ceil_millis(job.timeout),
                    &saturating_ceil_millis(job.delay),
                ],
            )
            .await
            .map_err(Error::database)?;
        if inserted > 0 {
            return Ok(());
        }
    }
}

impl crate::Enqueue for PgQueue {
    fn enqueue(&self, job: NewJob) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move { insert(&**self.client().await?, job).await })
    }
}

impl crate::JobStore for PgQueue {
    fn failed_jobs(&self, limit: u32) -> BoxFuture<'_, Result<Vec<crate::FailedJob>, Error>> {
        Box::pin(async move {
            self.client()
                .await?
                .query(
                    "SELECT id, queue_name, payload, attempts, cause, failed_at
                     FROM carabiner_job_queue_jobs
                     WHERE state = 'failed'
                     ORDER BY failed_at DESC, id DESC
                     LIMIT $1",
                    &[&i64::from(limit)],
                )
                .await
                .map_err(Error::database)?
                .iter()
                .map(|row| {
                    Ok(crate::FailedJob {
                        id: row.try_get("id").map_err(Error::database)?,
                        queue_name: row.try_get("queue_name").map_err(Error::database)?,
                        payload: row.try_get("payload").map_err(Error::database)?,
                        attempts: get_u32(row, "attempts")?,
                        cause: row.try_get("cause").map_err(Error::database)?,
                        failed_at: row.try_get("failed_at").map_err(Error::database)?,
                    })
                })
                .collect()
        })
    }

    fn retry_failed(&self, id: i64) -> BoxFuture<'_, Result<bool, Error>> {
        Box::pin(async move {
            self.client()
                .await?
                .execute(
                    "UPDATE carabiner_job_queue_jobs
                     SET state = 'waiting', attempts = 0, claimable_at = clock_timestamp(),
                         failed_at = NULL, cause = NULL
                     WHERE id = $1 AND state = 'failed'",
                    &[&id],
                )
                .await
                .map(|updated| updated > 0)
                .map_err(Error::database)
        })
    }

    fn delete_failed(&self, age: std::time::Duration) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            self.client()
                .await?
                .execute(
                    "DELETE FROM carabiner_job_queue_jobs
                     WHERE state = 'failed'
                         AND failed_at <= now() - $1::bigint * interval '1 millisecond'",
                    &[&saturating_ceil_millis(age)],
                )
                .await
                .map_err(Error::database)?;
            Ok(())
        })
    }
}

impl crate::WorkerBackend for PgQueue {
    fn fail_lost_and_claim_next<'a>(
        &'a self,
        queue_names: &'a [&'static str],
    ) -> BoxFuture<'a, Result<Option<ClaimedJob>, Error>> {
        Box::pin(async move {
            let client = self.client().await?;
            let statement = client
                .prepare_cached(
                    "WITH lost AS (
                         UPDATE carabiner_job_queue_jobs
                         SET state = 'failed', failed_at = clock_timestamp(), cause = $3
                         WHERE id IN (
                             SELECT id FROM carabiner_job_queue_jobs
                             WHERE state = 'running' AND claimable_at <= now()
                                 AND attempts >= max_attempts AND queue_name = ANY($1)
                             FOR UPDATE SKIP LOCKED
                         )
                     ), next AS (
                         SELECT id FROM carabiner_job_queue_jobs
                         WHERE state <> 'failed' AND claimable_at <= now()
                             AND attempts < max_attempts AND queue_name = ANY($1)
                         ORDER BY claimable_at, id
                         LIMIT 1
                         FOR UPDATE SKIP LOCKED
                     )
                     UPDATE carabiner_job_queue_jobs AS job
                     SET state = 'running', attempts = attempts + 1, claim_count = claim_count + 1,
                         claimable_at = clock_timestamp()
                             + (timeout_ms + $2::bigint) * interval '1 millisecond'
                     FROM next
                     WHERE job.id = next.id
                     RETURNING job.id, claim_count, queue_name, payload, attempts, max_attempts, timeout_ms",
                )
                .await
                .map_err(Error::database)?;
            client
                .query_opt(
                    &statement,
                    &[
                        &queue_names,
                        &saturating_ceil_millis(crate::RECLAIM_DELAY_AFTER_TIMEOUT),
                        &crate::LOST_RUN_CAUSE,
                    ],
                )
                .await
                .map_err(Error::database)?
                .map(|row| {
                    Ok(ClaimedJob {
                        run: Run {
                            job_id: row.try_get("id").map_err(Error::database)?,
                            claim_count: row.try_get("claim_count").map_err(Error::database)?,
                        },
                        queue_name: row.try_get("queue_name").map_err(Error::database)?,
                        payload: row.try_get("payload").map_err(Error::database)?,
                        attempt: get_u32(&row, "attempts")?,
                        max_attempts: get_u32(&row, "max_attempts")?,
                        timeout: std::time::Duration::from_millis(
                            row.try_get::<_, i64>("timeout_ms")
                                .map_err(Error::database)?
                                .unsigned_abs(),
                        ),
                    })
                })
                .transpose()
        })
    }

    fn heartbeat(&self, run: Run) -> BoxFuture<'_, Result<Ownership, Error>> {
        Box::pin(async move {
            self.client()
                .await?
                .execute(
                    "UPDATE carabiner_job_queue_jobs
                     SET claimable_at = clock_timestamp()
                         + (timeout_ms + $3::bigint) * interval '1 millisecond'
                     WHERE id = $1 AND claim_count = $2 AND state = 'running'",
                    &[
                        &run.job_id,
                        &run.claim_count,
                        &saturating_ceil_millis(crate::RECLAIM_DELAY_AFTER_TIMEOUT),
                    ],
                )
                .await
                .map(|updated| Ownership::held_if(updated > 0))
                .map_err(Error::database)
        })
    }

    fn finish(&self, run: Run, outcome: Outcome) -> BoxFuture<'_, Result<Ownership, Error>> {
        Box::pin(async move {
            let client = self.client().await?;
            match outcome {
                Outcome::Completed => {
                    client
                        .execute(
                            "DELETE FROM carabiner_job_queue_jobs
                             WHERE id = $1 AND claim_count = $2 AND state = 'running'",
                            &[&run.job_id, &run.claim_count],
                        )
                        .await
                }
                Outcome::Retry { after } => {
                    client
                        .execute(
                            "UPDATE carabiner_job_queue_jobs
                             SET state = 'waiting',
                                 claimable_at = clock_timestamp()
                                     + $3::bigint * interval '1 millisecond'
                             WHERE id = $1 AND claim_count = $2 AND state = 'running'",
                            &[
                                &run.job_id,
                                &run.claim_count,
                                &saturating_ceil_millis(after),
                            ],
                        )
                        .await
                }
                Outcome::Failed { cause } => {
                    client
                        .execute(
                            "UPDATE carabiner_job_queue_jobs
                             SET state = 'failed', failed_at = clock_timestamp(), cause = $3
                             WHERE id = $1 AND claim_count = $2 AND state = 'running'",
                            // PostgreSQL の TEXT は NUL を保存できない
                            &[
                                &run.job_id,
                                &run.claim_count,
                                &cause.replace('\0', "\u{fffd}"),
                            ],
                        )
                        .await
                }
            }
            .map(|updated| Ownership::held_if(updated > 0))
            .map_err(Error::database)
        })
    }

    fn next_run_at<'a>(
        &'a self,
        queue_names: &'a [&'static str],
    ) -> BoxFuture<'a, Result<Option<std::time::SystemTime>, Error>> {
        Box::pin(async move {
            self.client()
                .await?
                .query_one(
                    "SELECT min(claimable_at) FROM carabiner_job_queue_jobs
                     WHERE state <> 'failed' AND queue_name = ANY($1)",
                    &[&queue_names],
                )
                .await
                .and_then(|row| row.try_get(0))
                .map_err(Error::database)
        })
    }
}

fn get_u32(row: &tokio_postgres::Row, column: &str) -> Result<u32, Error> {
    row.try_get::<_, i64>(column)
        .map_err(Error::database)
        .and_then(|value| u32::try_from(value).map_err(Error::database))
}
