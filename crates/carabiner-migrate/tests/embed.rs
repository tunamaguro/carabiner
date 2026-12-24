use carabiner_migrate::{Migration, TransactionKind, embed_migrations};

const MIGRATIONS: &[Migration] = embed_migrations!("tests/migrations");

fn names(migrations: &[Migration]) -> Vec<(i64, &str)> {
    migrations
        .iter()
        .map(|m| (m.version, m.description.as_ref()))
        .collect()
}

#[test]
fn only_sql_files_directly_in_the_directory_are_embedded() {
    assert_eq!(
        names(MIGRATIONS),
        [(20250101, "create_post"), (20250102, "index_post")]
    );
}

#[test]
fn the_query_is_the_content_of_the_file() {
    assert_eq!(
        MIGRATIONS[0].query,
        "CREATE TABLE post (id INTEGER PRIMARY KEY);\n"
    );
}

#[test]
fn a_file_starting_with_no_transaction_runs_outside_a_transaction() {
    assert_eq!(MIGRATIONS[0].tx_kind, TransactionKind::InTx);
    assert_eq!(MIGRATIONS[1].tx_kind, TransactionKind::Preserve);
}

#[test]
fn versions_are_ordered_as_numbers() {
    assert_eq!(
        names(embed_migrations!("tests/numeric")),
        [(9, "add_user"), (10, "add_post")]
    );
}
