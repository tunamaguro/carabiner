//! いらなくなったものを、定期的に消す

use std::sync::Arc;
use std::time::Duration;

use carabiner_job_queue::{Attempt, Error, Job, JobFailure, JobStore, Json, NewJob, Worker};

const INTERVAL: Duration = Duration::from_secs(60 * 60);
const FAILED_JOB_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(serde::Serialize, serde::Deserialize)]
struct CleanUp;

#[derive(Clone)]
pub struct Context {
    instance: carabiner_domain::Instance,
    federation: Arc<carabiner_activitypub::Server>,
    jobs: Arc<dyn JobStore>,
}

impl Job for CleanUp {
    const QUEUE_NAME: &'static str = "clean_up";
    type Context = Context;

    async fn call(self, context: Context, _: &dyn Attempt) -> Result<(), JobFailure> {
        // 掃除に失敗しても次回が来るように、次回の分を先に登録する
        schedule(&*context.jobs, INTERVAL).await?;
        context.instance.clean_up().await?;
        context.federation.clean_up().await?;
        context.jobs.delete_failed(FAILED_JOB_LIFETIME).await?;
        Ok(())
    }
}

/// 掃除を実行する `Worker` を作り、最初の掃除を登録する
pub async fn worker(
    instance: carabiner_domain::Instance,
    federation: Arc<carabiner_activitypub::Server>,
    jobs: Arc<dyn JobStore>,
) -> Result<Worker<Context>, Error> {
    schedule(&*jobs, Duration::ZERO).await?;
    let context = Context {
        instance,
        federation,
        jobs: jobs.clone(),
    };
    Ok(Worker::new(jobs, context).register::<Json<CleanUp>>(std::num::NonZeroUsize::MIN))
}

async fn schedule(jobs: &dyn JobStore, delay: Duration) -> Result<(), Error> {
    let job = NewJob {
        delay,
        unique_key: Some(CleanUp::QUEUE_NAME.to_owned()),
        ..NewJob::new(Json(CleanUp))?
    };
    jobs.enqueue(job).await
}
