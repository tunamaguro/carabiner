//! SQLiteの型を使う操作

use carabiner_migrator::Migrator;

use crate::driver::{ClaimedJob, NewJob, Outcome, millis};

#[allow(dead_code, clippy::needless_borrow)]
#[rustfmt::skip]
mod queries;

/// ジョブキューのテーブルを作る
///
/// 適用履歴は、アプリケーションのマイグレーションとは別のテーブルに記録する。
pub fn migrate(conn: &mut rusqlite::Connection) -> Result<(), carabiner_migrator::Error> {
    carabiner_migrator::RusqliteMigrator::new(conn)
        .table_name(crate::MIGRATION_TABLE_NAME)
        .run_migrate(carabiner_migrator::embed_migrations!("migrations/sqlite"))
}

/// `tx`の中でジョブを登録する
///
/// ジョブは`tx`をコミットするまで実行されず、ロールバックすると登録されない。
pub fn insert_tx<T: crate::JobArgs>(
    tx: &rusqlite::Transaction<'_>,
    args: &T,
    opts: crate::InsertOpts,
) -> Result<(), crate::Error> {
    let job = NewJob::new(args, opts)?;
    insert(tx, &job).map_err(crate::Error::database)
}

pub(crate) fn insert(conn: &rusqlite::Connection, job: &NewJob) -> rusqlite::Result<()> {
    queries::InsertJob::builder()
        .kind(job.kind)
        .payload(&job.payload)
        .delay_ms(job.delay_ms)
        .build()
        .execute(conn)?;
    Ok(())
}

pub(crate) fn claim(
    conn: &rusqlite::Connection,
    kind: &str,
    max_jobs: i64,
    lease_ms: i64,
) -> rusqlite::Result<Vec<ClaimedJob>> {
    let rows = queries::ClaimJobs::builder()
        .lease_ms(lease_ms)
        .kind(kind)
        .max_jobs(max_jobs)
        .build()
        .query_many(conn)?;
    Ok(rows
        .into_iter()
        .map(|row| ClaimedJob {
            id: row.id,
            attempts: row.attempts,
            payload: row.payload,
        })
        .collect())
}

pub(crate) fn finish(
    conn: &rusqlite::Connection,
    id: i64,
    attempts: i64,
    outcome: &Outcome,
) -> rusqlite::Result<bool> {
    let updated = match outcome {
        Outcome::Completed => queries::CompleteJob::builder()
            .id(id)
            .attempts(attempts)
            .build()
            .execute(conn)?,
        Outcome::Retry { delay, error } => queries::RetryJob::builder()
            .delay_ms(millis(*delay))
            .error(error)
            .id(id)
            .attempts(attempts)
            .build()
            .execute(conn)?,
        Outcome::Failed { error } => queries::FailJob::builder()
            .error(error)
            .id(id)
            .attempts(attempts)
            .build()
            .execute(conn)?,
    };
    Ok(updated > 0)
}
