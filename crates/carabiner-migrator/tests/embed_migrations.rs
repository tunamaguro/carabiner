use carabiner_migrator::{Migration, TransactionKind, embed_migrations};

const MIGRATIONS: &[Migration] = embed_migrations!("tests/migrations/basic");

#[test]
fn embeds_file_name_and_content() {
    let migration = &MIGRATIONS[0];

    assert_eq!(migration.version, 20250101);
    assert_eq!(migration.description, "create_post");
    assert_eq!(
        migration.query,
        "CREATE TABLE post (id INTEGER PRIMARY KEY);\n"
    );
}

#[test]
fn ignores_other_files_and_subdirectories() {
    let versions: Vec<_> = MIGRATIONS.iter().map(|m| m.version).collect();

    assert_eq!(versions, [20250101, 20250102]);
}

#[test]
fn no_transaction_header_selects_preserve() {
    let tx_kinds: Vec<_> = MIGRATIONS.iter().map(|m| m.tx_kind).collect();

    assert_eq!(tx_kinds, [TransactionKind::InTx, TransactionKind::Preserve]);
}

#[test]
fn sorts_by_numeric_version() {
    let migrations = embed_migrations!("tests/migrations/numeric_order");
    let versions: Vec<_> = migrations.iter().map(|m| m.version).collect();

    assert_eq!(versions, [9, 10]);
}

// trybuildは`<target>/tests/trybuild/carabiner-migrator/`に作ったcrateで各ケースをコンパイルする。
// そのため、tests/ui内のパスはそのディレクトリからの相対パスで書いている。
// `CARGO_TARGET_DIR`などでtargetの場所を変えると、SQLファイルが見つからず失敗する。
#[test]
fn invalid_input_is_a_compile_error() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
