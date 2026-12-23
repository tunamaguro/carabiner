use std::cell::Cell;
use std::collections::BTreeSet;

use carabiner_migrate::AsyncMigrator;
use carabiner_test_db::PostgresDatabase;
use common::{Model, TABLE, quoted};
use proptest::prelude::*;
use test_context::test_context;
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

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn every_deploy_does_what_the_model_says(db: &PostgresDatabase) {
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let case = Cell::new(0);
            proptest!(ProptestConfig::with_cases(24), |(deploys in common::deploys())| {
                case.set(case.get() + 1);
                let schema = format!("case_{}", case.get());
                runtime.block_on(async {
                    let mut client = db.connect().await;
                    client
                        .batch_execute(&format!(
                            "CREATE SCHEMA {schema}; SET search_path TO {schema}; {CREATE_LOG}"
                        ))
                        .await
                        .unwrap();
                    let mut model = Model::default();
                    for deploy in &deploys {
                        let migrations = common::migrations(deploy);
                        for _ in 0..2 {
                            model
                                .deploy(deploy)
                                .check(&client.migrate(TABLE, &migrations).await)?;
                            prop_assert_eq!(log(&client).await, model.log());
                            prop_assert_eq!(history(&client, TABLE).await, model.history());
                        }
                    }
                    Ok(())
                })?;
            });
        });
    });
}
