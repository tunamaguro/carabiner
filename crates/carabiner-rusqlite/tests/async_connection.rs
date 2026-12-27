use std::sync::mpsc;

use carabiner_rusqlite::AsyncConnection;

fn open() -> AsyncConnection {
    let conn = rusqlite::Connection::open_in_memory().expect("cannot open an in-memory database");
    conn.execute_batch("CREATE TABLE runs (id INT)")
        .expect("cannot create the table");
    AsyncConnection::new(conn)
}

async fn insert(db: &AsyncConnection, id: i64) {
    db.call(move |conn| conn.execute("INSERT INTO runs VALUES (?1)", [id]))
        .await
        .expect("the closure must not panic")
        .expect("cannot insert the row");
}

async fn ids(db: &AsyncConnection) -> Vec<i64> {
    db.call(|conn| {
        conn.prepare("SELECT id FROM runs ORDER BY rowid")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()
    })
    .await
    .expect("the closure must not panic")
    .expect("cannot read ids")
}

struct PausedInsert {
    call: tokio::task::JoinHandle<()>,
    resume: mpsc::Sender<()>,
}

async fn start_paused_insert(db: &AsyncConnection, id: i64) -> PausedInsert {
    let (started, on_started) = tokio::sync::oneshot::channel();
    let (resume, on_resume) = mpsc::channel();
    let db = db.clone();
    let call = tokio::spawn(async move {
        db.call(move |conn| {
            started.send(()).expect("the test must wait for the start");
            on_resume.recv().expect("the test must resume the call");
            conn.execute("INSERT INTO runs VALUES (?1)", [id])
                .expect("cannot insert the row");
        })
        .await
        .expect("the closure must not panic");
    });
    on_started.await.expect("the call must start");
    PausedInsert { call, resume }
}

#[tokio::test]
async fn started_call_finishes_after_its_future_is_dropped() {
    let db = open();
    let paused = start_paused_insert(&db, 1).await;

    paused.call.abort();
    assert!(paused.call.await.unwrap_err().is_cancelled());
    paused.resume.send(()).unwrap();

    assert_eq!(ids(&db).await, [1]);
}

#[tokio::test]
async fn waiting_call_is_skipped_after_its_future_is_dropped() {
    let db = open();
    let paused = start_paused_insert(&db, 1).await;

    tokio::select! {
        biased;
        () = insert(&db, 2) => panic!("the call must wait for the paused one"),
        () = std::future::ready(()) => {}
    }
    paused.resume.send(()).unwrap();

    assert_eq!(ids(&db).await, [1]);
}

#[tokio::test]
async fn panic_becomes_an_error_and_leaves_the_connection_usable() {
    let db = open();

    let result = db.call(|_| panic!("panic in the closure")).await;
    assert!(result.is_err());

    insert(&db, 1).await;
    assert_eq!(ids(&db).await, [1]);
}

#[tokio::test]
async fn close_waits_for_accepted_calls() {
    let db = open();
    let paused = start_paused_insert(&db, 1).await;

    let mut close = std::pin::pin!(db.close());
    tokio::select! {
        biased;
        _ = &mut close => panic!("close must wait for the paused call"),
        () = std::future::ready(()) => {}
    }
    paused.resume.send(()).unwrap();

    close.await;
    paused.call.await.expect("the accepted call must finish");
}

#[tokio::test]
async fn call_fails_after_close() {
    let db = open();

    db.clone().close().await;

    assert!(db.call(|_| ()).await.is_err());
}
