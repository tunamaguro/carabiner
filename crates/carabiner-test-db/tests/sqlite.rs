use carabiner_test_db::SqliteDatabase;
use test_context::test_context;

#[test_context(SqliteDatabase)]
#[test]
fn uses_sqlite(db: &mut SqliteDatabase) {
    db.execute_batch("CREATE TABLE post (id INTEGER)").unwrap();
    let tx = db.transaction().unwrap();
    tx.commit().unwrap();
}

#[test_context(SqliteDatabase)]
#[test]
fn starts_without_tables(db: &mut SqliteDatabase) {
    let tables: i64 = db
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
        .unwrap();
    assert_eq!(tables, 0);
}

#[test_context(SqliteDatabase)]
#[test]
fn reads_back_a_committed_transaction(db: &mut SqliteDatabase) {
    let tx = db.transaction().unwrap();
    tx.execute_batch("CREATE TABLE post (id INTEGER); INSERT INTO post VALUES (7);")
        .unwrap();
    tx.commit().unwrap();

    let id: i64 = db
        .query_row("SELECT id FROM post", [], |row| row.get(0))
        .unwrap();
    assert_eq!(id, 7);
}
