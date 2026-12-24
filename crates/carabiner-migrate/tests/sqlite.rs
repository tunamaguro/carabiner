use std::thread;
use std::time::Duration;

use carabiner_migrate::{
    Ahead, Config, ErrorKind, Migration, Migrator, TransactionKind, embed_migrations,
};
use carabiner_test_db::SqliteDatabase;
use rusqlite::Connection;
use test_context::test_context;

const CREATE_LOG: &str = "CREATE TABLE log (id INTEGER PRIMARY KEY, name TEXT NOT NULL)";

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
fn applied(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT name FROM log ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.table_exists(None, name).unwrap()
}

// マイグレーションを適用する

#[test_context(SqliteDatabase)]
#[test]
fn embedded_migrations_are_applied(db: &mut SqliteDatabase) {
    db.migrate(&Config::default(), embed_migrations!("tests/migrations"))
        .unwrap();

    assert!(table_exists(db, "post"));
}

#[test_context(SqliteDatabase)]
#[test]
fn migrations_are_applied_in_version_order(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();

    db.migrate(&Config::default(), &logging(&["10_c", "9_b", "1_a"]))
        .unwrap();

    assert_eq!(applied(db), ["1_a", "9_b", "10_c"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn applied_migrations_are_not_applied_again(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(&Config::default(), &logging(&["1_a"])).unwrap();

    db.migrate(&Config::default(), &logging(&["1_a"])).unwrap();

    assert_eq!(applied(db), ["1_a"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn only_new_migrations_are_applied(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(&Config::default(), &logging(&["1_a"])).unwrap();

    db.migrate(&Config::default(), &logging(&["1_a", "2_b"]))
        .unwrap();

    assert_eq!(applied(db), ["1_a", "2_b"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn a_statement_that_refuses_a_transaction_runs_with_preserve(db: &mut SqliteDatabase) {
    let vacuum = Migration {
        tx_kind: TransactionKind::Preserve,
        ..migration("1_vacuum", "VACUUM")
    };

    let result = db.migrate(&Config::default(), &[vacuum]);

    assert!(result.is_ok(), "{result:?}");
}

// 失敗したとき

#[test_context(SqliteDatabase)]
#[test]
fn a_failed_migration_is_undone_and_earlier_ones_stay(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    let mut migrations = logging(&["1_a"]);
    migrations.push(migration(
        "2_b",
        "INSERT INTO log (name) VALUES ('2_b'); INSERT INTO missing VALUES (1)",
    ));

    let error = db.migrate(&Config::default(), &migrations).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Migration);
    assert_eq!(applied(db), ["1_a"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn a_failed_migration_is_applied_by_the_next_run(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(
        &Config::default(),
        &[migration("1_a", "INSERT INTO missing VALUES (1)")],
    )
    .unwrap_err();

    db.migrate(&Config::default(), &logging(&["1_a"])).unwrap();

    assert_eq!(applied(db), ["1_a"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn duplicate_versions_are_rejected(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();

    let error = db
        .migrate(&Config::default(), &logging(&["1_a", "1_b"]))
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::DuplicateVersion);
    assert!(applied(db).is_empty());
}

#[test_context(SqliteDatabase)]
#[test]
fn a_database_that_cannot_be_written_is_a_database_error(db: &mut SqliteDatabase) {
    db.execute_batch("PRAGMA query_only = ON").unwrap();

    let error = db
        .migrate(&Config::default(), &logging(&["1_a"]))
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Database);
}

// ファイルと履歴が食い違うとき

#[test_context(SqliteDatabase)]
#[test]
fn a_database_ahead_is_rejected_by_default(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(&Config::default(), &logging(&["1_a", "2_b"]))
        .unwrap();

    let error = db
        .migrate(&Config::default(), &logging(&["1_a"]))
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
}

#[test_context(SqliteDatabase)]
#[test]
fn a_database_ahead_is_accepted_with_warn(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(&Config::default(), &logging(&["1_a", "2_b"]))
        .unwrap();
    let config = Config {
        ahead: Ahead::Warn,
        ..Default::default()
    };

    db.migrate(&config, &logging(&["1_a"])).unwrap();

    assert_eq!(applied(db), ["1_a", "2_b"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn an_edited_migration_is_rejected(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(&Config::default(), &logging(&["1_a"])).unwrap();
    let mut migrations = logging(&["1_a", "2_b"]);
    migrations[0].query = "SELECT 1".into();

    let error = db.migrate(&Config::default(), &migrations).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(applied(db), ["1_a"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn a_renamed_migration_is_rejected(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(&Config::default(), &logging(&["1_a"])).unwrap();
    let mut migrations = logging(&["1_a", "2_b"]);
    migrations[0].description = "renamed".into();

    let error = db.migrate(&Config::default(), &migrations).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(applied(db), ["1_a"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn a_deleted_migration_is_rejected(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(&Config::default(), &logging(&["1_a", "2_b"]))
        .unwrap();

    let error = db
        .migrate(&Config::default(), &logging(&["2_b", "3_c"]))
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(applied(db), ["1_a", "2_b"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn a_new_migration_older_than_the_last_applied_is_rejected(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(&Config::default(), &logging(&["2_b"])).unwrap();

    let error = db
        .migrate(&Config::default(), &logging(&["1_a", "2_b", "3_c"]))
        .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert_eq!(applied(db), ["2_b"]);
}

#[test_context(SqliteDatabase)]
#[test]
fn the_error_lists_every_conflict_on_its_own_line_in_version_order(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    db.migrate(
        &Config::default(),
        &logging(&["1_same", "2_edited", "3_deleted", "5_last"]),
    )
    .unwrap();
    let mut migrations = logging(&["1_same", "2_edited", "4_late", "5_last"]);
    migrations[1].query = "SELECT 1".into();

    let message = db
        .migrate(&Config::default(), &migrations)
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

#[test_context(SqliteDatabase)]
#[test]
fn the_history_is_kept_in_carabiner_migrations_by_default(db: &mut SqliteDatabase) {
    db.migrate(&Config::default(), &[]).unwrap();

    assert!(table_exists(db, "carabiner_migrations"));
}

#[test_context(SqliteDatabase)]
#[test]
fn the_configured_table_name_is_used_as_is(db: &mut SqliteDatabase) {
    let config = Config {
        table: r#"app."migrations""#,
        ..Default::default()
    };

    db.migrate(&config, &[]).unwrap();

    assert!(table_exists(db, r#"app."migrations""#));
}

#[test_context(SqliteDatabase)]
#[test]
fn sets_with_different_tables_do_not_affect_each_other(db: &mut SqliteDatabase) {
    db.execute_batch(CREATE_LOG).unwrap();
    let jobs = Config {
        table: "carabiner_jobs_migrations",
        ..Default::default()
    };
    db.migrate(&jobs, &logging(&["1_job", "2_job"])).unwrap();

    db.migrate(&Config::default(), &logging(&["1_app"]))
        .unwrap();

    assert_eq!(applied(db), ["1_job", "2_job", "1_app"]);
}

// 複数のプロセスから同時に実行する

#[test]
fn concurrent_runs_apply_each_migration_once() {
    let path = std::env::temp_dir().join(format!("carabiner_concurrent_{}.db", std::process::id()));
    let mut conn = Connection::open(&path).unwrap();
    conn.execute_batch(CREATE_LOG).unwrap();
    conn.migrate(&Config::default(), &logging(&["1_a"]))
        .unwrap();

    // ほかの書き込みで全員を待たせてから、一斉に進ませる。
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let runs = [(); 4].map(|()| {
        let mut conn = Connection::open(&path).unwrap();
        conn.busy_timeout(Duration::from_secs(60)).unwrap();
        thread::spawn(move || conn.migrate(&Config::default(), &logging(&["1_a", "2_b", "3_c"])))
    });
    thread::sleep(Duration::from_millis(200));
    conn.execute_batch("COMMIT").unwrap();
    let results = runs.map(|run| run.join().unwrap());

    let applied = applied(&conn);
    drop(conn);
    std::fs::remove_file(&path).unwrap();
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(applied, ["1_a", "2_b", "3_c"]);
}
