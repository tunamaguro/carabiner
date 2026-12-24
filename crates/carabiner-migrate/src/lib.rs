use std::borrow::Cow;

pub use carabiner_migrate_macro::embed_migrations;

// ドライバーがないと、エラーを作る呼び出し元も、判定を使う呼び出し元もない。
#[cfg(any(feature = "rusqlite", feature = "tokio-postgres"))]
mod migrator;
#[cfg(any(feature = "rusqlite", feature = "tokio-postgres"))]
pub use migrator::{AsyncMigrator, Error, ErrorKind, Migrator};
#[cfg(feature = "tokio-postgres")]
mod postgres;
#[cfg(feature = "rusqlite")]
mod sqlite;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransactionKind {
    /// トランザクション中で実行する。クエリと履歴の行は一緒にコミットされる。
    #[default]
    InTx,
    /// 与えられたコネクションをそのまま使う。
    ///
    /// トランザクションの中で実行できないクエリ（SQLite の `VACUUM`、PostgreSQL の
    /// `CREATE INDEX CONCURRENTLY` など）に使う。クエリを実行したあとで履歴の行を書くので、
    /// その間で止まると次の実行でもう一度実行される。何度実行しても壊れないクエリにする。
    ///
    /// [`embed_migrations!`] では、1 行目が `-- no-transaction` のファイルがこれになる。
    Preserve,
}

#[derive(Debug, Clone)]
pub struct Migration {
    /// マイグレーションの識別子。適用は数として小さい順に行う。
    pub version: i64,
    pub description: Cow<'static, str>,
    pub query: Cow<'static, str>,
    pub tx_kind: TransactionKind,
}

/// `migrate` の設定。変えたい値だけを書き、ほかは [`Default`] に任せる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config<'a> {
    /// 履歴の表の名前。ない場合は作る。
    ///
    /// 引用符で囲むので、文字列がそのまま一つの表の名前になる。`.` でスキーマは指定できない。
    /// ロックのキーもこの名前から決まる。
    pub table: &'a str,
    pub ahead: Ahead,
}

impl Default for Config<'_> {
    fn default() -> Self {
        Self {
            table: "carabiner_migrations",
            ahead: Ahead::Reject,
        }
    }
}

/// このビルドが知らないマイグレーションを DB が適用済みのとき（追い越し）の扱い。
///
/// 新しいビルドで適用した DB に、古いビルドで実行すると起きる。どちらでも何も適用しない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ahead {
    /// 警告だけを出す。
    Warn,
    /// エラーにする。
    Reject,
}
