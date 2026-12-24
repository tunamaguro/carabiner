use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::task::Poll;
use std::time::Duration;

use tokio_postgres::types::ToSql;

use crate::{AheadBehavior, AppliedMigration, TransactionKind};
pub use crate::{AsyncMigrator, Error};

const LOCK_RETRY_INTERVAL: Duration = Duration::from_secs(1);

pub struct PgMigrator<'a> {
    conn: &'a mut tokio_postgres::Client,
    table_name: Cow<'a, str>,
    lock_retry_count: Option<u32>,
    ahead_behavior: AheadBehavior,
}

impl<'a> PgMigrator<'a> {
    pub const fn new(conn: &'a mut tokio_postgres::Client) -> Self {
        Self {
            conn,
            table_name: Cow::Borrowed(crate::DEFAULT_TABLE_NAME),
            lock_retry_count: Some(50),
            ahead_behavior: AheadBehavior::Ignore,
        }
    }

    /// 適用履歴を記録するテーブルの名前を変える
    pub fn table_name(self, table_name: impl Into<Cow<'a, str>>) -> Self {
        Self {
            table_name: table_name.into(),
            ..self
        }
    }

    /// ロックを取れなかったときに再試行する回数を変える
    ///
    /// `Some(0)`は再試行せずにエラーを返し、`None`は取れるまで無限に待つ。
    pub fn lock_retry_count(self, lock_retry_count: Option<u32>) -> Self {
        Self {
            lock_retry_count,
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

    /// アドバイザリロックを取ってから`f`を実行し、終わったらロックを解放する
    ///
    /// `f`がエラーを返しても、panicしても解放する。
    /// ただし、このFutureを途中でdropした場合は解放できない。
    async fn with_lock(
        &mut self,
        f: impl AsyncFnOnce(&mut tokio_postgres::Client) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.lock().await?;

        let result = {
            let mut fut = std::pin::pin!(f(self.conn));
            // panicしたFutureは二度とpollせず、解放後にpanicを再開するため、
            // 壊れた状態を観測することはない
            std::future::poll_fn(|cx| {
                match catch_unwind(AssertUnwindSafe(|| fut.as_mut().poll(cx))) {
                    Ok(poll) => poll.map(Ok),
                    Err(payload) => Poll::Ready(Err(payload)),
                }
            })
            .await
        };

        let unlocked = self.unlock().await;

        // `f`も失敗したときは、原因である`f`のエラーやpanicを優先する
        if let (Err(_) | Ok(Err(_)), Err(e)) = (&result, &unlocked) {
            tracing::error!(error = ?e, "failed to release migration lock");
        }
        match result {
            Ok(result) => result.and_then(|value| unlocked.map(|()| value)),
            Err(payload) => resume_unwind(payload),
        }
    }

    /// セッション単位のアドバイザリロックを取る
    ///
    /// 取れなければ`lock_retry_count`に従って再試行する。
    #[tracing::instrument(skip_all)]
    async fn lock(&self) -> Result<(), Error> {
        let mut remaining_retries: Option<u32> = self.lock_retry_count;

        // `pg_advisory_lock`で待つと、待っている間もスナップショットを保持し続ける。
        // ロックの保持側が`CREATE INDEX CONCURRENTLY`を実行するとその解放を待つため、
        // デッドロックになる。これを避けるためにポーリングする
        loop {
            let locked: bool = self
                .conn
                .query_one("SELECT pg_try_advisory_lock($1)", &[&self.lock_key()])
                .await
                .and_then(|row| row.try_get(0))
                .map_err(Error::database_error)?;
            if locked {
                return Ok(());
            }
            match &mut remaining_retries {
                Some(0) => {
                    return Err(Error::database_error(
                        "another migration is running: number of lock retries exceeded",
                    ));
                }
                Some(n) => *n -= 1,
                None => {}
            }
            tracing::debug!(table_name = %self.table_name, "waiting for migration lock");
            tokio::time::sleep(LOCK_RETRY_INTERVAL).await;
        }
    }

    /// `lock`で取ったロックを解放する
    #[tracing::instrument(skip_all)]
    async fn unlock(&self) -> Result<(), Error> {
        let released: bool = self
            .conn
            .query_one("SELECT pg_advisory_unlock($1)", &[&self.lock_key()])
            .await
            .and_then(|row| row.try_get(0))
            .map_err(Error::database_error)?;
        if !released {
            return Err(Error::database_error(
                "the lock was not held when releasing it",
            ));
        }
        Ok(())
    }

    fn lock_key(&self) -> i64 {
        crate::fnv_1a(self.table_name.as_bytes()).cast_signed()
    }

    /// 適用履歴をversionの昇順で取得する
    ///
    /// 履歴テーブルがなければ作り、空の履歴を返す。
    /// 同時に作成しないよう、ロックを取ってから呼ぶこと。
    /// `table`には引用符で囲んだテーブル名を渡す。
    #[tracing::instrument(skip_all)]
    async fn load_history(
        conn: &tokio_postgres::Client,
        table: &str,
    ) -> Result<Vec<AppliedMigration>, Error> {
        conn.batch_execute(&format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                version BIGINT PRIMARY KEY,
                description TEXT NOT NULL,
                checksum BIGINT NOT NULL
            )"
        ))
        .await
        .map_err(Error::database_error)?;

        conn.query(
            &format!("SELECT version, description, checksum FROM {table} ORDER BY version"),
            &[],
        )
        .await
        .map_err(Error::database_error)?
        .iter()
        .map(|row| {
            Ok(AppliedMigration {
                version: row.try_get("version")?,
                description: row.try_get("description")?,
                checksum: row.try_get("checksum")?,
            })
        })
        .collect::<Result<_, tokio_postgres::Error>>()
        .map_err(Error::database_error)
    }

    /// 未適用のマイグレーションを先頭から順に適用し、一つごとに履歴へ記録する
    ///
    /// 途中で失敗したら、そこで止める。それより前のものは適用済みのまま残る。
    /// `table`には引用符で囲んだテーブル名を渡す。
    #[tracing::instrument(skip_all)]
    async fn apply_pending(
        conn: &mut tokio_postgres::Client,
        table: &str,
        pending: &[crate::Migration],
    ) -> Result<(), Error> {
        let insert =
            format!("INSERT INTO {table} (version, description, checksum) VALUES ($1, $2, $3)");

        for migration in pending {
            tracing::info!(
                version = migration.version,
                description = %migration.description,
                "applying migration"
            );
            let checksum = migration.query_checksum();
            let record: [&(dyn ToSql + Sync); 3] =
                [&migration.version, &&*migration.description, &checksum];

            match migration.tx_kind {
                TransactionKind::InTx => {
                    let tx = conn.transaction().await.map_err(Error::database_error)?;
                    tx.batch_execute(&migration.query)
                        .await
                        .map_err(Error::database_error)?;
                    tx.execute(&insert, &record)
                        .await
                        .map_err(Error::database_error)?;
                    tx.commit().await.map_err(Error::database_error)?;
                }
                // クエリと記録を不可分にできないため、間で失敗すると適用済みでも記録が残らない
                TransactionKind::Preserve => {
                    conn.batch_execute(&migration.query)
                        .await
                        .map_err(Error::database_error)?;
                    conn.execute(&insert, &record)
                        .await
                        .map_err(Error::database_error)?;
                }
            }
        }
        Ok(())
    }
}

impl AsyncMigrator for PgMigrator<'_> {
    #[tracing::instrument(skip_all)]
    async fn run_migrate(&mut self, migrations: &[crate::Migration]) -> Result<(), Error> {
        crate::Migrations(migrations).check_valid()?;

        let table = format!("\"{}\"", self.table_name.replace('"', "\"\""));
        let ahead_behavior = self.ahead_behavior;
        self.with_lock(async |conn| {
            let applied = Self::load_history(conn, &table).await?;
            match crate::compare(migrations, &applied) {
                crate::MigrationState::UpToDate => {
                    tracing::debug!("all migrations are up to date");
                    Ok(())
                }
                crate::MigrationState::Pending(pending) => {
                    Self::apply_pending(conn, &table, pending).await
                }
                crate::MigrationState::Ahead(ahead) => {
                    let latest = &ahead[ahead.len() - 1];
                    match ahead_behavior {
                        AheadBehavior::Ignore => {
                            tracing::warn!(
                                version = latest.version,
                                description = %latest.description,
                                "database is newer than the latest local migration"
                            );
                            Ok(())
                        }
                        AheadBehavior::Error => Err(Error::invalid_migration(format!(
                            "database is already migrated to `{}_{}`, which is newer than the latest local migration. \
                             update the application",
                            latest.version, latest.description
                        ))),
                    }
                }
                crate::MigrationState::Diverged { local, applied } => {
                    Err(Error::diverged_migration(&local[0], &applied[0]))
                }
            }
        })
        .await
    }
}
