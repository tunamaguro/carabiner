use carabiner_test_db::RusqliteDatabase;
use test_context::test_context;

#[test_context(RusqliteDatabase)]
#[test]
fn test_rusqlite(conn: &mut RusqliteDatabase) {
    let int_val: i32 = conn
        .query_row("SELECT 1 as int_val", (), |row| row.get("int_val"))
        .unwrap();

    assert_eq!(int_val, 1);
}
