use std::time::{Duration, Instant};

use carabiner_jobs::{Client, Driver, InsertOpts, Job, JobArgs, Worker, WorkerOptions, Workers};
use carabiner_test_db::{PostgresDatabase, RusqliteDatabase};
use test_context::test_context;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

type WorkResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

const OPTIONS: WorkerOptions = WorkerOptions {
    concurrency: 1,
    timeout: Duration::from_secs(30),
    max_attempts: 5,
};

/// 指定した時間だけ何も届かないことを確かめるときの待ち時間。1回目の再実行までの1秒より長くする
const QUIET: Duration = Duration::from_secs(3);

#[derive(serde::Serialize, serde::Deserialize)]
struct Echo(String);

impl JobArgs for Echo {
    const KIND: &'static str = "echo";
}

/// 受け取った引数を送る
struct EchoWorker(UnboundedSender<String>);

impl Worker for EchoWorker {
    type Args = Echo;

    async fn work(&self, job: Job<Echo>) -> WorkResult {
        self.0.send(job.args.0)?;
        Ok(())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
enum FirstAttempt {
    Error,
    Panic,
    Hang,
}

impl JobArgs for FirstAttempt {
    const KIND: &'static str = "first_attempt";
}

/// 何回目の実行かを送り、1回目だけ引数のとおりに失敗する
struct FirstAttemptWorker(UnboundedSender<u32>);

impl Worker for FirstAttemptWorker {
    type Args = FirstAttempt;

    async fn work(&self, job: Job<FirstAttempt>) -> WorkResult {
        self.0.send(job.attempt)?;
        if job.attempt > 1 {
            return Ok(());
        }
        match job.args {
            FirstAttempt::Error => Err("the first attempt fails".into()),
            FirstAttempt::Panic => panic!("the first attempt panics"),
            FirstAttempt::Hang => std::future::pending().await,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Gated;

impl JobArgs for Gated {
    const KIND: &'static str = "gated";
}

/// 始まったことを送り、許可が出るまで終わらない
struct GatedWorker {
    started: UnboundedSender<()>,
    gate: std::sync::Arc<tokio::sync::Semaphore>,
}

impl Worker for GatedWorker {
    type Args = Gated;

    async fn work(&self, _: Job<Gated>) -> WorkResult {
        self.started.send(())?;
        self.gate.acquire().await?.forget();
        Ok(())
    }
}

async fn recv<T>(receiver: &mut UnboundedReceiver<T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), receiver.recv())
        .await
        .expect("no job ran in time")
        .expect("the worker is gone")
}

async fn assert_quiet<T>(receiver: &mut UnboundedReceiver<T>) {
    assert!(
        tokio::time::timeout(QUIET, receiver.recv()).await.is_err(),
        "a job ran unexpectedly"
    );
}

async fn runs_a_job_once_with_its_args(client: Client) {
    let (sender, mut ran) = unbounded_channel();
    let args = Echo("改行\nとNUL\0を含む".to_owned());
    client.insert(&args, InsertOpts::default()).await.unwrap();

    let _runner = client.start(Workers::new().add(EchoWorker(sender), OPTIONS));

    assert_eq!(recv(&mut ran).await, args.0);
    assert_quiet(&mut ran).await;
}

async fn runs_a_delayed_job_after_the_delay(client: Client) {
    let (sender, mut ran) = unbounded_channel();
    let _runner = client.start(Workers::new().add(EchoWorker(sender), OPTIONS));
    let delay = Duration::from_secs(2);
    let inserted_at = Instant::now();

    client
        .insert(&Echo("delayed".to_owned()), InsertOpts { delay })
        .await
        .unwrap();

    recv(&mut ran).await;
    // DBの時刻はミリ秒に丸められる
    assert!(inserted_at.elapsed() >= delay - Duration::from_millis(5));
}

async fn limits_concurrency_for_each_kind(client: Client) {
    let (started, mut on_started) = unbounded_channel();
    let (sender, mut echoed) = unbounded_channel();
    let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
    for _ in 0..3 {
        client.insert(&Gated, InsertOpts::default()).await.unwrap();
    }
    let gated = GatedWorker {
        started,
        gate: gate.clone(),
    };
    let two_at_once = WorkerOptions {
        concurrency: 2,
        ..OPTIONS
    };

    let _runner = client.start(
        Workers::new()
            .add(gated, two_at_once)
            .add(EchoWorker(sender), OPTIONS),
    );

    recv(&mut on_started).await;
    recv(&mut on_started).await;
    assert_quiet(&mut on_started).await;

    client
        .insert(&Echo("other kind".to_owned()), InsertOpts::default())
        .await
        .unwrap();
    recv(&mut echoed).await;

    gate.add_permits(1);
    recv(&mut on_started).await;
}

async fn retries_after(client: Client, first_attempt: FirstAttempt) {
    let (sender, mut attempts) = unbounded_channel();
    client
        .insert(&first_attempt, InsertOpts::default())
        .await
        .unwrap();
    let options = WorkerOptions {
        timeout: Duration::from_millis(500),
        ..OPTIONS
    };

    let _runner = client.start(Workers::new().add(FirstAttemptWorker(sender), options));

    assert_eq!(recv(&mut attempts).await, 1);
    assert_eq!(recv(&mut attempts).await, 2);
}

async fn retries_after_an_error(client: Client) {
    retries_after(client, FirstAttempt::Error).await;
}

async fn retries_after_a_panic(client: Client) {
    retries_after(client, FirstAttempt::Panic).await;
}

async fn retries_after_a_timeout(client: Client) {
    retries_after(client, FirstAttempt::Hang).await;
}

async fn stops_retrying_at_max_attempts(client: Client) {
    let (sender, mut attempts) = unbounded_channel();
    client
        .insert(&FirstAttempt::Error, InsertOpts::default())
        .await
        .unwrap();
    let options = WorkerOptions {
        max_attempts: 1,
        ..OPTIONS
    };

    let _runner = client.start(Workers::new().add(FirstAttemptWorker(sender), options));

    assert_eq!(recv(&mut attempts).await, 1);
    assert_quiet(&mut attempts).await;
}

async fn reruns_a_job_after_its_runner_is_dropped(client: Client) {
    let (sender, mut attempts) = unbounded_channel();
    client
        .insert(&FirstAttempt::Hang, InsertOpts::default())
        .await
        .unwrap();
    let options = WorkerOptions {
        timeout: Duration::from_secs(1),
        ..OPTIONS
    };
    let interrupted =
        client.start(Workers::new().add(FirstAttemptWorker(sender.clone()), options.clone()));
    assert_eq!(recv(&mut attempts).await, 1);

    drop(interrupted);
    let _runner = client.start(Workers::new().add(FirstAttemptWorker(sender), options));

    assert_quiet(&mut attempts).await;
    assert_eq!(recv(&mut attempts).await, 2);
}

async fn stop_waits_for_running_jobs(client: Client) {
    let (started, mut on_started) = unbounded_channel();
    let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
    for _ in 0..2 {
        client.insert(&Gated, InsertOpts::default()).await.unwrap();
    }
    let gated = GatedWorker {
        started,
        gate: gate.clone(),
    };
    let runner = client.start(Workers::new().add(gated, OPTIONS));
    recv(&mut on_started).await;

    let mut stopping = tokio::spawn(runner.stop());
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut stopping)
            .await
            .is_err(),
        "stopped while a job was running"
    );
    gate.add_permits(1);

    stopping.await.unwrap();
    assert!(
        on_started.try_recv().is_err(),
        "a new job started while stopping"
    );
}

async fn postgres_client(db: &PostgresDatabase) -> Client {
    let mut conn = db.get().await.unwrap();
    carabiner_jobs::postgres::migrate(&mut conn).await.unwrap();
    Client::new(Driver::postgres((**db).clone()))
}

fn sqlite_connection() -> carabiner_rusqlite::AsyncConnection {
    let RusqliteDatabase(mut conn) = <RusqliteDatabase as test_context::TestContext>::setup();
    carabiner_jobs::sqlite::migrate(&mut conn).unwrap();
    carabiner_rusqlite::AsyncConnection::new(conn)
}

macro_rules! on_both_databases {
    ($($name:ident),* $(,)?) => {
        mod postgres {
            use super::*;
            $(
                #[test_context(PostgresDatabase)]
                #[tokio::test]
                async fn $name(db: &PostgresDatabase) {
                    super::$name(postgres_client(db).await).await;
                }
            )*
        }

        mod sqlite {
            use super::*;
            $(
                #[tokio::test]
                async fn $name() {
                    super::$name(Client::new(Driver::sqlite(sqlite_connection()))).await;
                }
            )*
        }
    };
}

on_both_databases!(
    runs_a_job_once_with_its_args,
    runs_a_delayed_job_after_the_delay,
    limits_concurrency_for_each_kind,
    retries_after_an_error,
    retries_after_a_panic,
    retries_after_a_timeout,
    stops_retrying_at_max_attempts,
    reruns_a_job_after_its_runner_is_dropped,
    stop_waits_for_running_jobs,
);

#[test_context(PostgresDatabase)]
#[tokio::test]
async fn postgres_insert_tx_follows_the_transaction(db: &PostgresDatabase) {
    let client = postgres_client(db).await;
    let (sender, mut ran) = unbounded_channel();
    let _runner = client.start(Workers::new().add(EchoWorker(sender), OPTIONS));
    let mut conn = db.get().await.unwrap();

    let tx = conn.transaction().await.unwrap();
    let args = Echo("rolled back".to_owned());
    carabiner_jobs::postgres::insert_tx(&tx, &args, InsertOpts::default())
        .await
        .unwrap();
    tx.rollback().await.unwrap();

    let tx = conn.transaction().await.unwrap();
    let args = Echo("committed".to_owned());
    carabiner_jobs::postgres::insert_tx(&tx, &args, InsertOpts::default())
        .await
        .unwrap();
    assert_quiet(&mut ran).await;
    tx.commit().await.unwrap();

    assert_eq!(recv(&mut ran).await, "committed");
    assert_quiet(&mut ran).await;
}

#[tokio::test]
async fn sqlite_insert_tx_follows_the_transaction() {
    let conn = sqlite_connection();
    let client = Client::new(Driver::sqlite(conn.clone()));
    let (sender, mut ran) = unbounded_channel();
    let _runner = client.start(Workers::new().add(EchoWorker(sender), OPTIONS));

    conn.call(|conn| {
        let tx = conn.transaction().unwrap();
        let args = Echo("rolled back".to_owned());
        carabiner_jobs::sqlite::insert_tx(&tx, &args, InsertOpts::default()).unwrap();
        tx.rollback().unwrap();

        let tx = conn.transaction().unwrap();
        let args = Echo("committed".to_owned());
        carabiner_jobs::sqlite::insert_tx(&tx, &args, InsertOpts::default()).unwrap();
        tx.commit().unwrap();
    })
    .await
    .unwrap();

    assert_eq!(recv(&mut ran).await, "committed");
    assert_quiet(&mut ran).await;
}

#[test_context(PostgresDatabase)]
#[tokio::test(flavor = "multi_thread")]
async fn postgres_runners_never_share_a_job(db: &PostgresDatabase) {
    let client = postgres_client(db).await;
    let (sender, mut ran) = unbounded_channel();
    let mut expected: Vec<String> = (0..500).map(|i| format!("{i:03}")).collect();
    for name in &expected {
        client
            .insert(&Echo(name.clone()), InsertOpts::default())
            .await
            .unwrap();
    }
    let options = WorkerOptions {
        concurrency: 8,
        ..OPTIONS
    };

    let _runners: Vec<_> = (0..4)
        .map(|_| client.start(Workers::new().add(EchoWorker(sender.clone()), options.clone())))
        .collect();

    let mut actual = Vec::new();
    for _ in 0..expected.len() {
        actual.push(recv(&mut ran).await);
    }
    actual.sort();
    expected.sort();
    assert_eq!(actual, expected);
    assert_quiet(&mut ran).await;
}
