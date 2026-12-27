use carabiner_migrator::{Migration, embed_migrations};

const MIGRATIONS: &[Migration] =
    embed_migrations!("../../../../crates/carabiner-migrator/tests/ui/duplicate_version");

fn main() {}
