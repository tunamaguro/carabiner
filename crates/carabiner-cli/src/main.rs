//! The `carabiner` command.

use std::error::Error;
use std::process::ExitCode;

use carabiner_db::{Database, DatabaseUrl};
use carabiner_migrate::MigrationSet;

const USAGE: &str = "\
Usage: carabiner <command>

Commands:
  migrate  Apply pending schema migrations
  help     Show this message

Environment:
  DATABASE_URL  sqlite://<path> or postgres://<user>:<password>@<host>/<database>
";

/// The migrations of every crate that owns tables, in the order they apply.
const MIGRATIONS: &[MigrationSet] = &[];

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Migrate,
    Help,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Command, String> {
    let command = match args.next().as_deref() {
        Some("migrate") => Command::Migrate,
        Some("help" | "--help" | "-h") => Command::Help,
        Some(other) => return Err(format!("unknown command: {other}")),
        None => return Err("missing command".to_owned()),
    };
    if let Some(extra) = args.next() {
        return Err(format!("unexpected argument: {extra}"));
    }
    Ok(command)
}

#[tokio::main]
async fn main() -> ExitCode {
    let command = match parse_args(std::env::args().skip(1)) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let result = match command {
        Command::Help => {
            print!("{USAGE}");
            Ok(())
        }
        Command::Migrate => migrate().await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}", with_causes(e.as_ref()));
            ExitCode::FAILURE
        }
    }
}

/// The error followed by each of its causes, such as `could not get a PostgreSQL connection: ...`.
fn with_causes(error: &dyn Error) -> String {
    let mut message = error.to_string();
    let mut cause = error.source();
    while let Some(e) = cause {
        message.push_str(": ");
        message.push_str(&e.to_string());
        cause = e.source();
    }
    message
}

async fn migrate() -> Result<(), Box<dyn Error>> {
    let db = connect().await?;
    let applied = carabiner_migrate::run(&db, MIGRATIONS).await?;
    if applied.is_empty() {
        println!("No pending migrations.");
    }
    for migration in &applied {
        println!("Applied {}/{} {}", migration.set, migration.version, migration.name);
    }
    Ok(())
}

async fn connect() -> Result<Database, Box<dyn Error>> {
    let url = std::env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is not set")?;
    Ok(Database::connect(&DatabaseUrl::parse(&url)?).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        parse_args(args.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse(&["migrate"]), Ok(Command::Migrate));
        assert_eq!(parse(&["help"]), Ok(Command::Help));
        assert_eq!(parse(&["--help"]), Ok(Command::Help));
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["serve-forever"]).is_err());
        assert!(parse(&["migrate", "now"]).is_err());
    }
}
