//! Connections to the two supported databases, SQLite and PostgreSQL.

use std::any::Any;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub use deadpool_postgres;
use deadpool_postgres::tokio_postgres::{self, NoTls};
pub use rusqlite;

#[cfg(feature = "testing")]
pub mod testing;

/// Where the database lives, parsed from `DATABASE_URL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatabaseUrl {
    /// `sqlite://<path>`. The path is relative to the working directory unless it starts with `/`.
    Sqlite(PathBuf),
    /// `postgres://...` or `postgresql://...`, passed to the PostgreSQL driver unchanged.
    Postgres(String),
}

impl DatabaseUrl {
    pub fn parse(url: &str) -> Result<Self, Error> {
        if let Some(path) = url.strip_prefix("sqlite://") {
            if path.is_empty() {
                return Err(Error::InvalidUrl);
            }
            return Ok(Self::Sqlite(PathBuf::from(path)));
        }
        if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            return Ok(Self::Postgres(url.to_owned()));
        }
        Err(Error::InvalidUrl)
    }
}

/// An open database.
#[derive(Clone)]
pub enum Database {
    Sqlite(Sqlite),
    Postgres(deadpool_postgres::Pool),
}

impl Database {
    pub async fn connect(url: &DatabaseUrl) -> Result<Self, Error> {
        match url {
            DatabaseUrl::Sqlite(path) => Ok(Self::Sqlite(Sqlite::open(path)?)),
            DatabaseUrl::Postgres(url) => Self::postgres(url.parse()?).await,
        }
    }

    /// Opens a connection pool and checks that one connection can be made.
    pub async fn postgres(config: tokio_postgres::Config) -> Result<Self, Error> {
        let manager = deadpool_postgres::Manager::new(config, NoTls);
        let pool = deadpool_postgres::Pool::builder(manager).max_size(16).build()?;
        drop(pool.get().await?);
        Ok(Self::Postgres(pool))
    }
}

type Task = Box<dyn FnOnce(&mut rusqlite::Connection) + Send>;
type TaskResult<R> = Result<R, Box<dyn Any + Send>>;

/// The single SQLite connection of the process.
///
/// SQLite accepts one writer at a time, so a dedicated thread owns the only connection and runs
/// the closures passed to [`Sqlite::call`] one by one, in the order they arrive.
#[derive(Clone)]
pub struct Sqlite {
    tasks: mpsc::Sender<Task>,
}

impl Sqlite {
    pub fn open(path: &Path) -> Result<Self, Error> {
        let conn = rusqlite::Connection::open(path)?;
        // Other processes (for example an admin subcommand) may open the same file.
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::start(conn)
    }

    /// A database that lives only as long as this value and its clones. For tests.
    pub fn open_in_memory() -> Result<Self, Error> {
        Self::start(rusqlite::Connection::open_in_memory()?)
    }

    fn start(conn: rusqlite::Connection) -> Result<Self, Error> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let (tasks, queue) = mpsc::channel::<Task>();
        thread::Builder::new().name("sqlite".to_owned()).spawn(move || {
            let mut conn = conn;
            for task in queue {
                task(&mut conn);
            }
        })?;
        Ok(Self { tasks })
    }

    /// Runs `f` on the connection after the closures sent before it.
    ///
    /// A panic in `f` resumes in the caller, and the connection stays usable.
    pub async fn call<F, R>(&self, f: F) -> Result<R, Error>
    where
        F: FnOnce(&mut rusqlite::Connection) -> R + Send + 'static,
        R: Send + 'static,
    {
        let (reply, result) = tokio::sync::oneshot::channel::<TaskResult<R>>();
        let task: Task = Box::new(move |conn| {
            let outcome = panic::catch_unwind(AssertUnwindSafe(|| f(conn)));
            let _ = reply.send(outcome);
        });
        self.tasks.send(task).map_err(|_| Error::Closed)?;
        match result.await.map_err(|_| Error::Closed)? {
            Ok(value) => Ok(value),
            Err(payload) => panic::resume_unwind(payload),
        }
    }
}

/// The `Display` of each variant gives the context only. The cause is its `source`.
#[derive(Debug)]
pub enum Error {
    /// `DATABASE_URL` does not start with `sqlite://`, `postgres://`, or `postgresql://`.
    InvalidUrl,
    Sqlite(rusqlite::Error),
    Postgres(tokio_postgres::Error),
    Pool(deadpool_postgres::PoolError),
    BuildPool(deadpool_postgres::BuildError),
    Io(std::io::Error),
    /// The SQLite connection thread is gone.
    Closed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl => {
                f.write_str("DATABASE_URL must start with sqlite://, postgres://, or postgresql://")
            }
            Self::Sqlite(_) => f.write_str("SQLite error"),
            Self::Postgres(_) => f.write_str("PostgreSQL error"),
            Self::Pool(_) => f.write_str("could not get a PostgreSQL connection"),
            Self::BuildPool(_) => f.write_str("could not create the PostgreSQL connection pool"),
            Self::Io(_) => f.write_str("I/O error"),
            Self::Closed => f.write_str("the SQLite connection thread stopped"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(e) => Some(e),
            Self::Postgres(e) => Some(e),
            Self::Pool(e) => Some(e),
            Self::BuildPool(e) => Some(e),
            Self::Io(e) => Some(e),
            Self::InvalidUrl | Self::Closed => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<tokio_postgres::Error> for Error {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Postgres(e)
    }
}

impl From<deadpool_postgres::PoolError> for Error {
    fn from(e: deadpool_postgres::PoolError) -> Self {
        Self::Pool(e)
    }
}

impl From<deadpool_postgres::BuildError> for Error {
    fn from(e: deadpool_postgres::BuildError) -> Self {
        Self::BuildPool(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sqlite_urls() {
        assert_eq!(
            DatabaseUrl::parse("sqlite://data/carabiner.db").unwrap(),
            DatabaseUrl::Sqlite(PathBuf::from("data/carabiner.db"))
        );
        assert_eq!(
            DatabaseUrl::parse("sqlite:///var/lib/carabiner.db").unwrap(),
            DatabaseUrl::Sqlite(PathBuf::from("/var/lib/carabiner.db"))
        );
    }

    #[test]
    fn parses_postgres_urls() {
        for url in ["postgres://u:p@localhost/app", "postgresql://u:p@localhost/app"] {
            assert_eq!(DatabaseUrl::parse(url).unwrap(), DatabaseUrl::Postgres(url.to_owned()));
        }
    }

    #[test]
    fn rejects_other_urls() {
        for url in ["", "sqlite://", "mysql://localhost/app", "data/carabiner.db"] {
            assert!(matches!(DatabaseUrl::parse(url), Err(Error::InvalidUrl)), "{url}");
        }
    }

    #[tokio::test]
    async fn sqlite_runs_calls_in_order_and_survives_a_panic() {
        let db = Sqlite::open_in_memory().unwrap();
        db.call(|c| c.execute_batch("CREATE TABLE log (n INTEGER NOT NULL)"))
            .await
            .unwrap()
            .unwrap();
        let calls: Vec<_> = (0..50)
            .map(|n| db.call(move |c| c.execute("INSERT INTO log (n) VALUES (?1)", [n])))
            .collect();
        for call in calls {
            call.await.unwrap().unwrap();
        }

        let panicked = tokio::spawn({
            let db = db.clone();
            async move { db.call(|_| panic!("boom")).await }
        })
        .await;
        assert!(panicked.unwrap_err().is_panic());

        let order: Vec<i64> = db
            .call(|c| {
                let mut stmt = c.prepare("SELECT n FROM log ORDER BY rowid")?;
                stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(order, (0..50).collect::<Vec<i64>>());
    }
}
