use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use tokio::sync::oneshot;

type Task = Box<dyn FnOnce(&mut rusqlite::Connection) + Send>;

/// 専用のスレッドが保持する[`rusqlite::Connection`]への非同期のハンドル
///
/// `clone`しても接続は増えず、同じスレッドに処理を送る。
#[derive(Debug, Clone)]
pub struct AsyncConnection {
    tasks: mpsc::Sender<Task>,
    /// dropで`join`するとtokioのスレッドを止めるため、保持するだけにする
    _thread: Arc<JoinHandle<()>>,
}

impl AsyncConnection {
    /// スレッドを起動し、`conn`をそのスレッドに移す
    ///
    /// # Panics
    ///
    /// スレッドを起動できないときにpanicする。
    pub fn new(mut conn: rusqlite::Connection) -> Self {
        let (tasks, queue) = mpsc::channel::<Task>();
        let thread = std::thread::Builder::new()
            .name("rusqlite".to_owned())
            .spawn(move || {
                for task in queue {
                    task(&mut conn);
                }
            })
            .expect("cannot spawn the SQLite thread");
        Self {
            tasks,
            _thread: Arc::new(thread),
        }
    }

    /// 接続を保持するスレッドで`f`を実行し、その戻り値を返す
    ///
    /// Futureを途中でdropすると、まだ始まっていない`f`は実行しない。
    /// 始まっていれば最後まで実行し、戻り値を捨てる。
    ///
    /// # Panics
    ///
    /// `f`がpanicすると、同じ内容でpanicする。接続はその後も使える。
    pub async fn call<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut rusqlite::Connection) -> R + Send + 'static,
        R: Send + 'static,
    {
        let (reply, result) = oneshot::channel();
        let task: Task = Box::new(move |conn| {
            if reply.is_closed() {
                return;
            }
            // panicでスレッドが終わると、以後の呼び出しがすべて失敗する
            let outcome = catch_unwind(AssertUnwindSafe(|| f(conn)));
            let _ = reply.send(outcome);
        });
        self.tasks
            .send(task)
            .expect("the SQLite thread runs while a handle exists");
        match result.await.expect("the SQLite thread always replies") {
            Ok(value) => value,
            Err(payload) => resume_unwind(payload),
        }
    }
}
