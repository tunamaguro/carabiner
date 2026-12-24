use std::borrow::Cow;
use std::fmt;

pub use carabiner_migrate_macro::embed_migrations;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionKind {
    /// トランザクション中で実行する。クエリと履歴の行は一緒にコミットされる。
    InTx,
    /// 与えられたコネクションをそのまま使う。
    Preserve,
}

#[derive(Debug, Clone)]
pub struct Migration {
    pub query: Cow<'static, str>,
    /// マイグレーションの識別子。適用はこの文字列の順に行う。
    pub name: Cow<'static, str>,
    pub tx_kind: TransactionKind,
}

