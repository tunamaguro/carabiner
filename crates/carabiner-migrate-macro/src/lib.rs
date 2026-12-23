//! `carabiner-migrate` の `embed_migrations!` マクロ。`carabiner_migrate::embed_migrations` から使う。

use std::fs;
use std::path::{Path, PathBuf};

use proc_macro::{Span, TokenStream};
use quote::quote;
use syn::{LitStr, parse_macro_input};

/// ディレクトリの `.sql` ファイルを、`&'static [carabiner_migrate::Migration]` として埋め込む。
///
/// ```ignore
/// const MIGRATIONS: &[carabiner_migrate::Migration] =
///     carabiner_migrate::embed_migrations!("../migrations");
/// ```
///
/// - パスは `include_str!` と同じく、マクロを呼ぶファイルのディレクトリからの相対パスで書く。
///   絶対パスはそのまま使う。
/// - ディレクトリの直下にある `*.sql` ファイルだけを読み、ほかは無視する。サブディレクトリは読まない。
/// - ファイル名は `<1 桁以上の数字>_<説明>.sql`（例: `20250101_create_post.sql`）にする。
///   拡張子を除いたファイル名が `Migration::name` になる。
/// - 1 行目が `-- no-transaction` のファイルは `TransactionKind::Preserve`、ほかは `TransactionKind::InTx` になる。
///
/// ファイルの中身は `include_str!` で埋め込むので、ファイルを書き換えると crate は作り直される。
/// しかし、ディレクトリにファイルを足しても、このマクロからは cargo に知らせられない。
/// 呼び出す crate に `build.rs` を置き、ディレクトリを `rerun-if-changed` で知らせる。
/// このパスは crate のルート（`Cargo.toml` のあるディレクトリ）からの相対パスになる。
/// 上の例を `src/lib.rs` で呼ぶなら、次のように書く。
///
/// ```ignore
/// fn main() {
///     println!("cargo:rerun-if-changed=migrations");
/// }
/// ```
///
/// rust-analyzer は呼び出し元のファイルの場所をマクロに渡さないので、そこでは空のスライスに展開する。
#[proc_macro]
pub fn embed_migrations(input: TokenStream) -> TokenStream {
    let dir = parse_macro_input!(input as LitStr);
    let migrations = caller_dir().and_then(|caller| match caller {
        Some(caller) => read_migrations(&caller.join(dir.value())),
        None => Ok(Vec::new()),
    });
    let migrations = match migrations {
        Ok(migrations) => migrations,
        Err(message) => {
            return syn::Error::new(dir.span(), message)
                .to_compile_error()
                .into();
        }
    };
    let items = migrations.iter().map(|m| {
        let (name, absolute_path) = (&m.name, &m.absolute_path);
        let tx_kind = if m.preserve {
            quote!(Preserve)
        } else {
            quote!(InTx)
        };
        quote! {
            ::carabiner_migrate::Migration {
                name: ::std::borrow::Cow::Borrowed(#name),
                query: ::std::borrow::Cow::Borrowed(::core::include_str!(#absolute_path)),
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

/// マクロを呼んだファイルのディレクトリ。rust-analyzer の中では分からないので `None` を返す。
fn caller_dir() -> Result<Option<PathBuf>, String> {
    let Some(file) = Span::call_site().local_file() else {
        if std::env::var_os("RUST_ANALYZER_INTERNALS_DO_NOT_USE").is_some() {
            return Ok(None);
        }
        return Err("cannot find the file that calls embed_migrations!".to_owned());
    };
    let cwd = std::env::current_dir()
        .map_err(|e| format!("cannot read the compiler's working directory: {e}"))?;
    let file = cwd.join(file);
    let dir = file
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", file.display()))?;
    Ok(Some(dir.to_owned()))
}

struct Embedded {
    name: String,
    absolute_path: String,
    preserve: bool,
}

fn read_migrations(dir: &Path) -> Result<Vec<Embedded>, String> {
    let unreadable = |e| format!("cannot read migration directory {}: {e}", dir.display());
    let mut migrations = Vec::new();
    for entry in fs::read_dir(dir).map_err(unreadable)? {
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
            absolute_path: path_str.to_owned(),
            preserve: query
                .lines()
                .next()
                .is_some_and(|first| first.trim_end() == "-- no-transaction"),
        });
    }
    migrations.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(migrations)
}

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
