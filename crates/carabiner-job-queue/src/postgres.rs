use carabiner_migrator::AsyncMigrator;

use crate::{
    BoxFuture, ClaimedJob, Error, Kind, NewJob, Outcome, Ownership, Run, saturating_ceil_millis,
};

#[rustfmt::skip]
#[allow(dead_code, clippy::all)]
mod queries;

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
        if let Some(unique_key) = &job.unique_key {
            let locked_until_commit = queries::LockWaitingJobByKey::builder()
                .unique_key(unique_key)
                .build()
                .query_opt(client)
                .await
                .map_err(Error::database)?;
            if locked_until_commit.is_some() {
                return Ok(());
            }
        }
        // 同じキーの登録がまだコミットされていなければ、コミットかロールバックを待つ。
        // コミットされたら 0 行になるので、上の検索からやり直してそのジョブをロックする。
        let inserted = queries::InsertJob::builder()
            .queue_name(job.queue_name)
            .payload(&job.payload)
            .unique_key(job.unique_key.as_deref())
            .max_attempts(job.max_attempts.into())
            .timeout_ms(saturating_ceil_millis(job.timeout))
            .delay_ms(saturating_ceil_millis(job.delay))
            .build()
            .execute(client)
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
            queries::ListFailedJobs::builder()
                .max_jobs(limit.into())
                .build()
                .query_many(&**self.client().await?)
                .await
                .map_err(Error::database)?
                .into_iter()
                .map(|row| {
                    Ok(crate::FailedJob {
                        id: row.id,
                        queue_name: row.queue_name,
                        payload: row.payload,
                        attempts: row.attempts.try_into().map_err(Error::database)?,
                        cause: row.cause,
                        failed_at: row.failed_at,
                    })
                })
                .collect()
        })
    }

    fn retry_failed(&self, id: i64) -> BoxFuture<'_, Result<bool, Error>> {
        Box::pin(async move {
            queries::RetryFailedJob::builder()
                .id(id)
                .build()
                .execute(&**self.client().await?)
                .await
                .map(|updated| updated > 0)
                .map_err(Error::database)
        })
    }

    fn delete_failed(&self, age: std::time::Duration) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            queries::DeleteFailedJobs::builder()
                .age_ms(saturating_ceil_millis(age))
                .build()
                .execute(&**self.client().await?)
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
            let query = queries::FailLostAndClaimNextJob::builder()
                .reclaim_delay_ms(saturating_ceil_millis(crate::RECLAIM_DELAY_AFTER_TIMEOUT))
                .lost_cause(crate::LOST_RUN_CAUSE)
                .queue_names(queue_names)
                .build();
            let statement = client
                .prepare_cached(query.query_str())
                .await
                .map_err(Error::database)?;
            query
                .query_opt_prepared(&**client, &statement)
                .await
                .map_err(Error::database)?
                .map(|row| {
                    Ok(ClaimedJob {
                        run: Run {
                            job_id: row.id,
                            claim_count: row.claim_count,
                        },
                        queue_name: row.queue_name,
                        payload: row.payload,
                        attempt: row.attempts.try_into().map_err(Error::database)?,
                        max_attempts: row.max_attempts.try_into().map_err(Error::database)?,
                        timeout: std::time::Duration::from_millis(row.timeout_ms.unsigned_abs()),
                    })
                })
                .transpose()
        })
    }

    fn heartbeat(&self, run: Run) -> BoxFuture<'_, Result<Ownership, Error>> {
        Box::pin(async move {
            queries::ExtendRun::builder()
                .reclaim_delay_ms(saturating_ceil_millis(crate::RECLAIM_DELAY_AFTER_TIMEOUT))
                .id(run.job_id)
                .claim_count(run.claim_count)
                .build()
                .execute(&**self.client().await?)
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
                    queries::CompleteRun::builder()
                        .id(run.job_id)
                        .claim_count(run.claim_count)
                        .build()
                        .execute(&**client)
                        .await
                }
                Outcome::Retry { after } => {
                    queries::RetryRun::builder()
                        .delay_ms(saturating_ceil_millis(after))
                        .id(run.job_id)
                        .claim_count(run.claim_count)
                        .build()
                        .execute(&**client)
                        .await
                }
                Outcome::Failed { cause } => {
                    queries::FailRun::builder()
                        // PostgreSQL の TEXT は NUL を保存できない
                        .cause(&cause.replace('\0', "\u{fffd}"))
                        .id(run.job_id)
                        .claim_count(run.claim_count)
                        .build()
                        .execute(&**client)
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
            queries::NextClaimableAt::builder()
                .queue_names(queue_names)
                .build()
                .query_opt(&**self.client().await?)
                .await
                .map(|row| row.map(|row| row.claimable_at))
                .map_err(Error::database)
        })
    }
}
