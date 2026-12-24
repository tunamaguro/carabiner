use carabiner_test_db::PostgresDatabase;
use test_context::{AsyncTestContext, test_context};
use tokio_postgres::NoTls;

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn uses_pool(db: &PostgresDatabase) {
    let client = db.pool().get().await.unwrap();
    client
        .batch_execute("CREATE TABLE post (id int)")
        .await
        .unwrap();
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn uses_client(db: &PostgresDatabase) {
    let (client, connection) = db.connect().await;
    connection.spawn();
    client
        .batch_execute("CREATE TABLE post (id int)")
        .await
        .unwrap();
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn pool_and_client_share_one_database(db: &PostgresDatabase) {
    let (client, connection) = db.connect().await;
    connection.spawn();
    client
        .batch_execute("CREATE TABLE post (id int)")
        .await
        .unwrap();

    let pooled = db.pool().get().await.unwrap();
    assert!(
        pooled
            .query("SELECT * FROM post", &[])
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn databases_of_two_contexts_are_separate() {
    let a = PostgresDatabase::setup().await;
    let b = PostgresDatabase::setup().await;
    a.pool()
        .get()
        .await
        .unwrap()
        .batch_execute("CREATE TABLE post (id int)")
        .await
        .unwrap();

    for (db, has_post) in [(&a, true), (&b, false)] {
        let found: bool = db
            .pool()
            .get()
            .await
            .unwrap()
            .query_one("SELECT to_regclass('post') IS NOT NULL", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(found, has_post);
    }

    a.teardown().await;
    b.teardown().await;
}

#[tokio::test]
async fn teardown_drops_the_database() {
    let db = PostgresDatabase::setup().await;
    let name: String = db
        .pool()
        .get()
        .await
        .unwrap()
        .query_one("SELECT current_database()", &[])
        .await
        .unwrap()
        .get(0);

    db.teardown().await;

    let server: tokio_postgres::Config = std::env::var("POSTGRES_DATABASE_URL")
        .unwrap()
        .parse()
        .unwrap();
    let (client, connection) = server.connect(NoTls).await.unwrap();
    tokio::spawn(connection);
    let rows = client
        .query("SELECT 1 FROM pg_database WHERE datname = $1", &[&name])
        .await
        .unwrap();
    assert!(rows.is_empty(), "{name} still exists");
}

#[tokio::test]
async fn teardown_ends_connections_left_open() {
    let db = PostgresDatabase::setup().await;
    let (client, connection) = db.connect().await;
    let handle = connection.spawn();
    let pooled = db.pool().get().await.unwrap();
    pooled.batch_execute("SELECT 1").await.unwrap();

    db.teardown().await;

    assert!(handle.await.unwrap().is_err());
    assert!(client.batch_execute("SELECT 1").await.is_err());
    assert!(pooled.batch_execute("SELECT 1").await.is_err());
}
