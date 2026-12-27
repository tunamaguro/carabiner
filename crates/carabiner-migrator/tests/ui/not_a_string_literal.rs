use carabiner_migrator::{Migration, embed_migrations};

const DIR: &str = "migrations";
const MIGRATIONS: &[Migration] = embed_migrations!(DIR);

fn main() {}
