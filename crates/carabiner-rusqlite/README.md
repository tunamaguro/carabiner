# carabiner-rusqlite

`rusqlite`の接続を、tokioのスレッドを止めずに使う

接続の設定は`AsyncConnection::new`に渡す前に済ませる。DBの操作は`call`に渡すクロージャの中に書く。

```rust
use carabiner_rusqlite::AsyncConnection;

async fn create_author(
    db: &AsyncConnection,
    name: String,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    db.call(move |conn| {
        let tx = conn.transaction()?;
        tx.execute("INSERT INTO authors (name) VALUES (?1)", [&name])?;
        tx.commit()
    })
    .await??;
    Ok(())
}
```

- `call`はクロージャの戻り値を`Ok`で返す。クロージャが`Result`を返すなら、上の例のように`?`を2回書く。
- `AsyncConnection`を`clone`しても、同じ接続を使う。
- クロージャは1つずつ、受け付けた順に実行する。
- `call`のFutureを途中でdropすると、まだ始まっていないクロージャは実行しない。すでに始まったクロージャは最後まで実行する。
- プロセスが終わると、実行中のクロージャは打ち切られる。終了前に`close`を呼ぶ。
- クロージャがpanicすると、`call`は`carabiner_rusqlite::Error`を返す。接続はその後も使える。
- トランザクションは`conn.transaction()`で始める。SQLの`BEGIN`で始めたトランザクションは、クロージャがpanicするか途中でエラーを返すと、開いたまま残る。
- `close`は、先に受け付けたクロージャが終わるのを待ってから接続を閉じる。ほかの`clone`が残っていても閉じる。その後の`call`はエラーを返す。
- `close`のFutureを途中でdropしても、受け付けた`close`は取り消されない。
- `close`を呼ばなくても、最後の`AsyncConnection`をdropすると接続を閉じる。dropは閉じ終わるのを待たない。
