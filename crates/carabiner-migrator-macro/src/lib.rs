use std::fs;
use std::path::PathBuf;

use proc_macro::TokenStream;
use quote::quote;
use syn::{LitStr, parse_macro_input};

struct MigrationFile {
    version: i64,
    description: String,
    name: String,
    path: String,
    no_transaction: bool,
}

/// ディレクトリにあるSQLファイルを、コンパイル時に`&'static [Migration]`として埋め込む
///
/// ```ignore
/// use carabiner_migrator::{Migration, embed_migrations};
///
/// const MIGRATIONS: &[Migration] = embed_migrations!("migrations");
/// ```
///
/// # 引数
///
/// ディレクトリのパスを文字列リテラルで1つ渡す。
/// 相対パスは、呼び出し側の`Cargo.toml`があるディレクトリを基準にする。絶対パスはそのまま使う。
///
/// ディレクトリの直下にある`*.sql`だけを読む。サブディレクトリとほかのファイルは無視する。
/// `*.sql`が1つもなければ、空のスライスになる。
///
/// # ファイル名
///
/// `<version>_<description>.sql`とする。例: `20250101_create_post.sql`
///
/// - `version`: 1桁以上のASCII数字。`i64`に収まる値にする。
/// - `description`: 最初の`_`より後ろの、空でない文字列。そのまま`Migration::description`になる。
///
/// マイグレーションは`version`の小さい順に並ぶ。`9`は`10`より先になる。
///
/// # トランザクション
///
/// 1行目が`-- no-transaction`のファイルは`TransactionKind::Preserve`になる。1行目の行末の空白は無視する。
/// それ以外のファイルは`TransactionKind::InTx`になる。
///
/// # エラー
///
/// 次の場合はコンパイルエラーになる。
///
/// - ディレクトリまたはファイルを読めない
/// - `*.sql`のファイル名が上の形式ではない
/// - `version`が`i64`に収まらない
/// - `version`が重複している
///
/// # 再ビルド
///
/// 埋め込んだファイルを編集すると再ビルドされる。ファイルを追加しただけでは再ビルドされない。
/// 追加したときも再ビルドするには、マクロに渡したディレクトリを呼び出し側の`build.rs`に書く。
///
/// ```ignore
/// fn main() {
///     println!("cargo:rerun-if-changed=migrations");
/// }
/// ```
#[proc_macro]
pub fn embed_migrations(input: TokenStream) -> TokenStream {
    let dir = parse_macro_input!(input as LitStr);
    let files = match read_migrations(&dir.value()) {
        Ok(files) => files,
        Err(message) => {
            return syn::Error::new(dir.span(), message)
                .into_compile_error()
                .into();
        }
    };

    let migrations = files.iter().map(|file| {
        let MigrationFile {
            version,
            description,
            path,
            ..
        } = file;
        let tx_kind = if file.no_transaction {
            quote!(Preserve)
        } else {
            quote!(InTx)
        };
        quote! {
            ::carabiner_migrator::Migration {
                version: #version,
                description: ::std::borrow::Cow::Borrowed(#description),
                query: ::std::borrow::Cow::Borrowed(::std::include_str!(#path)),
                tx_kind: ::carabiner_migrator::TransactionKind::#tx_kind,
            }
        }
    });
    quote! {
        {
            const MIGRATIONS: &[::carabiner_migrator::Migration] = &[#(#migrations),*];
            MIGRATIONS
        }
    }
    .into()
}

fn read_migrations(dir: &str) -> Result<Vec<MigrationFile>, String> {
    let root = std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is not set");
    let entries = fs::read_dir(PathBuf::from(root).join(dir))
        .and_then(|entries| entries.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("cannot read migration directory `{dir}`: {e}"))?;

    let mut files = Vec::new();
    for entry in entries {
        let path = entry.path();
        if !path.is_file() || path.extension().is_none_or(|ext| ext != "sql") {
            continue;
        }

        let name = entry.file_name().to_string_lossy().into_owned();
        let (version, description) = name
            .strip_suffix(".sql")
            .and_then(|stem| stem.split_once('_'))
            .filter(|(version, description)| {
                !version.is_empty()
                    && version.bytes().all(|b| b.is_ascii_digit())
                    && !description.is_empty()
            })
            .ok_or_else(|| format!("`{name}` must be named `<version>_<description>.sql`"))?;
        let version = version
            .parse()
            .map_err(|_| format!("the version of `{name}` does not fit in i64"))?;
        let query = fs::read_to_string(&path).map_err(|e| format!("cannot read `{name}`: {e}"))?;

        files.push(MigrationFile {
            version,
            description: description.to_owned(),
            path: path
                .to_str()
                .ok_or_else(|| format!("the path of `{name}` is not UTF-8"))?
                .to_owned(),
            no_transaction: query
                .lines()
                .next()
                .is_some_and(|line| line.trim_end() == "-- no-transaction"),
            name,
        });
    }

    // read_dirの順序は不定なので、重複のエラーが毎回同じになるようにファイル名でも並べる
    files.sort_by(|a, b| (a.version, &a.name).cmp(&(b.version, &b.name)));
    if let Some([a, b]) = files
        .array_windows::<2>()
        .find(|[a, b]| a.version == b.version)
    {
        return Err(format!(
            "`{}` and `{}` have duplicate version",
            a.name, b.name
        ));
    }
    Ok(files)
}
