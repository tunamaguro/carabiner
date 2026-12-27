use carabiner_migrator::Migrator;

use crate::{
    BoxFuture, ClaimedJob, Error, Kind, NewJob, Outcome, Ownership, Run, saturating_ceil_millis,
};

#[rustfmt::skip]
#[allow(dead_code, clippy::all)]
mod queries;

const MIGRATIONS: &[carabiner_migrator::Migration] =
    carabiner_migrator::embed_migrations!("migrations/rusqlite");

/// SQLite に保存するキュー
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
    fn fail_lost_and_claim_next<'a>(
        &'a self,
        queue_names: &'a [&'static str],
    ) -> BoxFuture<'a, Result<Option<ClaimedJob>, Error>> {
        let queue_names = queue_names.to_vec();
        Box::pin(async move {
            self.call(move |conn| {
                let now = unix_millis_now();
                let has_claimable_job = queries::HasClaimableJob::builder()
                    .now(now)
                    .queue_names(&queue_names)
                    .build()
                    .query_one(conn)?
                    .has_claimable_job;
                if !has_claimable_job {
                    return Ok(None);
                }

                // 上の検索を同じトランザクションに入れると、間にほかの接続がコミットしたときに
                // `SQLITE_BUSY_SNAPSHOT` になる
                let tx = conn.transaction()?;
                queries::FailLostJobs::builder()
                    .now(now)
                    .cause(crate::LOST_RUN_CAUSE)
                    .queue_names(&queue_names)
                    .build()
                    .execute(&tx)?;
                let claimed = queries::ClaimNextJob::builder()
                    .now(now)
                    .reclaim_delay_ms(saturating_ceil_millis(crate::RECLAIM_DELAY_AFTER_TIMEOUT))
                    .queue_names(&queue_names)
                    .build()
                    .query_opt(&tx)?;
                tx.commit()?;
                Ok(claimed)
            })
            .await?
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

    fn next_run_at<'a>(
        &'a self,
        queue_names: &'a [&'static str],
    ) -> BoxFuture<'a, Result<Option<std::time::SystemTime>, Error>> {
        let queue_names = queue_names.to_vec();
        Box::pin(self.call(move |conn| {
            queries::NextClaimableAt::builder()
                .queue_names(&queue_names)
                .build()
                .query_opt(conn)
                .map(|row| row.map(|row| to_system_time(row.claimable_at)))
        }))
    }
}
