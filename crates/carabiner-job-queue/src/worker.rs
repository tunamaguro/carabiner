use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{oneshot, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{
    BoxFuture, ClaimedJob, Error, Job, JobFailure, JobStore, Kind, Outcome, Ownership, Run,
};

const POLL_INTERVAL: Duration = Duration::from_millis(500);

const RECORD_TIME_AFTER_GRACE: Duration = Duration::from_secs(1);

const FIRST_RETRY_INTERVAL: Duration = Duration::from_secs(5);
const RETRY_INTERVAL_FACTOR: u32 = 3;
const MAX_RETRY_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

type Handler = Arc<
    dyn for<'a> Fn(Vec<u8>, &'a dyn crate::Attempt) -> BoxFuture<'a, Result<(), JobFailure>>
        + Send
        + Sync,
>;

/// 保存先からジョブを取り出して実行し、結果を記録する
///
/// 取り出すのは、[`add`](Self::add) で加えた型のジョブだけである。
/// ジョブは 1 件ごとに専用のスレッドで実行するので、同期処理がほかのジョブを止めることはない。
/// タイムアウトや中断のあとも続いている同期処理は、終わるまで同時に実行している 1 件と数える。
pub struct Worker<C> {
    store: Arc<dyn JobStore>,
    context: C,
    handlers: std::collections::HashMap<&'static str, Handler>,
    queue_names: Vec<&'static str>,
    slots: Arc<tokio::sync::Semaphore>,
}

impl<C: Clone + Send + Sync + 'static> Worker<C> {
    /// `context` は、実行するすべてのジョブに [`Job::Context`] として渡す。
    /// `max_concurrency` は、この `Worker` で同時に呼んだ `run` と `run_pending` の合計の上限になる。
    pub fn new(
        store: Arc<dyn JobStore>,
        context: C,
        max_concurrency: std::num::NonZeroUsize,
    ) -> Self {
        let slots = max_concurrency
            .get()
            .min(tokio::sync::Semaphore::MAX_PERMITS);
        Self {
            store,
            context,
            handlers: Default::default(),
            queue_names: Vec::new(),
            slots: Arc::new(tokio::sync::Semaphore::new(slots)),
        }
    }

    /// `J` 型のジョブも実行するようにする
    ///
    /// # Panics
    ///
    /// 同じ [`Job::QUEUE_NAME`] の型をすでに加えているとき。
    pub fn add<J: Job<Context = C>>(mut self) -> Self {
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
        let previous = self.handlers.insert(J::QUEUE_NAME, handler);
        assert!(
            previous.is_none(),
            "a job type for the queue `{}` is already added",
            J::QUEUE_NAME
        );
        self.queue_names.push(J::QUEUE_NAME);
        self
    }

    /// `stop` が完了するまで、ジョブを実行し続ける
    ///
    /// `stop` が完了したら新しいジョブを取り出すのをやめ、実行中のジョブを `grace` まで待って戻る。
    /// 待っても終わらないジョブは中断する。中断した実行も 1 回と数え、次の機会に実行し直す。
    /// 中断を記録するために、戻るまでに `grace` のあと最長で 1 秒かかる。
    /// 保存先の一時的なエラーはログに出し、間を置いてやり直す。
    ///
    /// この Future を途中で drop すると、実行中のジョブを中断し、結果は記録しない。
    /// 中断したジョブは、プロセスが落ちたときと同じように実行し直す。
    pub async fn run(&self, stop: impl Future<Output = ()> + Send, grace: Duration) {
        let result = self.process(false, stop, grace).await;
        debug_assert!(result.is_ok(), "`run` retries every error");
    }

    /// 実行できるジョブがなくなるか、`stop` が完了したら戻る
    ///
    /// 処理している間に登録されたジョブや、予定の時刻になったジョブも実行する。
    /// `stop` が完了したあとの動作は [`run`](Self::run) と同じ。
    ///
    /// # Errors
    ///
    /// 保存先からジョブを取り出せないとき。実行中のジョブが終わるのを待ってから返す。
    pub async fn run_pending(
        &self,
        stop: impl Future<Output = ()> + Send,
        grace: Duration,
    ) -> Result<(), Error> {
        self.process(true, stop, grace).await
    }

    /// 次に [`run_pending`](Self::run_pending) を呼ぶべき時刻。残っているジョブがなければ `None`。
    ///
    /// すぐに実行できるジョブがあれば、過去の時刻を返す。
    /// 実行中のジョブについては、プロセスが落ちた場合に実行し直せる時刻を使う。
    /// [`add`](Self::add) で加えていない型のジョブは数えない。
    pub async fn next_run_at(&self) -> Result<Option<std::time::SystemTime>, Error> {
        self.store.next_run_at(&self.queue_names).await
    }

    async fn process(
        &self,
        until_empty_or_error: bool,
        stop: impl Future<Output = ()> + Send,
        grace: Duration,
    ) -> Result<(), Error> {
        let stopped = CancellationToken::new();
        let cancel_on_stop = async {
            stop.await;
            stopped.cancel();
            std::future::pending::<()>().await
        };

        let work = async {
            let mut return_deadline = std::pin::pin!(async {
                stopped.cancelled().await;
                tokio::time::sleep(grace.saturating_add(RECORD_TIME_AFTER_GRACE)).await;
            });
            let mut running = tokio::task::JoinSet::new();

            let result = loop {
                while running.try_join_next().is_some() {}

                let slot = tokio::select! {
                    biased;
                    () = stopped.cancelled() => break Ok(()),
                    slot = Arc::clone(&self.slots).acquire_owned() => {
                        slot.expect("the semaphore is never closed")
                    }
                };
                let claimed = tokio::select! {
                    claimed = self.store.fail_lost_and_claim_next(&self.queue_names) => claimed,
                    () = &mut return_deadline => {
                        tracing::warn!(
                            "the job store did not respond before the worker stopped; \
                             a job it was claiming runs only after its timeout"
                        );
                        running.abort_all();
                        return Ok(());
                    }
                };
                match claimed {
                    Ok(Some(job)) => {
                        let handler = Arc::clone(&self.handlers[job.queue_name.as_str()]);
                        let store = Arc::clone(&self.store);
                        running.spawn(execute(store, handler, job, slot, stopped.clone(), grace));
                        continue;
                    }
                    Ok(None) if until_empty_or_error && running.is_empty() => break Ok(()),
                    Ok(None) => {}
                    Err(e) if until_empty_or_error => break Err(e),
                    Err(e) => tracing::error!(error = %error_chain(&e), "cannot claim a job"),
                }
                drop(slot);

                tokio::select! {
                    biased;
                    () = stopped.cancelled() => break Ok(()),
                    Some(_) = running.join_next(), if until_empty_or_error => {}
                    _ = tokio::time::sleep(POLL_INTERVAL) => {}
                }
            };

            tokio::select! {
                _ = async { while running.join_next().await.is_some() {} } => {}
                () = return_deadline => {
                    tracing::warn!(
                        jobs = running.len(),
                        "returned without recording the results of running jobs"
                    );
                    running.abort_all();
                }
            }
            result
        };

        tokio::select! {
            result = work => result,
            () = cancel_on_stop => unreachable!("`cancel_on_stop` never completes"),
        }
    }
}

async fn execute(
    store: Arc<dyn JobStore>,
    handler: Handler,
    job: ClaimedJob,
    slot: tokio::sync::OwnedSemaphorePermit,
    stopped: CancellationToken,
    grace: Duration,
) {
    enum End {
        Returned(Result<Option<Result<(), JobFailure>>, oneshot::error::RecvError>),
        TimedOut,
        Interrupted,
    }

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
            let _slot_until_thread_ends = slot;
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
            let _ = returned.send(result);
        });
    if let Err(e) = thread {
        tracing::error!(parent: &span, error = %e, "cannot spawn a thread for the job");
    }

    let end = {
        let mut interrupted = std::pin::pin!(async {
            stopped.cancelled().await;
            tokio::time::sleep(grace).await;
        });
        loop {
            let current_deadline = *deadline.borrow();
            tokio::select! {
                biased;
                result = &mut on_return => break End::Returned(result),
                () = tokio::time::sleep_until(current_deadline) => {
                    let extended_while_sleeping = *deadline.borrow() > current_deadline;
                    if !extended_while_sleeping {
                        break End::TimedOut;
                    }
                }
                () = &mut interrupted => break End::Interrupted,
            }
        }
    };
    cancelled.cancel();
    let reclaimable_at = *deadline.borrow() + crate::RECLAIM_DELAY_AFTER_TIMEOUT;

    let result = match end {
        End::Returned(Ok(Some(result))) => result,
        End::Returned(_) => Err("cannot run the job on a thread".into()),
        End::TimedOut => {
            let _thread_ended = on_return.await;
            Err(format!("the job timed out after {timeout:?} without a heartbeat").into())
        }
        End::Interrupted => match on_return.await {
            Ok(Some(result)) => result,
            _ => Err(JobFailure::Retry {
                after: Some(Duration::ZERO),
                cause: "the job was interrupted because the worker stopped".into(),
            }),
        },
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
