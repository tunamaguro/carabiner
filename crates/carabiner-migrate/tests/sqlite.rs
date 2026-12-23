use std::collections::BTreeSet;
use std::sync::Barrier;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use carabiner_migrate::{Error, Migration, Migrator, TransactionKind};
use common::{Deploy, Model, Query, TABLE, log_insert, migration, quoted};
use proptest::prelude::*;
use proptest::sample::Index;
use rusqlite::Connection;

mod common;

const UNIVERSE: usize = 6;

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

fn query() -> impl Strategy<Value = Query> {
    prop_oneof![
        6 => Just(Query::Original),
        1 => Just(Query::Edited),
        1 => Just(Query::Failing),
    ]
}

fn deploy() -> impl Strategy<Value = Deploy> {
    let picked = prop::collection::vec(prop::option::weighted(0.7, query()), UNIVERSE);
    let duplicate = prop::option::weighted(0.1, (any::<Index>(), query()));
    (picked, duplicate)
        .prop_map(|(picked, duplicate)| {
            let mut deploy: Deploy = picked
                .into_iter()
                .enumerate()
                .filter_map(|(i, query)| Some((format!("{i:03}_m"), query?)))
                .collect();
            if let Some((index, query)) = duplicate
                && !deploy.is_empty()
            {
                let name = deploy[index.index(deploy.len())].0.clone();
                deploy.push((name, query));
            }
            deploy
        })
        .prop_shuffle()
}

fn deploys() -> impl Strategy<Value = Vec<Deploy>> {
    prop::collection::vec(deploy(), 1..=6)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn every_deploy_does_what_the_model_says(deploys in deploys()) {
        let mut conn = database();
        let mut model = Model::default();
        for deploy in &deploys {
            let migrations = common::migrations(deploy);
            for _ in 0..2 {
                model.deploy(deploy).assert_matches(&conn.migrate(TABLE, &migrations));
                assert_eq!(log(&conn), model.log());
                assert_eq!(history(&conn, TABLE), model.history());
            }
        }
    }
}

#[test]
fn concurrent_runners_apply_each_migration_exactly_once() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let path = std::env::temp_dir().join(format!(
        "carabiner_migrate_{}_{nanos}.sqlite",
        std::process::id()
    ));
    let migrations = [
        migration("001_m", log_insert("001_m")),
        migration(
            "002_slow",
            "INSERT INTO log (name) WITH RECURSIVE n(i) AS \
             (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1500000) \
             SELECT '002_slow' FROM n WHERE i = 1500000"
                .to_owned(),
        ),
        migration("003_m", log_insert("003_m")),
    ];
    let mut conn = Connection::open(&path).unwrap();
    conn.execute_batch(CREATE_LOG).unwrap();
    conn.migrate(TABLE, &migrations[..1]).unwrap();
    let barrier = Barrier::new(4);

    let results: Vec<_> = std::thread::scope(|scope| {
        let runners: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut conn = Connection::open(&path).unwrap();
                    conn.busy_timeout(Duration::from_secs(60)).unwrap();
                    barrier.wait();
                    conn.migrate(TABLE, &migrations)
                })
            })
            .collect();
        runners.into_iter().map(|r| r.join().unwrap()).collect()
    });

    let (log, history) = (log(&conn), history(&conn, TABLE));
    drop(conn);
    std::fs::remove_file(&path).unwrap();
    for result in results {
        result.unwrap();
    }
    assert_eq!(log, ["001_m", "002_slow", "003_m"]);
    assert_eq!(
        history,
        BTreeSet::from(["001_m", "002_slow", "003_m"].map(String::from))
    );
}

#[test]
fn preserve_runs_a_statement_that_refuses_a_transaction() {
    let mut conn = database();
    let vacuum = Migration {
        tx_kind: TransactionKind::Preserve,
        ..migration("001_vacuum", "VACUUM".to_owned())
    };

    conn.migrate(TABLE, &[vacuum]).unwrap();

    assert_eq!(
        history(&conn, TABLE),
        BTreeSet::from(["001_vacuum".to_owned()])
    );
}

#[test]
fn migration_sets_with_different_history_tables_do_not_see_each_other() {
    let mut conn = database();
    let other_table = r#"app "migrations""#;
    let a = [
        migration("001_a", log_insert("a/001_a")),
        migration("002_shared", log_insert("a/002_shared")),
    ];
    let b = [
        migration("001_b", log_insert("b/001_b")),
        migration("002_shared", log_insert("b/002_shared")),
    ];

    conn.migrate(TABLE, &a).unwrap();
    conn.migrate(other_table, &b).unwrap();
    conn.migrate(TABLE, &a).unwrap();

    assert_eq!(
        log(&conn),
        ["a/001_a", "a/002_shared", "b/001_b", "b/002_shared"]
    );
    assert_eq!(
        history(&conn, TABLE),
        BTreeSet::from(["001_a", "002_shared"].map(String::from))
    );
    assert_eq!(
        history(&conn, other_table),
        BTreeSet::from(["001_b", "002_shared"].map(String::from))
    );
}

#[test]
fn history_written_by_an_earlier_build_still_counts_as_applied() {
    let mut conn = database();
    conn.execute_batch(
        "CREATE TABLE schema_migrations (
            name TEXT PRIMARY KEY,
            checksum TEXT NOT NULL,
            applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        INSERT INTO schema_migrations (name, checksum) VALUES ('001_m', '2b8e0282da6e6d04');",
    )
    .unwrap();
    let query = "INSERT INTO log (name) VALUES ('001_m')";

    conn.migrate(TABLE, &[migration("001_m", query.to_owned())])
        .unwrap();
    assert_eq!(log(&conn), Vec::<String>::new());

    let edited = conn.migrate(TABLE, &[migration("001_m", format!("{query} -- v1"))]);
    assert!(matches!(edited, Err(Error::ChecksumMismatch { name }) if name == "001_m"));
}
