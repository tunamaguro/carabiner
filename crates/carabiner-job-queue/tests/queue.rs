use std::future::pending;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use carabiner_job_queue::{
    Attempt, Error, Job, JobFailure, JobStore, NewJob, PgQueue, RusqliteQueue, Worker,
};
use carabiner_test_db::PostgresDatabase;
use test_context::test_context;

const MAX_RECLAIM_DELAY_AFTER_TIMEOUT: Duration = Duration::from_secs(10);

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

type Script = Arc<
    dyn for<'a> Fn(String, &'a dyn Attempt) -> BoxFuture<'a, Result<(), JobFailure>> + Send + Sync,
>;

struct Task(&'static str);

struct OtherTask;

impl Job for Task {
    const QUEUE_NAME: &'static str = "task";
    type Context = Script;

    fn serialize(&self, buf: &mut Vec<u8>) -> Result<(), Error> {
        buf.extend_from_slice(self.0.as_bytes());
        Ok(())
    }

    fn deserialize(payload: &[u8]) -> Result<Self, Error> {
        std::str::from_utf8(payload)
            .map(|name| Self(name.to_owned().leak()))
            .map_err(Error::new)
    }

    async fn call(self, script: Script, attempt: &dyn Attempt) -> Result<(), JobFailure> {
        script(self.0.to_owned(), attempt).await
    }
}

impl Job for OtherTask {
    const QUEUE_NAME: &'static str = "other";
    type Context = ();

    fn serialize(&self, _: &mut Vec<u8>) -> Result<(), Error> {
        Ok(())
    }

    fn deserialize(_: &[u8]) -> Result<Self, Error> {
        Ok(Self)
    }

    async fn call(self, (): (), _: &dyn Attempt) -> Result<(), JobFailure> {
        Ok(())
    }
}

fn task(name: &'static str) -> NewJob {
    NewJob::new(&Task(name)).expect("cannot serialize the task")
}

fn worker<F>(store: &Arc<dyn JobStore>, max_concurrency: usize, script: F) -> Worker<Script>
where
    F: for<'a> Fn(String, &'a dyn Attempt) -> BoxFuture<'a, Result<(), JobFailure>>
        + Send
        + Sync
        + 'static,
{
    Worker::new(
        Arc::clone(store),
        Arc::new(script) as Script,
        max_concurrency.try_into().expect("must not be zero"),
    )
    .add::<Task>()
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn push(&self, event: impl Into<String>) {
        self.0.lock().unwrap().push(event.into());
    }

    fn events(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    async fn wait_for(&self, event: &str) {
        tokio::time::timeout(Duration::from_secs(20), async {
            while !self.events().iter().any(|e| e == event) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the event did not happen");
    }
}

fn recorder(
    log: &Log,
    result: fn() -> Result<(), JobFailure>,
) -> impl for<'a> Fn(String, &'a dyn Attempt) -> BoxFuture<'a, Result<(), JobFailure>>
+ Send
+ Sync
+ 'static {
    let log = log.clone();
    move |name, attempt| {
        log.push(format!("{name}#{}", attempt.number()));
        Box::pin(async move { result() })
    }
}

async fn drain(worker: &Worker<Script>) {
    worker
        .run_pending(pending(), Duration::ZERO)
        .await
        .expect("cannot run pending jobs");
}

async fn sqlite() -> RusqliteQueue {
    let conn = rusqlite::Connection::open_in_memory().expect("cannot open an in-memory database");
    let queue = RusqliteQueue::new(carabiner_rusqlite::AsyncConnection::new(conn));
    queue.migrate().await.expect("cannot migrate");
    queue
}

async fn postgres(db: &PostgresDatabase) -> PgQueue {
    let queue = PgQueue::new((**db).clone());
    queue.migrate().await.expect("cannot migrate");
    queue
}

macro_rules! test_both_stores {
    ($($name:ident,)*) => {
        mod sqlite {
            $(
                #[tokio::test(flavor = "current_thread")]
                async fn $name() {
                    super::$name(std::sync::Arc::new(super::sqlite().await)).await;
                }
            )*
        }

        mod postgres {
            $(
                #[test_context::test_context(carabiner_test_db::PostgresDatabase)]
                #[tokio::test(flavor = "current_thread")]
                async fn $name(db: &carabiner_test_db::PostgresDatabase) {
                    super::$name(std::sync::Arc::new(super::postgres(db).await)).await;
                }
            )*
        }
    };
}

test_both_stores! {
    run_starts_new_jobs_soon,
    delayed_job_starts_on_time,
    rejects_unsupported_options,
    waiting_key_blocks_enqueue,
    key_waiting_for_retry_blocks_enqueue,
    failing_job_and_its_successor_with_same_key_both_run,
    unregistered_queue_is_left_alone,
    run_pending_runs_jobs_enqueued_meanwhile,
    max_concurrency_is_shared_between_calls,
    retry_waits_for_given_time,
    default_retry_interval_grows,
    exhausted_job_is_kept_with_cause,
    abort_is_not_retried,
    undecodable_job_is_not_retried,
    panic_is_a_failure,
    timed_out_run_is_dropped_and_fails,
    timed_out_blocking_job_fails_after_it_ends,
    heartbeat_extends_timeout,
    blocking_job_does_not_disturb_others,
    dropped_run_is_retried_after_timeout,
    job_lost_in_last_attempt_fails,
    late_result_of_taken_over_run_is_discarded,
    stop_waits_for_running_jobs,
    stop_interrupts_jobs_after_grace,
    stop_does_not_wait_for_blocking_job,
    blocking_job_is_not_overlapped_after_stop,
    next_run_at_is_earliest_schedule,
    failed_jobs_are_listed_from_newest,
    retry_failed_restarts_from_first_attempt,
    delete_failed_removes_only_old_ones,
    id_of_deleted_job_is_not_reused,
}

async fn run_starts_new_jobs_soon(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Ok(())));

    let enqueue = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        store.enqueue(task("a")).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), log.wait_for("a#1"))
            .await
            .expect("the job did not start in time");
    };
    worker.run(enqueue, Duration::from_secs(5)).await;

    assert_eq!(log.events(), ["a#1"]);
}

async fn delayed_job_starts_on_time(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Ok(())));
    let delay = Duration::from_secs(1);

    let enqueued_at = Instant::now();
    store.enqueue(NewJob { delay, ..task("a") }).await.unwrap();
    worker.run(log.wait_for("a#1"), Duration::ZERO).await;

    let elapsed = enqueued_at.elapsed();
    assert!(elapsed >= delay, "started too early: {elapsed:?}");
    assert!(elapsed < delay + Duration::from_secs(2), "{elapsed:?}");
}

async fn rejects_unsupported_options(store: Arc<dyn JobStore>) {
    let too_long = store
        .enqueue(NewJob {
            delay: Duration::MAX,
            ..task("a")
        })
        .await;
    let never_runs = store
        .enqueue(NewJob {
            max_attempts: 0,
            ..task("a")
        })
        .await;

    assert!(too_long.is_err());
    assert!(never_runs.is_err());
}

async fn waiting_key_blocks_enqueue(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Ok(())));

    for name in ["first", "second"] {
        store
            .enqueue(NewJob {
                unique_key: Some("key".to_owned()),
                ..task(name)
            })
            .await
            .unwrap();
    }
    drain(&worker).await;

    assert_eq!(log.events(), ["first#1"]);
}

async fn key_waiting_for_retry_blocks_enqueue(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Err("failed".into())));

    for name in ["first", "second"] {
        store
            .enqueue(NewJob {
                unique_key: Some("key".to_owned()),
                ..task(name)
            })
            .await
            .unwrap();
        drain(&worker).await;
    }

    assert_eq!(log.events(), ["first#1"]);
}

async fn failing_job_and_its_successor_with_same_key_both_run(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, {
        let (store, log) = (Arc::clone(&store), log.clone());
        move |name, attempt| {
            let store = Arc::clone(&store);
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(async move {
                if name == "current" && attempt.number() == 1 {
                    store
                        .enqueue(NewJob {
                            unique_key: Some("key".to_owned()),
                            ..task("next")
                        })
                        .await?;
                    return Err(JobFailure::Retry {
                        after: Some(Duration::ZERO),
                        cause: "failed after enqueueing the next".into(),
                    });
                }
                Ok(())
            })
        }
    });

    store
        .enqueue(NewJob {
            unique_key: Some("key".to_owned()),
            ..task("current")
        })
        .await
        .unwrap();
    drain(&worker).await;

    let mut events = log.events();
    events.sort();
    assert_eq!(events, ["current#1", "current#2", "next#1"]);
}

async fn unregistered_queue_is_left_alone(store: Arc<dyn JobStore>) {
    let worker = worker(&store, 1, |_, _| Box::pin(async { Ok(()) }));

    store
        .enqueue(NewJob::new(&OtherTask).unwrap())
        .await
        .unwrap();
    drain(&worker).await;

    assert_eq!(worker.next_run_at().await.unwrap(), None);
    assert!(store.failed_jobs(10).await.unwrap().is_empty());
    let other = Worker::new(Arc::clone(&store), (), 1.try_into().unwrap()).add::<OtherTask>();
    assert!(other.next_run_at().await.unwrap().is_some());
}

async fn run_pending_runs_jobs_enqueued_meanwhile(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 4, {
        let (store, log) = (Arc::clone(&store), log.clone());
        move |name, _| {
            let (store, log) = (Arc::clone(&store), log.clone());
            Box::pin(async move {
                if name == "parent" {
                    store.enqueue(task("child")).await?;
                }
                log.push(name);
                Ok(())
            })
        }
    });

    store.enqueue(task("parent")).await.unwrap();
    drain(&worker).await;

    assert!(log.events().contains(&"child".to_owned()));
}

async fn max_concurrency_is_shared_between_calls(store: Arc<dyn JobStore>) {
    #[derive(Default)]
    struct Load {
        running: usize,
        peak: usize,
    }
    let load = Arc::new(Mutex::new(Load::default()));
    let worker = worker(&store, 2, {
        let load = Arc::clone(&load);
        move |_, _| {
            let load = Arc::clone(&load);
            Box::pin(async move {
                {
                    let mut load = load.lock().unwrap();
                    load.running += 1;
                    load.peak = load.peak.max(load.running);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                load.lock().unwrap().running -= 1;
                Ok(())
            })
        }
    });

    for _ in 0..8 {
        store.enqueue(task("a")).await.unwrap();
    }
    tokio::join!(drain(&worker), drain(&worker));

    assert_eq!(load.lock().unwrap().peak, 2);
    assert_eq!(worker.next_run_at().await.unwrap(), None);
}

async fn retry_waits_for_given_time(store: Arc<dyn JobStore>) {
    let worker = worker(&store, 1, |_, _| {
        Box::pin(async {
            Err(JobFailure::Retry {
                after: Some(Duration::from_secs(3600)),
                cause: "429".into(),
            })
        })
    });

    store.enqueue(task("a")).await.unwrap();
    drain(&worker).await;

    let wait = worker
        .next_run_at()
        .await
        .unwrap()
        .expect("the job must wait for a retry")
        .duration_since(SystemTime::now())
        .expect("the retry must be in the future");
    assert!(wait > Duration::from_secs(3590) && wait <= Duration::from_secs(3600));
}

async fn default_retry_interval_grows(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Err("failed".into())));

    store.enqueue(task("a")).await.unwrap();
    let mut intervals = Vec::new();
    for attempt in 1..=2 {
        worker
            .run(
                log.wait_for(&format!("a#{attempt}")),
                MAX_RECLAIM_DELAY_AFTER_TIMEOUT,
            )
            .await;
        let next = worker.next_run_at().await.unwrap().unwrap();
        intervals.push(next.duration_since(SystemTime::now()).unwrap());
    }

    assert!(intervals[1] > intervals[0], "{intervals:?}");
}

async fn exhausted_job_is_kept_with_cause(store: Arc<dyn JobStore>) {
    let worker = worker(&store, 1, |_, _| {
        Box::pin(async {
            Err(JobFailure::Retry {
                after: Some(Duration::ZERO),
                // PostgreSQL の TEXT は NUL を受け付けない
                cause: "the root\0 cause".into(),
            })
        })
    });

    store
        .enqueue(NewJob {
            max_attempts: 3,
            ..task("a")
        })
        .await
        .unwrap();
    drain(&worker).await;

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].queue_name, "task");
    assert_eq!(failed[0].payload, b"a");
    assert_eq!(failed[0].attempts, 3);
    assert!(failed[0].cause.contains("the root"), "{}", failed[0].cause);
    assert_eq!(worker.next_run_at().await.unwrap(), None);
}

async fn abort_is_not_retried(store: Arc<dyn JobStore>) {
    let worker = worker(&store, 1, |_, _| {
        Box::pin(async {
            Err(JobFailure::Abort {
                cause: "410".into(),
            })
        })
    });

    store.enqueue(task("a")).await.unwrap();
    drain(&worker).await;

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].attempts, 1);
}

async fn undecodable_job_is_not_retried(store: Arc<dyn JobStore>) {
    let worker = worker(&store, 1, |_, _| Box::pin(async { Ok(()) }));

    store
        .enqueue(NewJob {
            payload: vec![0xff],
            ..task("a")
        })
        .await
        .unwrap();
    drain(&worker).await;

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].cause.contains("utf-8"), "{}", failed[0].cause);
}

async fn panic_is_a_failure(store: Arc<dyn JobStore>) {
    let worker = worker(&store, 1, |_, _| Box::pin(async { panic!("boom") }));

    store.enqueue(task("retried")).await.unwrap();
    store
        .enqueue(NewJob {
            max_attempts: 1,
            ..task("exhausted")
        })
        .await
        .unwrap();
    drain(&worker).await;

    assert!(worker.next_run_at().await.unwrap() > Some(SystemTime::now()));
    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].cause.contains("boom"), "{}", failed[0].cause);
}

async fn timed_out_run_is_dropped_and_fails(store: Arc<dyn JobStore>) {
    struct LogOnDrop(Log);
    impl Drop for LogOnDrop {
        fn drop(&mut self) {
            self.0.push("dropped");
        }
    }
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |_, _| {
            let guard = LogOnDrop(log.clone());
            Box::pin(async move {
                let _guard = guard;
                pending().await
            })
        }
    });

    store
        .enqueue(NewJob {
            max_attempts: 1,
            timeout: Duration::from_millis(200),
            ..task("a")
        })
        .await
        .unwrap();
    drain(&worker).await;

    assert_eq!(log.events(), ["dropped"]);
    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].cause.contains("timed out"), "{}", failed[0].cause);
}

async fn timed_out_blocking_job_fails_after_it_ends(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 2, {
        let log = log.clone();
        move |_, _| {
            let log = log.clone();
            Box::pin(async move {
                std::thread::sleep(Duration::from_secs(1));
                log.push("ended");
                Ok(())
            })
        }
    });

    store
        .enqueue(NewJob {
            max_attempts: 1,
            timeout: Duration::from_millis(200),
            ..task("a")
        })
        .await
        .unwrap();
    drain(&worker).await;

    assert_eq!(log.events(), ["ended"]);
    assert_eq!(store.failed_jobs(10).await.unwrap().len(), 1);
}

async fn heartbeat_extends_timeout(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |_, attempt| {
            let log = log.clone();
            Box::pin(async move {
                for _ in 0..10 {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    attempt.heartbeat().await?;
                }
                log.push("done");
                Ok(())
            })
        }
    });

    store
        .enqueue(NewJob {
            max_attempts: 1,
            timeout: Duration::from_secs(1),
            ..task("a")
        })
        .await
        .unwrap();
    drain(&worker).await;

    assert_eq!(log.events(), ["done"]);
    assert!(store.failed_jobs(10).await.unwrap().is_empty());
}

async fn blocking_job_does_not_disturb_others(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 2, {
        let log = log.clone();
        move |name, attempt| {
            let log = log.clone();
            Box::pin(async move {
                if name == "blocking" {
                    std::thread::sleep(Duration::from_secs(4));
                } else {
                    for _ in 0..5 {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        attempt.heartbeat().await?;
                    }
                }
                log.push(name);
                Ok(())
            })
        }
    });

    store.enqueue(task("blocking")).await.unwrap();
    store
        .enqueue(NewJob {
            timeout: Duration::from_millis(700),
            ..task("beating")
        })
        .await
        .unwrap();
    drain(&worker).await;

    assert_eq!(log.events(), ["beating", "blocking"]);
}

async fn dropped_run_is_retried_after_timeout(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |name, attempt| {
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(async move {
                if attempt.number() == 1 {
                    pending().await
                }
                Ok(())
            })
        }
    });

    store
        .enqueue(NewJob {
            timeout: Duration::from_secs(1),
            ..task("a")
        })
        .await
        .unwrap();
    let started = Instant::now();
    tokio::select! {
        () = worker.run(pending(), Duration::ZERO) => unreachable!(),
        () = log.wait_for("a#1") => {}
    }
    drain(&worker).await;
    assert_eq!(log.events(), ["a#1"]);

    worker
        .run(log.wait_for("a#2"), MAX_RECLAIM_DELAY_AFTER_TIMEOUT)
        .await;

    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(worker.next_run_at().await.unwrap(), None);
}

async fn job_lost_in_last_attempt_fails(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |name, attempt| {
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(pending())
        }
    });

    store
        .enqueue(NewJob {
            max_attempts: 1,
            timeout: Duration::from_millis(100),
            ..task("a")
        })
        .await
        .unwrap();
    tokio::select! {
        () = worker.run(pending(), Duration::ZERO) => unreachable!(),
        () = log.wait_for("a#1") => {}
    }
    let reclaimed_at = worker.next_run_at().await.unwrap().unwrap();
    let wait = reclaimed_at.duration_since(SystemTime::now()).unwrap();
    assert!(wait <= Duration::from_millis(100) + MAX_RECLAIM_DELAY_AFTER_TIMEOUT);
    tokio::time::sleep(wait + Duration::from_millis(10)).await;
    drain(&worker).await;

    assert_eq!(log.events(), ["a#1"]);
    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].attempts, 1);
    assert_eq!(worker.next_run_at().await.unwrap(), None);
}

async fn late_result_of_taken_over_run_is_discarded(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let [old, new] = [(); 2].map(|()| {
        let log = log.clone();
        worker(&store, 1, move |_, attempt| {
            let log = log.clone();
            let number = attempt.number();
            log.push(format!("started#{number}"));
            if number > 1 {
                return Box::pin(async move {
                    while !log.events().contains(&"late heartbeat".to_owned()) {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        attempt.heartbeat().await?;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    Err(JobFailure::Abort {
                        cause: "from the new run".into(),
                    })
                });
            }
            Box::pin(async move {
                while !log.events().contains(&"started#2".to_owned()) {
                    std::thread::sleep(Duration::from_millis(100));
                }
                let runtime = tokio::runtime::Handle::current();
                let heartbeat = std::thread::scope(|scope| {
                    scope
                        .spawn(|| runtime.block_on(attempt.heartbeat()))
                        .join()
                        .unwrap()
                });
                assert!(heartbeat.is_err());
                log.push("late heartbeat");
                Ok(())
            })
        })
    });

    store
        .enqueue(NewJob {
            timeout: Duration::from_secs(1),
            ..task("a")
        })
        .await
        .unwrap();
    let old_run = old.run(
        log.wait_for("late heartbeat"),
        MAX_RECLAIM_DELAY_AFTER_TIMEOUT,
    );
    let new_run = async {
        log.wait_for("started#1").await;
        new.run(
            log.wait_for("late heartbeat"),
            MAX_RECLAIM_DELAY_AFTER_TIMEOUT,
        )
        .await;
    };
    tokio::join!(old_run, new_run);

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].attempts, 2);
    assert!(failed[0].cause.contains("from the new run"));
}

async fn stop_waits_for_running_jobs(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |name, _| {
            let log = log.clone();
            Box::pin(async move {
                log.push(format!("{name} started"));
                tokio::time::sleep(Duration::from_millis(500)).await;
                log.push(format!("{name} finished"));
                Ok(())
            })
        }
    });

    store.enqueue(task("a")).await.unwrap();
    store.enqueue(task("b")).await.unwrap();
    worker
        .run(log.wait_for("a started"), MAX_RECLAIM_DELAY_AFTER_TIMEOUT)
        .await;

    assert_eq!(log.events(), ["a started", "a finished"]);
}

async fn stop_interrupts_jobs_after_grace(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |name, attempt| {
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(pending())
        }
    });

    store
        .enqueue(NewJob {
            max_attempts: 2,
            ..task("a")
        })
        .await
        .unwrap();
    for event in ["a#1", "a#2"] {
        let stopped = Mutex::new(None);
        let stop = async {
            log.wait_for(event).await;
            *stopped.lock().unwrap() = Some(Instant::now());
        };
        worker
            .run_pending(stop, Duration::from_millis(300))
            .await
            .unwrap();
        let waited = stopped.lock().unwrap().unwrap().elapsed();
        assert!(waited >= Duration::from_millis(300), "{waited:?}");
        assert!(waited < Duration::from_secs(2), "{waited:?}");
    }

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].attempts, 2);
}

async fn stop_does_not_wait_for_blocking_job(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |_, _| {
            let log = log.clone();
            Box::pin(async move {
                log.push("started");
                std::thread::sleep(Duration::from_secs(5));
                Ok(())
            })
        }
    });

    store.enqueue(task("a")).await.unwrap();
    let started = Instant::now();
    worker.run(log.wait_for("started"), Duration::ZERO).await;

    assert!(started.elapsed() < Duration::from_secs(4));
}

async fn blocking_job_is_not_overlapped_after_stop(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let [stopped, next] = [(); 2].map(|()| {
        let log = log.clone();
        worker(&store, 1, move |name, attempt| {
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(async {
                std::thread::sleep(Duration::from_secs(4));
                Ok(())
            })
        })
    });

    store.enqueue(task("a")).await.unwrap();
    stopped.run(log.wait_for("a#1"), Duration::ZERO).await;
    drain(&next).await;

    assert_eq!(log.events(), ["a#1"]);
    assert!(next.next_run_at().await.unwrap().is_some());
}

async fn next_run_at_is_earliest_schedule(store: Arc<dyn JobStore>) {
    let worker = worker(&store, 1, |_, _| Box::pin(async { Ok(()) }));
    assert_eq!(worker.next_run_at().await.unwrap(), None);

    for secs in [7200, 3600] {
        store
            .enqueue(NewJob {
                delay: Duration::from_secs(secs),
                ..task("later")
            })
            .await
            .unwrap();
    }
    let wait = worker
        .next_run_at()
        .await
        .unwrap()
        .unwrap()
        .duration_since(SystemTime::now())
        .unwrap();
    assert!(wait > Duration::from_secs(3590) && wait <= Duration::from_secs(3600));

    store.enqueue(task("now")).await.unwrap();
    assert!(worker.next_run_at().await.unwrap().unwrap() <= SystemTime::now());
}

async fn failed_jobs_are_listed_from_newest(store: Arc<dyn JobStore>) {
    let worker = worker(&store, 1, |_, _| {
        Box::pin(async {
            Err(JobFailure::Abort {
                cause: "failed".into(),
            })
        })
    });

    for name in ["a", "b", "c"] {
        store.enqueue(task(name)).await.unwrap();
        drain(&worker).await;
    }

    let payloads: Vec<_> = store
        .failed_jobs(2)
        .await
        .unwrap()
        .into_iter()
        .map(|job| job.payload)
        .collect();
    assert_eq!(payloads, [b"c", b"b"]);
}

async fn retry_failed_restarts_from_first_attempt(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Err("failed".into())));

    store
        .enqueue(NewJob {
            max_attempts: 1,
            unique_key: Some("key".to_owned()),
            ..task("a")
        })
        .await
        .unwrap();
    drain(&worker).await;
    let id = store.failed_jobs(1).await.unwrap()[0].id;
    store
        .enqueue(NewJob {
            delay: Duration::from_secs(3600),
            unique_key: Some("key".to_owned()),
            ..task("other")
        })
        .await
        .unwrap();

    assert!(store.retry_failed(id).await.unwrap());
    assert!(!store.retry_failed(id).await.unwrap());
    drain(&worker).await;

    assert_eq!(log.events(), ["a#1", "a#1"]);
}

async fn delete_failed_removes_only_old_ones(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Err("failed".into())));
    for name in ["old", "new"] {
        store
            .enqueue(NewJob {
                max_attempts: 1,
                ..task(name)
            })
            .await
            .unwrap();
        drain(&worker).await;
        if name == "old" {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    store.delete_failed(Duration::from_secs(1)).await.unwrap();

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].payload, b"new");
}

async fn id_of_deleted_job_is_not_reused(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Err("failed".into())));
    let mut ids = Vec::new();

    for _ in 0..2 {
        store
            .enqueue(NewJob {
                max_attempts: 1,
                ..task("a")
            })
            .await
            .unwrap();
        drain(&worker).await;
        ids.push(store.failed_jobs(1).await.unwrap()[0].id);
        store.delete_failed(Duration::ZERO).await.unwrap();
    }

    assert_ne!(ids[0], ids[1]);
}

#[tokio::test]
async fn sqlite_transaction_decides_whether_job_is_enqueued() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let conn = carabiner_rusqlite::AsyncConnection::new(conn);
    let queue = RusqliteQueue::new(conn.clone());
    queue.migrate().await.unwrap();

    conn.call(|conn| {
        let tx = conn.transaction().unwrap();
        RusqliteQueue::enqueue_tx(&tx, task("rolled back")).unwrap();
        tx.rollback().unwrap();
        let tx = conn.transaction().unwrap();
        RusqliteQueue::enqueue_tx(&tx, task("committed")).unwrap();
        tx.commit().unwrap();
    })
    .await
    .unwrap();

    let log = Log::default();
    let store: Arc<dyn JobStore> = Arc::new(queue);
    drain(&worker(&store, 1, recorder(&log, || Ok(())))).await;
    assert_eq!(log.events(), ["committed#1"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn postgres_transaction_decides_whether_job_is_enqueued(db: &PostgresDatabase) {
    let store: Arc<dyn JobStore> = Arc::new(postgres(db).await);
    let mut client = db.get().await.unwrap();

    let tx = client.transaction().await.unwrap();
    PgQueue::enqueue_tx(&tx, task("rolled back")).await.unwrap();
    tx.rollback().await.unwrap();
    let tx = client.transaction().await.unwrap();
    PgQueue::enqueue_tx(&tx, task("committed")).await.unwrap();
    tx.commit().await.unwrap();

    let log = Log::default();
    drain(&worker(&store, 1, recorder(&log, || Ok(())))).await;
    assert_eq!(log.events(), ["committed#1"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn concurrent_enqueues_with_same_key_register_one(db: &PostgresDatabase) {
    let store: Arc<dyn JobStore> = Arc::new(postgres(db).await);
    let keyed = |name| NewJob {
        unique_key: Some("key".to_owned()),
        ..task(name)
    };
    let mut client = db.get().await.unwrap();

    let tx = client.transaction().await.unwrap();
    PgQueue::enqueue_tx(&tx, keyed("first")).await.unwrap();
    let commit = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        tx.commit().await.unwrap();
    };
    let (second, ()) = tokio::join!(store.enqueue(keyed("second")), commit);
    second.unwrap();

    let log = Log::default();
    drain(&worker(&store, 1, recorder(&log, || Ok(())))).await;
    assert_eq!(log.events(), ["first#1"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn job_that_absorbed_registration_starts_after_commit(db: &PostgresDatabase) {
    let store: Arc<dyn JobStore> = Arc::new(postgres(db).await);
    let keyed = |name| NewJob {
        unique_key: Some("key".to_owned()),
        ..task(name)
    };
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Ok(())));
    let mut client = db.get().await.unwrap();

    store.enqueue(keyed("waiting")).await.unwrap();
    let tx = client.transaction().await.unwrap();
    PgQueue::enqueue_tx(&tx, keyed("absorbed")).await.unwrap();
    drain(&worker).await;
    assert!(log.events().is_empty());
    tx.commit().await.unwrap();
    drain(&worker).await;

    assert_eq!(log.events(), ["waiting#1"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_workers_run_each_job_once(db: &PostgresDatabase) {
    let store: Arc<dyn JobStore> = Arc::new(postgres(db).await);
    for _ in 0..50 {
        store.enqueue(task("a")).await.unwrap();
    }

    let log = Log::default();
    let a = worker(&store, 8, recorder(&log, || Ok(())));
    let b = worker(&store, 8, recorder(&log, || Ok(())));
    tokio::join!(drain(&a), drain(&b));

    assert_eq!(log.events(), vec!["a#1"; 50]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn migrates_next_to_migrations_of_app(db: &PostgresDatabase) {
    use carabiner_migrator::AsyncMigrator;
    let mut client = db.get().await.unwrap();
    let app = [carabiner_migrator::Migration {
        version: 1,
        description: "create_jobs".into(),
        query: "CREATE TABLE jobs (id INT)".into(),
        tx_kind: Default::default(),
    }];
    carabiner_migrator::PgMigrator::new(&mut client)
        .run_migrate(&app)
        .await
        .unwrap();

    let queue = PgQueue::new((**db).clone());
    let (a, b) = tokio::join!(queue.migrate(), queue.migrate());

    a.unwrap();
    b.unwrap();
    carabiner_migrator::PgMigrator::new(&mut client)
        .run_migrate(&app)
        .await
        .unwrap();
}

#[tokio::test]
async fn job_claimed_while_stopping_reaches_its_handler() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let conn = carabiner_rusqlite::AsyncConnection::new(conn);
    let queue = RusqliteQueue::new(conn.clone());
    queue.migrate().await.unwrap();
    let store: Arc<dyn JobStore> = Arc::new(queue);
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |name, _| {
            log.push(name);
            Box::pin(pending())
        }
    });

    store.enqueue(task("a")).await.unwrap();
    let store_is_busy = conn.call(|_| std::thread::sleep(Duration::from_millis(600)));
    let stop_while_claim_is_waiting = tokio::time::sleep(Duration::from_millis(200));
    let (busy, ()) = tokio::join!(
        store_is_busy,
        worker.run(stop_while_claim_is_waiting, Duration::ZERO)
    );
    busy.unwrap();

    assert_eq!(log.events(), ["a"]);
}

#[tokio::test]
async fn run_returns_after_stop_while_store_does_not_respond() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let conn = carabiner_rusqlite::AsyncConnection::new(conn);
    let queue = RusqliteQueue::new(conn.clone());
    queue.migrate().await.unwrap();
    let store: Arc<dyn JobStore> = Arc::new(queue);
    let log = Log::default();
    let worker = worker(&store, 2, {
        let log = log.clone();
        move |name, _| {
            log.push(name);
            Box::pin(pending())
        }
    });

    store.enqueue(task("a")).await.unwrap();
    let started = Instant::now();
    let stop = async {
        log.wait_for("a").await;
        let store_is_busy = conn.call(|_| std::thread::sleep(Duration::from_secs(5)));
        let next_claim_is_waiting = tokio::time::sleep(Duration::from_secs(1));
        tokio::select! {
            result = store_is_busy => result.unwrap(),
            () = next_claim_is_waiting => {}
        }
    };
    worker.run(stop, Duration::ZERO).await;

    assert!(started.elapsed() < Duration::from_secs(4));
}

#[tokio::test]
async fn result_is_recorded_after_store_recovers() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("carabiner-job-queue-{}.sqlite", std::process::id()));
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.busy_timeout(Duration::ZERO).unwrap();
    let queue = RusqliteQueue::new(carabiner_rusqlite::AsyncConnection::new(conn));
    queue.migrate().await.unwrap();
    let store: Arc<dyn JobStore> = Arc::new(queue);

    let log = Log::default();
    let worker = worker(&store, 1, {
        let (log, path) = (log.clone(), path.clone());
        move |name, attempt| {
            log.push(format!("{name}#{}", attempt.number()));
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch("BEGIN IMMEDIATE").unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(1));
                conn.execute_batch("COMMIT").unwrap();
            });
            Box::pin(async { Ok(()) })
        }
    });
    store.enqueue(task("a")).await.unwrap();
    drain(&worker).await;

    let next = worker.next_run_at().await.unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(log.events(), ["a#1"]);
    assert_eq!(next, None);
}
