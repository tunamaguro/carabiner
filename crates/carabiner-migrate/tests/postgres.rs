use std::collections::BTreeSet;

use carabiner_migrate::{AsyncMigrator, Migration, TransactionKind};
use carabiner_test_db::PostgresDatabase;
use common::Query::{Edited, Failing, Original};
use common::{Deploy, Model, Query, TABLE, log_insert, migration, quoted};
use test_context::test_context;
use tokio::task::JoinSet;
use tokio_postgres::Client;

mod common;

const CREATE_LOG: &str = "CREATE TABLE log (id BIGSERIAL PRIMARY KEY, name TEXT NOT NULL)";

async fn names(client: &Client, query: &str) -> Vec<String> {
    client
        .query(query, &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect()
}

async fn log(client: &Client) -> Vec<String> {
    names(client, "SELECT name FROM log ORDER BY id").await
}

async fn history(client: &Client, table: &str) -> BTreeSet<String> {
    let exists: bool = client
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM pg_tables \
             WHERE schemaname = current_schema() AND tablename = $1)",
            &[&table],
        )
        .await
        .unwrap()
        .get(0);
    if !exists {
        return BTreeSet::new();
    }
    names(client, &format!("SELECT name FROM {}", quoted(table)))
        .await
        .into_iter()
        .collect()
}

async fn database(db: &PostgresDatabase) -> Client {
    let client = db.connect().await;
    client.batch_execute(CREATE_LOG).await.unwrap();
    client
}

fn deploy(migrations: &[(&str, Query)]) -> Deploy {
    migrations
        .iter()
        .map(|&(name, query)| (name.to_owned(), query))
        .collect()
}

async fn assert_deploys_follow_the_model(db: &PostgresDatabase, deploys: &[Deploy]) {
    let mut client = database(db).await;
    let mut model = Model::default();
    for deploy in deploys {
        let migrations = common::migrations(deploy);
        for _ in 0..2 {
            model
                .deploy(deploy)
                .assert_matches(&client.migrate(TABLE, &migrations).await);
            assert_eq!(log(&client).await, model.log());
            assert_eq!(history(&client, TABLE).await, model.history());
        }
    }
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn shuffled_migrations_apply_in_name_order(db: &PostgresDatabase) {
    let deploys = [deploy(&[
        ("003_m", Original),
        ("001_m", Original),
        ("002_m", Original),
    ])];
    assert_deploys_follow_the_model(db, &deploys).await;
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_new_name_sorting_before_an_applied_one_still_applies(db: &PostgresDatabase) {
    let deploys = [
        deploy(&[("002_m", Original)]),
        deploy(&[("002_m", Original), ("001_m", Original)]),
    ];
    assert_deploys_follow_the_model(db, &deploys).await;
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn applied_names_missing_from_the_list_are_ignored(db: &PostgresDatabase) {
    let deploys = [
        deploy(&[("001_m", Original), ("002_m", Original)]),
        deploy(&[("001_m", Original), ("003_m", Original)]),
    ];
    assert_deploys_follow_the_model(db, &deploys).await;
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_failed_migration_leaves_no_trace_until_a_later_deploy_fixes_it(db: &PostgresDatabase) {
    let deploys = [
        deploy(&[("001_m", Original), ("002_m", Failing), ("003_m", Original)]),
        deploy(&[
            ("001_m", Original),
            ("002_m", Original),
            ("003_m", Original),
        ]),
    ];
    assert_deploys_follow_the_model(db, &deploys).await;
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn editing_an_applied_migration_changes_nothing(db: &PostgresDatabase) {
    let deploys = [
        deploy(&[("001_m", Original)]),
        deploy(&[("001_m", Edited), ("002_m", Original)]),
    ];
    assert_deploys_follow_the_model(db, &deploys).await;
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn a_duplicate_name_changes_nothing(db: &PostgresDatabase) {
    let deploys = [
        deploy(&[("001_m", Original)]),
        deploy(&[
            ("002_m", Original),
            ("001_m", Original),
            ("002_m", Original),
        ]),
    ];
    assert_deploys_follow_the_model(db, &deploys).await;
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn concurrent_runners_apply_each_migration_exactly_once(db: &PostgresDatabase) {
    let migrations = vec![
        migration("001_m", log_insert("001_m")),
        migration(
            "002_slow",
            format!("SELECT pg_sleep(0.2); {}", log_insert("002_slow")),
        ),
        migration("003_m", log_insert("003_m")),
    ];
    let mut client = database(db).await;
    client.migrate(TABLE, &migrations[..1]).await.unwrap();

    let mut runners = JoinSet::new();
    for _ in 0..4 {
        let mut runner = db.connect().await;
        let migrations = migrations.clone();
        runners.spawn(async move { runner.migrate(TABLE, &migrations).await });
    }
    for result in runners.join_all().await {
        result.unwrap();
    }

    assert_eq!(log(&client).await, ["001_m", "002_slow", "003_m"]);
    assert_eq!(
        history(&client, TABLE).await,
        BTreeSet::from(["001_m", "002_slow", "003_m"].map(String::from))
    );
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn preserve_runs_a_statement_that_refuses_a_transaction(db: &PostgresDatabase) {
    let mut client = database(db).await;
    let index = Migration {
        tx_kind: TransactionKind::Preserve,
        ..migration(
            "001_index_log",
            "CREATE INDEX CONCURRENTLY log_name ON log (name)".to_owned(),
        )
    };

    client.migrate(TABLE, &[index]).await.unwrap();

    assert_eq!(
        history(&client, TABLE).await,
        BTreeSet::from(["001_index_log".to_owned()])
    );
    assert_eq!(
        names(
            &client,
            "SELECT indexname::text FROM pg_indexes WHERE indexname = 'log_name'"
        )
        .await,
        ["log_name"]
    );
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn migration_sets_with_different_history_tables_do_not_see_each_other(db: &PostgresDatabase) {
    let mut client = database(db).await;
    let other_table = r#"app "migrations""#;
    let a = [
        migration("001_a", log_insert("a/001_a")),
        migration("002_shared", log_insert("a/002_shared")),
    ];
    let b = [
        migration("001_b", log_insert("b/001_b")),
        migration("002_shared", log_insert("b/002_shared")),
    ];

    client.migrate(TABLE, &a).await.unwrap();
    client.migrate(other_table, &b).await.unwrap();
    client.migrate(TABLE, &a).await.unwrap();

    assert_eq!(
        log(&client).await,
        ["a/001_a", "a/002_shared", "b/001_b", "b/002_shared"]
    );
    assert_eq!(
        history(&client, TABLE).await,
        BTreeSet::from(["001_a", "002_shared"].map(String::from))
    );
    assert_eq!(
        history(&client, other_table).await,
        BTreeSet::from(["001_b", "002_shared"].map(String::from))
    );
}
