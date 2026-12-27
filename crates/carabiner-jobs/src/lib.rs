use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinSet;

mod driver;
pub use driver::Driver;
use driver::{ClaimedJob, NewJob, Outcome};
mod error;
pub use error::Error;
pub mod postgres;
pub mod sqlite;

const MIGRATION_TABLE_NAME: &str = "carabiner_jobs_migrations";

/// 取り出せるジョブがないときに、次に確かめるまでの間隔
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// タイムアウトから、ジョブが中断したとみなすまでの猶予
///
/// タイムアウトしたジョブの結果を記録し終える前に、ほかのプロセスが取り出すのを防ぐ。
const LEASE_MARGIN: Duration = Duration::from_secs(10);

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// ジョブの引数。JSONにして保存する
pub trait JobArgs: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static {
    /// ジョブの種類を表す名前
    ///
    /// 登録済みのジョブとワーカーを結び付けるので、一度使った名前は変えない。
    const KIND: &'static str;
}

#[derive(Debug, Clone)]
pub struct Job<T> {
    pub args: T,
    /// 何回目の実行か。1から始まる
    pub attempt: u32,
}

/// 1種類のジョブを処理する
pub trait Worker: Send + Sync + 'static {
    type Args: JobArgs;

    /// ジョブを実行する
    ///
    /// 同じジョブを二度以上実行することがあるので、何度実行しても同じ結果になるようにする。
    ///
    /// タイムアウトは、このFutureをdropして中断する。スレッドを止める処理や
    /// `spawn_blocking`に渡した処理は中断できず、同じジョブの次の実行と重なることがある。
    fn work(
        &self,
        job: Job<Self::Args>,
    ) -> impl std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send;
}

/// 種類ごとのジョブの実行方法
#[derive(Debug, Clone)]
pub struct WorkerOptions {
    /// 1つの[`Runner`]が同時に実行する数の上限
    pub concurrency: usize,
    /// 1回の実行にかけられる時間
    pub timeout: Duration,
    /// 最初の1回を含めた、実行する回数の上限
    pub max_attempts: u32,
}

type Work = dyn Fn(ClaimedJob) -> std::pin::Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>>
    + Send
    + Sync;

#[derive(Clone)]
struct RegisteredWorker {
    kind: &'static str,
    options: WorkerOptions,
    work: Arc<Work>,
}

/// 実行するワーカーの一覧
#[derive(Default)]
pub struct Workers(Vec<RegisteredWorker>);

impl Workers {
    pub fn new() -> Self {
        Self::default()
    }

    /// ワーカーを加える
    ///
    /// # Panics
    ///
    /// - 同じ種類のワーカーをすでに加えているとき
    /// - `concurrency`または`max_attempts`が0のとき
    pub fn add<W: Worker>(mut self, worker: W, options: WorkerOptions) -> Self {
        let kind = W::Args::KIND;
        assert!(
            self.0.iter().all(|registered| registered.kind != kind),
            "a worker for `{kind}` is already added"
        );
        assert!(options.concurrency > 0, "concurrency of `{kind}` is 0");
        assert!(options.max_attempts > 0, "max_attempts of `{kind}` is 0");

        let worker = Arc::new(worker);
        self.0.push(RegisteredWorker {
            kind,
            options,
            work: Arc::new(move |job| {
                let worker = worker.clone();
                Box::pin(async move {
                    let args = serde_json::from_str(&job.payload)?;
                    let attempt = job.attempts.try_into()?;
                    worker.work(Job { args, attempt }).await
                })
            }),
        });
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct InsertOpts {
    /// 登録してから、実行できるようになるまでの時間
    pub delay: Duration,
}

/// ジョブの登録と、ワーカーの起動を行う
///
/// `clone`しても同じDBを使う。
#[derive(Clone)]
pub struct Client {
    driver: Driver,
}

impl Client {
    pub fn new(driver: Driver) -> Self {
        Self { driver }
    }

    /// ジョブを登録する
    ///
    /// ほかのDBの変更と同時に登録するには、[`postgres::insert_tx`]か[`sqlite::insert_tx`]を使う。
    pub async fn insert<T: JobArgs>(&self, args: &T, opts: InsertOpts) -> Result<(), Error> {
        self.driver.insert(NewJob::new(args, opts)?).await
    }

    /// ジョブの実行を始める
    pub fn start(&self, workers: Workers) -> Runner {
        let (stop, on_stop) = tokio::sync::watch::channel(());
        let mut loops = JoinSet::new();
        for worker in workers.0 {
            loops.spawn(run_worker(self.driver.clone(), worker, on_stop.clone()));
        }
        Runner { stop, loops }
    }
}

/// 実行中のワーカー
///
/// dropすると、実行中のジョブを中断する。中断したジョブは、タイムアウトの時間が過ぎてから実行し直す。
#[must_use = "dropping the runner aborts its jobs"]
pub struct Runner {
    stop: tokio::sync::watch::Sender<()>,
    loops: JoinSet<()>,
}

impl Runner {
    /// 新しいジョブの取り出しをやめ、実行中のジョブが終わるのを待つ
    ///
    /// このFutureを途中でdropすると、残りのジョブを中断する。
    pub async fn stop(mut self) {
        self.stop.send_replace(());
        while let Some(result) = self.loops.join_next().await {
            result.expect("a worker loop panicked");
        }
    }
}

async fn run_worker(
    driver: Driver,
    worker: RegisteredWorker,
    mut on_stop: tokio::sync::watch::Receiver<()>,
) {
    let mut running = JoinSet::new();
    loop {
        let free = worker.options.concurrency - running.len();
        if free > 0 {
            let lease = worker.options.timeout.saturating_add(LEASE_MARGIN);
            match driver.claim(worker.kind, free, lease).await {
                Ok(jobs) => {
                    for job in jobs {
                        running.spawn(run_job(driver.clone(), worker.clone(), job));
                    }
                }
                Err(e) => tracing::error!(kind = worker.kind, error = ?e, "cannot fetch jobs"),
            }
        }

        tokio::select! {
            _ = on_stop.changed() => break,
            Some(_) = running.join_next() => {}
            () = tokio::time::sleep(POLL_INTERVAL) => {}
        }
    }
    while running.join_next().await.is_some() {}
}

#[tracing::instrument(skip_all, fields(kind = worker.kind, id = job.id, attempt = job.attempts))]
async fn run_job(driver: Driver, worker: RegisteredWorker, job: ClaimedJob) {
    let (id, attempts) = (job.id, job.attempts);
    let max_attempts = i64::from(worker.options.max_attempts);

    let result = if attempts > max_attempts {
        // 最後の実行が中断すると結果が残らないため、取り出し直したここで失敗にする
        Err("the last attempt was interrupted".to_owned())
    } else {
        // panicを受け取り、タイムアウトで中断できるように、別のタスクで実行する
        let mut task = JoinSet::new();
        task.spawn((worker.work)(job));
        match tokio::time::timeout(worker.options.timeout, task.join_next()).await {
            Ok(Some(Ok(Ok(())))) => Ok(()),
            Ok(Some(Ok(Err(e)))) => Err(format!("{e:?}")),
            Ok(Some(Err(e))) => Err(e.to_string()),
            Ok(None) => unreachable!("the task was just spawned"),
            Err(_) => {
                task.shutdown().await;
                Err(format!("timed out after {:?}", worker.options.timeout))
            }
        }
    };

    let outcome = match result {
        Ok(()) => Outcome::Completed,
        Err(error) if attempts >= max_attempts => {
            tracing::error!(error, "job failed and will not be retried");
            Outcome::Failed { error }
        }
        Err(error) => {
            let delay = Duration::from_secs(attempts.cast_unsigned().saturating_pow(4));
            tracing::warn!(error, ?delay, "job failed and will be retried");
            Outcome::Retry { delay, error }
        }
    };
    match driver.finish(id, attempts, outcome).await {
        Ok(true) => {}
        Ok(false) => tracing::warn!("job was fetched again before its result was recorded"),
        Err(e) => tracing::error!(error = ?e, "cannot record the result of the job"),
    }
}
