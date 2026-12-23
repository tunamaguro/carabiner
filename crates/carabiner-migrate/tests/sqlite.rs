use std::borrow::Cow;
use std::sync::Barrier;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use carabiner_migrate::{Error, Migration, Migrator, TransactionKind};
use rusqlite::Connection;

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

fn history(conn: &Connection) -> Vec<String> {
    names(conn, &format!("SELECT name FROM {TABLE} ORDER BY name"))
}

fn names(conn: &Connection, query: &str) -> Vec<String> {
    let mut stmt = conn.prepare(query).unwrap();
    stmt.query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get::<_, i64>(0),
    )
    .unwrap()
        == 1
}

#[test]
fn applies_migrations_in_name_order() {
    let mut conn = Connection::open_in_memory().unwrap();
    let migrations = [
        migration("2_add_post", "INSERT INTO post (id) VALUES (1)"),
        migration(
            "1_create_post",
            "CREATE TABLE post (id INTEGER PRIMARY KEY)",
        ),
    ];

    conn.migrate(TABLE, &migrations).unwrap();

    assert_eq!(history(&conn), ["1_create_post", "2_add_post"]);
    let posts: i64 = conn
        .query_row("SELECT count(*) FROM post", [], |row| row.get(0))
        .unwrap();
    assert_eq!(posts, 1);
}

#[test]
fn running_twice_applies_nothing_new() {
    let mut conn = Connection::open_in_memory().unwrap();
    let migrations = [
        migration(
            "1_create_post",
            "CREATE TABLE post (id INTEGER PRIMARY KEY)",
        ),
        migration("2_add_post", "INSERT INTO post (id) VALUES (1)"),
    ];

    conn.migrate(TABLE, &migrations).unwrap();
    conn.migrate(TABLE, &migrations).unwrap();

    assert_eq!(history(&conn), ["1_create_post", "2_add_post"]);
}

#[test]
fn edited_applied_migration_fails_and_applies_nothing() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.migrate(
        TABLE,
        &[migration("1_create_post", "CREATE TABLE post (id INTEGER)")],
    )
    .unwrap();

    let result = conn.migrate(
        TABLE,
        &[
            migration("1_create_post", "CREATE TABLE post (id BIGINT)"),
            migration("2_create_user", "CREATE TABLE user (id INTEGER)"),
        ],
    );

    assert!(matches!(result, Err(Error::ChecksumMismatch { name }) if name == "1_create_post"));
    assert_eq!(history(&conn), ["1_create_post"]);
    assert!(!table_exists(&conn, "user"));
}

#[test]
fn applied_migration_missing_from_the_list_is_ignored() {
    let mut conn = Connection::open_in_memory().unwrap();
    let first = migration("1_create_post", "CREATE TABLE post (id INTEGER)");
    conn.migrate(
        TABLE,
        &[
            first.clone(),
            migration("2_create_user", "CREATE TABLE user (id INTEGER)"),
        ],
    )
    .unwrap();

    conn.migrate(
        TABLE,
        &[
            first,
            migration("3_create_tag", "CREATE TABLE tag (id INTEGER)"),
        ],
    )
    .unwrap();

    assert_eq!(
        history(&conn),
        ["1_create_post", "2_create_user", "3_create_tag"]
    );
    assert!(table_exists(&conn, "tag"));
}

#[test]
fn duplicate_names_fail_before_touching_the_database() {
    let mut conn = Connection::open_in_memory().unwrap();

    let result = conn.migrate(
        TABLE,
        &[
            migration("1_create_post", "CREATE TABLE post (id INTEGER)"),
            migration("1_create_post", "CREATE TABLE user (id INTEGER)"),
        ],
    );

    assert!(matches!(result, Err(Error::DuplicateName { name }) if name == "1_create_post"));
    assert!(!table_exists(&conn, "schema_migrations"));
    assert!(!table_exists(&conn, "post"));
}

#[test]
fn failed_migration_leaves_no_trace_and_a_new_one_fixes_it() {
    let mut conn = Connection::open_in_memory().unwrap();
    let first = migration("1_create_post", "CREATE TABLE post (id INTEGER)");

    let result = conn.migrate(
        TABLE,
        &[
            first.clone(),
            migration(
                "2_broken",
                "CREATE TABLE user (id INTEGER); INSERT INTO missing VALUES (1);",
            ),
        ],
    );

    assert!(matches!(result, Err(Error::Migration { name, .. }) if name == "2_broken"));
    assert_eq!(history(&conn), ["1_create_post"]);
    assert!(table_exists(&conn, "post"));
    assert!(!table_exists(&conn, "user"));

    conn.migrate(
        TABLE,
        &[
            first,
            migration("3_create_user", "CREATE TABLE user (id INTEGER)"),
        ],
    )
    .unwrap();
    assert_eq!(history(&conn), ["1_create_post", "3_create_user"]);
    assert!(table_exists(&conn, "user"));
}

#[test]
fn preserve_runs_outside_a_transaction() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.migrate(TABLE, &[preserve("1_vacuum", "VACUUM")])
        .unwrap();
    assert_eq!(history(&conn), ["1_vacuum"]);

    let mut conn = Connection::open_in_memory().unwrap();
    let result = conn.migrate(TABLE, &[migration("1_vacuum", "VACUUM")]);
    assert!(matches!(result, Err(Error::Migration { name, .. }) if name == "1_vacuum"));
}

#[test]
fn pending_migration_sorting_before_an_applied_one_is_applied() {
    let mut conn = Connection::open_in_memory().unwrap();
    let later = migration("2_create_user", "CREATE TABLE user (id INTEGER)");
    conn.migrate(TABLE, std::slice::from_ref(&later)).unwrap();

    conn.migrate(
        TABLE,
        &[
            later,
            migration("1_create_post", "CREATE TABLE post (id INTEGER)"),
        ],
    )
    .unwrap();

    assert_eq!(history(&conn), ["1_create_post", "2_create_user"]);
    assert!(table_exists(&conn, "post"));
}

#[test]
fn records_history_in_the_given_table() {
    let mut conn = Connection::open_in_memory().unwrap();
    let migrations = [migration("1_create_post", "CREATE TABLE post (id INTEGER)")];

    conn.migrate(r#"app "migrations""#, &migrations).unwrap();
    conn.migrate(r#"app "migrations""#, &migrations).unwrap();

    assert_eq!(
        names(&conn, r#"SELECT name FROM "app ""migrations""""#),
        ["1_create_post"]
    );
    assert!(!table_exists(&conn, "schema_migrations"));
}

#[test]
fn concurrent_runs_apply_each_migration_once() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let path = std::env::temp_dir().join(format!(
        "carabiner_migrate_{}_{nanos}.sqlite",
        std::process::id()
    ));
    let migrations = [
        migration("1_create_post", "CREATE TABLE post (id INTEGER)"),
        migration(
            "2_fill_post",
            "INSERT INTO post (id) WITH RECURSIVE n(i) AS \
             (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1500000) SELECT i FROM n",
        ),
        migration("3_add_post", "INSERT INTO post (id) VALUES (0)"),
    ];
    Connection::open(&path)
        .unwrap()
        .migrate(TABLE, &migrations[..1])
        .unwrap();
    let barrier = Barrier::new(2);

    let results = std::thread::scope(|scope| {
        let run = || {
            let mut conn = Connection::open(&path).unwrap();
            conn.busy_timeout(Duration::from_secs(60)).unwrap();
            barrier.wait();
            conn.migrate(TABLE, &migrations)
        };
        let a = scope.spawn(run);
        let b = scope.spawn(run);
        [a.join().unwrap(), b.join().unwrap()]
    });

    let conn = Connection::open(&path).unwrap();
    let history = history(&conn);
    let posts: i64 = conn
        .query_row("SELECT count(*) FROM post", [], |row| row.get(0))
        .unwrap();
    drop(conn);
    std::fs::remove_file(&path).unwrap();
    for result in results {
        result.unwrap();
    }
    assert_eq!(history, ["1_create_post", "2_fill_post", "3_add_post"]);
    assert_eq!(posts, 1_500_001);
}
