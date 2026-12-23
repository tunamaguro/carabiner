use std::collections::BTreeMap;

use tokio_postgres::Client;

use crate::plan::{checksum, fnv1a, index_by_name, plan, quote_identifier};
use crate::{AsyncMigrator, Error, Migration, TransactionKind};

impl AsyncMigrator for Client {
    type Error = Error<tokio_postgres::Error>;

    /// 同じ DB に複数のプロセスが同時にマイグレーションしてもよい。
    /// 実行の間は、`table` から決まるキーでセッションのアドバイザリーロックを持ち、一度に一つずつ進める。
    ///
    /// PgBouncer のトランザクションプーリングを通すと、セッションのアドバイザリーロックで排他できない。
    /// マイグレーションは DB に直接つないだコネクションで実行する。
    ///
    /// 返る future を最後まで待たずに捨てたときは、ロックを外していないので、`Client` も捨てる。
    async fn migrate(&mut self, table: &str, migrations: &[Migration]) -> Result<(), Self::Error> {
        let by_name = index_by_name(migrations)?;
        let lock_key = fnv1a(table.as_bytes()).cast_signed();
        self.execute("SELECT pg_advisory_lock($1)", &[&lock_key])
            .await
            .map_err(Error::History)?;
        let result = migrate_locked(self, &quote_identifier(table), by_name).await;
        let unlocked = self
            .execute("SELECT pg_advisory_unlock($1)", &[&lock_key])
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
    table: &str,
    by_name: BTreeMap<&str, &Migration>,
) -> Result<(), Error<tokio_postgres::Error>> {
    client
        .batch_execute(&format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                name TEXT PRIMARY KEY,
                checksum TEXT NOT NULL,
                applied_at TIMESTAMPTZ NOT NULL DEFAULT now()
            )"
        ))
        .await
        .map_err(Error::History)?;
    let applied = client
        .query(&format!("SELECT name, checksum FROM {table}"), &[])
        .await
        .and_then(|rows| {
            rows.iter()
                .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
                .collect::<Result<Vec<(String, String)>, _>>()
        })
        .map_err(Error::History)?;
    let insert_history = format!("INSERT INTO {table} (name, checksum) VALUES ($1, $2)");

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
                tx.execute(&insert_history, &[&name, &sum])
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
                    .execute(&insert_history, &[&name, &sum])
                    .await
                    .map_err(Error::History)?;
            }
        }
    }
    Ok(())
}
