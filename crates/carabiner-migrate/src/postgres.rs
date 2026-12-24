use std::time::Duration;

use tokio_postgres::Client;

use crate::migrator::{AppliedMigration, AsyncMigrator, Error, Reason, fnv1a, judge};
use crate::{Config, Migration, TransactionKind};

impl AsyncMigrator for Client {
    /// `migrate` の間、`table` から決まるキーでセッションのアドバイザリーロックを持ち、一度に一つずつ進める。
    ///
    /// ロックは `pg_try_advisory_lock` を繰り返して待つ。`pg_advisory_lock` で待つと、待つ側の文が
    /// ロックを持つ側の `CREATE INDEX CONCURRENTLY` を止め、デッドロックとして検出される。
    async fn migrate(
        &mut self,
        config: &Config<'_>,
        migrations: &[Migration],
    ) -> Result<(), Error> {
        let mut sorted: Vec<&Migration> = migrations.iter().collect();
        sorted.sort_by_key(|m| m.version);
        if let Some(pair) = sorted
            .windows(2)
            .find(|pair| pair[0].version == pair[1].version)
        {
            return Err(Error(Reason::DuplicateVersion {
                version: pair[0].version,
            }));
        }

        let lock_key = fnv1a(config.table);
        loop {
            let locked: bool = self
                .query_one("SELECT pg_try_advisory_lock($1)", &[&lock_key])
                .await
                .and_then(|row| row.try_get(0))
                .map_err(Error::database)?;
            if locked {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        let result: Result<(), Error> = async {
            let table = format!("\"{}\"", config.table.replace('"', "\"\""));
            self.batch_execute(&format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    version BIGINT PRIMARY KEY,
                    description TEXT NOT NULL,
                    checksum BIGINT NOT NULL,
                    applied_at TIMESTAMPTZ NOT NULL DEFAULT now()
                )"
            ))
            .await
            .map_err(Error::database)?;
            let applied = self
                .query(
                    &format!("SELECT version, description, checksum FROM {table}"),
                    &[],
                )
                .await
                .and_then(|rows| {
                    rows.iter()
                        .map(|row| {
                            Ok(AppliedMigration {
                                version: row.try_get(0)?,
                                description: row.try_get(1)?,
                                checksum: row.try_get(2)?,
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .map_err(Error::database)?;
            let insert_history =
                format!("INSERT INTO {table} (version, description, checksum) VALUES ($1, $2, $3)");

            for migration in judge(config.ahead, &sorted, applied)
                .map_err(|conflicts| Error(Reason::Conflict(conflicts)))?
            {
                let description: &str = &migration.description;
                let failed = |source: tokio_postgres::Error| {
                    Error(Reason::Migration {
                        version: migration.version,
                        description: description.to_owned(),
                        source: Box::new(source),
                    })
                };
                let sum = fnv1a(&migration.query);
                match migration.tx_kind {
                    TransactionKind::InTx => {
                        let tx = self.transaction().await.map_err(Error::database)?;
                        tx.batch_execute(&migration.query).await.map_err(failed)?;
                        tx.execute(&insert_history, &[&migration.version, &description, &sum])
                            .await
                            .map_err(Error::database)?;
                        tx.commit().await.map_err(failed)?;
                    }
                    TransactionKind::Preserve => {
                        self.batch_execute(&migration.query).await.map_err(failed)?;
                        self.execute(&insert_history, &[&migration.version, &description, &sum])
                            .await
                            .map_err(Error::database)?;
                    }
                }
            }
            Ok(())
        }
        .await;

        let unlocked = self
            .execute("SELECT pg_advisory_unlock($1)", &[&lock_key])
            .await;
        result.and(unlocked.map(drop).map_err(Error::database))
    }
}
