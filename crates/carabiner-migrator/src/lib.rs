use std::borrow::Cow;
mod error;
pub use error::Error;
mod postgres;
pub use postgres::PgMigrator;

const DEFAULT_TABLE_NAME: &str = "carabiner_migrations";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransactionKind {
    /// トランザクションを発行してその中でマイグレーションする
    #[default]
    InTx,
    /// 与えられたコネクションを使ってマイグレーションする
    Preserve,
}

/// 手元にない新しいマイグレーションが、DBに適用済みだったときの挙動
///
/// 新しい版のアプリがマイグレーションしたDBに、古い版のアプリが接続したときなどに起こる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AheadBehavior {
    /// 警告をログに出し、何も適用せずに正常終了する
    #[default]
    Ignore,
    /// エラーを返す
    Error,
}

#[derive(Debug, Clone)]
pub struct Migration {
    /// マイグレーションの識別子。適用は数として小さい順に行う。
    pub version: i64,
    pub description: Cow<'static, str>,
    pub query: Cow<'static, str>,
    pub tx_kind: TransactionKind,
}

impl Migration {
    pub(crate) fn query_checksum(&self) -> i64 {
        let hash = fnv_1a(self.query.as_bytes());
        hash.cast_signed()
    }
}

pub trait Migrator {
    fn run_migrate(&mut self, migrations: &[Migration]) -> Result<(), Error>;
}

pub trait AsyncMigrator {
    fn run_migrate(
        &mut self,
        migrations: &[Migration],
    ) -> impl std::future::Future<Output = Result<(), Error>> + Send;
}

#[derive(Debug)]
struct AppliedMigration {
    pub(crate) version: i64,
    pub(crate) description: String,
    pub(crate) checksum: i64,
}

impl PartialEq<AppliedMigration> for Migration {
    fn eq(&self, other: &AppliedMigration) -> bool {
        let version = self.version == other.version;
        let description = self.description == other.description;
        let checksum = self.query_checksum() == other.checksum;
        version && description && checksum
    }
}

const fn fnv_1a(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    let mut hash = OFFSET_BASIS;
    let mut i = 0;
    // `for` は Iterator のトレイトメソッドを呼ぶため、stable の const fn では使えない
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(PRIME);
        i += 1;
    }
    hash
}

pub(crate) enum MigrationState<'a> {
    /// すべてのマイグレーションが適用済み
    UpToDate,
    /// 手元のマイグレーションに未適用あり
    Pending(&'a [Migration]),
    /// DBの方が新しい
    Ahead(&'a [AppliedMigration]),
    /// 分岐している
    Diverged {
        local: &'a [Migration],
        applied: &'a [AppliedMigration],
    },
}

fn compare<'a>(local: &'a [Migration], applied: &'a [AppliedMigration]) -> MigrationState<'a> {
    let n = local
        .iter()
        .zip(applied)
        .take_while(|(l, a)| l == a)
        .count();
    match (&local[n..], &applied[n..]) {
        ([], []) => MigrationState::UpToDate,
        (pending, []) => MigrationState::Pending(pending),
        ([], ahead) => MigrationState::Ahead(ahead),
        (local, applied) => MigrationState::Diverged { local, applied },
    }
}

struct Migrations<'a>(&'a [Migration]);

impl Migrations<'_> {
    fn check_valid(&self) -> Result<(), Error> {
        if !self.0.is_sorted_by(|a, b| a.version <= b.version) {
            return Err(Error::invalid_migration(
                "unsorted migration. please sort by version",
            ));
        }

        if let Some([a, b]) = self
            .0
            .array_windows::<2>()
            .find(|[a, b]| a.version == b.version)
        {
            return Err(Error::invalid_migration(format!(
                "`{}_{}` and `{}_{}` have duplicate version.",
                a.version, a.description, b.version, b.description
            )));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migration(version: i64) -> Migration {
        Migration {
            version,
            description: "test".into(),
            query: "SELECT 1".into(),
            tx_kind: TransactionKind::InTx,
        }
    }

    #[test]
    fn check_valid_accepts_ascending_versions() {
        let migrations = [migration(1), migration(2), migration(10)];

        assert!(Migrations(&migrations).check_valid().is_ok());
    }

    #[test]
    fn check_valid_rejects_unsorted_versions() {
        let migrations = [migration(1), migration(3), migration(2)];

        assert!(Migrations(&migrations).check_valid().is_err());
    }

    #[test]
    fn check_valid_rejects_duplicate_versions() {
        let migrations = [migration(1), migration(2), migration(2)];

        assert!(Migrations(&migrations).check_valid().is_err());
    }
}
