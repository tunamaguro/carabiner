use std::borrow::Cow;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use carabiner_migrate::{AsyncMigrator, Error, Migration, TransactionKind};
use tokio_postgres::{Client, Config, NoTls};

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

async fn connect(config: &Config) -> Client {
    let (client, connection) = config.connect(NoTls).await.unwrap();
    tokio::spawn(connection);
    client
}

async fn with_database<F, Fut>(test: F)
where
    F: FnOnce(Config) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let url = std::env::var("CARABINER_TEST_POSTGRES_URL")
        .expect("CARABINER_TEST_POSTGRES_URL must point to a PostgreSQL server");
    let server: Config = url.parse().unwrap();
    let admin = connect(&server).await;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let name = format!(
        "carabiner_test_{}_{}_{nanos}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .await
        .unwrap();

    let mut config = server.clone();
    config.dbname(&name);
    let outcome = tokio::spawn(test(config)).await;

    admin
        .batch_execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .await
        .unwrap();
    if let Err(e) = outcome {
        std::panic::resume_unwind(e.into_panic());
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

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn applies_migrations_in_name_order() {
    with_database(|config| async move {
        let mut client = connect(&config).await;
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
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn running_twice_applies_nothing_new() {
    with_database(|config| async move {
        let mut client = connect(&config).await;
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
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn edited_applied_migration_fails_and_applies_nothing() {
    with_database(|config| async move {
        let mut client = connect(&config).await;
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
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn applied_migration_missing_from_the_list_is_ignored() {
    with_database(|config| async move {
        let mut client = connect(&config).await;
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
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn duplicate_names_fail_before_touching_the_database() {
    with_database(|config| async move {
        let mut client = connect(&config).await;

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
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn failed_migration_leaves_no_trace_and_a_new_one_fixes_it() {
    with_database(|config| async move {
        let mut client = connect(&config).await;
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
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn preserve_runs_outside_a_transaction() {
    with_database(|config| async move {
        let mut client = connect(&config).await;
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
        assert!(
            matches!(result, Err(Error::Migration { name, .. }) if name == "3_index_post_again")
        );
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn pending_migration_sorting_before_an_applied_one_is_applied() {
    with_database(|config| async move {
        let mut client = connect(&config).await;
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
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn concurrent_runs_apply_each_migration_once() {
    with_database(|config| async move {
        let mut a = connect(&config).await;
        let mut b = connect(&config).await;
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
    })
    .await;
}

#[tokio::test]
#[ignore = "needs PostgreSQL; set CARABINER_TEST_POSTGRES_URL"]
async fn records_history_in_the_given_table() {
    with_database(|config| async move {
        let mut client = connect(&config).await;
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
    })
    .await;
}
