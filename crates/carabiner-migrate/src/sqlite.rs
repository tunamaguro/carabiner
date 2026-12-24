use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::migrator::{
    AppliedMigration, Conflict, ConflictKind, Error, Migrator, Reason, fnv1a, judge,
};
use crate::{Config, Migration, TransactionKind};

impl Migrator for Connection {
    /// マイグレーションごとに `BEGIN IMMEDIATE` で書き込みのロックを取り、その中で履歴を読み直す。
    /// ほかのコネクションが先に適用していれば飛ばす。
    ///
    /// [`TransactionKind::Preserve`] はロックを持たずに実行するので、同時の実行が同じマイグレーションを二度実行することがある。
    fn migrate(&mut self, config: &Config<'_>, migrations: &[Migration]) -> Result<(), Error> {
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

        let table = format!("\"{}\"", config.table.replace('"', "\"\""));
        self.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                checksum INTEGER NOT NULL,
                applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )"
        ))
        .map_err(Error::database)?;
        let applied = self
            .prepare(&format!(
                "SELECT version, description, checksum FROM {table}"
            ))
            .and_then(|mut stmt| {
                stmt.query_map([], |row| {
                    Ok(AppliedMigration {
                        version: row.get(0)?,
                        description: row.get(1)?,
                        checksum: row.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(Error::database)?;
        let select_recorded =
            format!("SELECT description, checksum FROM {table} WHERE version = ?1");
        let insert_history =
            format!("INSERT INTO {table} (version, description, checksum) VALUES (?1, ?2, ?3)");

        for migration in judge(config.ahead, &sorted, applied)
            .map_err(|conflicts| Error(Reason::Conflict(conflicts)))?
        {
            let version = migration.version;
            let description: &str = &migration.description;
            let failed = |source: rusqlite::Error| {
                Error(Reason::Migration {
                    version,
                    description: description.to_owned(),
                    source: Box::new(source),
                })
            };
            let sum = fnv1a(&migration.query);
            // `tx` がある間は、`self` で実行するクエリもこのトランザクションに入る。
            let tx = match migration.tx_kind {
                TransactionKind::InTx => Some(
                    Transaction::new_unchecked(self, TransactionBehavior::Immediate)
                        .map_err(Error::database)?,
                ),
                TransactionKind::Preserve => None,
            };
            let recorded: Option<(String, i64)> = self
                .query_row(&select_recorded, [version], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()
                .map_err(Error::database)?;
            match recorded {
                Some((recorded, recorded_sum))
                    if recorded == description && recorded_sum == sum =>
                {
                    continue;
                }
                Some((recorded, _)) => {
                    return Err(Error(Reason::Conflict(vec![Conflict {
                        version,
                        description: description.to_owned(),
                        kind: ConflictKind::Changed { recorded },
                    }])));
                }
                None => {}
            }
            self.execute_batch(&migration.query).map_err(failed)?;
            self.execute(&insert_history, (version, description, sum))
                .map_err(Error::database)?;
            if let Some(tx) = tx {
                tx.commit().map_err(failed)?;
            }
        }
        Ok(())
    }
}
