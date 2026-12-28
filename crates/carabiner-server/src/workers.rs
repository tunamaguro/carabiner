//! ジョブを実行するワーカーをまとめて動かす

use std::sync::Arc;
use std::time::Duration;

use carabiner_job_queue::{Error, Job, JobStore, Json, NewJob, Worker};

const CLEAN_UP_INTERVAL: Duration = Duration::from_secs(60 * 60);
const FAILED_JOB_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);

pub struct Workers {
    events: Worker<Arc<dyn carabiner_domain::port::Federation>>,
    deliveries: Worker<carabiner_activitypub::Server>,
    mails: Option<Worker<Arc<dyn carabiner_domain::port::Mailer>>>,
    clean_ups: Worker<CleanUpContext>,
    jobs: Arc<dyn JobStore>,
}

impl Workers {
    pub fn new(
        events: Worker<Arc<dyn carabiner_domain::port::Federation>>,
        deliveries: Worker<carabiner_activitypub::Server>,
        mails: Option<Worker<Arc<dyn carabiner_domain::port::Mailer>>>,
        instance: carabiner_domain::Instance,
        federation: Arc<carabiner_activitypub::Server>,
        jobs: Arc<dyn JobStore>,
    ) -> Self {
        let context = CleanUpContext {
            instance,
            federation,
            jobs: jobs.clone(),
        };
        Self {
            events,
            deliveries,
            mails,
            clean_ups: Worker::new(jobs.clone(), context)
                .register::<Json<CleanUp>>(std::num::NonZeroUsize::MIN),
            jobs,
        }
    }

    /// `signal` が完了するまでジョブを実行し、実行中のジョブが終わってから戻る
    pub async fn run_until(&self, signal: impl Future<Output = ()>) {
        let stopping = tokio_util::sync::CancellationToken::new();
        tokio::join!(
            self.events.run_with_graceful_shutdown(stopping.cancelled()),
            self.deliveries
                .run_with_graceful_shutdown(stopping.cancelled()),
            self.clean_ups
                .run_with_graceful_shutdown(stopping.cancelled()),
            async {
                if let Some(mails) = &self.mails {
                    mails.run_with_graceful_shutdown(stopping.cancelled()).await;
                }
            },
            async {
                signal.await;
                stopping.cancel();
            },
        );
    }

    pub async fn next_run_in(&self) -> Result<Option<Duration>, Error> {
        let next = [
            self.events.next_run_in().await?,
            self.deliveries.next_run_in().await?,
            self.clean_ups.next_run_in().await?,
            match &self.mails {
                Some(mails) => mails.next_run_in().await?,
                None => None,
            },
        ];
        Ok(next.into_iter().flatten().min())
    }

    /// 掃除が予定されていなければ、すぐに始める
    pub async fn schedule_clean_up(&self) -> Result<(), Error> {
        schedule_clean_up(&*self.jobs, Duration::ZERO).await
    }
}

/// いらなくなったものを消す。終わりなく、間を置いて繰り返す。
#[derive(serde::Serialize, serde::Deserialize)]
struct CleanUp;

#[derive(Clone)]
struct CleanUpContext {
    instance: carabiner_domain::Instance,
    federation: Arc<carabiner_activitypub::Server>,
    jobs: Arc<dyn JobStore>,
}

impl Job for CleanUp {
    const QUEUE_NAME: &'static str = "clean_up";
    type Context = CleanUpContext;

    async fn call(
        self,
        context: CleanUpContext,
        _: &dyn carabiner_job_queue::Attempt,
    ) -> Result<(), carabiner_job_queue::JobFailure> {
        // 掃除に失敗しても次回が来るように、次回の分を先に登録する
        schedule_clean_up(&*context.jobs, CLEAN_UP_INTERVAL).await?;
        context.instance.clean_up().await?;
        context.federation.clean_up().await?;
        context.jobs.delete_failed(FAILED_JOB_LIFETIME).await?;
        Ok(())
    }
}

async fn schedule_clean_up(jobs: &dyn JobStore, delay: Duration) -> Result<(), Error> {
    let job = NewJob {
        delay,
        unique_key: Some(CleanUp::QUEUE_NAME.to_owned()),
        ..NewJob::new(Json(CleanUp))?
    };
    jobs.enqueue(job).await
}
