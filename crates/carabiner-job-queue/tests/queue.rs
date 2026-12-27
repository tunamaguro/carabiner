use std::future::pending;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use carabiner_job_queue::{
    Attempt, Error, Job, JobFailure, JobStore, Json, NewJob, Payload, PgQueue, RusqliteQueue,
    Worker,
};
use carabiner_test_db::PostgresDatabase;
use test_context::test_context;

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

type Script = Arc<
    dyn for<'a> Fn(String, &'a dyn Attempt) -> BoxFuture<'a, Result<(), JobFailure>> + Send + Sync,
>;

#[derive(serde::Serialize, serde::Deserialize)]
struct Task(String);

impl Job for Task {
    const QUEUE_NAME: &'static str = "task";
    type Context = Script;

    async fn call(self, script: Script, attempt: &dyn Attempt) -> Result<(), JobFailure> {
        script(self.0, attempt).await
    }
}

struct OtherTask;

impl Job for OtherTask {
    const QUEUE_NAME: &'static str = "other";
    type Context = Script;

    async fn call(self, script: Script, attempt: &dyn Attempt) -> Result<(), JobFailure> {
        script("other".to_owned(), attempt).await
    }
}

impl Payload for OtherTask {
    type Job = Self;

    fn serialize(&self, _: &mut Vec<u8>) -> Result<(), Error> {
        Ok(())
    }

    fn deserialize(_: &[u8]) -> Result<Self, Error> {
        Ok(Self)
    }
}

fn task(name: &str) -> NewJob {
    NewJob::new(Json(Task(name.to_owned()))).expect("cannot serialize the task")
}

fn worker<F>(store: &Arc<dyn JobStore>, max_concurrency: usize, script: F) -> Worker<Script>
where
    F: for<'a> Fn(String, &'a dyn Attempt) -> BoxFuture<'a, Result<(), JobFailure>>
        + Send
        + Sync
        + 'static,
{
    Worker::new(Arc::clone(store), Arc::new(script) as Script)
        .register::<Json<Task>>(max_concurrency.try_into().expect("must not be zero"))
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
        self.wait_until(|events| events.iter().any(|e| e == event))
            .await;
    }

    async fn wait_until(&self, reached: impl Fn(&[String]) -> bool) {
        tokio::time::timeout(Duration::from_secs(20), async {
            while !reached(&self.events()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the events did not happen");
    }
}

struct LogOnDrop(Log);

impl Drop for LogOnDrop {
    fn drop(&mut self) {
        self.0.push("dropped");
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

async fn run_until_failed(worker: &Worker<Script>, store: &Arc<dyn JobStore>, count: usize) {
    let failed = async {
        while store.failed_jobs(10).await.unwrap().len() != count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let signal = async {
        tokio::time::timeout(Duration::from_secs(20), failed)
            .await
            .expect("the number of failed jobs did not become the expected one");
    };
    worker.run_with_graceful_shutdown(signal).await;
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
    periodic_job_goes_on_while_failed_run_waits_for_retry,
    unregistered_queue_is_left_alone,
    max_concurrency_is_shared_between_calls,
    full_job_type_does_not_block_others,
    freed_slot_is_reused_soon,
    retry_waits_for_given_time,
    default_retry_interval_grows,
    exhausted_job_is_kept_with_cause,
    abort_is_not_retried,
    undecodable_job_is_not_retried,
    panic_is_a_failure,
    run_past_timeout_is_not_interrupted,
    late_result_of_expired_run_is_discarded,
    heartbeat_extends_timeout,
    heartbeat_of_expired_run_fails,
    dropping_run_interrupts_jobs_and_starts_no_more,
    dropped_run_is_retried_after_timeout,
    job_lost_in_last_attempt_fails,
    graceful_shutdown_waits_for_running_jobs,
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
    worker.run_with_graceful_shutdown(enqueue).await;

    assert_eq!(log.events(), ["a#1"]);
}

async fn delayed_job_starts_on_time(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Ok(())));
    let delay = Duration::from_secs(1);

    let enqueued_at = Instant::now();
    store.enqueue(NewJob { delay, ..task("a") }).await.unwrap();
    worker.run_with_graceful_shutdown(log.wait_for("a#1")).await;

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
    store.enqueue(task("last")).await.unwrap();
    worker
        .run_with_graceful_shutdown(log.wait_for("last#1"))
        .await;

    assert_eq!(log.events(), ["first#1", "last#1"]);
}

async fn key_waiting_for_retry_blocks_enqueue(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Err("failed".into())));
    let keyed = |name| NewJob {
        unique_key: Some("key".to_owned()),
        ..task(name)
    };

    store.enqueue(keyed("first")).await.unwrap();
    worker
        .run_with_graceful_shutdown(log.wait_for("first#1"))
        .await;
    store.enqueue(keyed("second")).await.unwrap();
    store.enqueue(task("last")).await.unwrap();
    worker
        .run_with_graceful_shutdown(log.wait_for("last#1"))
        .await;

    assert_eq!(log.events(), ["first#1", "last#1"]);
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
    worker
        .run_with_graceful_shutdown(log.wait_until(|events| events.len() >= 3))
        .await;

    let mut events = log.events();
    events.sort();
    assert_eq!(events, ["current#1", "current#2", "next#1"]);
}

async fn periodic_job_goes_on_while_failed_run_waits_for_retry(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let keyed = |name| NewJob {
        unique_key: Some("key".to_owned()),
        ..task(name)
    };
    let worker = worker(&store, 1, {
        let (store, log) = (Arc::clone(&store), log.clone());
        move |name, attempt| {
            let store = Arc::clone(&store);
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(async move {
                match name.as_str() {
                    "first" => {
                        store.enqueue(keyed("second")).await?;
                        Err(JobFailure::Retry {
                            after: Some(Duration::from_secs(3600)),
                            cause: "failed after enqueueing the next".into(),
                        })
                    }
                    "second" => Ok(store.enqueue(keyed("third")).await?),
                    _ => Ok(()),
                }
            })
        }
    });

    store.enqueue(keyed("first")).await.unwrap();
    worker
        .run_with_graceful_shutdown(log.wait_for("third#1"))
        .await;

    assert_eq!(log.events(), ["first#1", "second#1", "third#1"]);
}

async fn unregistered_queue_is_left_alone(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let script: Script = Arc::new(recorder(&log, || Ok(())));
    let one = 1.try_into().unwrap();
    let worker = Worker::new(Arc::clone(&store), Arc::clone(&script)).register::<Json<Task>>(one);
    let other = Worker::new(Arc::clone(&store), script).register::<OtherTask>(one);

    store
        .enqueue(NewJob::new(OtherTask).unwrap())
        .await
        .unwrap();
    store.enqueue(task("a")).await.unwrap();
    worker.run_with_graceful_shutdown(log.wait_for("a#1")).await;
    assert_eq!(log.events(), ["a#1"]);
    other
        .run_with_graceful_shutdown(log.wait_for("other#1"))
        .await;

    assert_eq!(log.events(), ["a#1", "other#1"]);
}

async fn max_concurrency_is_shared_between_calls(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 2, {
        let log = log.clone();
        move |_, _| {
            let log = log.clone();
            Box::pin(async move {
                log.push("started");
                tokio::time::sleep(Duration::from_millis(100)).await;
                log.push("finished");
                Ok(())
            })
        }
    });

    for _ in 0..8 {
        store.enqueue(task("a")).await.unwrap();
    }
    let all_finished = || log.wait_until(|events| events.len() == 16);
    tokio::join!(
        worker.run_with_graceful_shutdown(all_finished()),
        worker.run_with_graceful_shutdown(all_finished()),
    );

    let mut running = 0;
    let mut peak = 0;
    for event in log.events() {
        if event == "started" {
            running += 1;
            peak = peak.max(running);
        } else {
            running -= 1;
        }
    }
    assert_eq!(peak, 2);
}

async fn full_job_type_does_not_block_others(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |name, _| {
            let log = log.clone();
            Box::pin(async move {
                log.push(format!("{name} started"));
                if name != "other" {
                    log.wait_for("other started").await;
                }
                Ok(())
            })
        }
    })
    .register::<OtherTask>(1.try_into().unwrap());

    for job in [task("a"), task("b"), NewJob::new(OtherTask).unwrap()] {
        store.enqueue(job).await.unwrap();
    }
    worker
        .run_with_graceful_shutdown(log.wait_for("b started"))
        .await;

    let events = log.events();
    assert_eq!(events.len(), 3);
    assert_eq!(events[2], "b started");
}

async fn freed_slot_is_reused_soon(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker =
        worker(&store, 1, recorder(&log, || Ok(()))).register::<OtherTask>(1.try_into().unwrap());

    for name in ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"] {
        store.enqueue(task(name)).await.unwrap();
    }
    let started = Instant::now();
    worker.run_with_graceful_shutdown(log.wait_for("j#1")).await;

    assert_eq!(log.events().len(), 10);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

async fn retry_waits_for_given_time(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(
        &store,
        1,
        recorder(&log, || {
            Err(JobFailure::Retry {
                after: Some(Duration::from_secs(1)),
                cause: "429".into(),
            })
        }),
    );

    store.enqueue(task("a")).await.unwrap();
    let started = Instant::now();
    worker.run_with_graceful_shutdown(log.wait_for("a#2")).await;

    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_secs(1), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
}

async fn default_retry_interval_grows(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Err("failed".into())));

    store.enqueue(task("a")).await.unwrap();
    let started = Instant::now();
    let longer_than_first_interval = async {
        log.wait_for("a#2").await;
        tokio::time::sleep(started.elapsed() + Duration::from_secs(1)).await;
    };
    worker
        .run_with_graceful_shutdown(longer_than_first_interval)
        .await;

    assert_eq!(log.events(), ["a#1", "a#2"]);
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
    run_until_failed(&worker, &store, 1).await;

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].queue_name, "task");
    assert_eq!(failed[0].payload, br#""a""#);
    assert_eq!(failed[0].attempts, 3);
    assert!(failed[0].cause.contains("the root"), "{}", failed[0].cause);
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
    run_until_failed(&worker, &store, 1).await;

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].attempts, 1);
}

async fn undecodable_job_is_not_retried(store: Arc<dyn JobStore>) {
    struct Unreadable;

    impl Payload for Unreadable {
        type Job = Task;

        fn serialize(&self, _: &mut Vec<u8>) -> Result<(), Error> {
            Ok(())
        }

        fn deserialize(_: &[u8]) -> Result<Task, Error> {
            Err(Error::new("unknown format"))
        }
    }

    let log = Log::default();
    let script: Script = Arc::new(recorder(&log, || Ok(())));
    let worker =
        Worker::new(Arc::clone(&store), script).register::<Unreadable>(1.try_into().unwrap());

    store.enqueue(task("a")).await.unwrap();
    run_until_failed(&worker, &store, 1).await;

    assert!(log.events().is_empty());
    let failed = store.failed_jobs(10).await.unwrap();
    assert!(failed[0].cause.contains("unknown format"));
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
    run_until_failed(&worker, &store, 1).await;

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].payload, br#""exhausted""#);
    assert!(failed[0].cause.contains("boom"), "{}", failed[0].cause);
}

async fn run_past_timeout_is_not_interrupted(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, {
        let log = log.clone();
        move |name, attempt| {
            let log = log.clone();
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                log.push(format!("{name} finished"));
                Ok(())
            })
        }
    });

    for name in ["a", "b"] {
        store
            .enqueue(NewJob {
                timeout: Duration::from_millis(100),
                ..task(name)
            })
            .await
            .unwrap();
    }
    worker
        .run_with_graceful_shutdown(log.wait_for("b finished"))
        .await;

    assert_eq!(log.events(), ["a#1", "a finished", "b#1", "b finished"]);
}

async fn late_result_of_expired_run_is_discarded(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 2, {
        let log = log.clone();
        move |name, attempt| {
            let log = log.clone();
            let number = attempt.number();
            log.push(format!("{name}#{number}"));
            Box::pin(async move {
                if number == 1 {
                    log.wait_for("a#2").await;
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
                Err(JobFailure::Abort {
                    cause: "from the new run".into(),
                })
            })
        }
    });

    store
        .enqueue(NewJob {
            timeout: Duration::from_millis(100),
            max_attempts: 2,
            ..task("a")
        })
        .await
        .unwrap();
    worker.run_with_graceful_shutdown(log.wait_for("a#2")).await;

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].cause.contains("from the new run"));
}

async fn heartbeat_extends_timeout(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 2, {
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
            timeout: Duration::from_millis(500),
            ..task("a")
        })
        .await
        .unwrap();
    worker
        .run_with_graceful_shutdown(log.wait_for("done"))
        .await;

    assert_eq!(log.events(), ["done"]);
    assert!(store.failed_jobs(10).await.unwrap().is_empty());
}

async fn heartbeat_of_expired_run_fails(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 2, {
        let log = log.clone();
        move |name, attempt| {
            let log = log.clone();
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(async move {
                if attempt.number() == 1 {
                    log.wait_for("a#2").await;
                    if attempt.heartbeat().await.is_err() {
                        log.push("heartbeat failed");
                    }
                }
                Ok(())
            })
        }
    });

    store
        .enqueue(NewJob {
            timeout: Duration::from_millis(100),
            ..task("a")
        })
        .await
        .unwrap();
    worker.run_with_graceful_shutdown(log.wait_for("a#2")).await;

    assert_eq!(log.events(), ["a#1", "a#2", "heartbeat failed"]);
}

async fn dropping_run_interrupts_jobs_and_starts_no_more(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 2, {
        let log = log.clone();
        move |name, _| {
            log.push(name);
            let guard = LogOnDrop(log.clone());
            Box::pin(async move {
                let _guard = guard;
                pending().await
            })
        }
    });

    store.enqueue(task("a")).await.unwrap();
    tokio::select! {
        () = worker.run() => unreachable!(),
        () = log.wait_for("a") => {}
    }
    log.wait_for("dropped").await;
    store.enqueue(task("b")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;

    assert_eq!(log.events(), ["a", "dropped"]);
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
        () = worker.run() => unreachable!(),
        () = log.wait_for("a#1") => {}
    }
    worker.run_with_graceful_shutdown(log.wait_for("a#2")).await;

    assert!(started.elapsed() >= Duration::from_secs(1));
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
        () = worker.run() => unreachable!(),
        () = log.wait_for("a#1") => {}
    }
    run_until_failed(&worker, &store, 1).await;

    assert_eq!(log.events(), ["a#1"]);
    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].attempts, 1);
}

async fn graceful_shutdown_waits_for_running_jobs(store: Arc<dyn JobStore>) {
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
        .run_with_graceful_shutdown(log.wait_for("a started"))
        .await;

    assert_eq!(log.events(), ["a started", "a finished"]);
}

async fn failed_jobs_are_listed_from_newest(store: Arc<dyn JobStore>) {
    let worker = worker(&store, 1, |_, _| {
        Box::pin(async {
            Err(JobFailure::Abort {
                cause: "failed".into(),
            })
        })
    });

    for (name, count) in [("a", 1), ("b", 2), ("c", 3)] {
        store.enqueue(task(name)).await.unwrap();
        run_until_failed(&worker, &store, count).await;
    }

    let payloads: Vec<_> = store
        .failed_jobs(2)
        .await
        .unwrap()
        .into_iter()
        .map(|job| job.payload)
        .collect();
    assert_eq!(payloads, [br#""c""#, br#""b""#]);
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
    run_until_failed(&worker, &store, 1).await;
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
    run_until_failed(&worker, &store, 1).await;

    assert_eq!(log.events(), ["a#1", "a#1"]);
}

async fn delete_failed_removes_only_old_ones(store: Arc<dyn JobStore>) {
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Err("failed".into())));
    for (name, count) in [("old", 1), ("new", 2)] {
        store
            .enqueue(NewJob {
                max_attempts: 1,
                ..task(name)
            })
            .await
            .unwrap();
        run_until_failed(&worker, &store, count).await;
        if name == "old" {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    store.delete_failed(Duration::from_secs(1)).await.unwrap();

    let failed = store.failed_jobs(10).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].payload, br#""new""#);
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
        run_until_failed(&worker, &store, 1).await;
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
    let worker = worker(&store, 1, recorder(&log, || Ok(())));
    worker
        .run_with_graceful_shutdown(log.wait_for("committed#1"))
        .await;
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
    let worker = worker(&store, 1, recorder(&log, || Ok(())));
    worker
        .run_with_graceful_shutdown(log.wait_for("committed#1"))
        .await;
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
    store.enqueue(task("last")).await.unwrap();

    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Ok(())));
    worker
        .run_with_graceful_shutdown(log.wait_for("last#1"))
        .await;
    assert_eq!(log.events(), ["first#1", "last#1"]);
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
    store.enqueue(task("last")).await.unwrap();
    worker
        .run_with_graceful_shutdown(log.wait_for("last#1"))
        .await;
    assert_eq!(log.events(), ["last#1"]);
    tx.commit().await.unwrap();
    worker
        .run_with_graceful_shutdown(log.wait_for("waiting#1"))
        .await;

    assert_eq!(log.events(), ["last#1", "waiting#1"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn retry_and_uncommitted_registration_with_same_key_both_run(db: &PostgresDatabase) {
    let store: Arc<dyn JobStore> = Arc::new(postgres(db).await);
    let keyed = |name| NewJob {
        unique_key: Some("key".to_owned()),
        ..task(name)
    };
    let log = Log::default();
    let next_is_registered = Arc::new(tokio::sync::Notify::new());
    let worker = worker(&store, 1, {
        let (log, next_is_registered) = (log.clone(), Arc::clone(&next_is_registered));
        move |name, attempt| {
            let next_is_registered = Arc::clone(&next_is_registered);
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(async move {
                if name == "failing" && attempt.number() == 1 {
                    next_is_registered.notified().await;
                    return Err(JobFailure::Retry {
                        after: Some(Duration::ZERO),
                        cause: "failed before the next is committed".into(),
                    });
                }
                Ok(())
            })
        }
    });
    let mut client = db.get().await.unwrap();

    store.enqueue(keyed("failing")).await.unwrap();
    let register_next = async {
        log.wait_for("failing#1").await;
        let tx = client.transaction().await.unwrap();
        PgQueue::enqueue_tx(&tx, keyed("next")).await.unwrap();
        next_is_registered.notify_one();
        tokio::time::sleep(Duration::from_millis(500)).await;
        tx.commit().await.unwrap();
        log.wait_until(|events| events.len() >= 3).await;
    };
    worker.run_with_graceful_shutdown(register_next).await;

    let mut events = log.events();
    events.sort();
    assert_eq!(events, ["failing#1", "failing#2", "next#1"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn unrelated_job_runs_while_retry_waits_for_transaction(db: &PostgresDatabase) {
    let store: Arc<dyn JobStore> = Arc::new(postgres(db).await);
    let keyed = |name| NewJob {
        unique_key: Some("key".to_owned()),
        timeout: Duration::from_millis(100),
        ..task(name)
    };
    let log = Log::default();
    let next_is_registered = Arc::new(tokio::sync::Notify::new());
    let worker = worker(&store, 1, {
        let (log, next_is_registered) = (log.clone(), Arc::clone(&next_is_registered));
        move |name, attempt| {
            let next_is_registered = Arc::clone(&next_is_registered);
            log.push(format!("{name}#{}", attempt.number()));
            Box::pin(async move {
                if name == "failing" && attempt.number() == 1 {
                    next_is_registered.notified().await;
                    return Err("failed before the next is committed".into());
                }
                Ok(())
            })
        }
    });
    let mut client = db.get().await.unwrap();

    store.enqueue(keyed("failing")).await.unwrap();
    let signal = async {
        log.wait_for("failing#1").await;
        let tx = client.transaction().await.unwrap();
        PgQueue::enqueue_tx(&tx, keyed("next")).await.unwrap();
        next_is_registered.notify_one();
        tokio::time::sleep(Duration::from_secs(6)).await;
        for name in ["b", "c", "d"] {
            store.enqueue(task(name)).await.unwrap();
        }
        log.wait_for("d#1").await;
        tx.rollback().await.unwrap();
    };
    worker.run_with_graceful_shutdown(signal).await;
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn retry_failed_next_to_uncommitted_registration_with_same_key(db: &PostgresDatabase) {
    let store: Arc<dyn JobStore> = Arc::new(postgres(db).await);
    let keyed = |name| NewJob {
        unique_key: Some("key".to_owned()),
        max_attempts: 1,
        ..task(name)
    };
    let log = Log::default();
    let failing = worker(&store, 1, recorder(&log, || Err("failed".into())));
    let mut client = db.get().await.unwrap();

    store.enqueue(keyed("a")).await.unwrap();
    run_until_failed(&failing, &store, 1).await;
    let id = store.failed_jobs(1).await.unwrap()[0].id;
    let tx = client.transaction().await.unwrap();
    PgQueue::enqueue_tx(&tx, keyed("b")).await.unwrap();
    let commit = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        tx.commit().await.unwrap();
    };
    let (retried, ()) = tokio::join!(store.retry_failed(id), commit);
    assert!(retried.unwrap());
    run_until_failed(&failing, &store, 2).await;

    let mut events = log.events();
    events.sort();
    assert_eq!(events, ["a#1", "a#1", "b#1"]);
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
    let all_started = || log.wait_until(|events| events.len() >= 50);
    tokio::join!(
        a.run_with_graceful_shutdown(all_started()),
        b.run_with_graceful_shutdown(all_started()),
    );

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
async fn run_works_in_a_spawned_task() {
    let store: Arc<dyn JobStore> = Arc::new(sqlite().await);
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Ok(())));

    store.enqueue(task("a")).await.unwrap();
    let run = tokio::spawn(async move { worker.run().await });
    log.wait_for("a#1").await;
    run.abort();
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
            Box::pin(async { Ok(()) })
        }
    });

    store.enqueue(task("a")).await.unwrap();
    let store_is_busy = conn.call(|_| std::thread::sleep(Duration::from_millis(600)));
    let stop_while_claim_is_waiting = tokio::time::sleep(Duration::from_millis(200));
    let (busy, ()) = tokio::join!(
        store_is_busy,
        worker.run_with_graceful_shutdown(stop_while_claim_is_waiting)
    );
    busy.unwrap();

    assert_eq!(log.events(), ["a"]);
}

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn postgres_wait_for_connection_does_not_use_up_attempt(db: &PostgresDatabase) {
    use deadpool_postgres::tokio_postgres;

    let client = db.get().await.unwrap();
    let row = client.query_one("SELECT current_database()::text", &[]);
    let mut config: tokio_postgres::Config = std::env::var("POSTGRES_DATABASE_URL")
        .unwrap()
        .parse()
        .unwrap();
    config.dbname(row.await.unwrap().get::<_, String>(0));
    let manager = deadpool_postgres::Manager::new(config, tokio_postgres::NoTls);
    let pool = deadpool_postgres::Pool::builder(manager)
        .max_size(1)
        .build()
        .unwrap();
    let queue = PgQueue::new(pool.clone());
    queue.migrate().await.unwrap();
    let store: Arc<dyn JobStore> = Arc::new(queue);
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Ok(())));

    store
        .enqueue(NewJob {
            timeout: Duration::from_millis(100),
            ..task("a")
        })
        .await
        .unwrap();
    let only_connection = pool.get().await.unwrap();
    let signal = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        drop(only_connection);
        log.wait_until(|events| !events.is_empty()).await;
    };
    worker.run_with_graceful_shutdown(signal).await;

    assert_eq!(log.events(), ["a#1"]);
}

#[tokio::test]
async fn sqlite_wait_for_connection_does_not_use_up_attempt() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let conn = carabiner_rusqlite::AsyncConnection::new(conn);
    let queue = RusqliteQueue::new(conn.clone());
    queue.migrate().await.unwrap();
    let store: Arc<dyn JobStore> = Arc::new(queue);
    let log = Log::default();
    let worker = worker(&store, 1, recorder(&log, || Ok(())));

    store
        .enqueue(NewJob {
            timeout: Duration::from_millis(100),
            ..task("a")
        })
        .await
        .unwrap();
    let (store_is_busy, ()) = tokio::join!(
        conn.call(|_| std::thread::sleep(Duration::from_secs(1))),
        worker.run_with_graceful_shutdown(log.wait_until(|events| !events.is_empty())),
    );
    store_is_busy.unwrap();

    assert_eq!(log.events(), ["a#1"]);
}

#[tokio::test]
async fn job_whose_claim_has_expired_does_not_start() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    let conn = carabiner_rusqlite::AsyncConnection::new(conn);
    let queue = RusqliteQueue::new(conn.clone());
    queue.migrate().await.unwrap();
    let store: Arc<dyn JobStore> = Arc::new(queue);
    let log = Log::default();
    let [stalled, other] = [(); 2].map(|()| worker(&store, 1, recorder(&log, || Ok(()))));

    store
        .enqueue(NewJob {
            timeout: Duration::from_millis(100),
            ..task("a")
        })
        .await
        .unwrap();
    let stalled = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let store_is_busy = conn.call(|_| std::thread::sleep(Duration::from_millis(300)));
                let stall_while_claim_is_waiting = async {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    std::thread::sleep(Duration::from_secs(2));
                };
                let stop = tokio::time::sleep(Duration::from_secs(3));
                let (busy, (), ()) = tokio::join!(
                    store_is_busy,
                    stall_while_claim_is_waiting,
                    stalled.run_with_graceful_shutdown(stop)
                );
                busy.unwrap();
            });
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    other.run_with_graceful_shutdown(log.wait_for("a#2")).await;
    stalled.join().unwrap();

    assert_eq!(log.events(), ["a#2"]);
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
            Box::pin(async {
                Err(JobFailure::Abort {
                    cause: "failed".into(),
                })
            })
        }
    });
    store.enqueue(task("a")).await.unwrap();
    worker.run_with_graceful_shutdown(log.wait_for("a#1")).await;

    let failed = store.failed_jobs(10).await.unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(failed.len(), 1);
}
