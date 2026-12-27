use carabiner_migrator::{Migration, embed_migrations};

const MIGRATIONS: &[Migration] =
    embed_migrations!("../../../../crates/carabiner-migrator/tests/ui/version_overflow");

fn main() {}
