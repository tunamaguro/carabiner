# carabiner-test-db

テストで使い捨てる PostgreSQL と SQLite のデータベースを、[test-context](https://docs.rs/test-context) の context として渡す。

## PostgreSQL のサーバーを用意する

`PostgresDatabase` は、環境変数 `POSTGRES_DATABASE_URL` が指すサーバーに、テストごとに新しいデータベースを作る。
テストが終わると、そのデータベースを消す。テストが panic したときも消す。
接続するロールには `CREATEDB` の権限が要る。

- 開発中は、compose.yaml の PostgreSQL を起動する。Nix の dev shell が `POSTGRES_DATABASE_URL` を設定する。

  ```sh
  podman compose up -d
  cargo test
  ```

- `nix flake check` では、`nix/modules/checks.nix` が postgresqlTestHook の起動したサーバーを `POSTGRES_DATABASE_URL` に設定する。

## deadpool-postgres の Pool を使う

`pool` は、このテストのデータベースを指す `deadpool_postgres::Pool` を返す。

```rust
use carabiner_test_db::PostgresDatabase;
use test_context::test_context;

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn uses_pool(db: &PostgresDatabase) {
    let client = db.pool().get().await.unwrap();
    client.batch_execute("CREATE TABLE post (id int)").await.unwrap();
}
```

## tokio-postgres の Client を使う

`connect` は、`tokio_postgres::Client` と、その接続を動かす `PostgresConnection` を返す。
`PostgresConnection::spawn` は、接続を今の tokio ランタイムに spawn する。

```rust
use carabiner_test_db::PostgresDatabase;
use test_context::test_context;

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn uses_client(db: &PostgresDatabase) {
    let (client, connection) = db.connect().await;
    connection.spawn();
    client.batch_execute("CREATE TABLE post (id int)").await.unwrap();
}
```

`spawn` は、接続が終わった結果を `JoinHandle` で返す。
テストの終わりにデータベースを消すと、残っている接続は切られてエラーで終わる。
そのため `spawn` は、接続がエラーで終わっても panic しない。
接続の終わり方を確かめるときは、`JoinHandle` を await する。

## Pool と Client から同じデータベースを使う

`pool` と `connect` は、どちらも同じテストのデータベースを指す。

```rust
use carabiner_test_db::PostgresDatabase;
use test_context::test_context;

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn pool_and_client_share_one_database(db: &PostgresDatabase) {
    let (client, connection) = db.connect().await;
    connection.spawn();
    client.batch_execute("CREATE TABLE post (id int)").await.unwrap();

    let pooled = db.pool().get().await.unwrap();
    assert!(pooled.query("SELECT * FROM post", &[]).await.unwrap().is_empty());
}
```

## rusqlite のインメモリのデータベースを使う

`SqliteDatabase` は、テストごとに新しいインメモリのデータベースを開く。
`SqliteDatabase` は `Deref` と `DerefMut` で `rusqlite::Connection` になるので、`Connection` のメソッドをそのまま呼べる。

```rust
use carabiner_test_db::SqliteDatabase;
use test_context::test_context;

#[test_context(SqliteDatabase)]
#[test]
fn uses_sqlite(db: &mut SqliteDatabase) {
    db.execute_batch("CREATE TABLE post (id INTEGER)").unwrap();
    let tx = db.transaction().unwrap();
    tx.commit().unwrap();
}
```
