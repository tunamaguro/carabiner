//! テストで使い捨てる PostgreSQL のデータベース。
//!
//! テストごとにサーバーを起動するより速いので、一つのテスト用のサーバーに、テストごとに新しいデータベースを作る。
//! `#[test_context(PostgresDatabase)]` を付けたテストで使う。
//!
//! ```ignore
//! #[test_context(PostgresDatabase)]
//! #[tokio::test]
//! async fn test(db: &mut PostgresDatabase) {
//!     let client = db.connect().await;
//! }
//! ```

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use test_context::AsyncTestContext;
use tokio_postgres::{Client, Config, NoTls};

const SERVER_ENV: &str = "CARABINER_TEST_POSTGRES";

/// テスト用のサーバーに作った、ほかのテストと名前が重ならないデータベース。
///
/// サーバーは環境変数 `CARABINER_TEST_POSTGRES` に、tokio-postgres の接続文字列で指定する。
/// URL（`postgres://root:password@127.0.0.1:5432/app`）と `key=value`（`host=/run/postgresql user=test_user dbname=test_db`）のどちらでもよい。
/// 接続するロールには `CREATEDB` の権限が要る。
///
/// `setup` でデータベースを作り、`teardown` で残っている接続ごと消す。テストが panic しても消す。
pub struct PostgresDatabase {
    server: Config,
    config: Config,
    name: String,
}

impl PostgresDatabase {
    /// このデータベースに接続する設定。
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// このデータベースに接続する。コネクションを動かすタスクは tokio のランタイムに spawn する。
    pub async fn connect(&self) -> Client {
        connect(&self.config).await
    }
}

impl AsyncTestContext for PostgresDatabase {
    async fn setup() -> Self {
        let server = server();
        let name = unique_name();
        execute(&server, &format!("CREATE DATABASE {name}")).await;
        let mut config = server.clone();
        config.dbname(&name);
        Self {
            server,
            config,
            name,
        }
    }

    async fn teardown(self) {
        execute(
            &self.server,
            &format!("DROP DATABASE {} WITH (FORCE)", self.name),
        )
        .await;
    }
}

fn server() -> Config {
    let hint = "Start the PostgreSQL server in compose.yaml; the Nix dev shell points \
                CARABINER_TEST_POSTGRES at it.";
    let value = std::env::var(SERVER_ENV).unwrap_or_else(|_| {
        panic!("{SERVER_ENV} must hold a connection string for the test PostgreSQL server. {hint}")
    });
    value.parse().unwrap_or_else(|e| {
        panic!("{SERVER_ENV} is not a tokio-postgres connection string: {e}. {hint}")
    })
}

async fn connect(config: &Config) -> Client {
    let (client, connection) = config.connect(NoTls).await.unwrap_or_else(|e| {
        panic!("cannot connect to the test PostgreSQL server in {SERVER_ENV}: {e}")
    });
    tokio::spawn(connection);
    client
}

async fn execute(server: &Config, query: &str) {
    connect(server)
        .await
        .batch_execute(query)
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"));
}

/// 英小文字、数字、`_` だけの名前。SQL に引用符なしで書ける。
fn unique_name() -> String {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    format!(
        "carabiner_test_{}_{}_{nanos}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}
