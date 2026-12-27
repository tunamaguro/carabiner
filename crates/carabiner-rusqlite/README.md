# carabiner-rusqlite

`rusqlite`の接続を、tokioのスレッドを止めずに使う

接続の設定は`AsyncConnection::new`に渡す前に済ませる。DBの操作は`call`に渡すクロージャの中に書く。

```rust
use carabiner_rusqlite::AsyncConnection;

async fn create_author(db: &AsyncConnection, name: String) -> rusqlite::Result<()> {
    db.call(move |conn| {
        let tx = conn.transaction()?;
        tx.execute("INSERT INTO authors (name) VALUES (?1)", [&name])?;
        tx.commit()
    })
    .await
}
```

- `call`はクロージャの戻り値をそのまま返す。
- `AsyncConnection`を`clone`しても、同じ接続を使う。
- クロージャは1つずつ、受け付けた順に実行する。
- `call`のFutureを途中でdropすると、まだ始まっていないクロージャは実行しない。始まっていれば最後まで実行する。
- クロージャがpanicすると、`call`の呼び出し元でpanicする。接続はその後も使える。
- 最後の`AsyncConnection`をdropすると接続を閉じる。dropは閉じ終わるのを待たない。
