use carabiner_db::Database;
use carabiner_db::testing::{PostgresContext, SqliteContext, query_i64};
use carabiner_migrate::{Applied, Error, Migration, MigrationSet, run};
use test_context::test_context;

/// Runs each scenario on an in-memory SQLite (`<name>::on_sqlite`) and on PostgreSQL (`<name>::on_postgres`).
macro_rules! on_both_databases {
    ($($name:ident),* $(,)?) => {$(
        mod $name {
            use super::*;

            #[test_context(SqliteContext)]
            #[tokio::test]
            async fn on_sqlite(ctx: &mut SqliteContext) {
                super::$name(&ctx.db).await;
            }

            #[test_context(PostgresContext)]
            #[tokio::test]
            async fn on_postgres(ctx: &mut PostgresContext) {
                super::$name(&ctx.db).await;
            }
        }
    )*};
}

on_both_databases!(
    applies_pending_migrations_once,
    applies_only_migrations_added_later,
    rejects_a_modified_migration,
    keeps_nothing_of_a_failed_migration,
    rejects_a_database_newer_than_the_build,
    tracks_sets_separately,
);

const fn m(version: u32, sql: &'static str) -> Migration {
    Migration { version, name: "test", sql }
}

/// The same SQL for both dialects. Every statement here is valid in SQLite and PostgreSQL.
const fn set(name: &'static str, migrations: &'static [Migration]) -> MigrationSet {
    MigrationSet { name, sqlite: migrations, postgres: migrations }
}

fn versions(applied: &[Applied]) -> Vec<u32> {
    applied.iter().map(|a| a.version).collect()
}

const T1: Migration = m(1, "CREATE TABLE t1 (id BIGINT NOT NULL)");
const T2: Migration = m(2, "CREATE TABLE t2 (id BIGINT NOT NULL)");

async fn applies_pending_migrations_once(db: &Database) {
    let s = set("s", &[T1, T2]);
    assert_eq!(versions(&run(db, &[s]).await.unwrap()), [1, 2]);
    assert_eq!(versions(&run(db, &[s]).await.unwrap()), [] as [u32; 0]);
    assert_eq!(query_i64(db, "SELECT count(*) FROM t2").await, 0);
    assert_eq!(query_i64(db, "SELECT count(*) FROM schema_migrations").await, 2);
}

async fn applies_only_migrations_added_later(db: &Database) {
    run(db, &[set("s", &[T1])]).await.unwrap();
    assert_eq!(versions(&run(db, &[set("s", &[T1, T2])]).await.unwrap()), [2]);
}

async fn rejects_a_modified_migration(db: &Database) {
    run(db, &[set("s", &[T1])]).await.unwrap();
    const EDITED: &[Migration] = &[m(1, "CREATE TABLE t1 (id BIGINT NOT NULL, extra TEXT)")];
    let edited = set("s", EDITED);
    let err = run(db, &[edited]).await.unwrap_err();
    assert!(matches!(err, Error::Modified { set: "s", version: 1 }), "{err:?}");
}

async fn keeps_nothing_of_a_failed_migration(db: &Database) {
    const BROKEN: &[Migration] =
        &[T1, m(2, "CREATE TABLE t2 (id BIGINT NOT NULL); INSERT INTO missing (id) VALUES (1)")];
    let err = run(db, &[set("s", BROKEN)]).await.unwrap_err();
    assert!(matches!(err, Error::Failed { set: "s", version: 2, .. }), "{err:?}");
    assert_eq!(query_i64(db, "SELECT count(*) FROM schema_migrations").await, 1);

    // If the failed run had kept t2, creating it again would fail.
    assert_eq!(versions(&run(db, &[set("s", &[T1, T2])]).await.unwrap()), [2]);
}

async fn rejects_a_database_newer_than_the_build(db: &Database) {
    run(db, &[set("s", &[T1, T2])]).await.unwrap();
    let err = run(db, &[set("s", &[T1])]).await.unwrap_err();
    assert!(matches!(err, Error::Unknown { set: "s", version: 2 }), "{err:?}");
}

async fn tracks_sets_separately(db: &Database) {
    const A: &[Migration] = &[m(1, "CREATE TABLE a1 (id BIGINT NOT NULL)")];
    const B: &[Migration] = &[m(1, "CREATE TABLE b1 (id BIGINT NOT NULL)")];
    let (a, b) = (set("a", A), set("b", B));
    let applied = run(db, &[a, b]).await.unwrap();
    let names: Vec<_> = applied.iter().map(|a| (a.set, a.version)).collect();
    assert_eq!(names, [("a", 1), ("b", 1)]);
}
