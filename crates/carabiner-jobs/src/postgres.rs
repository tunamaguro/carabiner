//! PostgreSQLの型を使う操作

use carabiner_migrator::AsyncMigrator;

use crate::driver::{ClaimedJob, NewJob, Outcome, millis};

#[allow(dead_code)]
#[rustfmt::skip]
mod queries;

/// ジョブキューのテーブルを作る
///
/// 適用履歴は、アプリケーションのマイグレーションとは別のテーブルに記録する。
pub async fn migrate(
    client: &mut deadpool_postgres::tokio_postgres::Client,
) -> Result<(), carabiner_migrator::Error> {
    carabiner_migrator::PgMigrator::new(client)
        .table_name(crate::MIGRATION_TABLE_NAME)
        .run_migrate(carabiner_migrator::embed_migrations!("migrations/postgres"))
        .await
}

/// `tx`の中でジョブを登録する
///
/// ジョブは`tx`をコミットするまで実行されず、ロールバックすると登録されない。
pub async fn insert_tx<T: crate::JobArgs>(
    tx: &deadpool_postgres::Transaction<'_>,
    args: &T,
    opts: crate::InsertOpts,
) -> Result<(), crate::Error> {
    let job = NewJob::new(args, opts)?;
    insert(tx, &job).await.map_err(crate::Error::database)
}

pub(crate) async fn insert(
    client: &impl deadpool_postgres::GenericClient,
    job: &NewJob,
) -> Result<(), deadpool_postgres::tokio_postgres::Error> {
    queries::InsertJob::builder()
        .kind(job.kind)
        .payload(&job.payload)
        .delay_ms(job.delay_ms)
        .build()
        .execute(client)
        .await?;
    Ok(())
}

pub(crate) async fn claim(
    client: &deadpool_postgres::Client,
    kind: &str,
    max_jobs: i64,
    lease_ms: i64,
) -> Result<Vec<ClaimedJob>, deadpool_postgres::tokio_postgres::Error> {
    let rows = queries::ClaimJobs::builder()
        .lease_ms(lease_ms)
        .kind(kind)
        .max_jobs(max_jobs)
        .build()
        .query_many(client)
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| ClaimedJob {
            id: row.id,
            attempts: row.attempts,
            payload: row.payload,
        })
        .collect())
}

pub(crate) async fn finish(
    client: &deadpool_postgres::Client,
    id: i64,
    attempts: i64,
    outcome: &Outcome,
) -> Result<bool, deadpool_postgres::tokio_postgres::Error> {
    let updated = match outcome {
        Outcome::Completed => {
            queries::CompleteJob::builder()
                .id(id)
                .attempts(attempts)
                .build()
                .execute(client)
                .await?
        }
        Outcome::Retry { delay, error } => {
            queries::RetryJob::builder()
                .delay_ms(millis(*delay))
                .error(error)
                .id(id)
                .attempts(attempts)
                .build()
                .execute(client)
                .await?
        }
        Outcome::Failed { error } => {
            queries::FailJob::builder()
                .error(error)
                .id(id)
                .attempts(attempts)
                .build()
                .execute(client)
                .await?
        }
    };
    Ok(updated > 0)
}
