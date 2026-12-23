use rusqlite::{Connection, TransactionBehavior};

use crate::plan::{checksum, index_by_name, plan};
use crate::{Error, Migration, Migrator, TransactionKind};

const CREATE_HISTORY: &str = "CREATE TABLE IF NOT EXISTS schema_migrations (
    name TEXT PRIMARY KEY,
    checksum TEXT NOT NULL,
    applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
)";

const INSERT_HISTORY: &str = "INSERT INTO schema_migrations (name, checksum) VALUES (?1, ?2)";

impl Migrator for Connection {
    type Error = Error<rusqlite::Error>;

    /// [`TransactionKind::InTx`] のマイグレーションは、IMMEDIATE のトランザクションで実行する。
    fn migrate(&mut self, migrations: &[Migration]) -> Result<(), Self::Error> {
        let by_name = index_by_name(migrations)?;
        self.execute_batch(CREATE_HISTORY).map_err(Error::History)?;
        let applied = self
            .prepare("SELECT name, checksum FROM schema_migrations")
            .and_then(|mut stmt| {
                stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<(String, String)>>>()
            })
            .map_err(Error::History)?;

        for migration in plan(by_name, &applied)? {
            let name: &str = &migration.name;
            let failed = |source| Error::Migration {
                name: name.to_owned(),
                source,
            };
            let row = (name, checksum(&migration.query));
            match migration.tx_kind {
                TransactionKind::InTx => {
                    let tx = self
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(Error::History)?;
                    tx.execute_batch(&migration.query).map_err(failed)?;
                    tx.execute(INSERT_HISTORY, row).map_err(Error::History)?;
                    tx.commit().map_err(failed)?;
                }
                TransactionKind::Preserve => {
                    self.execute_batch(&migration.query).map_err(failed)?;
                    self.execute(INSERT_HISTORY, row).map_err(Error::History)?;
                }
            }
        }
        Ok(())
    }
}
