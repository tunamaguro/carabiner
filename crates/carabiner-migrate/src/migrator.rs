use std::collections::BTreeMap;
use std::fmt;

use crate::{Ahead, Config, Migration};

/// 履歴の表の一行。
#[derive(Debug)]
pub(crate) struct AppliedMigration {
    pub(crate) version: i64,
    pub(crate) description: String,
    pub(crate) checksum: i64,
}

/// ファイルと履歴の食い違い。`description` は、ファイルにないものでは履歴に記録した説明になる。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Conflict {
    pub(crate) version: i64,
    pub(crate) description: String,
    pub(crate) kind: ConflictKind,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConflictKind {
    /// 適用したマイグレーションのクエリか説明が変わった。`recorded` は履歴に記録した説明。
    Changed { recorded: String },
    /// 適用したマイグレーションが、ファイルの列の途中から消えた。
    Deleted,
    /// 適用済みの最大のバージョンより小さい、未適用のマイグレーション（割り込み）。
    OutOfOrder,
    /// ファイルの最大のバージョンより大きい、適用したマイグレーション。
    Ahead,
}

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            version,
            description,
            kind,
        } = self;
        match kind {
            ConflictKind::Changed { recorded } if description != recorded => write!(
                f,
                "migration {version}_{recorded} was renamed to {version}_{description} after it was applied"
            ),
            ConflictKind::Changed { .. } => write!(
                f,
                "migration {version}_{description} was changed after it was applied"
            ),
            ConflictKind::Deleted => write!(
                f,
                "migration {version}_{description} was applied but is missing"
            ),
            ConflictKind::OutOfOrder => write!(
                f,
                "migration {version}_{description} is older than the last applied migration; give it a version above the last applied one to apply it on the next run"
            ),
            ConflictKind::Ahead => write!(
                f,
                "migration {version}_{description} was applied but is unknown to this build"
            ),
        }
    }
}

type Source = Box<dyn std::error::Error + Send + Sync>;

/// マイグレーションの失敗。種類は [`Error::kind`] で見分け、ほかの詳細はメッセージで読む。
///
/// [`ErrorKind::Migration`] と [`ErrorKind::Database`] では、ドライバーのエラーを
/// [`std::error::Error::source`] でたどれる。
#[derive(Debug)]
pub struct Error(pub(crate) Reason);

/// [`Error`] の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// 同じバージョンのマイグレーションが二つ以上ある。DB には何もしない。
    DuplicateVersion,
    /// ファイルと履歴が食い違う。
    ///
    /// 比べる前に、履歴の表がなければ作る。食い違いが見つかれば、マイグレーションは一つも適用しない。
    /// ただし SQLite では、適用の途中でほかのコネクションの適用したものとの食い違いが見つかることがあり、
    /// それより前に適用したファイルは、適用したまま残る。
    Conflict,
    /// マイグレーションのクエリが失敗した。それより前に適用したファイルは、適用したまま残る。
    ///
    /// [`TransactionKind::InTx`](crate::TransactionKind::InTx) なら、失敗したファイルは何も残さない。
    /// [`TransactionKind::Preserve`](crate::TransactionKind::Preserve) なら、途中までの結果が残ることがある。
    Migration,
    /// 履歴の表の読み書きなど、DB とのやりとりに失敗した。
    Database,
}

#[derive(Debug)]
pub(crate) enum Reason {
    DuplicateVersion {
        version: i64,
    },
    /// バージョンの順に並ぶ。
    Conflict(Vec<Conflict>),
    Migration {
        version: i64,
        description: String,
        source: Source,
    },
    Database(Source),
}

impl Error {
    pub fn kind(&self) -> ErrorKind {
        match self.0 {
            Reason::DuplicateVersion { .. } => ErrorKind::DuplicateVersion,
            Reason::Conflict(_) => ErrorKind::Conflict,
            Reason::Migration { .. } => ErrorKind::Migration,
            Reason::Database(_) => ErrorKind::Database,
        }
    }

    pub(crate) fn database(source: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self(Reason::Database(Box::new(source)))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Reason::DuplicateVersion { version } => {
                write!(f, "migration version {version} is listed more than once")
            }
            Reason::Conflict(conflicts) => {
                f.write_str("the migrations do not match the history")?;
                for conflict in conflicts {
                    write!(f, "\n{conflict}")?;
                }
                Ok(())
            }
            Reason::Migration {
                version,
                description,
                ..
            } => write!(f, "migration {version}_{description} failed"),
            Reason::Database(_) => f.write_str("a database call made by the migrator failed"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.0 {
            Reason::Migration { source, .. } | Reason::Database(source) => Some(source.as_ref()),
            Reason::DuplicateVersion { .. } | Reason::Conflict(_) => None,
        }
    }
}

/// 同期でマイグレーションする。
pub trait Migrator {
    /// ファイルと履歴を比べて、未適用のマイグレーションをバージョンの順に適用する。
    ///
    /// `migrations` の並びは問わない。
    fn migrate(&mut self, config: &Config<'_>, migrations: &[Migration]) -> Result<(), Error>;
}

/// 非同期でマイグレーションする。
pub trait AsyncMigrator {
    /// ファイルと履歴を比べて、未適用のマイグレーションをバージョンの順に適用する。
    ///
    /// `migrations` の並びは問わない。
    fn migrate(
        &mut self,
        config: &Config<'_>,
        migrations: &[Migration],
    ) -> impl Future<Output = Result<(), Error>> + Send;
}

/// FNV-1a のハッシュ。クエリのチェックサムと、PostgreSQL のロックのキーに使う。
pub(crate) fn fnv1a(text: &str) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash.cast_signed()
}

/// バージョンの順に並んだ重複のない `migrations` と、履歴の `applied` を比べて、
/// 適用するマイグレーションをバージョンの順に返す。
pub(crate) fn judge<'a>(
    policy: Ahead,
    migrations: &[&'a Migration],
    applied: Vec<AppliedMigration>,
) -> Result<Vec<&'a Migration>, Vec<Conflict>> {
    let max_file = migrations.last().map(|m| m.version);
    let mut applied: BTreeMap<i64, AppliedMigration> =
        applied.into_iter().map(|a| (a.version, a)).collect();
    let max_applied = applied.last_key_value().map(|(&version, _)| version);

    let mut conflicts = Vec::new();
    let mut pending = Vec::new();
    for &migration in migrations {
        let version = migration.version;
        let kind = match applied.remove(&version) {
            Some(a)
                if a.checksum == fnv1a(&migration.query)
                    && a.description == migration.description =>
            {
                continue;
            }
            Some(a) => ConflictKind::Changed {
                recorded: a.description,
            },
            None if max_applied.is_some_and(|max| version < max) => ConflictKind::OutOfOrder,
            None => {
                pending.push(migration);
                continue;
            }
        };
        conflicts.push(Conflict {
            version,
            description: migration.description.to_string(),
            kind,
        });
    }
    // 残ったのは、ファイルにないものだけ。
    conflicts.extend(applied.into_values().map(|a| Conflict {
        version: a.version,
        description: a.description,
        kind: if max_file.is_some_and(|max| a.version < max) {
            ConflictKind::Deleted
        } else {
            ConflictKind::Ahead
        },
    }));

    if policy == Ahead::Reject && !conflicts.is_empty()
        || conflicts.iter().any(|c| c.kind != ConflictKind::Ahead)
    {
        conflicts.sort_by_key(|c| c.version);
        return Err(conflicts);
    }
    // 追い越しだけなら、適用済みの最大のバージョンがどのファイルよりも大きいので、`pending` は空である。
    for conflict in &conflicts {
        tracing::warn!("{conflict}");
    }
    Ok(pending)
}

#[cfg(test)]
mod tests {
    use proptest::collection::{btree_map, btree_set};
    use proptest::prelude::*;

    use super::*;
    use crate::TransactionKind;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum State {
        /// ファイルと履歴が一致する。
        Same,
        /// 適用したあとで、ファイルの中身が変わった。
        Edited,
        /// 適用したあとで、ファイルの説明が変わった。
        Renamed,
        FileOnly,
        HistoryOnly,
    }

    #[derive(Debug, Clone, Copy)]
    struct Row {
        version: i64,
        state: State,
    }

    #[derive(Debug)]
    struct Case {
        /// バージョンの順に並ぶ。
        rows: Vec<Row>,
        files: Vec<Migration>,
        /// 並びはバージョンの順とは限らない。
        applied: Vec<AppliedMigration>,
    }

    fn case() -> impl Strategy<Value = Case> {
        let any_state = prop_oneof![
            Just(State::Same),
            Just(State::Edited),
            Just(State::Renamed),
            Just(State::FileOnly),
            Just(State::HistoryOnly),
        ];
        let mixed = btree_map(any::<i64>(), any_state, 0..8).prop_map(|rows| {
            rows.into_iter()
                .map(|(version, state)| Row { version, state })
                .collect::<Vec<_>>()
        });
        // 一方がもう一方の先頭部分になる組は、`mixed` ではあまり出ない。
        let prefix = (
            btree_set(any::<i64>(), 0..8),
            0..8_usize,
            prop_oneof![Just(State::FileOnly), Just(State::HistoryOnly)],
        )
            .prop_map(|(versions, shared, rest)| {
                versions
                    .into_iter()
                    .enumerate()
                    .map(|(i, version)| Row {
                        version,
                        state: if i < shared { State::Same } else { rest },
                    })
                    .collect()
            });

        prop_oneof![mixed, prefix]
            .prop_flat_map(|rows| (Just(rows.clone()), Just(rows).prop_shuffle()))
            .prop_map(|(rows, shuffled)| Case {
                files: rows
                    .iter()
                    .filter(|row| row.state != State::HistoryOnly)
                    .map(|row| Migration {
                        version: row.version,
                        description: "file".into(),
                        query: "SELECT 1".into(),
                        tx_kind: TransactionKind::InTx,
                    })
                    .collect(),
                applied: shuffled
                    .iter()
                    .filter(|row| row.state != State::FileOnly)
                    .map(|row| AppliedMigration {
                        version: row.version,
                        description: match row.state {
                            State::Renamed | State::HistoryOnly => "recorded".to_owned(),
                            _ => "file".to_owned(),
                        },
                        checksum: fnv1a(match row.state {
                            State::Edited => "SELECT 2",
                            _ => "SELECT 1",
                        }),
                    })
                    .collect(),
                rows,
            })
    }

    proptest! {
        /// 成功するのは、履歴がファイルの先頭部分であるときと、`Warn` でファイルが履歴の先頭部分であるときだけである。
        /// 適用するのは、履歴にないファイルのすべてである。
        #[test]
        fn only_a_prefix_is_accepted(
            case in case(),
            policy in prop_oneof![Just(Ahead::Warn), Just(Ahead::Reject)],
        ) {
            let rest: Vec<Row> = case
                .rows
                .iter()
                .copied()
                .skip_while(|row| row.state == State::Same)
                .collect();
            let expected = if rest.iter().all(|row| row.state == State::FileOnly) {
                Some(rest.iter().map(|row| row.version).collect())
            } else if policy == Ahead::Warn
                && rest.iter().all(|row| row.state == State::HistoryOnly)
            {
                Some(Vec::new())
            } else {
                None
            };

            let files: Vec<&Migration> = case.files.iter().collect();
            let pending: Option<Vec<i64>> = judge(policy, &files, case.applied)
                .ok()
                .map(|pending| pending.iter().map(|m| m.version).collect());

            prop_assert_eq!(pending, expected);
        }

        /// エラーは、食い違いのすべてを、バージョンの順に一つずつ持つ。
        #[test]
        fn an_error_lists_every_conflict_in_version_order(
            case in case(),
            policy in prop_oneof![Just(Ahead::Warn), Just(Ahead::Reject)],
        ) {
            let mut expected = Vec::new();
            for (i, row) in case.rows.iter().enumerate() {
                let newer = &case.rows[i + 1..];
                let newer_file = newer.iter().any(|row| row.state != State::HistoryOnly);
                let newer_applied = newer.iter().any(|row| row.state != State::FileOnly);
                let (description, kind) = match row.state {
                    State::Same => continue,
                    State::Edited => ("file", ConflictKind::Changed { recorded: "file".to_owned() }),
                    State::Renamed => ("file", ConflictKind::Changed { recorded: "recorded".to_owned() }),
                    State::FileOnly if newer_applied => ("file", ConflictKind::OutOfOrder),
                    State::FileOnly => continue,
                    State::HistoryOnly if newer_file => ("recorded", ConflictKind::Deleted),
                    State::HistoryOnly => ("recorded", ConflictKind::Ahead),
                };
                expected.push(Conflict {
                    version: row.version,
                    description: description.to_owned(),
                    kind,
                });
            }

            let files: Vec<&Migration> = case.files.iter().collect();
            if let Err(conflicts) = judge(policy, &files, case.applied) {
                prop_assert_eq!(conflicts, expected);
            }
        }
    }
}
