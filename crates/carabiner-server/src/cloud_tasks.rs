//! 要求のないときに止まる環境で、Cloud Tasks に起こしてもらってジョブを実行する
//!
//! 起動は次のように続く。途切れても、次に変更の要求が届いたときに再開する。
//!
//! - 変更の要求に答える前に、登録されたジョブのための起動を予約する。
//! - ジョブを実行し終えたら、次のジョブの時刻の起動を予約する。

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::{BoxError, workers::Workers};

const PATH: &str = "/internal/run-jobs";
const TOKEN_HEADER: &str = "x-carabiner-jobs-token";

/// 一度の起動で、新しいジョブを始める時間の上限。実行中のジョブを待つ時間を足しても、
/// Cloud Run の要求の制限時間（既定は 5 分）に収まるようにする。
const RUN_TIME: Duration = Duration::from_secs(150);

/// 起動を予約し直すよりも、待って続けて実行するほうが早い時間
const SOON: Duration = Duration::from_secs(3);

/// 起動を予約できるまで試し続ける時間。相手のサーバーが応答を待つ時間より十分に短くする。
const WAKE_TIME: Duration = Duration::from_secs(3);

const API_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, clap::Args)]
pub struct CloudTasksConfig {
    /// ジョブの実行を起こす Cloud Tasks のキュー。`projects/<ID>/locations/<リージョン>/queues/<名前>`
    ///
    /// 指定すると、プロセスの中ではジョブを実行せず、`serve` の始めにデータベースを変更しない。
    #[arg(long, env = "CARABINER_CLOUD_TASKS_QUEUE", required = false)]
    pub cloud_tasks_queue: String,
    /// Cloud Tasks からの要求だと確かめるための、推測できない文字列
    #[arg(
        long,
        env = "CARABINER_JOBS_TOKEN",
        hide_env_values = true,
        value_parser = clap::builder::NonEmptyStringValueParser::new(),
        required = false
    )]
    pub jobs_token: String,
    #[arg(
        long,
        env = "CARABINER_CLOUD_TASKS_API",
        default_value = "https://cloudtasks.googleapis.com",
        hide = true
    )]
    pub cloud_tasks_api: String,
}

pub(crate) struct CloudTasks {
    config: CloudTasksConfig,
    origin: String,
    http: reqwest::Client,
    workers: Workers,
    stopping: tokio::sync::watch::Receiver<bool>,
    /// 一つのプロセスの中で、同じジョブを探し合わないようにする。ジョブが終わるのを待つ間は持たない。
    claiming: tokio::sync::Mutex<()>,
    /// 最後に予約した起動の時刻
    scheduled_at: std::sync::atomic::AtomicI64,
}

impl CloudTasks {
    pub(crate) fn new(
        config: CloudTasksConfig,
        origin: String,
        workers: Workers,
        stopping: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Arc<Self>, BoxError> {
        Ok(Arc::new(Self {
            config,
            origin,
            http: reqwest::Client::builder().timeout(API_TIMEOUT).build()?,
            workers,
            stopping,
            claiming: tokio::sync::Mutex::default(),
            scheduled_at: std::sync::atomic::AtomicI64::default(),
        }))
    }

    /// `router` の変更の要求がジョブを登録したら起こしてもらい、起こされたらジョブを実行するようにする
    pub(crate) fn attach(self: Arc<Self>, router: axum::Router) -> axum::Router {
        router
            .layer(axum::middleware::from_fn_with_state(
                self.clone(),
                wake_after_change,
            ))
            .route(PATH, axum::routing::post(run_jobs).with_state(self))
    }

    /// 次のジョブを実行できる時刻に、起こしてもらう
    async fn wake_for_next_job(&self) -> Result<(), BoxError> {
        let Some(after) = self.workers.next_run_in().await? else {
            return Ok(());
        };
        // この秒の起動は、もう済んでいるかもしれない
        let at = (jiff::Timestamp::now() + after).as_second() + 1;
        if self.scheduled_at.load(std::sync::atomic::Ordering::Relaxed) == at {
            return Ok(());
        }
        // Cloud Tasks は、順に並ぶ名前を続けて使うと遅くなる。トークンも混ぜて、変えたあとの起動を、変える前のものと区別する。
        let mut hasher = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&(at, &self.config.jobs_token), &mut hasher);
        let prefix = std::hash::Hasher::finish(&hasher);

        let queue = &self.config.cloud_tasks_queue;
        let metadata_host = std::env::var("GCE_METADATA_HOST");
        let metadata_host = metadata_host
            .as_deref()
            .unwrap_or("metadata.google.internal");
        let token: serde_json::Value = self
            .http
            .get(format!(
                "http://{metadata_host}/computeMetadata/v1/instance/service-accounts/default/token"
            ))
            .header("metadata-flavor", "Google")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let token = token["access_token"]
            .as_str()
            .ok_or("the metadata server returned no access token")?;
        let created = self
            .http
            .post(format!("{}/v2/{queue}/tasks", self.config.cloud_tasks_api))
            .bearer_auth(token)
            .json(&serde_json::json!({
                "task": {
                    // 同じ名前のタスクは作れないので、同じ時刻の起動は一度だけになる
                    "name": format!("{queue}/tasks/{prefix:016x}-{at}"),
                    "scheduleTime": jiff::Timestamp::from_second(at)?.to_string(),
                    "httpRequest": {
                        "httpMethod": "POST",
                        "url": format!("{}{PATH}", self.origin),
                        "headers": { TOKEN_HEADER: self.config.jobs_token },
                    },
                },
            }))
            .send()
            .await?;
        if created.status() != reqwest::StatusCode::CONFLICT {
            created.error_for_status()?;
        }
        self.scheduled_at
            .store(at, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// 期限の来たジョブをすべて実行し、次の起動を予約する
    async fn run_due_jobs(&self) -> Result<(), BoxError> {
        let deadline = tokio::time::Instant::now() + RUN_TIME;
        self.workers.schedule_clean_up().await?;
        let has_due_job = async || {
            let next = self.workers.next_run_in().await?;
            let is_soon = next.is_some_and(|after| after <= SOON);
            let may_start = !*self.stopping.borrow() && tokio::time::Instant::now() < deadline;
            Ok::<_, BoxError>(is_soon && may_start)
        };
        while has_due_job().await? {
            let claiming = self.claiming.lock().await;
            let until_idle = async {
                let _claiming = claiming;
                while has_due_job().await.unwrap_or(false) {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            };
            // 実行中のジョブが新しいジョブを登録することがあるので、終わったあとにもう一度調べる
            self.workers.run_until(until_idle).await;
        }
        self.wake_for_next_job().await
    }
}

async fn wake_after_change(
    State(cloud_tasks): State<Arc<CloudTasks>>,
    request: Request,
    next: axum::middleware::Next,
) -> Response {
    if matches!(*request.method(), Method::GET | Method::HEAD) {
        return next.run(request).await;
    }
    // 途中で接続が切れても、登録したジョブの起動を予約し終えるようにする
    let answer = tokio::spawn(async move {
        let response = next.run(request).await;
        // 答えたあとは、プロセスが止まることがあるので、予約してから答える
        let retried = async {
            while let Err(error) = cloud_tasks.wake_for_next_job().await {
                tracing::warn!(error, "cannot schedule a run of the jobs yet");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        if tokio::time::timeout(WAKE_TIME, retried).await.is_err() {
            tracing::error!("gave up scheduling a run of the jobs");
        }
        response
    });
    match answer.await {
        Ok(response) => response,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn run_jobs(State(cloud_tasks): State<Arc<CloudTasks>>, request: Request) -> Response {
    let token = request.headers().get(TOKEN_HEADER);
    if token.is_none_or(|token| token != cloud_tasks.config.jobs_token.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match cloud_tasks.run_due_jobs().await {
        Ok(()) => StatusCode::OK.into_response(),
        // Cloud Tasks は、成功でない答えを受け取ると、間を置いてもう一度起こす
        Err(error) => {
            tracing::error!(error, "cannot run the jobs");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
