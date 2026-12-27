# carabiner-migrator

SQLのマイグレーションライブラリ

## マイグレーションを埋め込む

1つのディレクトリに`<version>_<description>.sql`という名前でSQLファイルを置く。例: `20250101_create_post.sql`

- `version`は1桁以上の数字で、`i64`に収まる値にする。
- `version`の小さい順に適用する。数として比べるので、`9_create_user.sql`は`10_create_post.sql`より先になる。
- 1行目が`-- no-transaction`のファイルは、トランザクションの外で実行する。
- サブディレクトリと`.sql`以外のファイルは無視する。

`embed_migrations!`に、`Cargo.toml`があるディレクトリからの相対パスを渡す。

```rust
use carabiner_migrator::{Migration, embed_migrations};

const MIGRATIONS: &[Migration] = embed_migrations!("migrations");
```

次の場合はコンパイルエラーになる。

- ディレクトリまたはファイルを読めない
- `.sql`ファイルの名前が上の形式ではない
- `version`が`i64`に収まらない
- `version`が重複している

ファイルを追加しただけでは再ビルドされない。追加したときも再ビルドするには、`embed_migrations!`に渡したディレクトリを`build.rs`に書く。

```rust
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
```
