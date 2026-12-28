use std::sync::{Arc, Mutex};
use std::time::Duration;

use carabiner_job_queue::{
    Attempt, Job, JobFailure, JobStore, Json, NewJob, PgQueue, RusqliteQueue, Worker,
};
use carabiner_test_db::PostgresDatabase;

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

type Handler = for<'a> fn(App, String, &'a dyn Attempt) -> BoxFuture<'a, Result<(), JobFailure>>;

/// ジョブの開始を `名前#何回目` として記録してから、テストごとの `handler` を呼ぶ
#[derive(Clone)]
struct App {
    store: Arc<dyn JobStore>,
    handler: Handler,
    events: Arc<Mutex<Vec<String>>>,
}

impl App {
    fn new(store: Arc<dyn JobStore>, handler: Handler) -> Self {
        Self {
            store,
            handler,
            events: Arc::default(),
        }
    }

    fn worker(&self, max_concurrency: usize) -> Worker<Self> {
        Worker::new(Arc::clone(&self.store), self.clone())
            .register::<Json<Task>>(max_concurrency.try_into().expect("must not be zero"))
    }

    fn push(&self, event: &str) {
        self.events.lock().unwrap().push(event.to_owned());
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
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

    async fn wait_for_failed_jobs(&self, count: usize) {
        tokio::time::timeout(Duration::from_secs(20), async {
            while self.store.failed_jobs(10).await.unwrap().len() != count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the number of failed jobs did not become the expected one");
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Task(String);

impl Job for Task {
    const QUEUE_NAME: &'static str = "task";
    type Context = App;

    async fn call(self, app: App, attempt: &dyn Attempt) -> Result<(), JobFailure> {
        app.push(&format!("{}#{}", self.0, attempt.number()));
        (app.handler)(app, self.0, attempt).await
    }
}

fn task(name: &str) -> NewJob {
    NewJob::new(Json(Task(name.to_owned()))).expect("cannot serialize the task")
}

fn keyed_task(name: &str) -> NewJob {
    NewJob {
        unique_key: Some("key".to_owned()),
        ..task(name)
    }
}

async fn sqlite() -> Arc<dyn JobStore> {
    let conn = rusqlite::Connection::open_in_memory().expect("cannot open an in-memory database");
    let queue = RusqliteQueue::new(carabiner_rusqlite::AsyncConnection::new(conn));
    queue.migrate().await.expect("cannot migrate");
    Arc::new(queue)
}

async fn postgres(db: &PostgresDatabase) -> Arc<dyn JobStore> {
    let queue = PgQueue::new((**db).clone());
    queue.migrate().await.expect("cannot migrate");
    Arc::new(queue)
}

macro_rules! test_both_stores {
    ($($name:ident,)*) => {
        mod sqlite {
            $(
                #[tokio::test]
                async fn $name() {
                    super::$name(super::sqlite().await).await;
                }
            )*
        }

        mod postgres {
            $(
                #[test_context::test_context(carabiner_test_db::PostgresDatabase)]
                #[tokio::test]
                async fn $name(db: &carabiner_test_db::PostgresDatabase) {
                    super::$name(super::postgres(db).await).await;
                }
            )*
        }
    };
}

test_both_stores! {
    concurrency_is_limited_per_job_type,
    job_waiting_for_retry_blocks_its_key,
    retry_runs_even_if_next_job_took_its_key,
    exhausted_job_is_kept_with_cause,
    heartbeat_extends_timeout,
    expired_run_cannot_affect_new_run,
    job_lost_in_last_attempt_fails,
    retry_failed_starts_over,
    delete_failed_removes_only_old_ones,
    next_run_is_the_earliest_job_of_a_registered_type,
}

async fn concurrency_is_limited_per_job_type(store: Arc<dyn JobStore>) {
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Other;

    impl Job for Other {
        const QUEUE_NAME: &'static str = "other";
        type Context = App;

        async fn call(self, app: App, _: &dyn Attempt) -> Result<(), JobFailure> {
            app.push("other");
            Ok(())
        }
    }

    let app = App::new(store, |app, _, _| {
        Box::pin(async move {
            for event in ["a#1", "b#1", "other"] {
                app.wait_for(event).await;
            }
            Ok(())
        })
    });
    let worker = app.worker(2).register::<Json<Other>>(1.try_into().unwrap());

    let other = NewJob::new(Json(Other)).unwrap();
    for job in [task("a"), task("b"), task("c"), other] {
        app.store.enqueue(job).await.unwrap();
    }
    worker.run_with_graceful_shutdown(app.wait_for("c#1")).await;

    let events = app.events();
    assert_eq!(events.len(), 4);
    assert_eq!(events[3], "c#1");
}

async fn job_waiting_for_retry_blocks_its_key(store: Arc<dyn JobStore>) {
    let app = App::new(store, |_, name, _| {
        Box::pin(async move {
            if name == "other" {
                return Ok(());
            }
            Err(JobFailure::Retry {
                after: Some(Duration::from_secs(2)),
                cause: "429".into(),
            })
        })
    });
    let worker = app.worker(1);

    app.store.enqueue(keyed_task("first")).await.unwrap();
    worker
        .run_with_graceful_shutdown(app.wait_for("first#1"))
        .await;
    app.store.enqueue(keyed_task("second")).await.unwrap();
    app.store.enqueue(task("other")).await.unwrap();
    worker
        .run_with_graceful_shutdown(app.wait_for("first#2"))
        .await;

    assert_eq!(app.events(), ["first#1", "other#1", "first#2"]);
}

async fn retry_runs_even_if_next_job_took_its_key(store: Arc<dyn JobStore>) {
    let app = App::new(store, |app, name, attempt| {
        Box::pin(async move {
            if name == "current" && attempt.number() == 1 {
                let next = NewJob {
                    delay: Duration::from_secs(2),
                    ..keyed_task("next")
                };
                app.store.enqueue(next).await?;
                return Err(JobFailure::Retry {
                    after: Some(Duration::ZERO),
                    cause: "failed after enqueueing the next".into(),
                });
            }
            Ok(())
        })
    });

    app.store.enqueue(keyed_task("current")).await.unwrap();
    app.worker(1)
        .run_with_graceful_shutdown(app.wait_for("next#1"))
        .await;

    assert_eq!(app.events(), ["current#1", "current#2", "next#1"]);
}

async fn exhausted_job_is_kept_with_cause(store: Arc<dyn JobStore>) {
    let app = App::new(store, |_, _, _| {
        Box::pin(async {
            Err(JobFailure::Retry {
                after: Some(Duration::ZERO),
                // PostgreSQL の TEXT は NUL を受け付けない
                cause: "the root\0 cause".into(),
            })
        })
    });

    let job = NewJob {
        max_attempts: 2,
        ..task("a")
    };
    app.store.enqueue(job).await.unwrap();
    app.worker(1)
        .run_with_graceful_shutdown(app.wait_for_failed_jobs(1))
        .await;

    assert_eq!(app.events(), ["a#1", "a#2"]);
    let failed = app.store.failed_jobs(10).await.unwrap();
    assert_eq!(failed[0].queue_name, "task");
    assert_eq!(failed[0].payload, br#""a""#);
    assert_eq!(failed[0].attempts, 2);
    assert!(failed[0].cause.contains("the root"), "{}", failed[0].cause);
}

async fn heartbeat_extends_timeout(store: Arc<dyn JobStore>) {
    let app = App::new(store, |app, _, attempt| {
        Box::pin(async move {
            for _ in 0..3 {
                tokio::time::sleep(Duration::from_millis(600)).await;
                attempt.heartbeat().await?;
            }
            app.push("done");
            Ok(())
        })
    });

    let job = NewJob {
        timeout: Duration::from_secs(1),
        ..task("a")
    };
    app.store.enqueue(job).await.unwrap();
    let longer_than_timeout = async {
        app.wait_for("done").await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    app.worker(2)
        .run_with_graceful_shutdown(longer_than_timeout)
        .await;

    assert_eq!(app.events(), ["a#1", "done"]);
}

async fn expired_run_cannot_affect_new_run(store: Arc<dyn JobStore>) {
    let app = App::new(store, |app, _, attempt| {
        Box::pin(async move {
            if attempt.number() == 1 {
                app.wait_for("a#2").await;
                if attempt.heartbeat().await.is_err() {
                    app.push("heartbeat failed");
                }
                return Ok(());
            }
            app.wait_for("heartbeat failed").await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            Err(JobFailure::Abort {
                cause: "from the new run".into(),
            })
        })
    });

    let job = NewJob {
        timeout: Duration::from_millis(100),
        ..task("a")
    };
    app.store.enqueue(job).await.unwrap();
    app.worker(2)
        .run_with_graceful_shutdown(app.wait_for("a#2"))
        .await;

    assert_eq!(app.events(), ["a#1", "a#2", "heartbeat failed"]);
    assert_eq!(app.store.failed_jobs(10).await.unwrap().len(), 1);
}

async fn job_lost_in_last_attempt_fails(store: Arc<dyn JobStore>) {
    let app = App::new(store, |_, _, _| Box::pin(std::future::pending()));
    let worker = app.worker(1);

    let job = NewJob {
        max_attempts: 1,
        timeout: Duration::from_millis(100),
        ..task("a")
    };
    app.store.enqueue(job).await.unwrap();
    tokio::select! {
        () = worker.run() => unreachable!(),
        () = app.wait_for("a#1") => {}
    }
    worker
        .run_with_graceful_shutdown(app.wait_for_failed_jobs(1))
        .await;

    assert_eq!(app.events(), ["a#1"]);
}

async fn retry_failed_starts_over(store: Arc<dyn JobStore>) {
    let app = App::new(store, |_, _, _| Box::pin(async { Err("failed".into()) }));
    let worker = app.worker(1);

    let job = NewJob {
        max_attempts: 1,
        ..keyed_task("a")
    };
    app.store.enqueue(job).await.unwrap();
    worker
        .run_with_graceful_shutdown(app.wait_for_failed_jobs(1))
        .await;
    let waiting_with_same_key = NewJob {
        delay: Duration::from_secs(3600),
        ..keyed_task("next")
    };
    app.store.enqueue(waiting_with_same_key).await.unwrap();

    let id = app.store.failed_jobs(1).await.unwrap()[0].id;
    assert!(app.store.retry_failed(id).await.unwrap());
    assert!(!app.store.retry_failed(id).await.unwrap());
    worker
        .run_with_graceful_shutdown(app.wait_for_failed_jobs(1))
        .await;

    assert_eq!(app.events(), ["a#1", "a#1"]);
}

async fn delete_failed_removes_only_old_ones(store: Arc<dyn JobStore>) {
    let app = App::new(store, |_, _, _| Box::pin(async { Err("failed".into()) }));

    let job = NewJob {
        max_attempts: 1,
        ..task("a")
    };
    app.store.enqueue(job).await.unwrap();
    app.worker(1)
        .run_with_graceful_shutdown(app.wait_for_failed_jobs(1))
        .await;

    let hour = Duration::from_secs(3600);
    app.store.delete_failed(hour).await.unwrap();
    assert_eq!(app.store.failed_jobs(10).await.unwrap().len(), 1);
    app.store.delete_failed(Duration::ZERO).await.unwrap();
    assert!(app.store.failed_jobs(10).await.unwrap().is_empty());
}

#[tokio::test]
async fn aborted_or_undecodable_job_is_not_retried() {
    let app = App::new(sqlite().await, |_, _, _| {
        Box::pin(async {
            Err(JobFailure::Abort {
                cause: "410".into(),
            })
        })
    });

    let undecodable = NewJob {
        payload: b"{".to_vec(),
        ..task("undecodable")
    };
    for job in [task("aborted"), undecodable] {
        app.store.enqueue(job).await.unwrap();
    }
    app.worker(1)
        .run_with_graceful_shutdown(app.wait_for_failed_jobs(2))
        .await;

    assert_eq!(app.events(), ["aborted#1"]);
}

#[tokio::test]
async fn panic_is_a_failure() {
    let app = App::new(sqlite().await, |_, _, _| Box::pin(async { panic!("boom") }));

    let job = NewJob {
        max_attempts: 1,
        ..task("a")
    };
    app.store.enqueue(job).await.unwrap();
    app.worker(1)
        .run_with_graceful_shutdown(app.wait_for_failed_jobs(1))
        .await;

    let failed = app.store.failed_jobs(10).await.unwrap();
    assert!(failed[0].cause.contains("boom"), "{}", failed[0].cause);
}

#[test_context::test_context(PostgresDatabase)]
#[tokio::test]
async fn concurrent_workers_run_each_job_once(db: &PostgresDatabase) {
    let app = App::new(postgres(db).await, |_, _, _| Box::pin(async { Ok(()) }));
    let names: Vec<_> = (100..300).map(|i| i.to_string()).collect();
    for name in &names {
        app.store.enqueue(task(name)).await.unwrap();
    }

    let workers = [(); 2].map(|()| {
        let app = app.clone();
        tokio::spawn(async move {
            app.worker(1)
                .run_with_graceful_shutdown(app.wait_for("299#1"))
                .await;
        })
    });
    for worker in workers {
        worker.await.unwrap();
    }

    let mut events = app.events();
    events.sort();
    let once: Vec<_> = names.iter().map(|name| format!("{name}#1")).collect();
    assert_eq!(events, once);
}

#[test_context::test_context(PostgresDatabase)]
#[tokio::test]
async fn job_that_absorbed_registration_starts_after_commit(db: &PostgresDatabase) {
    let app = App::new(postgres(db).await, |_, _, _| Box::pin(async { Ok(()) }));
    let worker = app.worker(1);
    let mut client = db.get().await.unwrap();

    app.store.enqueue(keyed_task("waiting")).await.unwrap();
    let tx = client.transaction().await.unwrap();
    PgQueue::enqueue_tx(&tx, keyed_task("absorbed"))
        .await
        .unwrap();
    app.store.enqueue(task("other")).await.unwrap();
    worker
        .run_with_graceful_shutdown(app.wait_for("other#1"))
        .await;
    tx.commit().await.unwrap();
    worker
        .run_with_graceful_shutdown(app.wait_for("waiting#1"))
        .await;

    assert_eq!(app.events(), ["other#1", "waiting#1"]);
}

async fn next_run_is_the_earliest_job_of_a_registered_type(store: Arc<dyn JobStore>) {
    let app = App::new(store, |_, _, _| Box::pin(async { Ok(()) }));
    let worker = app.worker(1);
    let other_type = NewJob {
        queue_name: "other",
        ..task("other")
    };
    app.store.enqueue(other_type).await.unwrap();
    assert_eq!(worker.next_run_in().await.unwrap(), None);

    for (name, delay) in [("later", 60), ("soon", 30)] {
        let job = NewJob {
            delay: Duration::from_secs(delay),
            ..task(name)
        };
        app.store.enqueue(job).await.unwrap();
    }
    let next = worker.next_run_in().await.unwrap().unwrap();
    assert!(next > Duration::from_secs(20) && next <= Duration::from_secs(30));

    app.store.enqueue(task("now")).await.unwrap();
    assert_eq!(worker.next_run_in().await.unwrap(), Some(Duration::ZERO));
}
