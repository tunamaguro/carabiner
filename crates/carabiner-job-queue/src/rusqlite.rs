use carabiner_migrator::Migrator;

use crate::{
    BoxFuture, ClaimedJob, Error, Kind, NewJob, Outcome, Ownership, Run, saturating_ceil_millis,
};

#[rustfmt::skip]
#[allow(dead_code, clippy::complexity, clippy::style)]
mod queries;

const MIGRATIONS: &[carabiner_migrator::Migration] =
    carabiner_migrator::embed_migrations!("migrations/rusqlite");

#[derive(Debug, Clone)]
pub struct RusqliteQueue {
    conn: carabiner_rusqlite::AsyncConnection,
}

impl RusqliteQueue {
    pub fn new(conn: carabiner_rusqlite::AsyncConnection) -> Self {
        Self { conn }
    }

    /// ジョブを保存するテーブルを作り、最新の形にする。適用済みなら何もしない。
    pub async fn migrate(&self) -> Result<(), Error> {
        self.conn
            .call(|conn| {
                carabiner_migrator::RusqliteMigrator::new(conn)
                    .table_name(crate::MIGRATION_TABLE)
                    .run_migrate(MIGRATIONS)
            })
            .await
            .map_err(Error::database)?
            .map_err(|e| Error(Kind::Migration(Box::new(e))))
    }

    /// アプリのトランザクションの中でジョブを登録する。`tx` をコミットしたときだけ登録される。
    pub fn enqueue_tx(tx: &rusqlite::Transaction<'_>, job: NewJob) -> Result<(), Error> {
        job.check_supported()?;
        insert(tx, &job).map_err(Error::database)
    }

    async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, Error> {
        self.conn
            .call(f)
            .await
            .map_err(Error::database)?
            .map_err(Error::database)
    }
}

fn insert(conn: &rusqlite::Connection, job: &NewJob) -> rusqlite::Result<()> {
    queries::InsertJob::builder()
        .queue_name(job.queue_name)
        .payload(&job.payload)
        .unique_key(job.unique_key.as_deref())
        .max_attempts(job.max_attempts.into())
        .timeout_ms(saturating_ceil_millis(job.timeout))
        .claimable_at(unix_millis_now() + saturating_ceil_millis(job.delay))
        .build()
        .execute(conn)?;
    Ok(())
}

fn unix_millis_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the system clock is before 1970")
        .as_millis()
        .try_into()
        .expect("the system clock is too far in the future")
}

fn to_system_time(millis: i64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_millis(millis.unsigned_abs())
}

impl crate::Enqueue for RusqliteQueue {
    fn enqueue(&self, job: NewJob) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            job.check_supported()?;
            self.call(move |conn| insert(conn, &job)).await
        })
    }
}

impl crate::JobStore for RusqliteQueue {
    fn failed_jobs(&self, limit: u32) -> BoxFuture<'_, Result<Vec<crate::FailedJob>, Error>> {
        Box::pin(async move {
            self.call(move |conn| {
                queries::ListFailedJobs::builder()
                    .max_jobs(limit.into())
                    .build()
                    .query_many(conn)
            })
            .await?
            .into_iter()
            .map(|row| {
                Ok(crate::FailedJob {
                    id: row.id,
                    queue_name: row.queue_name,
                    payload: row.payload,
                    attempts: row.attempts.try_into().map_err(Error::database)?,
                    cause: row.cause,
                    failed_at: to_system_time(row.failed_at),
                })
            })
            .collect()
        })
    }

    fn retry_failed(&self, id: i64) -> BoxFuture<'_, Result<bool, Error>> {
        Box::pin(self.call(move |conn| {
            queries::RetryFailedJob::builder()
                .now(unix_millis_now())
                .id(id)
                .build()
                .execute(conn)
                .map(|updated| updated > 0)
        }))
    }

    fn delete_failed(&self, age: std::time::Duration) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(self.call(move |conn| {
            queries::DeleteFailedJobs::builder()
                .failed_until(unix_millis_now() - saturating_ceil_millis(age))
                .build()
                .execute(conn)?;
            Ok(())
        }))
    }
}

impl crate::WorkerBackend for RusqliteQueue {
    fn claim(
        &self,
        queue_name: &'static str,
        max_jobs: usize,
    ) -> BoxFuture<'_, Result<Vec<ClaimedJob>, Error>> {
        Box::pin(async move {
            let rows = self
                .call(move |conn| {
                    let now = unix_millis_now();
                    // 該当する行がなくても UPDATE は書き込みロックを取るので、先に調べる
                    let has_claimable_job = queries::HasClaimableJob::builder()
                        .queue_name(queue_name)
                        .now(now)
                        .build()
                        .query_one(conn)?
                        .has_claimable_job;
                    if !has_claimable_job {
                        return Ok(Vec::new());
                    }
                    queries::ClaimJobs::builder()
                        .now(now)
                        .reclaim_delay_ms(saturating_ceil_millis(
                            crate::RECLAIM_DELAY_AFTER_TIMEOUT,
                        ))
                        .queue_name(queue_name)
                        .max_jobs(max_jobs.try_into().unwrap_or(i64::MAX))
                        .build()
                        .query_many(conn)
                })
                .await?;
            Ok(rows
                .into_iter()
                .map(|row| ClaimedJob {
                    run: Run {
                        job_id: row.id,
                        claim_count: row.claim_count,
                    },
                    payload: row.payload,
                    attempt: row.attempts.try_into().unwrap_or(u32::MAX),
                    max_attempts: row.max_attempts.try_into().unwrap_or(u32::MAX),
                    timeout: std::time::Duration::from_millis(row.timeout_ms.unsigned_abs()),
                })
                .collect())
        })
    }

    fn fail_lost<'a>(
        &'a self,
        queue_names: &'a [&'static str],
    ) -> BoxFuture<'a, Result<(), Error>> {
        let queue_names = queue_names.to_vec();
        Box::pin(self.call(move |conn| {
            let now = unix_millis_now();
            let has_lost_job = queries::HasLostJob::builder()
                .now(now)
                .queue_names(&queue_names)
                .build()
                .query_one(conn)?
                .has_lost_job;
            if has_lost_job {
                queries::FailLostJobs::builder()
                    .now(now)
                    .cause(crate::LOST_RUN_CAUSE)
                    .queue_names(&queue_names)
                    .build()
                    .execute(conn)?;
            }
            Ok(())
        }))
    }

    fn heartbeat(&self, run: Run) -> BoxFuture<'_, Result<Ownership, Error>> {
        Box::pin(self.call(move |conn| {
            queries::ExtendRun::builder()
                .now(unix_millis_now())
                .reclaim_delay_ms(saturating_ceil_millis(crate::RECLAIM_DELAY_AFTER_TIMEOUT))
                .id(run.job_id)
                .claim_count(run.claim_count)
                .build()
                .execute(conn)
                .map(|updated| Ownership::held_if(updated > 0))
        }))
    }

    fn finish(&self, run: Run, outcome: Outcome) -> BoxFuture<'_, Result<Ownership, Error>> {
        Box::pin(self.call(move |conn| {
            match outcome {
                Outcome::Completed => queries::CompleteRun::builder()
                    .id(run.job_id)
                    .claim_count(run.claim_count)
                    .build()
                    .execute(conn),
                Outcome::Retry { after } => queries::RetryRun::builder()
                    .claimable_at(unix_millis_now() + saturating_ceil_millis(after))
                    .id(run.job_id)
                    .claim_count(run.claim_count)
                    .build()
                    .execute(conn),
                Outcome::Failed { cause } => queries::FailRun::builder()
                    .failed_at(unix_millis_now())
                    .cause(&cause)
                    .id(run.job_id)
                    .claim_count(run.claim_count)
                    .build()
                    .execute(conn),
            }
            .map(|updated| Ownership::held_if(updated > 0))
        }))
    }
}
