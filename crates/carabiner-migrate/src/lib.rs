//! Schema migrations for SQLite and PostgreSQL.
//!
//! Each crate that owns tables declares one [`MigrationSet`]: numbered SQL files for each dialect.
//! [`run`] applies the pending ones in order and records each in the `schema_migrations` table,
//! keyed by the set name and the version, together with a checksum of its SQL.

use std::collections::BTreeMap;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use carabiner_db::rusqlite::{self, TransactionBehavior};
use carabiner_db::{Database, deadpool_postgres};

#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

/// The migrations of one crate. Both dialects list the same versions in increasing order.
#[derive(Debug, Clone, Copy)]
pub struct MigrationSet {
    pub name: &'static str,
    pub sqlite: &'static [Migration],
    pub postgres: &'static [Migration],
}

/// A migration that [`run`] applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub set: &'static str,
    pub version: u32,
    pub name: &'static str,
}

#[derive(Debug)]
pub enum Error {
    /// A set's versions are not increasing, or differ between the dialects.
    InvalidSet {
        set: &'static str,
        reason: String,
    },
    /// The SQL of an applied migration changed after it was applied.
    Modified {
        set: &'static str,
        version: u32,
    },
    /// The database records a migration that this build does not know, so it is newer than the build.
    Unknown {
        set: &'static str,
        version: u32,
    },
    /// A migration's SQL failed. Nothing of that migration was kept.
    Failed {
        set: &'static str,
        version: u32,
        source: carabiner_db::Error,
    },
    Db(carabiner_db::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSet { set, reason } => write!(f, "migration set {set}: {reason}"),
            Self::Modified { set, version } => {
                write!(f, "migration {set}/{version} changed after it was applied")
            }
            Self::Unknown { set, version } => write!(
                f,
                "the database has migration {set}/{version}, which this build does not know; \
                 the database is newer than this build"
            ),
            Self::Failed { set, version, .. } => write!(f, "migration {set}/{version} failed"),
            Self::Db(_) => f.write_str("could not read or write the migration history"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Failed { source, .. } => Some(source),
            Self::Db(e) => Some(e),
            Self::InvalidSet { .. } | Self::Modified { .. } | Self::Unknown { .. } => None,
        }
    }
}

impl From<carabiner_db::Error> for Error {
    fn from(e: carabiner_db::Error) -> Self {
        Self::Db(e)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.into())
    }
}

impl From<deadpool_postgres::tokio_postgres::Error> for Error {
    fn from(e: deadpool_postgres::tokio_postgres::Error) -> Self {
        Self::Db(e.into())
    }
}

impl From<deadpool_postgres::PoolError> for Error {
    fn from(e: deadpool_postgres::PoolError) -> Self {
        Self::Db(e.into())
    }
}

const CREATE_HISTORY: &str = "CREATE TABLE IF NOT EXISTS schema_migrations (
    set_name TEXT NOT NULL,
    version BIGINT NOT NULL,
    name TEXT NOT NULL,
    checksum TEXT NOT NULL,
    applied_at BIGINT NOT NULL,
    PRIMARY KEY (set_name, version)
)";

/// Applies the pending migrations of every set, set by set in the given order.
///
/// Running it again applies nothing. Each migration runs in its own transaction together with its
/// history row, so a failed migration leaves neither its changes nor its row behind.
pub async fn run(db: &Database, sets: &[MigrationSet]) -> Result<Vec<Applied>, Error> {
    for set in sets {
        validate(set)?;
    }
    match db {
        Database::Sqlite(sqlite) => {
            let sets = sets.to_vec();
            sqlite.call(move |conn| run_sqlite(conn, &sets)).await?
        }
        Database::Postgres(pool) => run_postgres(pool, sets).await,
    }
}

fn validate(set: &MigrationSet) -> Result<(), Error> {
    let invalid = |reason: String| Error::InvalidSet { set: set.name, reason };
    for (dialect, migrations) in [("sqlite", set.sqlite), ("postgres", set.postgres)] {
        for pair in migrations.windows(2) {
            if pair[0].version >= pair[1].version {
                return Err(invalid(format!(
                    "{dialect} versions must increase, but {} comes before {}",
                    pair[0].version, pair[1].version
                )));
            }
        }
    }
    let versions = |m: &[Migration]| m.iter().map(|m| m.version).collect::<Vec<_>>();
    if versions(set.sqlite) != versions(set.postgres) {
        return Err(invalid(format!(
            "sqlite has versions {:?} but postgres has {:?}",
            versions(set.sqlite),
            versions(set.postgres)
        )));
    }
    Ok(())
}

/// Picks the migrations to apply, given the recorded `version -> checksum` history of one set.
fn pending<'a>(
    set: &'static str,
    migrations: &'a [Migration],
    history: &BTreeMap<u32, String>,
) -> Result<Vec<&'a Migration>, Error> {
    for version in history.keys() {
        if !migrations.iter().any(|m| m.version == *version) {
            return Err(Error::Unknown { set, version: *version });
        }
    }
    let mut todo = Vec::new();
    for migration in migrations {
        match history.get(&migration.version) {
            Some(recorded) if *recorded != checksum(migration.sql) => {
                return Err(Error::Modified { set, version: migration.version });
            }
            Some(_) => {}
            None => todo.push(migration),
        }
    }
    Ok(todo)
}

/// FNV-1a, 64 bit. Stable across builds and Rust versions, unlike the standard library's hasher.
fn checksum(sql: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in sql.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn now_millis() -> i64 {
    let millis = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}

fn run_sqlite(
    conn: &mut rusqlite::Connection,
    sets: &[MigrationSet],
) -> Result<Vec<Applied>, Error> {
    conn.execute_batch(CREATE_HISTORY)?;
    let mut applied = Vec::new();
    for set in sets {
        let history = {
            let mut stmt = conn
                .prepare("SELECT version, checksum FROM schema_migrations WHERE set_name = ?1")?;
            stmt.query_map([set.name], |row| Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<BTreeMap<_, _>>>()?
        };
        for migration in pending(set.name, set.sqlite, &history)? {
            let failed = |source: rusqlite::Error| Error::Failed {
                set: set.name,
                version: migration.version,
                source: source.into(),
            };
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(migration.sql).map_err(failed)?;
            tx.execute(
                "INSERT INTO schema_migrations (set_name, version, name, checksum, applied_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                (
                    set.name,
                    migration.version,
                    migration.name,
                    checksum(migration.sql),
                    now_millis(),
                ),
            )?;
            tx.commit()?;
            applied.push(Applied {
                set: set.name,
                version: migration.version,
                name: migration.name,
            });
        }
    }
    Ok(applied)
}

async fn run_postgres(
    pool: &deadpool_postgres::Pool,
    sets: &[MigrationSet],
) -> Result<Vec<Applied>, Error> {
    let mut client = pool.get().await?;
    client.batch_execute(CREATE_HISTORY).await?;
    let mut applied = Vec::new();
    for set in sets {
        let history = client
            .query(
                "SELECT version, checksum FROM schema_migrations WHERE set_name = $1",
                &[&set.name],
            )
            .await?
            .into_iter()
            .map(|row| {
                let version: i64 = row.get(0);
                (u32::try_from(version).unwrap_or(u32::MAX), row.get::<_, String>(1))
            })
            .collect::<BTreeMap<_, _>>();
        for migration in pending(set.name, set.postgres, &history)? {
            let tx = client.transaction().await?;
            tx.batch_execute(migration.sql).await.map_err(|source| Error::Failed {
                set: set.name,
                version: migration.version,
                source: source.into(),
            })?;
            tx.execute(
                "INSERT INTO schema_migrations (set_name, version, name, checksum, applied_at) \
                 VALUES ($1, $2, $3, $4, $5)",
                &[
                    &set.name,
                    &i64::from(migration.version),
                    &migration.name,
                    &checksum(migration.sql),
                    &now_millis(),
                ],
            )
            .await?;
            tx.commit().await?;
            applied.push(Applied {
                set: set.name,
                version: migration.version,
                name: migration.name,
            });
        }
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn m(version: u32, sql: &'static str) -> Migration {
        Migration { version, name: "test", sql }
    }

    #[test]
    fn rejects_versions_out_of_order() {
        const SET: MigrationSet = MigrationSet {
            name: "s",
            sqlite: &[m(2, ""), m(1, "")],
            postgres: &[m(2, ""), m(1, "")],
        };
        assert!(matches!(validate(&SET), Err(Error::InvalidSet { .. })));
    }

    #[test]
    fn rejects_dialects_with_different_versions() {
        const SET: MigrationSet =
            MigrationSet { name: "s", sqlite: &[m(1, ""), m(2, "")], postgres: &[m(1, "")] };
        assert!(matches!(validate(&SET), Err(Error::InvalidSet { .. })));
    }

    #[test]
    fn pending_skips_applied_and_returns_the_rest_in_order() {
        let migrations = [m(1, "a"), m(2, "b"), m(3, "c")];
        let history = BTreeMap::from([(1, checksum("a"))]);
        let todo = pending("s", &migrations, &history).unwrap();
        assert_eq!(todo.iter().map(|m| m.version).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn checksum_is_stable() {
        // Changing the hash function would make every applied migration look modified.
        assert_eq!(checksum(""), "cbf29ce484222325");
        assert_eq!(checksum("a"), "af63dc4c8601ec8c");
    }
}
