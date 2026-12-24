# carabiner-migrate

DB のスキーマを変える SQL ファイルをバージョンの順に適用し、適用したものを DB の履歴の表に記録する。
適用したマイグレーションを元に戻す機能はない。

ドライバーは feature で有効にする。

- `rusqlite`: `rusqlite::Connection` で `Migrator` を使える。
- `tokio-postgres`: `tokio_postgres::Client` で `AsyncMigrator` を使える。

## マイグレーションを書く

マイグレーションは、一つのディレクトリに `<バージョン>_<説明>.sql` の名前で置く（例: `20250101_create_post.sql`）。
バージョンは 1 桁以上の数字で、数として小さい順に適用する。`9_add_user.sql` は `10_add_post.sql` より先に適用する。
名前がこの形でない `.sql` ファイルと、同じバージョンの重複は、`embed_migrations!` がコンパイルエラーにする。

- 一つのファイルは、一つのトランザクションで適用する。失敗したファイルは何も残さず、次の実行でもう一度適用する。
  同じ実行でそれより前に適用したファイルは、適用したまま残る。
- 適用したファイルは、中身も説明も変えない。誤りは、直すマイグレーションを新しく足して直す。
- 1 行目が `-- no-transaction` のファイルは、トランザクションの外で実行する。
  `CREATE INDEX CONCURRENTLY` のように、トランザクションの中で実行できないクエリに使う。
  途中で止まると、次の実行でもう一度実行されることがある。
  何度実行しても壊れないクエリにする（例: `CREATE INDEX CONCURRENTLY IF NOT EXISTS`）。

`embed_migrations!` で、ディレクトリのファイルをバイナリに埋め込む。
パスは、呼び出す crate のルート（`Cargo.toml` のあるディレクトリ）からの相対パスで書く。
ディレクトリの直下にある `.sql` ファイルだけを読み、ほかのファイルとサブディレクトリは無視する。

```rust
use carabiner_migrate::{Migration, embed_migrations};

const MIGRATIONS: &[Migration] = embed_migrations!("migrations");
```

ディレクトリにファイルを足しただけでは、crate は再ビルドされない。
再ビルドさせるには、呼び出す crate に `build.rs` を置き、`embed_migrations!` と同じパスを書く。

```rust
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
```

## マイグレーションを適用する

SQLite では `Migrator::migrate` を呼ぶ。

```rust
use carabiner_migrate::{Config, Migrator};

let mut conn = rusqlite::Connection::open("carabiner.db")?;
conn.migrate(&Config::default(), MIGRATIONS)?;
```

PostgreSQL では `AsyncMigrator::migrate` を呼ぶ。

```rust
use carabiner_migrate::{AsyncMigrator, Config};

let (mut client, connection) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await?;
tokio::spawn(connection);
client.migrate(&Config::default(), MIGRATIONS).await?;
```

履歴の表がなければ作る。
二回目からは、まだ適用していないファイルだけを適用する。すべて適用済みなら何もしない。

## 設定を変える

`Config::default()` は、履歴の表を `carabiner_migrations` にし、追い越しをエラーにする。
変えたい値だけを書き、ほかは `Default` に任せる。

```rust
use carabiner_migrate::{Ahead, Config};

let jobs = Config {
    table: "carabiner_jobs_migrations",
    ..Default::default()
};
let lenient = Config {
    ahead: Ahead::Warn,
    ..Default::default()
};
```

- `table` は履歴の表の名前。文字列がそのまま一つの表の名前になり、`.` でスキーマは指定できない。
  PostgreSQL では、表は `search_path` の最初のスキーマにできる。
- `ahead` は追い越しの扱い。`Ahead::Reject` はエラーにし、`Ahead::Warn` は警告だけを出す。

## マイグレーションのまとまりを分ける

ジョブキューとアプリのように、crate ごとに別のマイグレーションを持てる。
まとまりごとに `table` を変えて、別々に `migrate` を呼ぶ。

```rust
use carabiner_migrate::{AsyncMigrator, Config};

let jobs = Config {
    table: "carabiner_jobs_migrations",
    ..Default::default()
};
client.migrate(&jobs, carabiner_jobs::MIGRATIONS).await?;
client.migrate(&Config::default(), MIGRATIONS).await?;
```

- 表の違うまとまりは、互いに影響しない。互いの適用を待つこともない。
- 二つのまとまりで同じ表を使わない。相手のマイグレーションを、自分のファイルとの食い違いとして扱ってしまう。

## ファイルと履歴が食い違うとき

`migrate` は、ファイルと履歴をバージョンの順に比べて、次のように動く。
警告は `tracing::warn!` で出す。

| 状態 | ファイルと履歴の関係 | 動き |
| --- | --- | --- |
| 最新 | 一致する | 何もしない |
| 未適用あり | 履歴が、ファイルの先頭部分と一致する | 残りをバージョンの順に適用する |
| 追い越し | ファイルが、履歴の先頭部分と一致する。新しいビルドで適用した DB に、古いビルドで実行したときに起きる | `Reject` ならエラーにする。`Warn` なら警告だけを出す。どちらでも何も適用しない |
| 分岐 | 上のどれでもない | エラーにする。何も適用しない |

分岐になるのは、次のどれかがあるときである。

- 変更: 適用したファイルの中身か説明が変わった。
- 欠落: 適用したバージョンのファイルが消えたか、バージョンが変わった。
- 割り込み: まだ適用していないファイルのバージョンが、適用済みの最大のバージョンより小さい。
  そのファイルのバージョンを、適用済みの最大のバージョンより大きくすると、次の実行で適用される。

エラーのときは、マイグレーションを一つも適用しない。履歴の表がなければ、表だけは作る。
エラーのメッセージには、食い違いをバージョンの順に 1 行ずつ、すべて書く。

```rust
use carabiner_migrate::{AsyncMigrator, Config};

if let Err(e) = client.migrate(&Config::default(), MIGRATIONS).await {
    eprintln!("{e}");
}
```

## 複数のプロセスから同時に実行する

同じ DB に複数のプロセスから同時に `migrate` を呼んでも、各マイグレーションは一度だけ適用され、どの呼び出しも同じ状態で終わる。
ただし、SQLite の `-- no-transaction` のファイルは例外で、下に書く。
後から来た呼び出しは、先の呼び出しが終わるのを待ってから、残りを適用する。

- PostgreSQL では、DB に直接つないだコネクションで呼ぶ。PgBouncer のトランザクションプーリングを通すと、同時の実行を防げない。
- PostgreSQL では、`migrate` の future を最後まで待たずに捨てたら、その `Client` も捨てる。捨てないと、ほかの呼び出しが待ち続ける。
- SQLite では、1 行目が `-- no-transaction` のファイルは、同時に呼ぶと二度以上実行されることがある。
  そのときは、履歴に記録できなかった呼び出しがエラーになることもある。
- SQLite では、後から来た呼び出しは `rusqlite::Connection::busy_timeout` の間だけ待つ。それより長くかかるマイグレーションがあれば、待つ時間を延ばす。
