use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::{BoxFuture, ClaimedJob, Error, Job, JobFailure, JobStore, Kind, Outcome, Payload, Run};

const POLL_INTERVAL: Duration = Duration::from_millis(500);

const FIRST_RETRY_INTERVAL: Duration = Duration::from_secs(5);
const RETRY_INTERVAL_FACTOR: u32 = 3;
const MAX_RETRY_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// 保存先からジョブを取り出して実行し、結果を記録する
///
/// 取り出すのは、[`register`](Self::register) で加えた型のジョブだけである。
/// 型ごとに、上限から実行中の数を引いた数のジョブを、一度に取り出す。
pub struct Worker<C> {
    store: Arc<dyn JobStore>,
    context: C,
    job_types: Vec<JobType>,
}

#[derive(Clone)]
struct JobType {
    queue_name: &'static str,
    handler: Handler,
    slots: Arc<Semaphore>,
}

type Handler = Arc<
    dyn for<'a> Fn(Vec<u8>, &'a dyn crate::Attempt) -> BoxFuture<'a, Result<(), JobFailure>>
        + Send
        + Sync,
>;

impl<C: Clone + Send + Sync + 'static> Worker<C> {
    /// `context` は、実行するすべてのジョブに [`Job::Context`] として渡す。
    pub fn new(store: Arc<dyn JobStore>, context: C) -> Self {
        Self {
            store,
            context,
            job_types: Vec::new(),
        }
    }

    /// 実行するジョブの型に `P::Job` を加え、保存されたバイト列を `P` で変換する
    ///
    /// `max_concurrency` は、同時に実行するこの型のジョブの上限である。
    /// この `Worker` で [`run`](Self::run) などを同時に呼んだときは、その合計の上限になる。
    ///
    /// # Panics
    ///
    /// 同じ [`Job::QUEUE_NAME`] の型をすでに加えているとき。
    pub fn register<P: Payload<Job: Job<Context = C>>>(
        mut self,
        max_concurrency: std::num::NonZeroUsize,
    ) -> Self {
        let queue_name = P::Job::QUEUE_NAME;
        assert!(
            self.job_types.iter().all(|t| t.queue_name != queue_name),
            "a job type for the queue `{queue_name}` is already registered"
        );
        let context = self.context.clone();
        self.job_types.push(JobType {
            queue_name,
            handler: Arc::new(move |payload, attempt| {
                let context = context.clone();
                Box::pin(async move {
                    let job = P::deserialize(&payload).map_err(|e| JobFailure::Abort {
                        cause: Box::new(Error(Kind::Deserialize {
                            queue_name,
                            cause: Box::new(e),
                        })),
                    })?;
                    job.call(context, attempt).await
                })
            }),
            slots: Arc::new(Semaphore::new(
                max_concurrency.get().min(Semaphore::MAX_PERMITS),
            )),
        });
        self
    }

    /// ジョブを実行し続ける
    ///
    /// 保存先の一時的なエラーはログに出し、間を置いてやり直す。
    ///
    /// この Future を途中で drop すると、実行中のジョブを中断し、結果は記録しない。
    /// 中断したジョブは、プロセスが落ちたときと同じように実行し直す。
    pub async fn run(&self) {
        self.run_with_graceful_shutdown(std::future::pending())
            .await
    }

    /// `signal` が完了するまで、[`run`](Self::run) と同じようにジョブを実行し続ける
    ///
    /// `signal` が完了したら新しいジョブを始めるのをやめ、実行中のジョブが終わるのを待って戻る。
    /// 待つ時間に上限はない。
    pub async fn run_with_graceful_shutdown(&self, signal: impl Future<Output = ()> + Send) {
        let stopping = CancellationToken::new();
        let job_types: Vec<_> = self
            .job_types
            .iter()
            .map(|job_type| {
                let run = job_type
                    .clone()
                    .run(Arc::clone(&self.store), stopping.clone());
                tokio_util::task::AbortOnDropHandle::new(tokio::spawn(run))
            })
            .collect();
        signal.await;
        stopping.cancel();
        futures_util::future::join_all(job_types).await;
    }
}

impl JobType {
    async fn run(self, store: Arc<dyn JobStore>, stopping: CancellationToken) {
        let executions = tokio_util::task::TaskTracker::new();
        let run_dropped = CancellationToken::new();
        let _guard = run_dropped.clone().drop_guard();

        let mut may_have_more = true;
        loop {
            if !may_have_more {
                let next_poll = tokio::time::sleep(POLL_INTERVAL);
                stopping.run_until_cancelled(next_poll).await;
            }
            let first_slot = Arc::clone(&self.slots).acquire_owned();
            let Some(first_slot) = stopping.run_until_cancelled(first_slot).await else {
                break;
            };
            let mut free_slots = first_slot.expect("the semaphore is never closed");
            let others = self
                .slots
                .available_permits()
                .try_into()
                .unwrap_or(u32::MAX);
            if let Ok(others) = Arc::clone(&self.slots).try_acquire_many_owned(others) {
                free_slots.merge(others);
            }

            let max_jobs = free_slots.num_permits();
            let claimed_at = Instant::now();
            let jobs = store
                .claim(self.queue_name, max_jobs)
                .await
                .unwrap_or_else(|e| {
                    let error = error_chain(&e);
                    tracing::error!(queue = self.queue_name, error, "cannot claim jobs");
                    Vec::new()
                });
            may_have_more = jobs.len() == max_jobs;
            for job in jobs {
                let slot = free_slots
                    .split(1)
                    .expect("the store returns at most `max_jobs` jobs");
                let span = tracing::info_span!(
                    "job",
                    id = job.run.job_id,
                    queue = self.queue_name,
                    attempt = job.run.attempt
                );
                let execution = execute(
                    Arc::clone(&store),
                    Arc::clone(&self.handler),
                    job,
                    claimed_at,
                    slot,
                );
                executions.spawn(
                    run_dropped
                        .clone()
                        .run_until_cancelled_owned(execution.instrument(span)),
                );
            }
        }
        executions.close();
        executions.wait().await;
    }
}

async fn execute(
    store: Arc<dyn JobStore>,
    handler: Handler,
    job: ClaimedJob,
    claimed_at: Instant,
    slot: OwnedSemaphorePermit,
) {
    let attempt = StoredAttempt {
        store,
        run: job.run,
        timeout: job.timeout,
        deadline: std::sync::Mutex::new(claimed_at + job.timeout),
    };
    let call = std::panic::AssertUnwindSafe(handler(job.payload, &attempt)).catch_unwind();
    let timed_out = async {
        while Instant::now() < attempt.deadline() {
            tokio::time::sleep_until(attempt.deadline()).await;
        }
    };
    let starts_in_time = Instant::now() < attempt.deadline();
    let result = tokio::select! {
        biased;
        result = call, if starts_in_time => result.unwrap_or_else(|panic| {
            let message = panic
                .downcast_ref::<&'static str>()
                .copied()
                .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("non-string panic payload");
            Err(format!("the job panicked: {message}").into())
        }),
        () = timed_out => {
            Err(format!("the job timed out after {:?} without a heartbeat", job.timeout).into())
        }
    };
    drop(slot);

    let outcome = match result {
        Ok(()) => Outcome::Completed,
        Err(JobFailure::Retry { after, cause }) if job.run.attempt < job.max_attempts => {
            let after = after.unwrap_or_else(|| {
                FIRST_RETRY_INTERVAL
                    .saturating_mul(RETRY_INTERVAL_FACTOR.saturating_pow(job.run.attempt - 1))
                    .min(MAX_RETRY_INTERVAL)
            });
            let cause = error_chain(&*cause);
            tracing::warn!(cause, ?after, "job failed and will be retried");
            Outcome::Retry { after }
        }
        Err(JobFailure::Retry { cause, .. } | JobFailure::Abort { cause }) => {
            let cause = error_chain(&*cause);
            tracing::error!(cause, "job failed");
            Outcome::Failed { cause }
        }
    };

    let give_up_at = attempt.deadline().max(Instant::now()) + crate::RECLAIM_DELAY_AFTER_TIMEOUT;
    let recorded = tokio::time::timeout_at(give_up_at, async {
        loop {
            match attempt.store.finish(attempt.run, outcome.clone()).await {
                Ok(()) => return,
                Err(e @ Error(Kind::RunTakenOver)) => {
                    tracing::warn!(error = %e, "discarded the result");
                    return;
                }
                Err(e) => tracing::error!(error = error_chain(&e), "cannot record the result"),
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    });
    if recorded.await.is_err() {
        tracing::error!("gave up recording the result");
    }
}

struct StoredAttempt {
    store: Arc<dyn JobStore>,
    run: Run,
    timeout: Duration,
    deadline: std::sync::Mutex<Instant>,
}

impl StoredAttempt {
    fn deadline(&self) -> Instant {
        *self.deadline.lock().expect("no code panics with the lock")
    }
}

impl crate::Attempt for StoredAttempt {
    fn number(&self) -> u32 {
        self.run.attempt
    }

    fn heartbeat(&self) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            let deadline = Instant::now() + self.timeout;
            self.store.heartbeat(self.run).await?;
            *self.deadline.lock().expect("no code panics with the lock") = deadline;
            Ok(())
        })
    }
}

fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut chain = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        chain.push_str(": ");
        chain.push_str(&error.to_string());
        source = error.source();
    }
    chain
}
