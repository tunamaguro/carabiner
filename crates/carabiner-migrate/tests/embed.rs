use carabiner_migrate::{Migration, TransactionKind, embed_migrations};

#[path = "embed/from_subdir.rs"]
mod from_subdir;

const MIGRATIONS: &[Migration] = embed_migrations!("migrations");

fn embedded_in_a_function() -> &'static [Migration] {
    embed_migrations!("migrations")
}

const FIXTURES: [(&str, &str, TransactionKind); 2] = [
    (
        "20250101_create_post",
        "CREATE TABLE post (id INTEGER PRIMARY KEY);\n",
        TransactionKind::InTx,
    ),
    (
        "20250102_index_post",
        "-- no-transaction\r\nCREATE INDEX post_id ON post (id);\n",
        TransactionKind::Preserve,
    ),
];

fn contents(migrations: &[Migration]) -> Vec<(&str, &str, TransactionKind)> {
    migrations
        .iter()
        .map(|m| (m.name.as_ref(), m.query.as_ref(), m.tx_kind))
        .collect()
}

#[test]
fn embeds_the_top_level_sql_files_in_name_order() {
    assert_eq!(contents(MIGRATIONS), FIXTURES);
    assert_eq!(contents(embedded_in_a_function()), FIXTURES);
}

#[test]
fn resolves_the_path_from_the_calling_file() {
    assert_eq!(contents(from_subdir::MIGRATIONS), FIXTURES);
}

#[cfg(feature = "rusqlite")]
#[test]
fn embedded_migrations_apply_to_sqlite() {
    use carabiner_migrate::Migrator;

    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.migrate("schema_migrations", MIGRATIONS).unwrap();

    let mut stmt = conn
        .prepare(
            "SELECT type, name FROM sqlite_master WHERE name IN ('post', 'post_id') ORDER BY name",
        )
        .unwrap();
    let objects: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        objects,
        [("table", "post"), ("index", "post_id")].map(|(t, n)| (t.to_owned(), n.to_owned()))
    );
}
