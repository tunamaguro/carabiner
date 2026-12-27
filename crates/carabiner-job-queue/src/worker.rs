use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Semaphore, oneshot, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{
    BoxFuture, ClaimedJob, Error, Job, JobFailure, JobStore, Kind, Outcome, Ownership, Run,
};

const POLL_INTERVAL: Duration = Duration::from_millis(500);

const FIRST_RETRY_INTERVAL: Duration = Duration::from_secs(5);
const RETRY_INTERVAL_FACTOR: u32 = 3;
const MAX_RETRY_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

type Handler = Arc<
    dyn for<'a> Fn(Vec<u8>, &'a dyn crate::Attempt) -> BoxFuture<'a, Result<(), JobFailure>>
        + Send
        + Sync,
>;

struct JobType {
    handler: Handler,
    slots: Arc<Semaphore>,
}

/// 保存先からジョブを取り出して実行し、結果を記録する
///
/// 取り出すのは、[`register`](Self::register) で加えた型のジョブだけである。
/// ジョブは 1 件ごとに専用のスレッドで実行するので、同期処理がほかのジョブを止めることはない。
/// タイムアウトや中断のあとも続いている同期処理は、終わるまで同時に実行している 1 件と数える。
pub struct Worker<C> {
    store: Arc<dyn JobStore>,
    context: C,
    job_types: HashMap<&'static str, JobType>,
}

impl<C: Clone + Send + Sync + 'static> Worker<C> {
    /// `context` は、実行するすべてのジョブに [`Job::Context`] として渡す。
    pub fn new(store: Arc<dyn JobStore>, context: C) -> Self {
        Self {
            store,
            context,
            job_types: HashMap::new(),
        }
    }

    /// 実行するジョブの型に `J` を加える
    ///
    /// `max_concurrency` は、同時に実行する `J` 型のジョブの上限である。
    /// この `Worker` で [`run`](Self::run) などを同時に呼んだときは、その合計の上限になる。
    ///
    /// # Panics
    ///
    /// 同じ [`Job::QUEUE_NAME`] の型をすでに加えているとき。
    pub fn register<J: Job<Context = C>>(
        mut self,
        max_concurrency: std::num::NonZeroUsize,
    ) -> Self {
        let context = self.context.clone();
        let handler: Handler = Arc::new(move |payload, attempt| {
            let context = context.clone();
            Box::pin(async move {
                let job = J::deserialize(&payload).map_err(|e| JobFailure::Abort {
                    cause: Box::new(Error(Kind::Deserialize {
                        queue_name: J::QUEUE_NAME,
                        cause: Box::new(e),
                    })),
                })?;
                job.call(context, attempt).await
            })
        });
        let slots = max_concurrency.get().min(Semaphore::MAX_PERMITS);
        let job_type = JobType {
            handler,
            slots: Arc::new(Semaphore::new(slots)),
        };
        let previous = self.job_types.insert(J::QUEUE_NAME, job_type);
        assert!(
            previous.is_none(),
            "a job type for the queue `{}` is already registered",
            J::QUEUE_NAME
        );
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
        let mut signal = std::pin::pin!(signal);
        let mut running = tokio::task::JoinSet::new();
        let mut may_have_more = true;
        loop {
            tokio::select! {
                biased;
                () = &mut signal => break,
                () = std::future::ready(()), if may_have_more => {}
                Some(_) = running.join_next() => {}
                () = tokio::time::sleep(POLL_INTERVAL) => {}
            }
            while running.try_join_next().is_some() {}

            let mut free_slots: HashMap<_, _> = self
                .job_types
                .iter()
                .filter_map(|(&queue_name, job_type)| {
                    let slot = Arc::clone(&job_type.slots).try_acquire_owned().ok()?;
                    Some((queue_name, slot))
                })
                .collect();
            may_have_more = false;
            if free_slots.is_empty() {
                continue;
            }
            let queue_names: Vec<_> = free_slots.keys().copied().collect();
            match self.store.fail_lost_and_claim_next(&queue_names).await {
                Ok(Some(job)) => {
                    let queue_name = job.queue_name.as_str();
                    let handler = Arc::clone(&self.job_types[queue_name].handler);
                    let slot = free_slots
                        .remove(queue_name)
                        .expect("only the types with a free slot are claimed");
                    running.spawn(execute(Arc::clone(&self.store), handler, job, slot));
                    may_have_more = true;
                }
                Ok(None) => {}
                Err(e) => tracing::error!(error = %error_chain(&e), "cannot claim a job"),
            }
        }
        while running.join_next().await.is_some() {}
    }
}

async fn execute(
    store: Arc<dyn JobStore>,
    handler: Handler,
    job: ClaimedJob,
    slot: tokio::sync::OwnedSemaphorePermit,
) {
    let ClaimedJob {
        run,
        queue_name,
        payload,
        attempt: number,
        max_attempts,
        timeout,
    } = job;
    let span = tracing::info_span!("job", id = run.job_id, queue = %queue_name, attempt = number);

    let cancelled = CancellationToken::new();
    let _cancel_if_dropped = cancelled.clone().drop_guard();
    let (extended_deadline, deadline) = watch::channel(Instant::now() + timeout);
    let attempt = StoredAttempt {
        store: Arc::clone(&store),
        run,
        number,
        timeout,
        extended_deadline,
        cancelled: cancelled.clone(),
    };
    let (returned, mut on_return) = oneshot::channel();
    let runtime = tokio::runtime::Handle::current();
    let thread_span = span.clone();
    // `tokio::spawn` では、ワーカースレッドが 1 本の環境で、同期処理がほかのタスクをすべて止める。
    // `spawn_blocking` では、Runtime を終了するときに、同期処理が終わるまで待たされる。
    let thread = std::thread::Builder::new()
        .name("carabiner-job".to_owned())
        .spawn(move || {
            let _span = thread_span.entered();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                runtime.block_on(async {
                    tokio::select! {
                        biased;
                        result = handler(payload, &attempt) => Some(result),
                        () = attempt.cancelled.cancelled() => None,
                    }
                })
            }))
            .unwrap_or_else(|panic| {
                let message = panic
                    .downcast_ref::<&'static str>()
                    .copied()
                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("non-string panic payload");
                Some(Err(format!("the job panicked: {message}").into()))
            });
            drop(slot);
            let _ = returned.send(result);
        });
    if let Err(e) = thread {
        tracing::error!(parent: &span, error = %e, "cannot spawn a thread for the job");
    }

    let returned_in_time = loop {
        let current_deadline = *deadline.borrow();
        tokio::select! {
            biased;
            result = &mut on_return => break Some(result),
            () = tokio::time::sleep_until(current_deadline) => {
                let extended_while_sleeping = *deadline.borrow() > current_deadline;
                if !extended_while_sleeping {
                    break None;
                }
            }
        }
    };
    cancelled.cancel();
    let reclaimable_at = *deadline.borrow() + crate::RECLAIM_DELAY_AFTER_TIMEOUT;

    let result = match returned_in_time {
        Some(Ok(Some(result))) => result,
        Some(_) => Err("cannot run the job on a thread".into()),
        None => {
            let _thread_ended = on_return.await;
            Err(format!("the job timed out after {timeout:?} without a heartbeat").into())
        }
    };

    let outcome = match result {
        Ok(()) => Outcome::Completed,
        Err(JobFailure::Retry { after, cause }) if number < max_attempts => {
            let after = after.unwrap_or_else(|| {
                FIRST_RETRY_INTERVAL
                    .saturating_mul(RETRY_INTERVAL_FACTOR.saturating_pow(number - 1))
                    .min(MAX_RETRY_INTERVAL)
            });
            let cause = error_chain(&*cause);
            tracing::warn!(parent: &span, cause, ?after, "job failed and will be retried");
            Outcome::Retry { after }
        }
        Err(JobFailure::Retry { cause, .. } | JobFailure::Abort { cause }) => {
            let cause = error_chain(&*cause);
            tracing::error!(parent: &span, cause, "job failed");
            Outcome::Failed { cause }
        }
    };

    let give_up_at = reclaimable_at.max(Instant::now() + crate::RECLAIM_DELAY_AFTER_TIMEOUT);
    let recorded = tokio::time::timeout_at(give_up_at, async {
        loop {
            match store.finish(run, outcome.clone()).await {
                Ok(ownership) => break ownership,
                Err(e) => {
                    let error = error_chain(&e);
                    tracing::error!(parent: &span, error, "cannot record the result");
                }
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await;
    match recorded {
        Ok(Ownership::Held) => {}
        Ok(Ownership::Lost) => {
            tracing::warn!(parent: &span, "discarded the result because another run has taken over the job");
        }
        Err(_) => tracing::error!(parent: &span, "gave up recording the result"),
    }
}

struct StoredAttempt {
    store: Arc<dyn JobStore>,
    run: Run,
    number: u32,
    timeout: Duration,
    extended_deadline: watch::Sender<Instant>,
    cancelled: CancellationToken,
}

impl crate::Attempt for StoredAttempt {
    fn number(&self) -> u32 {
        self.number
    }

    fn heartbeat(&self) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            let deadline = Instant::now() + self.timeout;
            if self.cancelled.is_cancelled() {
                return Err(Error(Kind::RunEnded));
            }
            match self.store.heartbeat(self.run).await? {
                Ownership::Held => {
                    self.extended_deadline.send_replace(deadline);
                    Ok(())
                }
                Ownership::Lost => Err(Error(Kind::RunTakenOver)),
            }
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
