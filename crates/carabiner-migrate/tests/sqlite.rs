use std::collections::BTreeSet;

use carabiner_migrate::Migrator;
use common::{Model, TABLE, quoted};
use proptest::prelude::*;
use rusqlite::Connection;

mod common;

const CREATE_LOG: &str =
    "CREATE TABLE log (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)";

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(CREATE_LOG).unwrap();
    conn
}

fn names(conn: &Connection, query: &str) -> Vec<String> {
    let mut stmt = conn.prepare(query).unwrap();
    stmt.query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn log(conn: &Connection) -> Vec<String> {
    names(conn, "SELECT name FROM log ORDER BY id")
}

fn history(conn: &Connection, table: &str) -> BTreeSet<String> {
    let exists: bool = conn
        .query_row(
            "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .unwrap();
    if !exists {
        return BTreeSet::new();
    }
    names(conn, &format!("SELECT name FROM {}", quoted(table)))
        .into_iter()
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn every_deploy_does_what_the_model_says(deploys in common::deploys()) {
        let mut conn = database();
        let mut model = Model::default();
        for deploy in &deploys {
            let migrations = common::migrations(deploy);
            for _ in 0..2 {
                model.deploy(deploy).check(&conn.migrate(TABLE, &migrations))?;
                prop_assert_eq!(log(&conn), model.log());
                prop_assert_eq!(history(&conn, TABLE), model.history());
            }
        }
    }
}
