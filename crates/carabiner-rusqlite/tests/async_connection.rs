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

struct PanicOnDrop;

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        panic!("panic in drop");
    }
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
async fn calls_run_in_order() {
    let db = open();

    tokio::join!(insert(&db, 1), insert(&db, 2), insert(&db, 3));

    assert_eq!(ids(&db).await, [1, 2, 3]);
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

    let result = db
        .call(|conn| {
            let tx = conn.transaction().expect("cannot begin a transaction");
            tx.execute("INSERT INTO runs VALUES (1)", [])
                .expect("cannot insert the row");
            panic!("panic in the closure");
        })
        .await;
    assert!(result.is_err());

    insert(&db, 2).await;
    assert_eq!(ids(&db).await, [2]);
}

#[tokio::test]
async fn panic_while_dropping_a_value_leaves_the_connection_usable() {
    let db = open();

    let result = db.call(|_| std::panic::panic_any(PanicOnDrop)).await;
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

    close.await.unwrap();
    paused.call.await.expect("the accepted call must finish");
}

#[tokio::test]
async fn call_fails_after_close() {
    let db = open();

    db.clone().close().await.unwrap();

    assert!(db.call(|_| ()).await.is_err());
}

#[tokio::test]
async fn closing_a_closed_connection_succeeds() {
    let db = open();

    db.clone().close().await.unwrap();

    db.close().await.unwrap();
}

#[tokio::test]
async fn calls_waiting_behind_close_fail_even_if_a_drop_panics() {
    let db = open();
    let paused = start_paused_insert(&db, 1).await;
    let value = PanicOnDrop;

    let waiting = async {
        tokio::join!(
            db.clone().close(),
            db.call(move |_| drop(value)),
            db.call(|_| ()),
            async { paused.resume.send(()).unwrap() },
        )
    };
    let (closed, first, second, ()) =
        tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
            .await
            .expect("every call must return");

    assert!(closed.is_ok());
    assert!(first.is_err());
    assert!(second.is_err());
}

#[tokio::test]
async fn close_reports_a_failure() {
    let db = open();
    db.call(|conn| std::mem::forget(conn.prepare("SELECT id FROM runs").unwrap()))
        .await
        .unwrap();

    assert!(db.close().await.is_err());
}

#[test]
fn dropping_the_last_handle_closes_the_connection() {
    let path = concat!(env!("CARGO_TARGET_TMPDIR"), "/dropping_the_last_handle.db");
    let _ = std::fs::remove_file(path);
    let conn = rusqlite::Connection::open(path).expect("cannot open the database");
    // 接続を閉じるまで、ほかの接続は書き込めない
    conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; CREATE TABLE runs (id INT)")
        .expect("cannot lock the database");
    let other = rusqlite::Connection::open(path).expect("cannot open the database");
    other
        .busy_timeout(std::time::Duration::from_secs(5))
        .expect("cannot set the timeout");

    drop(AsyncConnection::new(conn));

    other
        .execute("INSERT INTO runs VALUES (1)", [])
        .expect("the first connection must be closed");
}
