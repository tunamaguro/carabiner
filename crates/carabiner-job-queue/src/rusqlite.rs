use carabiner_migrator::Migrator;
use rusqlite::OptionalExtension;

use crate::{
    BoxFuture, ClaimedJob, Error, Kind, NewJob, Outcome, Ownership, Run, saturating_ceil_millis,
};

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
    conn.execute(
        "INSERT INTO carabiner_job_queue_jobs
             (queue_name, payload, unique_key, max_attempts, timeout_ms, claimable_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6
         WHERE NOT EXISTS (
             SELECT 1 FROM carabiner_job_queue_jobs WHERE unique_key = ?3 AND state = 'waiting'
         )",
        rusqlite::params![
            job.queue_name,
            job.payload,
            job.unique_key,
            job.max_attempts,
            saturating_ceil_millis(job.timeout),
            unix_millis_now() + saturating_ceil_millis(job.delay),
        ],
    )?;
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
        Box::pin(self.call(move |conn| {
            conn.prepare(
                "SELECT id, queue_name, payload, attempts, cause, failed_at
                 FROM carabiner_job_queue_jobs
                 WHERE state = 'failed'
                 ORDER BY failed_at DESC, id DESC
                 LIMIT ?1",
            )?
            .query_map([limit], |row| {
                Ok(crate::FailedJob {
                    id: row.get("id")?,
                    queue_name: row.get("queue_name")?,
                    payload: row.get("payload")?,
                    attempts: row.get("attempts")?,
                    cause: row.get("cause")?,
                    failed_at: to_system_time(row.get("failed_at")?),
                })
            })?
            .collect::<rusqlite::Result<_>>()
        }))
    }

    fn retry_failed(&self, id: i64) -> BoxFuture<'_, Result<bool, Error>> {
        Box::pin(self.call(move |conn| {
            conn.execute(
                "UPDATE carabiner_job_queue_jobs
                 SET state = 'waiting', attempts = 0, claimable_at = ?2, failed_at = NULL, cause = NULL
                 WHERE id = ?1 AND state = 'failed'",
                [id, unix_millis_now()],
            )
            .map(|updated| updated > 0)
        }))
    }

    fn delete_failed(&self, age: std::time::Duration) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(self.call(move |conn| {
            conn.execute(
                "DELETE FROM carabiner_job_queue_jobs WHERE state = 'failed' AND failed_at <= ?1",
                [unix_millis_now() - saturating_ceil_millis(age)],
            )
            .map(|_| ())
        }))
    }
}

impl crate::WorkerBackend for RusqliteQueue {
    fn fail_lost_and_claim_next<'a>(
        &'a self,
        queue_names: &'a [&'static str],
    ) -> BoxFuture<'a, Result<Option<ClaimedJob>, Error>> {
        let names = queue_names.to_vec();
        Box::pin(self.call(move |conn| {
            let now = unix_millis_now();
            let margin = saturating_ceil_millis(crate::RECLAIM_DELAY_AFTER_TIMEOUT);
            let placeholders = vec!["?"; names.len()].join(", ");
            let mut params: Vec<&dyn rusqlite::ToSql> = vec![&now];
            params.extend(names.iter().map(|name| name as &dyn rusqlite::ToSql));

            let has_claimable_job: bool = conn
                .prepare_cached(&format!(
                    "SELECT EXISTS (
                         SELECT 1 FROM carabiner_job_queue_jobs
                         WHERE state <> 'failed' AND claimable_at <= ? AND queue_name IN ({placeholders})
                     )"
                ))?
                .query_row(params.as_slice(), |row| row.get(0))?;
            if !has_claimable_job {
                return Ok(None);
            }

            // 上の検索を同じトランザクションに入れると、間にほかの接続がコミットしたときに
            // `SQLITE_BUSY_SNAPSHOT` になる
            let tx = conn.transaction()?;
            params.insert(1, &crate::LOST_RUN_CAUSE);
            tx.prepare_cached(&format!(
                "UPDATE carabiner_job_queue_jobs
                 SET state = 'failed', failed_at = ?1, cause = ?2
                 WHERE state <> 'failed' AND claimable_at <= ?1 AND attempts >= max_attempts
                     AND queue_name IN ({placeholders})"
            ))?
            .execute(params.as_slice())?;

            params[1] = &margin;
            let claimed = tx
                .prepare_cached(&format!(
                    "UPDATE carabiner_job_queue_jobs
                     SET state = 'running', attempts = attempts + 1, claim_count = claim_count + 1,
                         claimable_at = ?1 + timeout_ms + ?2
                     WHERE id = (
                         SELECT id FROM carabiner_job_queue_jobs
                         WHERE state <> 'failed' AND claimable_at <= ?1
                             AND queue_name IN ({placeholders})
                         ORDER BY claimable_at, id
                         LIMIT 1
                     )
                     RETURNING id, claim_count, queue_name, payload, attempts, max_attempts, timeout_ms"
                ))?
                .query_row(params.as_slice(), |row| {
                    Ok(ClaimedJob {
                        run: Run {
                            job_id: row.get("id")?,
                            claim_count: row.get("claim_count")?,
                        },
                        queue_name: row.get("queue_name")?,
                        payload: row.get("payload")?,
                        attempt: row.get("attempts")?,
                        max_attempts: row.get("max_attempts")?,
                        timeout: std::time::Duration::from_millis(
                            row.get::<_, i64>("timeout_ms")?.unsigned_abs(),
                        ),
                    })
                })
                .optional()?;
            tx.commit()?;
            Ok(claimed)
        }))
    }

    fn heartbeat(&self, run: Run) -> BoxFuture<'_, Result<Ownership, Error>> {
        Box::pin(self.call(move |conn| {
            conn.execute(
                "UPDATE carabiner_job_queue_jobs SET claimable_at = ?3 + timeout_ms
                 WHERE id = ?1 AND claim_count = ?2 AND state = 'running'",
                [
                    run.job_id,
                    run.claim_count,
                    unix_millis_now() + saturating_ceil_millis(crate::RECLAIM_DELAY_AFTER_TIMEOUT),
                ],
            )
            .map(|updated| Ownership::held_if(updated > 0))
        }))
    }

    fn finish(&self, run: Run, outcome: Outcome) -> BoxFuture<'_, Result<Ownership, Error>> {
        Box::pin(self.call(move |conn| {
            match outcome {
                Outcome::Completed => conn.execute(
                    "DELETE FROM carabiner_job_queue_jobs
                     WHERE id = ?1 AND claim_count = ?2 AND state = 'running'",
                    [run.job_id, run.claim_count],
                ),
                Outcome::Retry { after } => conn.execute(
                    "UPDATE carabiner_job_queue_jobs SET state = 'waiting', claimable_at = ?3
                     WHERE id = ?1 AND claim_count = ?2 AND state = 'running'",
                    [
                        run.job_id,
                        run.claim_count,
                        unix_millis_now() + saturating_ceil_millis(after),
                    ],
                ),
                Outcome::Failed { cause } => conn.execute(
                    "UPDATE carabiner_job_queue_jobs
                     SET state = 'failed', failed_at = ?3, cause = ?4
                     WHERE id = ?1 AND claim_count = ?2 AND state = 'running'",
                    rusqlite::params![run.job_id, run.claim_count, unix_millis_now(), cause],
                ),
            }
            .map(|updated| Ownership::held_if(updated > 0))
        }))
    }

    fn next_run_at<'a>(
        &'a self,
        queue_names: &'a [&'static str],
    ) -> BoxFuture<'a, Result<Option<std::time::SystemTime>, Error>> {
        let names = queue_names.to_vec();
        Box::pin(self.call(move |conn| {
            conn.query_row(
                &format!(
                    "SELECT claimable_at FROM carabiner_job_queue_jobs
                     WHERE state <> 'failed' AND queue_name IN ({})
                     ORDER BY claimable_at
                     LIMIT 1",
                    vec!["?"; names.len()].join(", ")
                ),
                rusqlite::params_from_iter(&names),
                |row| row.get(0).map(to_system_time),
            )
            .optional()
        }))
    }
}
