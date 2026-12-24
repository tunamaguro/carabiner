//! `carabiner-migrate` の `embed_migrations!` マクロ。`carabiner_migrate::embed_migrations` から使う。

use std::fs;
use std::path::{Path, PathBuf};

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
/// - パスは、呼び出す crate のルート（`Cargo.toml` のあるディレクトリ）からの相対パスで書く。
///   絶対パスはそのまま使う。
/// - ディレクトリの直下にある `*.sql` ファイルだけを読み、ほかは無視する。サブディレクトリは読まない。
///   `*.sql` ファイルが一つもなければ、空になる。
/// - ファイル名は `<バージョン>_<説明>.sql`（例: `20250101_create_post.sql`）にする。
///   バージョンは 1 桁以上の数字で `Migration::version` に、最初の `_` より後ろは `Migration::description` になる。
/// - 1 行目が `-- no-transaction` のファイルは `TransactionKind::Preserve`、ほかは `TransactionKind::InTx` になる。
///
/// 次のどれかがあれば、コンパイルエラーにする。
///
/// - ディレクトリを読めない。
/// - `*.sql` ファイルの名前が、上の形でない。
/// - バージョンが `i64` に収まらない。
/// - 同じバージョンのファイルが二つある。
///
/// ファイルの中身は `include_str!` で埋め込むので、ファイルを書き換えると crate は再ビルドされる。
/// ファイルを足したときに再ビルドさせるには、呼び出す crate の `build.rs` で `cargo:rerun-if-changed` にディレクトリを書く。
#[proc_macro]
pub fn embed_migrations(input: TokenStream) -> TokenStream {
    let dir = parse_macro_input!(input as LitStr);
    let root = std::env::var_os("CARGO_MANIFEST_DIR")
        .expect("CARGO_MANIFEST_DIR is not set; build the crate with cargo");
    let files = match read_migrations(&PathBuf::from(root).join(dir.value())) {
        Ok(files) => files,
        Err(message) => {
            return syn::Error::new(dir.span(), message)
                .to_compile_error()
                .into();
        }
    };

    let items = files.iter().map(
        |File {
             version,
             description,
             path,
             preserve,
             ..
         }| {
            let tx_kind = if *preserve {
                quote!(Preserve)
            } else {
                quote!(InTx)
            };
            quote! {
                ::carabiner_migrate::Migration {
                    version: #version,
                    description: ::std::borrow::Cow::Borrowed(#description),
                    query: ::std::borrow::Cow::Borrowed(::core::include_str!(#path)),
                    tx_kind: ::carabiner_migrate::TransactionKind::#tx_kind,
                }
            }
        },
    );
    quote! {
        {
            const MIGRATIONS: &[::carabiner_migrate::Migration] = &[#(#items),*];
            MIGRATIONS
        }
    }
    .into()
}

#[derive(Debug)]
struct File {
    version: i64,
    name: String,
    description: String,
    path: String,
    preserve: bool,
}

/// `dir` の直下の `*.sql` ファイルを、バージョンの順に返す。
fn read_migrations(dir: &Path) -> Result<Vec<File>, String> {
    let entries = fs::read_dir(dir)
        .and_then(|entries| entries.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("cannot read migration directory {}: {e}", dir.display()))?;

    let mut files = Vec::new();
    for entry in entries {
        let path = entry.path();
        if !path.is_file() || path.extension().is_none_or(|ext| ext != "sql") {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let path_str = path
            .to_str()
            .ok_or_else(|| format!("migration path is not UTF-8: {name}"))?;
        let (digits, description) = name
            .strip_suffix(".sql")
            .and_then(|stem| stem.split_once('_'))
            .filter(|(digits, description)| {
                !digits.is_empty()
                    && digits.bytes().all(|b| b.is_ascii_digit())
                    && !description.is_empty()
            })
            .ok_or_else(|| format!("{name} must be named <digits>_<description>.sql"))?;
        let version = digits
            .parse()
            .map_err(|_| format!("the version of {name} does not fit in i64"))?;
        let query = fs::read_to_string(&path).map_err(|e| format!("cannot read {name}: {e}"))?;
        files.push(File {
            version,
            description: description.to_owned(),
            path: path_str.to_owned(),
            preserve: query
                .lines()
                .next()
                .is_some_and(|first| first.trim_end() == "-- no-transaction"),
            name,
        });
    }

    // 同じバージョンのファイルは、エラーのメッセージが読み出しの順で変わらないように、ファイル名でも並べる。
    files.sort_by(|a, b| (a.version, &a.name).cmp(&(b.version, &b.name)));
    if let Some(pair) = files
        .windows(2)
        .find(|pair| pair[0].version == pair[1].version)
    {
        return Err(format!(
            "{} and {} have the same version {}",
            pair[0].name, pair[1].name, pair[0].version
        ));
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    /// 名前が `names` のファイルを置いたディレクトリを読む。
    fn read(names: &[&str]) -> Result<Vec<File>, String> {
        let dir = std::env::temp_dir().join(format!(
            "carabiner_embed_{}_{}",
            std::process::id(),
            names.join("_")
        ));
        fs::create_dir_all(&dir).unwrap();
        for name in names {
            fs::write(dir.join(name), "SELECT 1").unwrap();
        }
        let result = read_migrations(&dir);
        fs::remove_dir_all(dir).unwrap();
        result
    }

    #[rstest]
    #[case::no_version("create_post.sql")]
    #[case::letters_in_the_version("2025a_create_post.sql")]
    #[case::empty_version("_create_post.sql")]
    #[case::no_description("20250101.sql")]
    #[case::empty_description("20250101_.sql")]
    #[case::version_over_i64("9223372036854775808_create_post.sql")]
    fn an_invalid_name_is_an_error_that_names_the_file(#[case] name: &str) {
        let message = read(&[name]).unwrap_err();

        assert!(message.contains(name), "{message}");
    }

    #[test]
    fn a_duplicate_version_is_an_error_that_names_both_files() {
        let message = read(&["1_create_user.sql", "01_create_post.sql"]).unwrap_err();

        assert!(message.contains("01_create_post.sql"), "{message}");
        assert!(message.contains("1_create_user.sql"), "{message}");
    }

    #[test]
    fn a_directory_without_sql_files_has_no_migrations() {
        let files = read(&["notes.txt"]).unwrap();

        assert!(files.is_empty(), "{files:?}");
    }

    #[test]
    fn a_missing_directory_is_an_error() {
        let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("missing");

        assert!(read_migrations(&missing).is_err());
    }
}
