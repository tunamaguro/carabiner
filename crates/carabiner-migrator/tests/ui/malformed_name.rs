use carabiner_migrator::{Migration, embed_migrations};

const MIGRATIONS: &[Migration] =
    embed_migrations!("../../../../crates/carabiner-migrator/tests/ui/malformed_name");

fn main() {}
