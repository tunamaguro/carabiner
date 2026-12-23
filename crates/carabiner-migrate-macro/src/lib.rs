//! `carabiner-migrate` の `embed_migrations!` マクロ。`carabiner_migrate::embed_migrations` から使う。

use std::fs;
use std::path::Path;

use proc_macro::TokenStream;
use quote::quote;
use syn::{LitStr, parse_macro_input};

/// ディレクトリの `.sql` ファイルを、`&'static [carabiner_migrate::Migration]` として埋め込む。
///
/// ```ignore
/// const MIGRATIONS: &[carabiner_migrate::Migration] =
///     carabiner_migrate::embed_migrations!("migrations");
/// ```
///
/// - パスは、呼び出す crate の `CARGO_MANIFEST_DIR` からの相対パスで書く。
/// - ディレクトリの直下にある `*.sql` ファイルだけを読み、ほかは無視する。サブディレクトリは読まない。
/// - ファイル名は `<1 桁以上の数字>_<説明>.sql`（例: `20250101_create_post.sql`）にする。
///   拡張子を除いたファイル名が `Migration::name` になる。
/// - 1 行目が `-- no-transaction` のファイルは `TransactionKind::Preserve`、ほかは `TransactionKind::InTx` になる。
///
/// ファイルの中身は `include_str!` で埋め込むので、ファイルを書き換えると crate は作り直される。
/// しかし、ディレクトリにファイルを足しても、このマクロからは cargo に知らせられない。
/// 呼び出す crate に次の `build.rs` を置く。
///
/// ```ignore
/// fn main() {
///     println!("cargo:rerun-if-changed=migrations");
/// }
/// ```
#[proc_macro]
pub fn embed_migrations(input: TokenStream) -> TokenStream {
    let dir = parse_macro_input!(input as LitStr);
    let migrations = match read_migrations(&dir.value()) {
        Ok(migrations) => migrations,
        Err(message) => {
            return syn::Error::new(dir.span(), message)
                .to_compile_error()
                .into();
        }
    };
    let items = migrations.iter().map(|m| {
        let (name, path) = (&m.name, &m.path);
        let tx_kind = if m.preserve {
            quote!(Preserve)
        } else {
            quote!(InTx)
        };
        quote! {
            ::carabiner_migrate::Migration {
                name: ::std::borrow::Cow::Borrowed(#name),
                query: ::std::borrow::Cow::Borrowed(::core::include_str!(#path)),
                tx_kind: ::carabiner_migrate::TransactionKind::#tx_kind,
            }
        }
    });
    quote! {
        {
            const MIGRATIONS: &[::carabiner_migrate::Migration] = &[#(#items),*];
            MIGRATIONS
        }
    }
    .into()
}

struct Embedded {
    name: String,
    /// 絶対パス。
    path: String,
    preserve: bool,
}

/// `CARGO_MANIFEST_DIR` からの相対パス `relative` にある移行ファイルを、名前の順に読む。
fn read_migrations(relative: &str) -> Result<Vec<Embedded>, String> {
    let manifest_dir =
        std::env::var("CARGO_MANIFEST_DIR").map_err(|_| "CARGO_MANIFEST_DIR is not set")?;
    let dir = Path::new(&manifest_dir).join(relative);
    let unreadable = |e| format!("cannot read migration directory {}: {e}", dir.display());
    let mut migrations = Vec::new();
    for entry in fs::read_dir(&dir).map_err(unreadable)? {
        let path = entry.map_err(unreadable)?.path();
        if !path.is_file() || path.extension().is_none_or(|ext| ext != "sql") {
            continue;
        }
        let path_str = path
            .to_str()
            .ok_or_else(|| format!("migration path is not UTF-8: {}", path.display()))?;
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| is_valid_name(stem))
            .ok_or_else(|| format!("{path_str} must be named <digits>_<description>.sql"))?;
        let query =
            fs::read_to_string(&path).map_err(|e| format!("cannot read {path_str}: {e}"))?;
        migrations.push(Embedded {
            name: name.to_owned(),
            path: path_str.to_owned(),
            preserve: query
                .lines()
                .next()
                .is_some_and(|first| first.trim_end() == "-- no-transaction"),
        });
    }
    migrations.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(migrations)
}

/// 拡張子を除いたファイル名が `<1 桁以上の ASCII 数字>_<空でない説明>` か。
fn is_valid_name(stem: &str) -> bool {
    stem.split_once('_').is_some_and(|(prefix, description)| {
        !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit()) && !description.is_empty()
    })
}

#[cfg(test)]
mod tests {
    use super::is_valid_name;

    #[test]
    fn accepts_digits_then_a_description() {
        assert!(is_valid_name("20250101_create_post"));
        assert!(is_valid_name("1_a"));
        assert!(is_valid_name("0001_add-index_on post"));
    }

    #[test]
    fn rejects_names_without_a_digit_prefix_or_description() {
        assert!(!is_valid_name("create_post"));
        assert!(!is_valid_name("20250101"));
        assert!(!is_valid_name("20250101_"));
        assert!(!is_valid_name("_create_post"));
        assert!(!is_valid_name("2025a_create_post"));
        assert!(!is_valid_name("２０２５_create_post"));
    }
}
