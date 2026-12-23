use std::borrow::Cow;

use carabiner_migrate::{AsyncMigrator, Error, Migration, TransactionKind};
use carabiner_test_db::PostgresDatabase;
use test_context::test_context;
use tokio_postgres::Client;

const TABLE: &str = "schema_migrations";

fn migration(name: &'static str, query: &'static str) -> Migration {
    Migration {
        name: Cow::Borrowed(name),
        query: Cow::Borrowed(query),
        tx_kind: TransactionKind::InTx,
    }
}

fn preserve(name: &'static str, query: &'static str) -> Migration {
    Migration {
        tx_kind: TransactionKind::Preserve,
        ..migration(name, query)
    }
}

async fn history(client: &Client) -> Vec<String> {
    names(client, &format!("SELECT name FROM {TABLE} ORDER BY name")).await
}

async fn names(client: &Client, query: &str) -> Vec<String> {
    client
        .query(query, &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect()
}

async fn table_exists(client: &Client, table: &str) -> bool {
    client
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM pg_tables WHERE schemaname = 'public' AND tablename = $1)",
            &[&table],
        )
        .await
        .unwrap()
        .get(0)
}

async fn advisory_locks(client: &Client) -> i64 {
    client
        .query_one(
            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' \
             AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
            &[],
        )
        .await
        .unwrap()
        .get(0)
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn applies_migrations_in_name_order(db: &PostgresDatabase) {
    let mut client = db.connect().await;
    let migrations = [
        migration("2_add_post", "INSERT INTO post (id) VALUES (1)"),
        migration(
            "1_create_post",
            "CREATE TABLE post (id INTEGER PRIMARY KEY)",
        ),
    ];

    client.migrate(TABLE, &migrations).await.unwrap();

    assert_eq!(history(&client).await, ["1_create_post", "2_add_post"]);
    let posts: i64 = client
        .query_one("SELECT count(*) FROM post", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(posts, 1);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn running_twice_applies_nothing_new(db: &PostgresDatabase) {
    let mut client = db.connect().await;
    let migrations = [
        migration(
            "1_create_post",
            "CREATE TABLE post (id INTEGER PRIMARY KEY)",
        ),
        migration("2_add_post", "INSERT INTO post (id) VALUES (1)"),
    ];

    client.migrate(TABLE, &migrations).await.unwrap();
    client.migrate(TABLE, &migrations).await.unwrap();

    assert_eq!(history(&client).await, ["1_create_post", "2_add_post"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn edited_applied_migration_fails_and_applies_nothing(db: &PostgresDatabase) {
    let mut client = db.connect().await;
    client
        .migrate(
            TABLE,
            &[migration("1_create_post", "CREATE TABLE post (id INTEGER)")],
        )
        .await
        .unwrap();

    let result = client
        .migrate(
            TABLE,
            &[
                migration("1_create_post", "CREATE TABLE post (id BIGINT)"),
                migration("2_create_account", "CREATE TABLE account (id INTEGER)"),
            ],
        )
        .await;

    assert!(matches!(result, Err(Error::ChecksumMismatch { name }) if name == "1_create_post"));
    assert_eq!(history(&client).await, ["1_create_post"]);
    assert!(!table_exists(&client, "account").await);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn applied_migration_missing_from_the_list_is_ignored(db: &PostgresDatabase) {
    let mut client = db.connect().await;
    let first = migration("1_create_post", "CREATE TABLE post (id INTEGER)");
    client
        .migrate(
            TABLE,
            &[
                first.clone(),
                migration("2_create_account", "CREATE TABLE account (id INTEGER)"),
            ],
        )
        .await
        .unwrap();

    client
        .migrate(
            TABLE,
            &[
                first,
                migration("3_create_tag", "CREATE TABLE tag (id INTEGER)"),
            ],
        )
        .await
        .unwrap();

    assert_eq!(
        history(&client).await,
        ["1_create_post", "2_create_account", "3_create_tag"]
    );
    assert!(table_exists(&client, "tag").await);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn duplicate_names_fail_before_touching_the_database(db: &PostgresDatabase) {
    let mut client = db.connect().await;

    let result = client
        .migrate(
            TABLE,
            &[
                migration("1_create_post", "CREATE TABLE post (id INTEGER)"),
                migration("1_create_post", "CREATE TABLE account (id INTEGER)"),
            ],
        )
        .await;

    assert!(matches!(result, Err(Error::DuplicateName { name }) if name == "1_create_post"));
    assert!(!table_exists(&client, "schema_migrations").await);
    assert!(!table_exists(&client, "post").await);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn failed_migration_leaves_no_trace_and_a_new_one_fixes_it(db: &PostgresDatabase) {
    let mut client = db.connect().await;
    let first = migration("1_create_post", "CREATE TABLE post (id INTEGER)");

    let result = client
        .migrate(
            TABLE,
            &[
                first.clone(),
                migration(
                    "2_broken",
                    "CREATE TABLE account (id INTEGER); INSERT INTO missing VALUES (1);",
                ),
            ],
        )
        .await;

    assert!(matches!(result, Err(Error::Migration { name, .. }) if name == "2_broken"));
    assert_eq!(advisory_locks(&client).await, 0);
    assert_eq!(history(&client).await, ["1_create_post"]);
    assert!(table_exists(&client, "post").await);
    assert!(!table_exists(&client, "account").await);

    client
        .migrate(
            TABLE,
            &[
                first,
                migration("3_create_account", "CREATE TABLE account (id INTEGER)"),
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        history(&client).await,
        ["1_create_post", "3_create_account"]
    );
    assert!(table_exists(&client, "account").await);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn preserve_runs_outside_a_transaction(db: &PostgresDatabase) {
    let mut client = db.connect().await;
    let create = migration("1_create_post", "CREATE TABLE post (id INTEGER)");
    let index = preserve(
        "2_index_post",
        "CREATE INDEX CONCURRENTLY post_id ON post (id)",
    );

    client
        .migrate(TABLE, &[create.clone(), index.clone()])
        .await
        .unwrap();
    assert_eq!(history(&client).await, ["1_create_post", "2_index_post"]);

    let result = client
        .migrate(
            TABLE,
            &[
                create,
                index,
                migration(
                    "3_index_post_again",
                    "CREATE INDEX CONCURRENTLY post_id_again ON post (id)",
                ),
            ],
        )
        .await;
    assert!(matches!(result, Err(Error::Migration { name, .. }) if name == "3_index_post_again"));
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn pending_migration_sorting_before_an_applied_one_is_applied(db: &PostgresDatabase) {
    let mut client = db.connect().await;
    let later = migration("2_create_account", "CREATE TABLE account (id INTEGER)");
    client
        .migrate(TABLE, std::slice::from_ref(&later))
        .await
        .unwrap();

    client
        .migrate(
            TABLE,
            &[
                later,
                migration("1_create_post", "CREATE TABLE post (id INTEGER)"),
            ],
        )
        .await
        .unwrap();

    assert_eq!(
        history(&client).await,
        ["1_create_post", "2_create_account"]
    );
    assert!(table_exists(&client, "post").await);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn concurrent_runs_apply_each_migration_once(db: &PostgresDatabase) {
    let mut a = db.connect().await;
    let mut b = db.connect().await;
    let migrations = [
        migration(
            "1_create_post",
            "SELECT pg_sleep(0.2); CREATE TABLE post (id INTEGER)",
        ),
        migration("2_add_post", "INSERT INTO post (id) VALUES (1)"),
    ];

    let (from_a, from_b) =
        tokio::join!(a.migrate(TABLE, &migrations), b.migrate(TABLE, &migrations));

    from_a.unwrap();
    from_b.unwrap();
    assert_eq!(history(&a).await, ["1_create_post", "2_add_post"]);
    let posts: i64 = a
        .query_one("SELECT count(*) FROM post", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(posts, 1);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn records_history_in_the_given_table(db: &PostgresDatabase) {
    let mut client = db.connect().await;
    let migrations = [migration("1_create_post", "CREATE TABLE post (id INTEGER)")];

    client
        .migrate(r#"app "Migrations""#, &migrations)
        .await
        .unwrap();
    client
        .migrate(r#"app "Migrations""#, &migrations)
        .await
        .unwrap();

    assert_eq!(
        names(&client, r#"SELECT name FROM "app ""Migrations""""#).await,
        ["1_create_post"]
    );
    assert!(!table_exists(&client, "schema_migrations").await);
}
