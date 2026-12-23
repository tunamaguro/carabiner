//! 上り方向だけのスキーマのマイグレーション。
//!
//! マイグレーションは [`Migration::name`] で識別し、名前の文字列順に適用する。
//! 適用したマイグレーションは、呼び出す側が名前を決める履歴の表に、名前とクエリのチェックサムを記録する。
//! 誤ったマイグレーションは書き換えずに、直すマイグレーションを新しく足す。
//! 適用済みのクエリを書き換えると、チェックサムが合わずに失敗する。
//!
//! ドライバーは feature で有効にする。
//!
//! - `rusqlite`: `rusqlite::Connection` の [`Migrator`]
//! - `tokio-postgres`: `tokio_postgres::Client` の [`AsyncMigrator`]

use std::borrow::Cow;
use std::fmt;

pub use carabiner_migrate_macro::embed_migrations;

#[cfg(any(feature = "rusqlite", feature = "tokio-postgres"))]
mod plan;
#[cfg(feature = "tokio-postgres")]
mod postgres;
#[cfg(feature = "rusqlite")]
mod sqlite;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionKind {
    /// トランザクション中で実行する。クエリと履歴の行は一緒にコミットされる。
    InTx,
    /// 与えられたコネクションをそのまま使う。
    ///
    /// トランザクションの中で実行できないクエリ（SQLite の `VACUUM`、PostgreSQL の
    /// `CREATE INDEX CONCURRENTLY` など）に使う。クエリを実行したあとで履歴の行を書くので、
    /// その間で止まると次の実行でもう一度実行される。何度実行しても壊れないクエリにする。
    ///
    /// PostgreSQL は、複数の文を含むクエリを一つのトランザクションとして実行する。
    /// `CREATE INDEX CONCURRENTLY` は、それだけを一つのマイグレーションにする。
    ///
    /// SQLite では書き込みのロックを持たずに実行するので、同時に二つの実行が同じマイグレーションを実行することがある。
    ///
    /// [`embed_migrations!`] では、1 行目が `-- no-transaction` のファイルがこれになる。
    Preserve,
}

#[derive(Debug, Clone)]
pub struct Migration {
    pub query: Cow<'static, str>,
    /// マイグレーションの識別子。適用はこの文字列の順に行う。
    pub name: Cow<'static, str>,
    pub tx_kind: TransactionKind,
}

/// 同期でマイグレーションする。
pub trait Migrator {
    type Error: std::error::Error + Send + Sync + 'static;
    /// まだ適用していないマイグレーションを、名前の順に適用する。
    ///
    /// `migrations` の並びは問わない。適用済みとして記録されていて `migrations` にない名前は無視する。
    ///
    /// `table` は履歴の表の名前（例: `schema_migrations`）。ない場合は作る。
    /// 識別子として引用符で囲むので、文字列がそのまま一つの表の名前になる。`.` でスキーマは指定できない。
    fn migrate(&mut self, table: &str, migrations: &[Migration]) -> Result<(), Self::Error>;
}

/// 非同期でマイグレーションする。
pub trait AsyncMigrator {
    type Error: std::error::Error + Send + Sync + 'static;
    /// まだ適用していないマイグレーションを、名前の順に適用する。
    ///
    /// `migrations` の並びは問わない。適用済みとして記録されていて `migrations` にない名前は無視する。
    ///
    /// `table` は履歴の表の名前（例: `schema_migrations`）。ない場合は作る。
    /// 識別子として引用符で囲むので、文字列がそのまま一つの表の名前になる。`.` でスキーマは指定できない。
    fn migrate(
        &mut self,
        table: &str,
        migrations: &[Migration],
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// マイグレーションの失敗。`E` はドライバーのエラー。
#[derive(Debug)]
pub enum Error<E> {
    /// 同じ名前のマイグレーションが二つ以上ある。DB には何もしていない。
    DuplicateName { name: String },
    /// 適用済みのマイグレーションのクエリが、適用したあとで書き換えられた。
    ChecksumMismatch { name: String },
    /// マイグレーションのクエリが失敗した。
    Migration { name: String, source: E },
    /// 履歴の表を読み書きできなかった。
    History(E),
}

impl<E> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateName { name } => write!(f, "migration {name} is listed more than once"),
            Self::ChecksumMismatch { name } => {
                write!(f, "migration {name} was edited after it was applied")
            }
            Self::Migration { name, .. } => write!(f, "migration {name} failed"),
            Self::History(_) => f.write_str("could not read or write the migration history"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for Error<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Migration { source, .. } => Some(source),
            Self::History(source) => Some(source),
            Self::DuplicateName { .. } | Self::ChecksumMismatch { .. } => None,
        }
    }
}
