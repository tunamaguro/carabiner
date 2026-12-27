# carabiner-migrator

SQLのマイグレーションライブラリ

## マイグレーションを埋め込む

1つのディレクトリに`<version>_<description>.sql`という名前でSQLファイルを置く。例: `20250101_create_post.sql`

- `version`は`i64`に収まる1桁以上の数字で、数として小さい順に適用する。`9_create_user.sql`は`10_create_post.sql`より先になる。
- 1行目が`-- no-transaction`のファイルは、トランザクションの外で実行する。
- サブディレクトリと`.sql`以外のファイルは無視する。

`embed_migrations!`に、`Cargo.toml`があるディレクトリからの相対パスを渡す。

```rust
use carabiner_migrator::{Migration, embed_migrations};

const MIGRATIONS: &[Migration] = embed_migrations!("migrations");
```

ディレクトリを読めない場合、ファイル名が形式に合わない場合、`version`が重複している場合は、コンパイルエラーになる。

ファイルを追加しただけでは再ビルドされない。追加したときも再ビルドするには、`build.rs`に同じディレクトリを書く。

```rust
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
```
