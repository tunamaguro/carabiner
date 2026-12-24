use carabiner_migrator::{AsyncMigrator, Migration, PgMigrator, TransactionKind};
use carabiner_test_db::PostgresDatabase;
use test_context::test_context;

const CREATE_RUNS_SLOW_ENOUGH_TO_OVERLAP: &str = "CREATE TABLE runs (id INT); SELECT pg_sleep(0.3)";

fn migration(version: i64, query: &'static str) -> Migration {
    Migration {
        version,
        description: "test".into(),
        query: query.into(),
        tx_kind: TransactionKind::InTx,
    }
}

async fn runs(client: &tokio_postgres::Client) -> Vec<i32> {
    client
        .query("SELECT id FROM runs ORDER BY id", &[])
        .await
        .expect("cannot read runs")
        .iter()
        .map(|row| row.get(0))
        .collect()
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn rerun_applies_nothing(db: &PostgresDatabase) {
    let (mut client, conn) = db.connect().await;
    conn.spawn();
    let migrations = [
        migration(1, "CREATE TABLE runs (id INT)"),
        migration(2, "INSERT INTO runs VALUES (2)"),
    ];

    for _ in 0..3 {
        PgMigrator::new(&mut client)
            .run_migrate(&migrations)
            .await
            .unwrap();
    }

    assert_eq!(runs(&client).await, [2]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn concurrent_runs_apply_once(db: &PostgresDatabase) {
    let (mut client_a, conn_a) = db.connect().await;
    conn_a.spawn();
    let (mut client_b, conn_b) = db.connect().await;
    conn_b.spawn();
    let migrations = [
        migration(1, CREATE_RUNS_SLOW_ENOUGH_TO_OVERLAP),
        migration(2, "INSERT INTO runs VALUES (2)"),
    ];

    let mut migrator_a = PgMigrator::new(&mut client_a);
    let mut migrator_b = PgMigrator::new(&mut client_b);
    let (a, b) = tokio::join!(
        migrator_a.run_migrate(&migrations),
        migrator_b.run_migrate(&migrations),
    );

    a.unwrap();
    b.unwrap();
    assert_eq!(runs(&client_a).await, [2]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn concurrent_runs_with_create_index_concurrently_succeed(db: &PostgresDatabase) {
    let (mut client_a, conn_a) = db.connect().await;
    conn_a.spawn();
    let (mut client_b, conn_b) = db.connect().await;
    conn_b.spawn();
    let migrations = [
        migration(1, CREATE_RUNS_SLOW_ENOUGH_TO_OVERLAP),
        Migration {
            tx_kind: TransactionKind::Preserve,
            ..migration(2, "CREATE INDEX CONCURRENTLY runs_id ON runs (id)")
        },
    ];

    let mut migrator_a = PgMigrator::new(&mut client_a);
    let mut migrator_b = PgMigrator::new(&mut client_b);
    let (a, b) = tokio::join!(
        migrator_a.run_migrate(&migrations),
        migrator_b.run_migrate(&migrations),
    );

    a.unwrap();
    b.unwrap();
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn only_added_migrations_are_applied(db: &PostgresDatabase) {
    let (mut client, conn) = db.connect().await;
    conn.spawn();
    let migrations = [
        migration(1, "CREATE TABLE runs (id INT)"),
        migration(2, "INSERT INTO runs VALUES (2)"),
        migration(3, "INSERT INTO runs VALUES (3)"),
    ];
    PgMigrator::new(&mut client)
        .run_migrate(&migrations[..2])
        .await
        .unwrap();

    PgMigrator::new(&mut client)
        .run_migrate(&migrations)
        .await
        .unwrap();

    assert_eq!(runs(&client).await, [2, 3]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn diverged_history_is_rejected_without_applying(db: &PostgresDatabase) {
    let (mut client, conn) = db.connect().await;
    conn.spawn();
    let first = migration(1, "CREATE TABLE runs (id INT)");
    let third = migration(3, "INSERT INTO runs VALUES (3)");
    let pending = migration(4, "INSERT INTO runs VALUES (4)");
    PgMigrator::new(&mut client)
        .run_migrate(&[first.clone(), third.clone()])
        .await
        .unwrap();

    let renamed = Migration {
        description: "renamed".into(),
        ..third.clone()
    };
    let cases = [
        (
            "changed query",
            vec![
                first.clone(),
                migration(3, "INSERT INTO runs VALUES (30)"),
                pending.clone(),
            ],
        ),
        (
            "changed description",
            vec![first.clone(), renamed, pending.clone()],
        ),
        (
            "missing applied migration",
            vec![first.clone(), pending.clone()],
        ),
        (
            "inserted before applied migration",
            vec![
                first,
                migration(2, "INSERT INTO runs VALUES (2)"),
                third,
                pending,
            ],
        ),
    ];
    for (case, migrations) in cases {
        let result = PgMigrator::new(&mut client).run_migrate(&migrations).await;

        assert!(result.is_err(), "{case}");
        assert_eq!(runs(&client).await, [3], "{case}");
    }
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn migrations_after_failure_are_not_applied(db: &PostgresDatabase) {
    let (mut client, conn) = db.connect().await;
    conn.spawn();

    let result = PgMigrator::new(&mut client)
        .run_migrate(&[
            migration(1, "CREATE TABLE runs (id INT)"),
            migration(2, "INSERT INTO runs VALUES (2)"),
            migration(3, "SELECT 1 / 0"),
            migration(4, "INSERT INTO runs VALUES (4)"),
        ])
        .await;

    assert!(result.is_err());
    assert_eq!(runs(&client).await, [2]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn migration_is_rolled_back_when_recording_fails(db: &PostgresDatabase) {
    let (mut client, conn) = db.connect().await;
    conn.spawn();

    // クエリの失敗はPostgreSQLの暗黙のトランザクションでも取り消されるため、記録だけを失敗させる
    let result = PgMigrator::new(&mut client)
        .table_name("history")
        .run_migrate(&[
            migration(1, "CREATE TABLE runs (id INT)"),
            migration(2, "INSERT INTO runs VALUES (2); DROP TABLE history"),
        ])
        .await;

    assert!(result.is_err());
    assert!(runs(&client).await.is_empty());
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn rerun_after_fixing_failure_resumes(db: &PostgresDatabase) {
    let (mut client, conn) = db.connect().await;
    conn.spawn();
    let mut migrations = [
        migration(1, "CREATE TABLE runs (id INT)"),
        migration(2, "INSERT INTO runs VALUES (2)"),
        migration(3, "SELECT 1 / 0"),
        migration(4, "INSERT INTO runs VALUES (4)"),
    ];
    PgMigrator::new(&mut client)
        .run_migrate(&migrations)
        .await
        .unwrap_err();

    migrations[2] = migration(3, "INSERT INTO runs VALUES (3)");
    PgMigrator::new(&mut client)
        .run_migrate(&migrations)
        .await
        .unwrap();

    assert_eq!(runs(&client).await, [2, 3, 4]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn failure_does_not_block_other_connections(db: &PostgresDatabase) {
    // 接続を閉じるとロックも解放されるため、失敗した側の接続は最後まで開いておく
    let (mut failed_client, failed_conn) = db.connect().await;
    failed_conn.spawn();
    let (mut other_client, other_conn) = db.connect().await;
    other_conn.spawn();
    PgMigrator::new(&mut failed_client)
        .run_migrate(&[migration(1, "SELECT 1 / 0")])
        .await
        .unwrap_err();

    PgMigrator::new(&mut other_client)
        .lock_retry_count(Some(0))
        .run_migrate(&[migration(1, "SELECT 1")])
        .await
        .unwrap();

    assert!(!failed_client.is_closed());
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn preserve_runs_outside_transaction(db: &PostgresDatabase) {
    let (mut client, conn) = db.connect().await;
    conn.spawn();

    // `CREATE INDEX CONCURRENTLY`はトランザクションの中では失敗する
    PgMigrator::new(&mut client)
        .run_migrate(&[
            migration(1, "CREATE TABLE runs (id INT)"),
            Migration {
                tx_kind: TransactionKind::Preserve,
                ..migration(2, "CREATE INDEX CONCURRENTLY runs_id ON runs (id)")
            },
        ])
        .await
        .unwrap();
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn preserve_is_applied_once(db: &PostgresDatabase) {
    let (mut client, conn) = db.connect().await;
    conn.spawn();
    let migrations = [
        migration(1, "CREATE TABLE runs (id INT)"),
        Migration {
            tx_kind: TransactionKind::Preserve,
            ..migration(2, "INSERT INTO runs VALUES (2)")
        },
    ];

    for _ in 0..2 {
        PgMigrator::new(&mut client)
            .run_migrate(&migrations)
            .await
            .unwrap();
    }

    assert_eq!(runs(&client).await, [2]);
}
