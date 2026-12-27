use carabiner_migrator::{Migration, embed_migrations};

const MIGRATIONS: &[Migration] =
    embed_migrations!("../../../../crates/carabiner-migrator/tests/ui/not_a_directory.rs");

fn main() {}
