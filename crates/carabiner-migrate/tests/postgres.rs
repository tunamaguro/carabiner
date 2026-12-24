use std::time::Duration;

use carabiner_migrate::{
    Ahead, AsyncMigrator, Config, ErrorKind, Migration, TransactionKind, embed_migrations,
};
use carabiner_test_db::PostgresDatabase;
use test_context::test_context;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use tokio_postgres::Client;

const CREATE_LOG: &str = "CREATE TABLE log (id BIGSERIAL PRIMARY KEY, name TEXT NOT NULL)";

async fn connect(db: &PostgresDatabase) -> Client {
    let (client, connection) = db.connect().await;
    connection.spawn();
    client
}

fn migration(name: &str, query: &str) -> Migration {
    let (version, description) = name.split_once('_').expect("<version>_<description>");
    Migration {
        version: version.parse().expect("a version is a number"),
        description: description.to_owned().into(),
        query: query.to_owned().into(),
        tx_kind: TransactionKind::InTx,
    }
}

/// 適用されると、自分の名前を `log` に書くマイグレーション。
fn logging(names: &[&str]) -> Vec<Migration> {
    names
        .iter()
        .map(|name| migration(name, &format!("INSERT INTO log (name) VALUES ('{name}')")))
        .collect()
}

/// 適用されたマイグレーションの名前を、適用された順に返す。
async fn applied(client: &Client) -> Vec<String> {
    client
        .query("SELECT name FROM log ORDER BY id", &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect()
}

async fn table_exists(client: &Client, name: &str) -> bool {
    client
        .query_one(
            "SELECT EXISTS (SELECT FROM pg_tables WHERE tablename = $1)",
            &[&name],
        )
        .await
        .unwrap()
        .get(0)
}

/// `1_a` を適用したあと、`2_blocked` の途中で止まるマイグレーション。
/// 返した `Client` を drop すると、続きが進む。
async fn blocked_migrations(db: &PostgresDatabase) -> (Client, Vec<Migration>) {
    let blocker = connect(db).await;
    blocker.batch_execute("CREATE TABLE gate ()").await.unwrap();
    blocker
        .batch_execute("BEGIN; LOCK TABLE gate")
        .await
        .unwrap();
    let mut migrations = logging(&["1_a"]);
    migrations.push(migration(
        "2_blocked",
        "SELECT FROM gate; INSERT INTO log (name) VALUES ('2_blocked')",
    ));
    (blocker, migrations)
}

async fn wait_until_the_first_is_applied(client: &Client) {
    timeout(Duration::from_secs(30), async {
        while applied(client).await.is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("no migration was applied");
}

// マイグレーションを適用する

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn embedded_migrations_are_applied(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client
        .migrate(&Config::default(), embed_migrations!("tests/migrations"))
        .await
        .unwrap();

    assert!(table_exists(&client, "post").await);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn migrations_are_applied_in_version_order(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();

    client
        .migrate(&Config::default(), &logging(&["10_c", "9_b", "1_a"]))
        .await
        .unwrap();

    assert_eq!(applied(&client).await, ["1_a", "9_b", "10_c"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn applied_migrations_are_not_applied_again(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(&Config::default(), &logging(&["1_a"]))
        .await
        .unwrap();

    client
        .migrate(&Config::default(), &logging(&["1_a"]))
        .await
        .unwrap();

    assert_eq!(applied(&client).await, ["1_a"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn only_new_migrations_are_applied(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(&Config::default(), &logging(&["1_a"]))
        .await
        .unwrap();

    client
        .migrate(&Config::default(), &logging(&["1_a", "2_b"]))
        .await
        .unwrap();

    assert_eq!(applied(&client).await, ["1_a", "2_b"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_statement_that_refuses_a_transaction_runs_with_preserve(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    let index = Migration {
        tx_kind: TransactionKind::Preserve,
        ..migration("1_index", "CREATE INDEX CONCURRENTLY ON log (name)")
    };

    let result = client.migrate(&Config::default(), &[index]).await;

    assert!(result.is_ok(), "{result:?}");
}

// 失敗したとき

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_failed_migration_is_undone_and_earlier_ones_stay(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    let mut migrations = logging(&["1_a"]);
    migrations.push(migration(
        "2_b",
        "INSERT INTO log (name) VALUES ('2_b'); INSERT INTO missing VALUES (1)",
    ));

    let error = client
        .migrate(&Config::default(), &migrations)
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Migration);
    assert_eq!(applied(&client).await, ["1_a"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_failed_migration_is_applied_by_the_next_run(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(
            &Config::default(),
            &[migration("1_a", "INSERT INTO missing VALUES (1)")],
        )
        .await
        .unwrap_err();

    client
        .migrate(&Config::default(), &logging(&["1_a"]))
        .await
        .unwrap();

    assert_eq!(applied(&client).await, ["1_a"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn duplicate_versions_are_rejected(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();

    let error = client
        .migrate(&Config::default(), &logging(&["1_a", "1_b"]))
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::DuplicateVersion);
    assert!(applied(&client).await.is_empty());
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_database_that_cannot_be_written_is_a_database_error(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client
        .batch_execute("SET default_transaction_read_only = on")
        .await
        .unwrap();

    let error = client
        .migrate(&Config::default(), &logging(&["1_a"]))
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Database);
}

// ファイルと履歴が食い違うとき

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_database_ahead_is_rejected_by_default(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(&Config::default(), &logging(&["1_a", "2_b"]))
        .await
        .unwrap();

    let error = client
        .migrate(&Config::default(), &logging(&["1_a"]))
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_database_ahead_is_accepted_with_warn(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(&Config::default(), &logging(&["1_a", "2_b"]))
        .await
        .unwrap();
    let config = Config {
        ahead: Ahead::Warn,
        ..Default::default()
    };

    client.migrate(&config, &logging(&["1_a"])).await.unwrap();

    assert_eq!(applied(&client).await, ["1_a", "2_b"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn an_edited_migration_is_rejected(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(&Config::default(), &logging(&["1_a"]))
        .await
        .unwrap();
    let mut migrations = logging(&["1_a", "2_b"]);
    migrations[0].query = "SELECT 1".into();

    let error = client
        .migrate(&Config::default(), &migrations)
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(applied(&client).await, ["1_a"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_renamed_migration_is_rejected(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(&Config::default(), &logging(&["1_a"]))
        .await
        .unwrap();
    let mut migrations = logging(&["1_a", "2_b"]);
    migrations[0].description = "renamed".into();

    let error = client
        .migrate(&Config::default(), &migrations)
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(applied(&client).await, ["1_a"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_deleted_migration_is_rejected(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(&Config::default(), &logging(&["1_a", "2_b"]))
        .await
        .unwrap();

    let error = client
        .migrate(&Config::default(), &logging(&["2_b", "3_c"]))
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(applied(&client).await, ["1_a", "2_b"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_new_migration_older_than_the_last_applied_is_rejected(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(&Config::default(), &logging(&["2_b"]))
        .await
        .unwrap();

    let error = client
        .migrate(&Config::default(), &logging(&["1_a", "2_b", "3_c"]))
        .await
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(applied(&client).await, ["2_b"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn the_error_lists_every_conflict_on_its_own_line_in_version_order(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
        .migrate(
            &Config::default(),
            &logging(&["1_same", "2_edited", "3_deleted", "5_last"]),
        )
        .await
        .unwrap();
    let mut migrations = logging(&["1_same", "2_edited", "4_late", "5_last"]);
    migrations[1].query = "SELECT 1".into();

    let message = client
        .migrate(&Config::default(), &migrations)
        .await
        .unwrap_err()
        .to_string();

    let listed: Vec<&str> = message
        .lines()
        .filter_map(|line| {
            ["1_same", "2_edited", "3_deleted", "4_late", "5_last"]
                .into_iter()
                .find(|name| line.contains(name))
        })
        .collect();
    assert_eq!(listed, ["2_edited", "3_deleted", "4_late"], "{message}");
}

// 履歴の表とまとまり

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn the_history_is_kept_in_carabiner_migrations_by_default(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.migrate(&Config::default(), &[]).await.unwrap();

    assert!(table_exists(&client, "carabiner_migrations").await);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn the_configured_table_name_is_used_as_is(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    let config = Config {
        table: r#"app."migrations""#,
        ..Default::default()
    };

    client.migrate(&config, &[]).await.unwrap();

    assert!(table_exists(&client, r#"app."migrations""#).await);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn sets_with_different_tables_do_not_affect_each_other(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    let jobs = Config {
        table: "carabiner_jobs_migrations",
        ..Default::default()
    };
    client
        .migrate(&jobs, &logging(&["1_job", "2_job"]))
        .await
        .unwrap();

    client
        .migrate(&Config::default(), &logging(&["1_app"]))
        .await
        .unwrap();

    assert_eq!(applied(&client).await, ["1_job", "2_job", "1_app"]);
}

// 複数のプロセスから同時に実行する

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn concurrent_runs_apply_each_migration_once(db: &PostgresDatabase) {
    let client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();

    let mut runs = JoinSet::new();
    for _ in 0..8 {
        let mut client = connect(db).await;
        runs.spawn(async move {
            client
                .migrate(&Config::default(), &logging(&["1_a", "2_b", "3_c"]))
                .await
        });
    }
    let results = runs.join_all().await;

    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(applied(&client).await, ["1_a", "2_b", "3_c"]);
}

/// `CREATE INDEX CONCURRENTLY` は、ほかのトランザクションが終わるのを待つ。
/// 順番を待つ側の実行がトランザクションを開いたままだと、互いに待ち合って失敗する。
#[test_context(PostgresDatabase)]
#[tokio::test]
async fn concurrent_runs_can_create_an_index_concurrently(db: &PostgresDatabase) {
    let migrations = [
        migration(
            "1_create_item",
            "CREATE TABLE item (id BIGINT); SELECT pg_sleep(0.5)",
        ),
        Migration {
            tx_kind: TransactionKind::Preserve,
            ..migration("2_index_item", "CREATE INDEX CONCURRENTLY ON item (id)")
        },
    ];

    let mut runs = JoinSet::new();
    for _ in 0..8 {
        let mut client = connect(db).await;
        let migrations = migrations.clone();
        runs.spawn(async move { client.migrate(&Config::default(), &migrations).await });
    }
    let results = runs.join_all().await;

    assert!(results.iter().all(Result::is_ok), "{results:?}");
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_set_does_not_wait_for_another_set(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    let (_blocker, job_migrations) = blocked_migrations(db).await;
    let mut jobs_client = connect(db).await;
    tokio::spawn(async move {
        let jobs = Config {
            table: "carabiner_jobs_migrations",
            ..Default::default()
        };
        jobs_client.migrate(&jobs, &job_migrations).await
    });
    wait_until_the_first_is_applied(&client).await;

    timeout(
        Duration::from_secs(10),
        client.migrate(&Config::default(), &logging(&["1_app"])),
    )
    .await
    .expect("waited for the other set")
    .unwrap();

    assert_eq!(applied(&client).await, ["1_a", "1_app"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn dropping_a_run_with_its_client_lets_the_next_run_finish(db: &PostgresDatabase) {
    let mut client = connect(db).await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    let (blocker, migrations) = blocked_migrations(db).await;
    let mut dropped_client = connect(db).await;
    let dropped_migrations = migrations.clone();
    let run = tokio::spawn(async move {
        dropped_client
            .migrate(&Config::default(), &dropped_migrations)
            .await
    });
    wait_until_the_first_is_applied(&client).await;

    run.abort();
    drop(blocker);
    timeout(
        Duration::from_secs(30),
        client.migrate(&Config::default(), &migrations),
    )
    .await
    .expect("waited for the dropped run")
    .unwrap();

    assert_eq!(applied(&client).await, ["1_a", "2_blocked"]);
}
