//! Throwaway databases for tests, set up and torn down by `test_context`.
//!
//! SQLite tests use an in-memory database. PostgreSQL tests share one running server, such as the
//! one in `compose.yaml`, and each gets a new database on it, because starting a server per test is
//! slow. Name a test that needs PostgreSQL with `on_postgres`, so that runs without a server can
//! skip it with `cargo test -- --skip on_postgres`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use deadpool_postgres::tokio_postgres::{self, NoTls};
use test_context::AsyncTestContext;

use crate::{Database, Sqlite};

/// The PostgreSQL server for tests. Each test creates and drops its own database there.
pub const POSTGRES_URL_ENV: &str = "POSTGRES_DATABASE_URL";
/// The server in `compose.yaml`, used when [`POSTGRES_URL_ENV`] is unset.
const DEFAULT_POSTGRES_URL: &str = "postgres://root:password@127.0.0.1:5432/app";

/// An in-memory SQLite database.
pub struct SqliteContext {
    pub db: Database,
}

impl AsyncTestContext for SqliteContext {
    async fn setup() -> Self {
        Self { db: Database::Sqlite(Sqlite::open_in_memory().expect("open an in-memory SQLite")) }
    }
}

/// A SQLite file in the temporary directory, for tests that run the `carabiner` binary against it.
pub struct SqliteFileContext {
    pub db: Database,
    /// A `DATABASE_URL` for this file.
    pub url: String,
    path: PathBuf,
}

impl AsyncTestContext for SqliteFileContext {
    async fn setup() -> Self {
        let path = std::env::temp_dir().join(format!("{}.db", unique_name()));
        let db = Database::Sqlite(Sqlite::open(&path).expect("open a test SQLite file"));
        Self { db, url: format!("sqlite://{}", path.display()), path }
    }

    async fn teardown(self) {
        drop(self.db);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}

/// A new database on the PostgreSQL server for tests.
pub struct PostgresContext {
    pub db: Database,
    /// A `DATABASE_URL` for this database.
    pub url: String,
    server: tokio_postgres::Config,
    name: String,
}

impl AsyncTestContext for PostgresContext {
    async fn setup() -> Self {
        let server_url =
            std::env::var(POSTGRES_URL_ENV).unwrap_or_else(|_| DEFAULT_POSTGRES_URL.to_owned());
        let server: tokio_postgres::Config = server_url
            .parse()
            .unwrap_or_else(|e| panic!("{POSTGRES_URL_ENV} is not a valid URL: {e}"));
        let name = unique_name();
        execute_on_server(&server, &format!("CREATE DATABASE {name}")).await;
        let mut config = server.clone();
        config.dbname(&name);
        let db = Database::postgres(config).await.expect("connect to the test database");
        Self { db, url: with_database_name(&server_url, &name), server, name }
    }

    async fn teardown(self) {
        drop(self.db);
        execute_on_server(
            &self.server,
            &format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.name),
        )
        .await;
    }
}

/// Runs SQL that returns nothing.
pub async fn execute(db: &Database, sql: &str) {
    let sql = sql.to_owned();
    match db {
        Database::Sqlite(db) => db.call(move |c| c.execute_batch(&sql)).await.unwrap().unwrap(),
        Database::Postgres(pool) => pool.get().await.unwrap().batch_execute(&sql).await.unwrap(),
    }
}

/// Runs a query that returns one integer, such as `SELECT count(*) FROM ...`.
pub async fn query_i64(db: &Database, sql: &str) -> i64 {
    let sql = sql.to_owned();
    match db {
        Database::Sqlite(db) => {
            db.call(move |c| c.query_row(&sql, [], |r| r.get(0))).await.unwrap().unwrap()
        }
        Database::Postgres(pool) => {
            pool.get().await.unwrap().query_one(&sql, &[]).await.unwrap().get(0)
        }
    }
}

/// Lowercase letters, digits, and underscores only, so it needs no quoting in SQL.
fn unique_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("carabiner_test_{}_{nanos}_{n}", std::process::id())
}

async fn execute_on_server(server: &tokio_postgres::Config, sql: &str) {
    let (client, connection) =
        server.connect(NoTls).await.expect("connect to the PostgreSQL server for tests");
    let connection = tokio::spawn(connection);
    client.batch_execute(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    drop(client);
    let _ = connection.await;
}

fn with_database_name(url: &str, name: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let authority_start = base.find("://").map_or(0, |i| i + 3);
    let base = match base[authority_start..].find('/') {
        Some(i) => &base[..authority_start + i],
        None => base,
    };
    match query {
        Some(query) => format!("{base}/{name}?{query}"),
        None => format!("{base}/{name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::with_database_name;

    #[test]
    fn replaces_the_database_name() {
        assert_eq!(
            with_database_name("postgres://u:p@h:5432/app", "t1"),
            "postgres://u:p@h:5432/t1"
        );
        assert_eq!(
            with_database_name("postgres://u:p@h/app?sslmode=disable", "t1"),
            "postgres://u:p@h/t1?sslmode=disable"
        );
        assert_eq!(with_database_name("postgres://u:p@h", "t1"), "postgres://u:p@h/t1");
    }
}
