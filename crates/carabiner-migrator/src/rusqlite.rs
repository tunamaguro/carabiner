use rusqlite::OptionalExtension;

use crate::{
    AheadBehavior, AppliedMigration, Error, Migration, MigrationState, Migrator, TransactionKind,
};

/// SQLiteのマイグレーションを実行する
///
/// 実行中は外部キー制約を無効にするため、`ON DELETE CASCADE`などは動作しない。
/// 接続の外部キー制約が有効なら、[`TransactionKind::InTx`]の適用後に外部キー違反を検査する。
/// 違反があればロールバックし、エラーを返す。
pub struct RusqliteMigrator<'a> {
    conn: &'a mut rusqlite::Connection,
    table_name: std::borrow::Cow<'a, str>,
    ahead_behavior: AheadBehavior,
}

impl<'a> RusqliteMigrator<'a> {
    pub const fn new(conn: &'a mut rusqlite::Connection) -> Self {
        RusqliteMigrator {
            conn,
            table_name: std::borrow::Cow::Borrowed(crate::DEFAULT_TABLE_NAME),
            ahead_behavior: AheadBehavior::Ignore,
        }
    }
    /// 適用履歴を記録するテーブルの名前を変える
    pub fn table_name(self, table_name: impl Into<std::borrow::Cow<'a, str>>) -> Self {
        Self {
            table_name: table_name.into(),
            ..self
        }
    }
    /// 手元にない新しいマイグレーションが、DBに適用済みだったときの挙動を変える。
    pub fn ahead_behavior(self, ahead_behavior: AheadBehavior) -> Self {
        Self {
            ahead_behavior,
            ..self
        }
    }
    #[tracing::instrument(skip_all)]
    fn load_history(
        conn: &rusqlite::Connection,
        quoted_table: &str,
    ) -> Result<Vec<AppliedMigration>, rusqlite::Error> {
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {quoted_table} (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                checksum INTEGER NOT NULL
            )"
        ))?;

        let mut stmt = conn.prepare(&format!(
            "SELECT version, description, checksum FROM {quoted_table} ORDER BY version"
        ))?;
        let rows = stmt.query([])?;
        rows.mapped(|r| {
            Ok(AppliedMigration {
                version: r.get("version")?,
                description: r.get("description")?,
                checksum: r.get("checksum")?,
            })
        })
        .collect::<Result<Vec<_>, _>>()
    }

    #[tracing::instrument(skip_all)]
    fn apply_next(
        &mut self,
        quoted_table: &str,
        migrations: &[Migration],
        check_foreign_keys: bool,
    ) -> Result<bool, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        let applied = Self::load_history(&tx, quoted_table)?;
        let next = match crate::compare(migrations, &applied) {
            MigrationState::UpToDate => {
                tracing::debug!("all migrations are up to date");
                return Ok(false);
            }
            MigrationState::Pending(pending) => &pending[0],
            MigrationState::Ahead(ahead) => {
                let latest = &ahead[ahead.len() - 1];
                return match self.ahead_behavior {
                    AheadBehavior::Ignore => {
                        tracing::warn!(
                            version = latest.version,
                            description = %latest.description,
                            "database is newer than the latest local migration"
                        );
                        Ok(false)
                    }
                    AheadBehavior::Error => Err(Error::invalid_migration(format!(
                        "database is already migrated to `{}_{}`, which is newer than the latest local migration. \
                         update the application",
                        latest.version, latest.description
                    ))),
                };
            }
            MigrationState::Diverged { local, applied } => {
                return Err(Error::diverged_migration(&local[0], &applied[0]));
            }
        };

        tracing::info!(
            version = next.version,
            description = %next.description,
            "applying migration"
        );
        let insert = format!(
            "INSERT INTO {quoted_table} (version, description, checksum) VALUES (?1, ?2, ?3)"
        );
        let record = (next.version, &*next.description, next.query_checksum());

        if next.tx_kind == TransactionKind::Preserve {
            tx.commit()?;
            self.conn.execute_batch(&next.query)?;
            self.conn.execute(&insert, record)?;
            return Ok(true);
        }

        tx.execute_batch(&next.query)?;

        if check_foreign_keys {
            let violation: Option<(String, String)> = tx
                .query_row(
                    "SELECT \"table\", parent FROM pragma_foreign_key_check",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((child, parent)) = violation {
                return Err(Error::invalid_migration(format!(
                    "`{}_{}` was rolled back because `{child}` has rows \
                     that refer to missing rows of `{parent}`",
                    next.version, next.description
                )));
            }
        }

        tx.execute(&insert, record)?;
        tx.commit()?;
        Ok(true)
    }
}

impl Migrator for RusqliteMigrator<'_> {
    #[tracing::instrument(skip_all)]
    fn run_migrate(&mut self, migrations: &[Migration]) -> Result<(), Error> {
        crate::Migrations(migrations).check_valid()?;
        let quoted_table = format!("\"{}\"", self.table_name.replace('"', "\"\""));

        let foreign_keys: bool = self
            .conn
            .pragma_query_value(None, "foreign_keys", |r| r.get(0))?;

        // `PRAGMA foreign_keys`はトランザクションの中では無視されるため、外で切り替える
        self.conn.pragma_update(None, "foreign_keys", false)?;

        let result = loop {
            match self.apply_next(&quoted_table, migrations, foreign_keys) {
                Ok(true) => {}
                Ok(false) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        let restored = self.conn.pragma_update(None, "foreign_keys", foreign_keys);
        result?;
        restored?;

        Ok(())
    }
}

impl From<rusqlite::Error> for crate::Error {
    fn from(value: rusqlite::Error) -> Self {
        crate::Error::database_error(value)
    }
}
