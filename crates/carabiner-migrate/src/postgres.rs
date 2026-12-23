use std::collections::BTreeMap;

use tokio_postgres::Client;

use crate::plan::{checksum, index_by_name, plan};
use crate::{AsyncMigrator, Error, Migration, TransactionKind};

/// 実行中ずっと持つアドバイザリーロックの鍵。ASCII の "carabinr"。
const LOCK_KEY: i64 = 0x6361_7261_6269_6e72;

const CREATE_HISTORY: &str = "CREATE TABLE IF NOT EXISTS schema_migrations (
    name TEXT PRIMARY KEY,
    checksum TEXT NOT NULL,
    applied_at TIMESTAMPTZ NOT NULL DEFAULT now()
)";

const INSERT_HISTORY: &str = "INSERT INTO schema_migrations (name, checksum) VALUES ($1, $2)";

impl AsyncMigrator for Client {
    type Error = Error<tokio_postgres::Error>;

    /// 同じ DB に複数のプロセスが同時にマイグレーションしてもよい。
    /// 実行の間はセッションのアドバイザリーロックを持ち、一度に一つずつ進める。
    async fn migrate(&mut self, migrations: &[Migration]) -> Result<(), Self::Error> {
        let by_name = index_by_name(migrations)?;
        self.execute("SELECT pg_advisory_lock($1)", &[&LOCK_KEY])
            .await
            .map_err(Error::History)?;
        let result = migrate_locked(self, by_name).await;
        let unlocked = self
            .execute("SELECT pg_advisory_unlock($1)", &[&LOCK_KEY])
            .await;
        match (result, unlocked) {
            (Err(e), _) => Err(e),
            (Ok(()), Err(e)) => Err(Error::History(e)),
            (Ok(()), Ok(_)) => Ok(()),
        }
    }
}

async fn migrate_locked(
    client: &mut Client,
    by_name: BTreeMap<&str, &Migration>,
) -> Result<(), Error<tokio_postgres::Error>> {
    client
        .batch_execute(CREATE_HISTORY)
        .await
        .map_err(Error::History)?;
    let applied = client
        .query("SELECT name, checksum FROM schema_migrations", &[])
        .await
        .and_then(|rows| {
            rows.iter()
                .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
                .collect::<Result<Vec<(String, String)>, _>>()
        })
        .map_err(Error::History)?;

    for migration in plan(by_name, &applied)? {
        let name: &str = &migration.name;
        let failed = |source| Error::Migration {
            name: name.to_owned(),
            source,
        };
        let sum = checksum(&migration.query);
        match migration.tx_kind {
            TransactionKind::InTx => {
                let tx = client.transaction().await.map_err(Error::History)?;
                tx.batch_execute(&migration.query).await.map_err(failed)?;
                tx.execute(INSERT_HISTORY, &[&name, &sum])
                    .await
                    .map_err(Error::History)?;
                tx.commit().await.map_err(failed)?;
            }
            TransactionKind::Preserve => {
                client
                    .batch_execute(&migration.query)
                    .await
                    .map_err(failed)?;
                client
                    .execute(INSERT_HISTORY, &[&name, &sum])
                    .await
                    .map_err(Error::History)?;
            }
        }
    }
    Ok(())
}
