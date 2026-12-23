use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use crate::plan::{checksum, index_by_name, plan, quote_identifier};
use crate::{Error, Migration, Migrator, TransactionKind};

impl Migrator for Connection {
    type Error = Error<rusqlite::Error>;

    /// [`TransactionKind::InTx`] のマイグレーションは、IMMEDIATE のトランザクションで実行する。
    /// トランザクションの中で記録をもう一度読み、ほかのコネクションが先に適用していれば飛ばす。
    ///
    /// 同じ DB に複数のコネクションから同時にマイグレーションしてもよい。後の実行は、書き込みのロックを
    /// [`Connection::busy_timeout`] の間だけ待つ。それより長くかかるマイグレーションがあれば、待つ時間を延ばす。
    fn migrate(&mut self, table: &str, migrations: &[Migration]) -> Result<(), Self::Error> {
        let by_name = index_by_name(migrations)?;
        let table = quote_identifier(table);
        self.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                name TEXT PRIMARY KEY,
                checksum TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )"
        ))
        .map_err(Error::History)?;
        let applied = self
            .prepare(&format!("SELECT name, checksum FROM {table}"))
            .and_then(|mut stmt| {
                stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<(String, String)>>>()
            })
            .map_err(Error::History)?;
        let select_checksum = format!("SELECT checksum FROM {table} WHERE name = ?1");
        let insert_history = format!("INSERT INTO {table} (name, checksum) VALUES (?1, ?2)");

        for migration in plan(by_name, &applied)? {
            let name: &str = &migration.name;
            let failed = |source| Error::Migration {
                name: name.to_owned(),
                source,
            };
            let sum = checksum(&migration.query);
            match migration.tx_kind {
                TransactionKind::InTx => {
                    let tx = self
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(Error::History)?;
                    if is_recorded(&tx, &select_checksum, name, &sum)? {
                        continue;
                    }
                    tx.execute_batch(&migration.query).map_err(failed)?;
                    tx.execute(&insert_history, (name, &sum))
                        .map_err(Error::History)?;
                    tx.commit().map_err(failed)?;
                }
                TransactionKind::Preserve => {
                    if is_recorded(self, &select_checksum, name, &sum)? {
                        continue;
                    }
                    self.execute_batch(&migration.query).map_err(failed)?;
                    self.execute(&insert_history, (name, &sum))
                        .map_err(Error::History)?;
                }
            }
        }
        Ok(())
    }
}

/// `name` が `sum` のチェックサムで記録済みなら `true` を返す。違うチェックサムで記録済みなら [`Error::ChecksumMismatch`] を返す。
fn is_recorded(
    conn: &Connection,
    select_checksum: &str,
    name: &str,
    sum: &str,
) -> Result<bool, Error<rusqlite::Error>> {
    let recorded: Option<String> = conn
        .query_row(select_checksum, [name], |row| row.get(0))
        .optional()
        .map_err(Error::History)?;
    match recorded {
        None => Ok(false),
        Some(recorded) if recorded == sum => Ok(true),
        Some(_) => Err(Error::ChecksumMismatch {
            name: name.to_owned(),
        }),
    }
}
