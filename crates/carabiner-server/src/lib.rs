//! 設定に従ってアダプターを組み立て、carabiner を動かす

use std::sync::Arc;

use carabiner_domain::Instance;
use carabiner_store::{PgStore, SqliteStore};

mod system;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone, clap::Args)]
pub struct Config {
    /// 保存先。`sqlite:<ファイル>` か `postgres://...`
    #[arg(long, env = "DATABASE_URL")]
    pub database_url: String,
    /// サーバーを公開する URL。`https://carabiner.example` のように、パスを付けずに書く。連合を始めたら変えない。
    #[arg(long, env = "CARABINER_ORIGIN")]
    pub origin: String,
    /// 公開されていないアドレスや `http` のサーバーとの連合を許す。開発のときだけ使う。
    #[arg(long, env = "CARABINER_ALLOW_INSECURE_PEERS")]
    pub allow_insecure_peers: bool,
}

/// 組み立てた carabiner
pub struct App {
    pub instance: Instance,
    federation: Arc<carabiner_activitypub::Server>,
    jobs: Arc<dyn carabiner_job_queue::JobStore>,
    database: Database,
}

enum Database {
    Sqlite(SqliteStore, carabiner_rusqlite::AsyncConnection),
    Postgres(PgStore),
}

impl App {
    /// 保存先に接続して組み立てる。テーブルは作らない。
    pub async fn open(config: &Config) -> Result<Self, BoxError> {
        let store: Arc<dyn carabiner_domain::port::Store>;
        let federation_store: Arc<dyn carabiner_activitypub::FederationStore>;
        let jobs: Arc<dyn carabiner_job_queue::JobStore>;
        let database;
        if let Some(path) = config.database_url.strip_prefix("sqlite:") {
            let conn = rusqlite::Connection::open(path)?;
            conn.pragma_update(None, "journal_mode", "WAL")?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
            conn.pragma_update(None, "foreign_keys", "ON")?;
            let conn = carabiner_rusqlite::AsyncConnection::new(conn);
            let sqlite = SqliteStore::new(conn.clone());
            store = Arc::new(sqlite.clone());
            federation_store = Arc::new(sqlite.clone());
            jobs = Arc::new(carabiner_job_queue::RusqliteQueue::new(conn.clone()));
            database = Database::Sqlite(sqlite, conn);
        } else {
            let manager = deadpool_postgres::Manager::new(
                config.database_url.parse()?,
                deadpool_postgres::tokio_postgres::NoTls,
            );
            let pool = deadpool_postgres::Pool::builder(manager).build()?;
            let postgres = PgStore::new(pool.clone());
            store = Arc::new(postgres.clone());
            federation_store = Arc::new(postgres.clone());
            jobs = Arc::new(carabiner_job_queue::PgQueue::new(pool));
            database = Database::Postgres(postgres);
        }
        let clock = Arc::new(system::SystemClock);
        let random = Arc::new(system::SystemRandom);
        let client = Arc::new(carabiner_activitypub::Client::new(
            carabiner_activitypub::ClientConfig {
                origin: config.origin.clone(),
                allows_insecure_peers: config.allow_insecure_peers,
                store: store.clone(),
                federation_store,
                clock: clock.clone(),
                random: random.clone(),
            },
        )?);
        let instance = Instance::new(carabiner_domain::Ports {
            host: client.host().clone(),
            store,
            directory: client.clone(),
            password_hasher: Arc::new(system::Argon2Hasher::new()),
            clock,
            random,
        });
        Ok(Self {
            federation: Arc::new(carabiner_activitypub::Server::new(
                client,
                instance.clone(),
                jobs.clone(),
            )),
            instance,
            jobs,
            database,
        })
    }

    /// テーブルを作り、最新の形にする。適用済みなら何もしない。
    pub async fn migrate(&self) -> Result<(), BoxError> {
        match &self.database {
            Database::Sqlite(store, _) => store.migrate().await?,
            Database::Postgres(store) => store.migrate().await?,
        }
        Ok(())
    }

    /// `shutdown` が完了するまで、HTTP の要求に答え、ジョブを実行する
    ///
    /// 受け付けた要求と実行中のジョブが終わってから戻る。
    pub async fn serve(
        self,
        listener: tokio::net::TcpListener,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), BoxError> {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            shutdown.await;
            let _ = stop.send(true);
        });
        let until_stopped = || {
            let mut stopped = stopped.clone();
            async move {
                let _ = stopped.wait_for(|stopped| *stopped).await;
            }
        };
        let events = match &self.database {
            Database::Sqlite(store, _) => store.event_worker(self.federation.clone()),
            Database::Postgres(store) => store.event_worker(self.federation.clone()),
        };
        let deliveries = self.federation.worker(self.jobs.clone());
        let http =
            axum::serve(listener, self.federation.router()).with_graceful_shutdown(until_stopped());
        let (http, (), ()) = tokio::join!(
            async { http.await },
            events.run_with_graceful_shutdown(until_stopped()),
            deliveries.run_with_graceful_shutdown(until_stopped()),
        );
        if let Database::Sqlite(_, conn) = self.database {
            conn.close().await;
        }
        Ok(http?)
    }
}
