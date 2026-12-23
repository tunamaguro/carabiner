//! SQLite と PostgreSQL のテストで共有する、利用者から見たマイグレーションの約束のモデル。

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

use carabiner_migrate::{Error, Migration, TransactionKind};

pub const TABLE: &str = "schema_migrations";

/// マイグレーションのクエリの版。`Original` と `Edited` は同じ効果で、チェックサムだけが違う。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query {
    Original,
    Edited,
    /// `log` に書いてから失敗する。
    Failing,
}

/// 一回のデプロイで渡すマイグレーションの名前とクエリの版。並びは渡す順。
pub type Deploy = Vec<(String, Query)>;

pub fn log_insert(name: &str) -> String {
    format!("INSERT INTO log (name) VALUES ('{name}')")
}

pub fn migration(name: &str, query: String) -> Migration {
    Migration {
        name: Cow::Owned(name.to_owned()),
        query: Cow::Owned(query),
        tx_kind: TransactionKind::InTx,
    }
}

pub fn migrations(deploy: &[(String, Query)]) -> Vec<Migration> {
    deploy
        .iter()
        .map(|(name, query)| {
            let insert = log_insert(name);
            let query = match query {
                Query::Original => insert,
                Query::Edited => format!("{insert} -- v1"),
                Query::Failing => format!("{insert}; INSERT INTO missing (id) VALUES (1)"),
            };
            migration(name, query)
        })
        .collect()
}

/// SQL の識別子として引用符で囲む。
pub fn quoted(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Expected {
    Applied,
    DuplicateName(String),
    /// どの名前を報告してもよい。
    ChecksumMismatch(BTreeSet<String>),
    Migration(String),
}

impl Expected {
    pub fn assert_matches<E: Debug>(&self, actual: &Result<(), Error<E>>) {
        let matches = match (self, actual) {
            (Self::Applied, Ok(())) => true,
            (Self::DuplicateName(expected), Err(Error::DuplicateName { name })) => expected == name,
            (Self::ChecksumMismatch(expected), Err(Error::ChecksumMismatch { name })) => {
                expected.contains(name)
            }
            (Self::Migration(expected), Err(Error::Migration { name, .. })) => expected == name,
            _ => false,
        };
        assert!(matches, "expected {self:?}, got {actual:?}");
    }
}

/// 適用したマイグレーションを、適用した順に持つ。
#[derive(Debug, Default)]
pub struct Model {
    applied: Vec<(String, Query)>,
}

impl Model {
    pub fn deploy(&mut self, deploy: &[(String, Query)]) -> Expected {
        let mut listed = BTreeMap::new();
        for (name, query) in deploy {
            if listed.insert(name.as_str(), *query).is_some() {
                return Expected::DuplicateName(name.clone());
            }
        }
        let edited: BTreeSet<String> = self
            .applied
            .iter()
            .filter(|(name, query)| listed.get(name.as_str()).is_some_and(|l| l != query))
            .map(|(name, _)| name.clone())
            .collect();
        if !edited.is_empty() {
            return Expected::ChecksumMismatch(edited);
        }
        for (name, query) in listed {
            if self.applied.iter().any(|(applied, _)| applied == name) {
                continue;
            }
            if query == Query::Failing {
                return Expected::Migration(name.to_owned());
            }
            self.applied.push((name.to_owned(), query));
        }
        Expected::Applied
    }

    pub fn log(&self) -> Vec<String> {
        self.applied.iter().map(|(name, _)| name.clone()).collect()
    }

    pub fn history(&self) -> BTreeSet<String> {
        self.applied.iter().map(|(name, _)| name.clone()).collect()
    }
}
