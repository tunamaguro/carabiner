use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod};
use test_context::{AsyncTestContext, TestContext};
use tokio::task::JoinHandle;
use tokio_postgres::tls::NoTlsStream;
use tokio_postgres::{Client, Config, Connection, NoTls, Socket};

/// テストごとに作って消す PostgreSQL のデータベース。
///
/// サーバーは環境変数 `POSTGRES_DATABASE_URL` に、tokio-postgres の接続文字列で指定する。
/// URL（`postgres://root:password@127.0.0.1:5432/app`）と `key=value`（`host=/run/postgresql user=test_user dbname=test_db`）のどちらでもよい。
/// 接続するロールには `CREATEDB` の権限が要る。
///
/// `setup` でデータベースを作り、`teardown` で残っている接続ごと消す。テストが panic しても消す。
pub struct PostgresDatabase {
    server: Config,
    name: String,
    config: Config,
    pool: Pool,
}

impl PostgresDatabase {
    /// このデータベースへのコネクションプール。接続は最初に取り出すときに開く。
    pub fn pool(&self) -> &Pool {
        &self.pool
    }

    /// プールを通さずにこのデータベースに接続する。
    ///
    /// 返した [`PostgresConnection`] を動かすまで `Client` は応答しない。[`PostgresConnection::spawn`] で動かすか、自分で poll する。
    pub async fn connect(&self) -> (Client, PostgresConnection) {
        let (client, connection) = self
            .config
            .connect(NoTls)
            .await
            .expect("cannot connect to the test PostgreSQL server");
        (client, PostgresConnection(connection))
    }
}

impl AsyncTestContext for PostgresDatabase {
    async fn setup() -> Self {
        let server: Config = std::env::var("POSTGRES_DATABASE_URL")
            .expect("POSTGRES_DATABASE_URL must hold the test PostgreSQL server; start the server in compose.yaml")
            .parse()
            .expect("POSTGRES_DATABASE_URL is not a tokio-postgres connection string");

        // 英小文字、数字、`_` だけなので、SQL に引用符なしで書ける。
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "carabiner_test_{}_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );

        let (client, connection) = server
            .connect(NoTls)
            .await
            .expect("cannot connect to the test PostgreSQL server");
        tokio::spawn(connection);
        client
            .batch_execute(&format!("CREATE DATABASE {name}"))
            .await
            .expect("cannot create the test database");

        let mut config = server.clone();
        config.dbname(&name);
        let manager = Manager::from_config(
            config.clone(),
            NoTls,
            ManagerConfig {
                recycling_method: RecyclingMethod::Fast,
            },
        );
        let pool = Pool::builder(manager)
            .build()
            .expect("cannot build the connection pool");
        Self {
            server,
            name,
            config,
            pool,
        }
    }

    async fn teardown(self) {
        self.pool.close();
        let (client, connection) = self
            .server
            .connect(NoTls)
            .await
            .expect("cannot connect to the test PostgreSQL server");
        tokio::spawn(connection);
        client
            .batch_execute(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .await
            .expect("cannot drop the test database");
    }
}

/// [`PostgresDatabase::connect`] の `Client` の通信を担うコネクション。
pub struct PostgresConnection(Connection<Socket, NoTlsStream>);

impl PostgresConnection {
    /// tokio のランタイムでコネクションを動かす。コネクションが終わると、その結果を返す。
    pub fn spawn(self) -> JoinHandle<Result<(), tokio_postgres::Error>> {
        tokio::spawn(self.0)
    }
}

/// テストごとに開くメモリ上の SQLite のデータベース。
///
/// `rusqlite::Connection` として使える。データベースは値を drop すると消える。
pub struct SqliteDatabase(rusqlite::Connection);

impl TestContext for SqliteDatabase {
    fn setup() -> Self {
        Self(
            rusqlite::Connection::open_in_memory()
                .expect("cannot open an in-memory SQLite database"),
        )
    }
}

impl Deref for SqliteDatabase {
    type Target = rusqlite::Connection;

    fn deref(&self) -> &rusqlite::Connection {
        &self.0
    }
}

impl DerefMut for SqliteDatabase {
    fn deref_mut(&mut self) -> &mut rusqlite::Connection {
        &mut self.0
    }
}
