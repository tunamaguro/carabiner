use carabiner_migrator::{AheadBehavior, Migration, Migrator, RusqliteMigrator, TransactionKind};
use carabiner_test_db::RusqliteDatabase;
use test_context::test_context;

const CREATE_USERS_AND_POSTS: &str = "
    CREATE TABLE users (id INTEGER PRIMARY KEY);
    CREATE TABLE posts (
        id INTEGER PRIMARY KEY,
        user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE
    );
    INSERT INTO users VALUES (1);
    INSERT INTO posts VALUES (10, 1);
";

fn migration(version: i64, query: &'static str) -> Migration {
    Migration {
        version,
        description: "test".into(),
        query: query.into(),
        tx_kind: TransactionKind::InTx,
    }
}

fn ids(conn: &rusqlite::Connection, table: &str) -> Vec<i64> {
    conn.prepare(&format!("SELECT id FROM {table} ORDER BY id"))
        .expect("cannot prepare the query")
        .query_map([], |row| row.get(0))
        .expect("cannot read ids")
        .collect::<Result<_, _>>()
        .expect("cannot read ids")
}

#[test_context(RusqliteDatabase)]
#[test]
fn rerun_applies_nothing(db: &mut RusqliteDatabase) {
    let migrations = [
        migration(1, "CREATE TABLE runs (id INT)"),
        migration(2, "INSERT INTO runs VALUES (2)"),
    ];

    for _ in 0..3 {
        RusqliteMigrator::new(db).run_migrate(&migrations).unwrap();
    }

    assert_eq!(ids(db, "runs"), [2]);
}

#[test_context(RusqliteDatabase)]
#[test]
fn only_added_migrations_are_applied(db: &mut RusqliteDatabase) {
    let migrations = [
        migration(1, "CREATE TABLE runs (id INT)"),
        migration(2, "INSERT INTO runs VALUES (2)"),
        migration(3, "INSERT INTO runs VALUES (3)"),
    ];
    RusqliteMigrator::new(db)
        .run_migrate(&migrations[..2])
        .unwrap();

    RusqliteMigrator::new(db).run_migrate(&migrations).unwrap();

    assert_eq!(ids(db, "runs"), [2, 3]);
}

#[test_context(RusqliteDatabase)]
#[test]
fn diverged_history_is_rejected_without_applying(db: &mut RusqliteDatabase) {
    let first = migration(1, "CREATE TABLE runs (id INT)");
    let third = migration(3, "INSERT INTO runs VALUES (3)");
    let pending = migration(4, "INSERT INTO runs VALUES (4)");
    RusqliteMigrator::new(db)
        .run_migrate(&[first.clone(), third.clone()])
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
        let result = RusqliteMigrator::new(db).run_migrate(&migrations);

        assert!(result.is_err(), "{case}");
        assert_eq!(ids(db, "runs"), [3], "{case}");
    }
}

#[test_context(RusqliteDatabase)]
#[test]
fn newer_database_is_handled_as_configured(db: &mut RusqliteDatabase) {
    let migrations = [
        migration(1, "CREATE TABLE runs (id INT)"),
        migration(2, "INSERT INTO runs VALUES (2)"),
    ];
    RusqliteMigrator::new(db).run_migrate(&migrations).unwrap();

    let ignored = RusqliteMigrator::new(db)
        .ahead_behavior(AheadBehavior::Ignore)
        .run_migrate(&migrations[..1]);
    let rejected = RusqliteMigrator::new(db)
        .ahead_behavior(AheadBehavior::Error)
        .run_migrate(&migrations[..1]);

    assert!(ignored.is_ok());
    assert!(rejected.is_err());
}

#[test_context(RusqliteDatabase)]
#[test]
fn failed_migration_is_rolled_back_and_stops_the_rest(db: &mut RusqliteDatabase) {
    let result = RusqliteMigrator::new(db).run_migrate(&[
        migration(1, "CREATE TABLE runs (id INT)"),
        migration(2, "INSERT INTO runs VALUES (2)"),
        migration(
            3,
            "INSERT INTO runs VALUES (3); INSERT INTO missing VALUES (3)",
        ),
        migration(4, "INSERT INTO runs VALUES (4)"),
    ]);

    assert!(result.is_err());
    assert_eq!(ids(db, "runs"), [2]);
}

#[test_context(RusqliteDatabase)]
#[test]
fn migration_is_rolled_back_when_recording_fails(db: &mut RusqliteDatabase) {
    let result = RusqliteMigrator::new(db)
        .table_name("history")
        .run_migrate(&[
            migration(1, "CREATE TABLE runs (id INT)"),
            migration(2, "INSERT INTO runs VALUES (2); DROP TABLE history"),
        ]);

    assert!(result.is_err());
    assert!(ids(db, "runs").is_empty());
}

#[test_context(RusqliteDatabase)]
#[test]
fn rerun_after_fixing_failure_resumes(db: &mut RusqliteDatabase) {
    let mut migrations = [
        migration(1, "CREATE TABLE runs (id INT)"),
        migration(2, "INSERT INTO runs VALUES (2)"),
        migration(3, "INSERT INTO missing VALUES (3)"),
        migration(4, "INSERT INTO runs VALUES (4)"),
    ];
    RusqliteMigrator::new(db)
        .run_migrate(&migrations)
        .unwrap_err();

    migrations[2] = migration(3, "INSERT INTO runs VALUES (3)");
    RusqliteMigrator::new(db).run_migrate(&migrations).unwrap();

    assert_eq!(ids(db, "runs"), [2, 3, 4]);
}

#[test_context(RusqliteDatabase)]
#[test]
fn rebuilding_a_referenced_table_keeps_referencing_rows(db: &mut RusqliteDatabase) {
    RusqliteMigrator::new(db)
        .run_migrate(&[
            migration(1, CREATE_USERS_AND_POSTS),
            migration(
                2,
                "CREATE TABLE new_users (id INTEGER PRIMARY KEY, name TEXT);
                 INSERT INTO new_users (id) SELECT id FROM users;
                 DROP TABLE users;
                 ALTER TABLE new_users RENAME TO users;",
            ),
        ])
        .unwrap();

    assert_eq!(ids(db, "posts"), [10]);
}

#[test_context(RusqliteDatabase)]
#[test]
fn migration_that_breaks_a_foreign_key_is_rolled_back(db: &mut RusqliteDatabase) {
    let result = RusqliteMigrator::new(db).run_migrate(&[
        migration(1, CREATE_USERS_AND_POSTS),
        migration(2, "DELETE FROM users"),
    ]);

    assert!(result.is_err());
    assert_eq!(ids(db, "users"), [1]);
}

#[test_context(RusqliteDatabase)]
#[test]
fn foreign_keys_are_enforced_again_after_migration(db: &mut RusqliteDatabase) {
    const INSERT_ORPHAN: &str = "INSERT INTO posts VALUES (20, 999)";
    let migrations = [
        migration(1, CREATE_USERS_AND_POSTS),
        migration(2, "INSERT INTO missing VALUES (2)"),
    ];

    RusqliteMigrator::new(db)
        .run_migrate(&migrations[..1])
        .unwrap();
    assert!(db.execute(INSERT_ORPHAN, []).is_err(), "after success");

    RusqliteMigrator::new(db)
        .run_migrate(&migrations)
        .unwrap_err();
    assert!(db.execute(INSERT_ORPHAN, []).is_err(), "after failure");
}

#[test_context(RusqliteDatabase)]
#[test]
fn foreign_keys_are_not_checked_when_connection_disables_them(db: &mut RusqliteDatabase) {
    db.pragma_update(None, "foreign_keys", false)
        .expect("cannot disable foreign keys");

    RusqliteMigrator::new(db)
        .run_migrate(&[
            migration(1, CREATE_USERS_AND_POSTS),
            migration(2, "DELETE FROM users"),
        ])
        .unwrap();

    db.execute("INSERT INTO posts VALUES (20, 999)", [])
        .expect("foreign keys must stay disabled");
    assert_eq!(ids(db, "posts"), [10, 20]);
}

#[test_context(RusqliteDatabase)]
#[test]
fn preserve_runs_outside_transaction(db: &mut RusqliteDatabase) {
    // `VACUUM`はトランザクションの中では失敗する
    RusqliteMigrator::new(db)
        .run_migrate(&[Migration {
            tx_kind: TransactionKind::Preserve,
            ..migration(1, "VACUUM")
        }])
        .unwrap();
}

#[test_context(RusqliteDatabase)]
#[test]
fn preserve_is_applied_once(db: &mut RusqliteDatabase) {
    let migrations = [
        migration(1, "CREATE TABLE runs (id INT)"),
        Migration {
            tx_kind: TransactionKind::Preserve,
            ..migration(2, "INSERT INTO runs VALUES (2)")
        },
    ];

    for _ in 0..2 {
        RusqliteMigrator::new(db).run_migrate(&migrations).unwrap();
    }

    assert_eq!(ids(db, "runs"), [2]);
}
