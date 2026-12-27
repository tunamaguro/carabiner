use carabiner_migrator::{Migration, embed_migrations};

const MIGRATIONS: &[Migration] =
    embed_migrations!("../../../../crates/carabiner-migrator/tests/ui/missing_directory");

fn main() {}
