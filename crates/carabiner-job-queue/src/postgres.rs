use carabiner_migrator::AsyncMigrator;
use deadpool_postgres::tokio_postgres::error::SqlState;

use crate::{BoxFuture, ClaimedJob, Error, Kind, NewJob, Outcome, Run, saturating_ceil_millis};

#[rustfmt::skip]
#[allow(dead_code, clippy::complexity, clippy::style)]
mod queries;

const MIGRATIONS: &[carabiner_migrator::Migration] =
    carabiner_migrator::embed_migrations!("migrations/postgres");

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
        let mut closed_on_drop = deadpool_postgres::Object::take(self.client().await?);
        carabiner_migrator::PgMigrator::new(&mut closed_on_drop)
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
        tx: &deadpool_postgres::Transaction<'_>,
        job: NewJob,
    ) -> Result<(), Error> {
        insert(tx, &job).await
    }

    async fn client(&self) -> Result<deadpool_postgres::Object, Error> {
        self.pool.get().await.map_err(Error::database)
    }
}

async fn insert(client: &impl deadpool_postgres::GenericClient, job: &NewJob) -> Result<(), Error> {
    job.check_supported()?;
    queries::EnqueueJob::builder()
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
    Ok(())
}

impl crate::Enqueue for PgQueue {
    fn enqueue(&self, job: NewJob) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move { insert(&self.client().await?, &job).await })
    }
}

impl crate::JobStore for PgQueue {
    fn failed_jobs(&self, limit: u32) -> BoxFuture<'_, Result<Vec<crate::FailedJob>, Error>> {
        Box::pin(async move {
            let rows = queries::ListFailedJobs::builder()
                .max_jobs(limit.into())
                .build()
                .query_many(&self.client().await?)
                .await
                .map_err(Error::database)?;
            Ok(rows
                .into_iter()
                .map(|row| crate::FailedJob {
                    id: row.id,
                    queue_name: row.queue_name,
                    payload: row.payload,
                    attempts: row.attempts.try_into().unwrap_or(u32::MAX),
                    cause: row.cause,
                    failed_at: row.failed_at,
                })
                .collect())
        })
    }

    fn retry_failed(&self, id: i64) -> BoxFuture<'_, Result<bool, Error>> {
        Box::pin(async move {
            let client = self.client().await?;
            loop {
                let inserted = queries::RetryFailedJob::builder()
                    .id(id)
                    .build()
                    .execute(&client)
                    .await;
                match inserted {
                    Ok(inserted) => return Ok(inserted > 0),
                    Err(e) if e.code() == Some(&SqlState::UNIQUE_VIOLATION) => {}
                    Err(e) => return Err(Error::database(e)),
                }
            }
        })
    }

    fn delete_failed(&self, age: std::time::Duration) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            queries::DeleteOldFailedJobs::builder()
                .age_ms(saturating_ceil_millis(age))
                .build()
                .execute(&self.client().await?)
                .await
                .map_err(Error::database)?;
            Ok(())
        })
    }
}

impl crate::RunStore for PgQueue {
    fn claim(
        &self,
        queue_name: &'static str,
        max_jobs: usize,
    ) -> BoxFuture<'_, Result<Vec<ClaimedJob>, Error>> {
        Box::pin(async move {
            let client = self.client().await?;
            let claimed_at = tokio::time::Instant::now();
            let rows = queries::ClaimJobs::builder()
                .queue_name(queue_name)
                .max_jobs(max_jobs.try_into().unwrap_or(i64::MAX))
                .lost_run_cause(crate::LOST_RUN_CAUSE)
                .build()
                .query_many(&client)
                .await
                .map_err(Error::database)?;
            Ok(rows
                .into_iter()
                .filter(|row| row.state == "running")
                .map(|row| ClaimedJob {
                    run: Run {
                        job_id: row.id,
                        attempt: row.attempts.try_into().unwrap_or(u32::MAX),
                    },
                    payload: row.payload,
                    max_attempts: row.max_attempts.try_into().unwrap_or(u32::MAX),
                    expires_at: claimed_at
                        + std::time::Duration::from_millis(row.timeout_ms.unsigned_abs()),
                })
                .collect())
        })
    }

    fn heartbeat(&self, run: Run) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            let updated = queries::ExtendRun::builder()
                .id(run.job_id)
                .attempt(run.attempt.into())
                .build()
                .execute(&self.client().await?)
                .await
                .map_err(Error::database)?;
            Error::expired_if(updated == 0)
        })
    }

    fn finish(&self, run: Run, outcome: Outcome) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            let client = self.client().await?;
            let ended = match outcome {
                Outcome::Completed => {
                    queries::CompleteRun::builder()
                        .id(run.job_id)
                        .attempt(run.attempt.into())
                        .build()
                        .execute(&client)
                        .await
                }
                Outcome::Retry { after } => {
                    queries::RetryRun::builder()
                        .delay_ms(saturating_ceil_millis(after))
                        .id(run.job_id)
                        .attempt(run.attempt.into())
                        .build()
                        .execute(&client)
                        .await
                }
                Outcome::Failed { cause } => {
                    queries::FailRun::builder()
                        // PostgreSQL の TEXT は NUL を保存できない
                        .cause(&cause.replace('\0', "\u{fffd}"))
                        .id(run.job_id)
                        .attempt(run.attempt.into())
                        .build()
                        .execute(&client)
                        .await
                }
            };
            Error::expired_if(ended.map_err(Error::database)? == 0)
        })
    }
}
