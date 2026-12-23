use carabiner_migrate::{Migration, embed_migrations};

pub const MIGRATIONS: &[Migration] = embed_migrations!("../migrations");
