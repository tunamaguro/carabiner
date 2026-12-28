//! 設定に従ってアダプターを組み立て、carabiner を動かす

use std::sync::Arc;

use rustls_platform_verifier::ConfigVerifierExt;

use carabiner_domain::Instance;
use carabiner_store::{PgStore, SqliteStore};

use crate::cloud_tasks::CloudTasks;
use crate::workers::Workers;

mod cloud_tasks;
pub use cloud_tasks::CloudTasksConfig;
mod mail;
pub use mail::MailConfig;
mod system;
mod workers;

const MAX_IDLE_TIME: std::time::Duration = std::time::Duration::from_secs(30);

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone, clap::Args)]
pub struct Config {
    /// 保存先。`sqlite:<ファイル>` か `postgres://...`。`?sslmode=require` を付けると、証明書を確かめて TLS で接続する。
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: String,
    /// サーバーを公開する URL。`https://carabiner.example` のように、パスを付けずに書く。連合を始めたら変えない。
    #[arg(long, env = "CARABINER_ORIGIN")]
    pub origin: String,
    /// 公開されていないアドレスや `http` のサーバーとの連合を許す。開発のときだけ使う。
    #[arg(long, env = "CARABINER_ALLOW_INSECURE_PEERS")]
    pub allow_insecure_peers: bool,
    /// アップロードされたファイルを保存するディレクトリ。S3 互換のサービスに保存するときは使わない。
    #[arg(long, env = "CARABINER_MEDIA_DIR", default_value = "media")]
    pub media_dir: std::path::PathBuf,
    #[command(flatten)]
    pub s3: Option<S3Config>,
    #[command(flatten)]
    pub mail: Option<MailConfig>,
    #[command(flatten)]
    pub cloud_tasks: Option<CloudTasksConfig>,
}

/// アップロードされたファイルを、S3 互換のサービスに保存するための設定
#[derive(Debug, Clone, clap::Args)]
pub struct S3Config {
    /// `https://s3.ap-northeast-1.amazonaws.com` のような、バケット名を含まない URL
    #[arg(long, env = "CARABINER_S3_ENDPOINT", required = false)]
    pub s3_endpoint: String,
    #[arg(long, env = "CARABINER_S3_REGION", required = false)]
    pub s3_region: String,
    #[arg(long, env = "CARABINER_S3_BUCKET", required = false)]
    pub s3_bucket: String,
    #[arg(long, env = "CARABINER_S3_ACCESS_KEY", required = false)]
    pub s3_access_key: String,
    #[arg(
        long,
        env = "CARABINER_S3_SECRET_KEY",
        hide_env_values = true,
        required = false
    )]
    pub s3_secret_key: String,
    /// バケット名を、ホスト名ではなく URL のパスに入れる
    #[arg(long, env = "CARABINER_S3_PATH_STYLE")]
    pub s3_path_style: bool,
}

/// 組み立てた carabiner
pub struct App {
    pub instance: Instance,
    origin: String,
    cloud_tasks: Option<CloudTasksConfig>,
    federation: Arc<carabiner_activitypub::Server>,
    mailer: Option<Arc<dyn carabiner_domain::port::Mailer>>,
    jobs: Arc<dyn carabiner_job_queue::JobStore>,
    database: Database,
}

enum Database {
    Sqlite(SqliteStore, carabiner_rusqlite::AsyncConnection),
    Postgres(PgStore),
}

impl App {
    /// 保存先に接続して組み立てる。テーブルは作らない。
    pub async fn open(config: &Config) -> Result<Self, BoxError> {
        let store: Arc<dyn carabiner_domain::port::Store>;
        let federation_store: Arc<dyn carabiner_activitypub::FederationStore>;
        let jobs: Arc<dyn carabiner_job_queue::JobStore>;
        let database;
        if let Some(path) = config.database_url.strip_prefix("sqlite:") {
            let conn = rusqlite::Connection::open(path)?;
            conn.pragma_update(None, "journal_mode", "WAL")?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
            conn.pragma_update(None, "foreign_keys", "ON")?;
            let conn = carabiner_rusqlite::AsyncConnection::new(conn);
            let sqlite = SqliteStore::new(conn.clone());
            store = Arc::new(sqlite.clone());
            federation_store = Arc::new(sqlite.clone());
            jobs = Arc::new(carabiner_job_queue::RusqliteQueue::new(conn.clone()));
            database = Database::Sqlite(sqlite, conn);
        } else {
            let pg_config: tokio_postgres::Config = config.database_url.parse()?;
            let manager = if pg_config.get_ssl_mode() == tokio_postgres::config::SslMode::Require {
                let tls = rustls::ClientConfig::with_platform_verifier()?;
                let tls = tokio_postgres_rustls::MakeRustlsConnect::new(tls);
                deadpool_postgres::Manager::new(pg_config, tls)
            } else {
                deadpool_postgres::Manager::new(pg_config, tokio_postgres::NoTls)
            };
            // 要求がなくて止まっていた間に、気付かないうちに切れた接続を使わない
            let is_fresh = deadpool_postgres::Hook::sync_fn(|_, metrics| {
                if metrics.last_used() < MAX_IDLE_TIME {
                    Ok(())
                } else {
                    Err(deadpool_postgres::HookError::message("idle for too long"))
                }
            });
            let pool = deadpool_postgres::Pool::builder(manager)
                .pre_recycle(is_fresh)
                .build()?;
            let postgres = PgStore::new(pool.clone());
            store = Arc::new(postgres.clone());
            federation_store = Arc::new(postgres.clone());
            jobs = Arc::new(carabiner_job_queue::PgQueue::new(pool));
            database = Database::Postgres(postgres);
        }
        let clock = Arc::new(system::SystemClock);
        let random = Arc::new(system::SystemRandom);
        let client = Arc::new(carabiner_activitypub::Client::new(
            carabiner_activitypub::ClientConfig {
                origin: config.origin.clone(),
                allows_insecure_peers: config.allow_insecure_peers,
                store: store.clone(),
                federation_store,
                clock: clock.clone(),
                random: random.clone(),
            },
        )?);
        // ブラウザが送る Origin と比べられるように、整えた形を使う
        let origin = client.origin().to_owned();
        let blobs: Arc<dyn carabiner_domain::port::Blobs> = match &config.s3 {
            Some(s3) => Arc::new(carabiner_media::S3Blobs::new(
                carabiner_media::S3Settings {
                    endpoint: s3.s3_endpoint.clone(),
                    region: s3.s3_region.clone(),
                    bucket: s3.s3_bucket.clone(),
                    access_key: s3.s3_access_key.clone(),
                    secret_key: s3.s3_secret_key.clone(),
                    path_style: s3.s3_path_style,
                },
            )?),
            None => Arc::new(carabiner_media::FileBlobs::new(&config.media_dir)),
        };
        let mailer = match &config.mail {
            Some(mail) => {
                let mailer = mail::SmtpMailer::new(mail, &origin, client.host().as_str())?;
                Some(Arc::new(mailer) as Arc<dyn carabiner_domain::port::Mailer>)
            }
            None => None,
        };
        let instance = Instance::new(carabiner_domain::Ports {
            host: client.host().clone(),
            store,
            directory: client.clone(),
            media_cleaner: Arc::new(carabiner_media::MetadataCleaner::default()),
            blobs,
            password_hasher: Arc::new(system::Argon2Hasher::new()),
            mailer: mailer.clone(),
            clock,
            random,
        });
        Ok(Self {
            federation: Arc::new(carabiner_activitypub::Server::new(
                client,
                instance.clone(),
                jobs.clone(),
            )),
            instance,
            mailer,
            origin,
            cloud_tasks: config.cloud_tasks.clone(),
            jobs,
            database,
        })
    }

    /// テーブルを作り、最新の形にする。適用済みなら何もしない。
    pub async fn migrate(&self) -> Result<(), BoxError> {
        match &self.database {
            Database::Sqlite(store, _) => store.migrate().await?,
            Database::Postgres(store) => store.migrate().await?,
        }
        Ok(())
    }

    /// `shutdown` が完了するまで、HTTP の要求に答え、ジョブを実行する
    ///
    /// [`cloud_tasks`](Config::cloud_tasks) を指定していなければ、始める前に [`migrate`](Self::migrate) と同じ処理をする。
    ///
    /// 受け付けた要求と実行中のジョブが終わってから戻る。
    pub async fn serve(
        self,
        listener: tokio::net::TcpListener,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), BoxError> {
        if self.cloud_tasks.is_none() {
            self.migrate().await?;
        }
        let (stop, stopped) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            shutdown.await;
            let _ = stop.send(true);
        });
        let until_stopped = || {
            let mut stopped = stopped.clone();
            async move {
                let _ = stopped.wait_for(|stopped| *stopped).await;
            }
        };
        let events = match &self.database {
            Database::Sqlite(store, _) => store.event_worker(self.federation.clone()),
            Database::Postgres(store) => store.event_worker(self.federation.clone()),
        };
        let mails = self.mailer.map(|mailer| match &self.database {
            Database::Sqlite(store, _) => store.mail_worker(mailer),
            Database::Postgres(store) => store.mail_worker(mailer),
        });
        let deliveries = self.federation.worker(self.jobs.clone());
        let web = carabiner_web::router(self.instance.clone(), self.origin.clone());
        let router = self.federation.router().merge(web);
        let workers = Workers::new(
            events,
            deliveries,
            mails,
            self.instance,
            self.federation,
            self.jobs,
        );
        let serve = async |router| {
            axum::serve(listener, router)
                .with_graceful_shutdown(until_stopped())
                .await
        };
        let served = match self.cloud_tasks {
            Some(config) => {
                let cloud_tasks = CloudTasks::new(config, self.origin, workers, stopped.clone())?;
                serve(cloud_tasks.attach(router)).await
            }
            None => {
                workers.schedule_clean_up().await?;
                tokio::join!(serve(router), workers.run_until(until_stopped())).0
            }
        };
        if let Database::Sqlite(_, conn) = self.database {
            conn.close().await;
        }
        Ok(served?)
    }
}
