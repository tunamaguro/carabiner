use carabiner_migrate::{Migration, TransactionKind, embed_migrations};

#[path = "embed/from_subdir.rs"]
mod from_subdir;

const MIGRATIONS: &[Migration] = embed_migrations!("migrations");

fn embedded_in_a_function() -> &'static [Migration] {
    embed_migrations!("migrations")
}

fn fixture(file: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/migrations/{file}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn embeds_the_sql_files_directly_in_the_directory_in_name_order() {
    let names: Vec<&str> = MIGRATIONS.iter().map(|m| m.name.as_ref()).collect();
    assert_eq!(names, ["20250101_create_post", "20250102_index_post"]);
}

#[test]
fn embeds_each_file_as_its_query() {
    assert_eq!(MIGRATIONS[0].query, fixture("20250101_create_post.sql"));
    assert_eq!(MIGRATIONS[1].query, fixture("20250102_index_post.sql"));
}

#[test]
fn no_transaction_header_selects_preserve() {
    assert_eq!(MIGRATIONS[0].tx_kind, TransactionKind::InTx);
    assert_eq!(MIGRATIONS[1].tx_kind, TransactionKind::Preserve);
}

#[test]
fn expands_to_a_static_slice_outside_a_const() {
    let names: Vec<&str> = embedded_in_a_function()
        .iter()
        .map(|m| m.name.as_ref())
        .collect();
    assert_eq!(names, ["20250101_create_post", "20250102_index_post"]);
}

#[test]
fn resolves_the_path_from_the_calling_file() {
    let names: Vec<&str> = from_subdir::MIGRATIONS
        .iter()
        .map(|m| m.name.as_ref())
        .collect();
    assert_eq!(names, ["20250101_create_post", "20250102_index_post"]);
}
