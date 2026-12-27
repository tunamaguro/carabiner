//! SQLite と PostgreSQL に保存するジョブキュー
//!
//! 配送は At-Least-Once である。同じジョブを二度以上実行することがあり、実行の順序も保証しない。

mod postgres;
pub use postgres::PgQueue;
mod rusqlite;
pub use rusqlite::RusqliteQueue;
mod worker;
pub use worker::Worker;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// ジョブの型。種類を表す名前、バイト列との変換、処理をまとめて決める。
///
/// 同じジョブを二度以上実行することがあるので、何度実行しても同じ結果になるように作る。
pub trait Job: Sized + Send + 'static {
    /// 種類を表す名前。登録済みのジョブにも保存されているので、一度使った名前は変えない。
    const QUEUE_NAME: &'static str;

    /// アプリ全体で共有する値
    type Context: Clone + Send + Sync + 'static;

    fn serialize(&self, buf: &mut Vec<u8>) -> Result<(), crate::Error>;

    /// `Err` を返したジョブは、再試行せずに失敗として残す
    fn deserialize(payload: &[u8]) -> Result<Self, crate::Error>;

    /// ジョブを 1 回実行する。`Ok` を返すとジョブは完了する。
    ///
    /// - タイムアウトを過ぎると、Future は途中で drop され、その実行は失敗になる。
    /// - panic した実行は、時間を指定しない [`JobFailure::Retry`] と同じ扱いになる。
    fn call(
        self,
        context: Self::Context,
        attempt: &dyn crate::Attempt,
    ) -> impl std::future::Future<Output = Result<(), crate::JobFailure>> + Send;
}

/// 今の実行。保存先ごとに実装する。テストでは、テスト用の型に実装して [`Job::call`] に渡す。
pub trait Attempt: Send + Sync {
    /// 何回目の実行か。1 から始まる。
    fn number(&self) -> u32;

    /// 処理が進んでいることを知らせ、今からタイムアウトを数え直す
    ///
    /// # Errors
    ///
    /// - ほかのプロセスが、このジョブをすでに実行し直しているとき。
    /// - 保存先に記録できないとき。
    fn heartbeat(&self) -> crate::BoxFuture<'_, Result<(), crate::Error>>;
}

/// 失敗したジョブを次にどうするか
///
/// `?` で変換したエラーは、時間を指定しない [`Retry`](Self::Retry) になる。
#[derive(Debug)]
pub enum JobFailure {
    /// 再試行する。`after` が `None` なら、失敗するたびに間隔を広げる。
    Retry {
        after: Option<std::time::Duration>,
        cause: Box<dyn std::error::Error + Send + Sync>,
    },
    /// 再試行せず、失敗として残す
    Abort {
        cause: Box<dyn std::error::Error + Send + Sync>,
    },
}

impl<E: Into<BoxError>> From<E> for JobFailure {
    fn from(cause: E) -> Self {
        Self::Retry {
            after: None,
            cause: cause.into(),
        }
    }
}

/// 登録するジョブ
#[derive(Debug, Clone)]
pub struct NewJob {
    pub queue_name: &'static str,
    pub payload: Vec<u8>,
    /// 実行を始めるまでの遅延。既定は 0。
    pub delay: std::time::Duration,
    /// 実行する最大回数。既定は 10。0 なら登録がエラーになる。
    pub max_attempts: u32,
    /// ハートビートがないまま実行を続けてよい時間。既定は 60 秒。
    pub timeout: std::time::Duration,
    /// 同じキーのジョブが実行を待っていれば、登録しない
    pub unique_key: Option<String>,
}

impl NewJob {
    /// `job` を [`Job::serialize`] で変換し、ほかは既定値のジョブを作る
    pub fn new<J: Job>(job: &J) -> Result<Self, Error> {
        let mut payload = Vec::new();
        job.serialize(&mut payload).map_err(|e| {
            Error(Kind::Serialize {
                queue_name: J::QUEUE_NAME,
                cause: Box::new(e),
            })
        })?;
        Ok(Self {
            queue_name: J::QUEUE_NAME,
            payload,
            delay: std::time::Duration::ZERO,
            max_attempts: 10,
            timeout: std::time::Duration::from_secs(60),
            unique_key: None,
        })
    }

    fn check_supported(&self) -> Result<(), Error> {
        if self.max_attempts == 0 {
            return Err(Error(Kind::NoAttempts));
        }
        if self.delay > MAX_DURATION || self.timeout > MAX_DURATION {
            return Err(Error(Kind::DurationTooLong));
        }
        Ok(())
    }
}

/// ジョブを登録する
pub trait Enqueue: Send + Sync {
    /// 同じ [`NewJob::unique_key`] のジョブが実行を待っていれば、何もせずに `Ok` を返す
    fn enqueue(&self, job: crate::NewJob) -> crate::BoxFuture<'_, Result<(), crate::Error>>;
}

/// ジョブを DB に持つ保存先
///
/// [`RusqliteQueue`] と [`PgQueue`] が実装する。この crate の外では実装できない。
/// `Arc<dyn JobStore>` は、そのまま `Arc<dyn Enqueue>` としても渡せる。
#[expect(
    private_bounds,
    reason = "only this crate implements and calls the operations of `WorkerBackend`"
)]
pub trait JobStore: Enqueue + WorkerBackend + 'static {
    /// 失敗したジョブを、新しく失敗したものから `limit` 件まで返す
    fn failed_jobs(
        &self,
        limit: u32,
    ) -> crate::BoxFuture<'_, Result<Vec<crate::FailedJob>, crate::Error>>;

    /// 失敗したジョブを、もう一度実行を待つ状態に戻す。実行回数は 1 回目から数え直す。
    ///
    /// `id` のジョブが失敗として残っていなければ、何もせずに `false` を返す。
    /// 重複を防ぐキーは登録するときだけ調べるので、ここでは調べない。
    fn retry_failed(&self, id: i64) -> crate::BoxFuture<'_, Result<bool, crate::Error>>;

    /// 失敗してから `age` が過ぎたジョブを削除する
    fn delete_failed(
        &self,
        age: std::time::Duration,
    ) -> crate::BoxFuture<'_, Result<(), crate::Error>>;
}

/// 最大回数まで失敗したか、打ち切ったジョブ
#[derive(Debug, Clone)]
pub struct FailedJob {
    pub id: i64,
    pub queue_name: String,
    pub payload: Vec<u8>,
    /// 実行した回数
    pub attempts: u32,
    /// 最後の実行が失敗した原因。エラーの文に、`source()` でたどれる原因をつなげる。
    /// タイムアウトやプロセスの停止で終わったときは、それを原因として書く。
    pub cause: String,
    pub failed_at: std::time::SystemTime,
}

/// キューの操作が失敗したときのエラー
#[derive(Debug)]
pub struct Error(Kind);

#[derive(Debug)]
enum Kind {
    Database(BoxError),
    Migration(BoxError),
    Serialize {
        queue_name: &'static str,
        cause: BoxError,
    },
    Deserialize {
        queue_name: &'static str,
        cause: BoxError,
    },
    NoAttempts,
    DurationTooLong,
    RunEnded,
    RunTakenOver,
    Custom(BoxError),
}

impl Error {
    /// この crate の外で [`Job`]、[`Attempt`]、[`Enqueue`] を実装するときに使う。`cause` と同じ文を表示する。
    pub fn new(cause: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self(Kind::Custom(cause.into()))
    }

    fn database(cause: impl Into<BoxError>) -> Self {
        Self(Kind::Database(cause.into()))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Kind::Database(_) => write!(f, "database operation failed"),
            Kind::Migration(_) => write!(f, "cannot migrate the job queue tables"),
            Kind::Serialize { queue_name, .. } => {
                write!(f, "cannot serialize a job for the queue `{queue_name}`")
            }
            Kind::Deserialize { queue_name, .. } => {
                write!(f, "cannot deserialize a job from the queue `{queue_name}`")
            }
            Kind::NoAttempts => write!(f, "max_attempts must be at least 1"),
            Kind::DurationTooLong => write!(
                f,
                "delay and timeout must be at most {} days",
                MAX_DURATION.as_secs() / 86_400
            ),
            Kind::RunEnded => write!(f, "this run has already timed out or been stopped"),
            Kind::RunTakenOver => write!(f, "another run has taken over the job"),
            Kind::Custom(cause) => cause.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.0 {
            Kind::Database(cause)
            | Kind::Migration(cause)
            | Kind::Serialize { cause, .. }
            | Kind::Deserialize { cause, .. } => Some(&**cause),
            Kind::Custom(cause) => cause.source(),
            Kind::NoAttempts | Kind::DurationTooLong | Kind::RunEnded | Kind::RunTakenOver => None,
        }
    }
}

trait WorkerBackend {
    fn fail_lost_and_claim_next<'a>(
        &'a self,
        queue_names: &'a [&'static str],
    ) -> BoxFuture<'a, Result<Option<ClaimedJob>, Error>>;

    fn heartbeat(&self, run: Run) -> BoxFuture<'_, Result<Ownership, Error>>;

    fn finish(&self, run: Run, outcome: Outcome) -> BoxFuture<'_, Result<Ownership, Error>>;

    fn next_run_at<'a>(
        &'a self,
        queue_names: &'a [&'static str],
    ) -> BoxFuture<'a, Result<Option<std::time::SystemTime>, Error>>;
}

#[derive(Debug, Clone, Copy)]
struct Run {
    job_id: i64,
    claim_count: i64,
}

enum Ownership {
    Held,
    Lost,
}

impl Ownership {
    fn held_if(updated: bool) -> Self {
        if updated { Self::Held } else { Self::Lost }
    }
}

#[derive(Debug)]
struct ClaimedJob {
    run: Run,
    queue_name: String,
    payload: Vec<u8>,
    attempt: u32,
    max_attempts: u32,
    timeout: std::time::Duration,
}

#[derive(Debug, Clone)]
enum Outcome {
    Completed,
    Retry { after: std::time::Duration },
    Failed { cause: String },
}

const MIGRATION_TABLE: &str = "carabiner_job_queue_migrations";

const RECLAIM_DELAY_AFTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

const MAX_DURATION: std::time::Duration = std::time::Duration::from_secs(36_500 * 86_400);

const LOST_RUN_CAUSE: &str = "the last run ended without a result because \
     the process stopped or the job kept blocking after its timeout";

fn saturating_ceil_millis(duration: std::time::Duration) -> i64 {
    i64::try_from(duration.min(MAX_DURATION).as_nanos().div_ceil(1_000_000))
        .expect("MAX_DURATION fits in i64")
}
