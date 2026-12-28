use carabiner_server::{App, Config};
use clap::Parser;

/// 少人数で使う ActivityPub 対応のマイクロブログ
#[derive(clap::Parser)]
#[command(name = "carabiner")]
struct Cli {
    #[command(flatten)]
    config: Config,
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand)]
enum Command {
    /// サーバーを動かす。始める前にデータベースを最新の形にする。
    Serve {
        /// 待ち受けるアドレス
        #[arg(long, env = "CARABINER_LISTEN", default_value = "127.0.0.1:3000")]
        listen: std::net::SocketAddr,
    },
    /// データベースを最新の形にする
    Migrate,
    /// 管理者を操作する
    #[command(subcommand)]
    Admin(AdminCommand),
}

#[derive(clap::Subcommand)]
enum AdminCommand {
    /// 管理者のアカウントを作り、パスワードを表示する
    Create { username: String },
    /// 既存の利用者を管理者にする
    Promote { username: String },
    /// 利用者のパスワードを作り直して表示する
    ResetPassword { username: String },
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    if let Err(error) = run(Cli::parse()).await {
        let mut message = format!("error: {error}");
        let mut cause = error.source();
        while let Some(error) = cause {
            message.push_str(&format!(": {error}"));
            cause = error.source();
        }
        eprintln!("{message}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

async fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let app = App::open(&cli.config).await?;
    match cli.command {
        Command::Serve { listen } => {
            app.migrate().await?;
            let listener = tokio::net::TcpListener::bind(listen).await?;
            let mut terminate =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            app.serve(listener, async move {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                }
            })
            .await?;
        }
        Command::Migrate => app.migrate().await?,
        Command::Admin(AdminCommand::Create { username }) => {
            let (account, password) = app.instance.create_admin(&username).await?;
            println!("username: {}", account.handle.username);
            println!("password: {password}");
        }
        Command::Admin(AdminCommand::Promote { username }) => {
            app.instance.promote_to_admin(&username).await?;
        }
        Command::Admin(AdminCommand::ResetPassword { username }) => {
            let password = app.instance.reset_password(&username).await?;
            println!("password: {password}");
        }
    }
    Ok(())
}
