use std::any::Any;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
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
                    // `call`が受け止めないpanic（戻り値のdropなど）でスレッドが終わると、
                    // 以後の呼び出しがすべて失敗する
                    let _ = catch_unwind(AssertUnwindSafe(|| task(&mut conn)));
                }
            })
            .expect("cannot spawn the SQLite thread");
        Self {
            tasks,
            _thread: Arc::new(thread),
        }
    }

    /// 接続を保持するスレッドで`f`を実行し、その戻り値を`Ok`で返す
    ///
    /// Futureを途中でdropすると、まだ始まっていない`f`は実行しない。
    /// 始まっていれば最後まで実行し、戻り値を捨てる。ただし、プロセスが終わると途中で止まる。
    ///
    /// # Errors
    ///
    /// `f`がpanicするなどして戻り値を得られないと、エラーを返す。接続はその後も使える。
    pub async fn call<F, R>(&self, f: F) -> Result<R, Error>
    where
        F: FnOnce(&mut rusqlite::Connection) -> R + Send + 'static,
        R: Send + 'static,
    {
        let (reply, result) = oneshot::channel();
        let task: Task = Box::new(move |conn| {
            if reply.is_closed() {
                return;
            }
            let outcome = catch_unwind(AssertUnwindSafe(|| f(conn))).map_err(Error::panicked);
            let _ = reply.send(outcome);
        });
        self.tasks.send(task).map_err(|_| Error(Kind::NoReply))?;
        result.await.unwrap_or(Err(Error(Kind::NoReply)))
    }
}

/// [`AsyncConnection::call`]がクロージャの戻り値を返せなかったときのエラー
#[derive(Debug)]
pub struct Error(Kind);

#[derive(Debug)]
enum Kind {
    /// panicのメッセージ。文字列でなければ`None`
    Panicked(Option<String>),
    NoReply,
}

impl Error {
    fn panicked(payload: Box<dyn Any + Send>) -> Self {
        let message = payload
            .downcast::<String>()
            .map(|message| *message)
            .or_else(|payload| {
                payload
                    .downcast::<&str>()
                    .map(|message| message.to_string())
            })
            .ok();
        Self(Kind::Panicked(message))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Kind::Panicked(Some(message)) => write!(f, "the closure panicked: {message}"),
            Kind::Panicked(None) => write!(f, "the closure panicked"),
            Kind::NoReply => write!(f, "the SQLite thread did not return a result"),
        }
    }
}

impl std::error::Error for Error {}
