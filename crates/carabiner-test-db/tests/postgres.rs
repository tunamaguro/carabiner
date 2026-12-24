use carabiner_test_db::PostgresDatabase;
use test_context::test_context;

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn tokio_postgres(db: &PostgresDatabase) {
    let (client, conn) = db.connect().await;
    conn.spawn();

    let row = client
        .query_one("SELECT $1::INT as int_val", &[&123])
        .await
        .unwrap();

    let int_val: i32 = row.try_get("int_val").unwrap();
    assert_eq!(int_val, 123);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn deadpool_postgres(db: &PostgresDatabase) {
    let client = db.get().await.unwrap();
    let row = client
        .query_one("SELECT $1::INT as int_val", &[&123])
        .await
        .unwrap();

    let int_val: i32 = row.try_get("int_val").unwrap();
    assert_eq!(int_val, 123);
}
