use std::ops::Deref;

/// テストごとに作って消す PostgreSQL のデータベース
///
/// 接続先は環境変数`POSTGRES_DATABASE_URL`で決定される
pub struct PostgresDatabase {
    db_name: String,
    admin_config: tokio_postgres::Config,
    connection_config: tokio_postgres::Config,
    pool: deadpool_postgres::Pool,
}

impl Deref for PostgresDatabase {
    type Target = deadpool_postgres::Pool;
    fn deref(&self) -> &Self::Target {
        &self.pool
    }
}

impl PostgresDatabase {
    /// プールを経由せずにデータベースに接続する
    ///
    /// `client`を使う前に`TokioPostgresConnection`をspawnさせておく必要がある
    pub async fn connect(&self) -> (tokio_postgres::Client, TokioPostgresConnection) {
        let (client, connection) = self
            .connection_config
            .connect(tokio_postgres::NoTls)
            .await
            .expect("cannot connect to the test PostgreSQL server");
        (client, TokioPostgresConnection(connection))
    }
}

impl test_context::AsyncTestContext for PostgresDatabase {
    async fn setup() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let admin_config: tokio_postgres::Config = std::env::var("POSTGRES_DATABASE_URL")
            .expect("POSTGRES_DATABASE_URL must hold the test PostgreSQL server; start the server in compose.yaml")
            .parse()
            .expect("POSTGRES_DATABASE_URL is not a tokio-postgres connection string");
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let db_name = format!(
            "carabiner_test_{}_{}",
            COUNTER.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        let (client, connection) = admin_config
            .connect(tokio_postgres::NoTls)
            .await
            .expect("cannot connect to the test PostgreSQL server");

        TokioPostgresConnection(connection).spawn();

        client
            .batch_execute(&format!("CREATE DATABASE {db_name}"))
            .await
            .expect("cannot create database");

        let mut config = admin_config.clone();
        config.dbname(db_name.clone());

        let manager = deadpool_postgres::Manager::from_config(
            config.clone(),
            tokio_postgres::NoTls,
            Default::default(),
        );
        let pool = deadpool_postgres::Pool::builder(manager)
            .build()
            .expect("cannot build connection pool");

        Self {
            db_name,
            admin_config,
            connection_config: config,
            pool,
        }
    }
    async fn teardown(self) {
        let (client, connection) = self
            .admin_config
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        TokioPostgresConnection(connection).spawn();

        client
            .batch_execute(&format!("DROP DATABASE {} WITH (FORCE)", self.db_name))
            .await
            .expect("cannot drop the test database");
    }
}

/// [`PostgresDatabase::connect`] の `Client` の通信を担うコネクション
pub struct TokioPostgresConnection(
    pub tokio_postgres::Connection<tokio_postgres::Socket, tokio_postgres::tls::NoTlsStream>,
);
impl TokioPostgresConnection {
    /// tokio のランタイムでコネクションを動かす
    pub fn spawn(self) -> tokio::task::JoinHandle<()> {
        let conn = self.0;
        tokio::spawn(async move {
            if let Err(e) = conn.await {
                panic!("connection error: {e}");
            }
        })
    }
}

/// テストごとに開くメモリ上の SQLite のデータベース
pub struct RusqliteDatabase(pub rusqlite::Connection);

impl test_context::TestContext for RusqliteDatabase {
    fn setup() -> Self {
        Self(
            rusqlite::Connection::open_in_memory()
                .expect("cannot open an in-memory SQLite database"),
        )
    }
}

impl Deref for RusqliteDatabase {
    type Target = rusqlite::Connection;

    fn deref(&self) -> &rusqlite::Connection {
        &self.0
    }
}

impl std::ops::DerefMut for RusqliteDatabase {
    fn deref_mut(&mut self) -> &mut rusqlite::Connection {
        &mut self.0
    }
}
