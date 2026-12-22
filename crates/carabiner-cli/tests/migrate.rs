//! Runs the `carabiner` binary against real databases.

use std::process::{Command, Output};

use carabiner_db::Database;
use carabiner_db::testing::{PostgresContext, SqliteFileContext, query_i64};
use test_context::test_context;

fn carabiner(database_url: Option<&str>, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_carabiner"));
    command.args(args).env_remove("DATABASE_URL");
    if let Some(url) = database_url {
        command.env("DATABASE_URL", url);
    }
    command.output().expect("run carabiner")
}

fn stdout(output: &Output) -> String {
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout.clone()).unwrap()
}

async fn migrate_creates_the_history_and_then_does_nothing(db: &Database, url: &str) {
    stdout(&carabiner(Some(url), &["migrate"]));
    assert_eq!(stdout(&carabiner(Some(url), &["migrate"])), "No pending migrations.\n");
    assert_eq!(query_i64(db, "SELECT count(*) FROM schema_migrations").await, 0);
}

#[test_context(SqliteFileContext)]
#[tokio::test]
async fn migrate_on_sqlite(ctx: &mut SqliteFileContext) {
    migrate_creates_the_history_and_then_does_nothing(&ctx.db, &ctx.url).await;
}

#[test_context(PostgresContext)]
#[tokio::test]
async fn migrate_on_postgres(ctx: &mut PostgresContext) {
    migrate_creates_the_history_and_then_does_nothing(&ctx.db, &ctx.url).await;
}

#[test]
fn migrate_without_database_url_fails() {
    let output = carabiner(None, &["migrate"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("DATABASE_URL is not set"));
}

#[test]
fn unknown_command_exits_with_usage_error() {
    let output = carabiner(None, &["frobnicate"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Usage: carabiner"));
}
