use std::any::Any;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use tokio::sync::oneshot;

type Task = Box<dyn FnOnce(&mut rusqlite::Connection) + Send>;

enum Message {
    Run(Task),
    Close(oneshot::Sender<rusqlite::Result<()>>),
}

/// 専用のスレッドが保持する[`rusqlite::Connection`]への非同期のハンドル
///
/// `clone`しても接続は増えず、同じスレッドに処理を送る。
#[derive(Debug, Clone)]
pub struct AsyncConnection {
    messages: mpsc::Sender<Message>,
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
        let (messages, queue) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("rusqlite".to_owned())
            .spawn(move || {
                for message in queue {
                    match message {
                        Message::Run(task) => {
                            // 戻り値のdropなどがpanicしてスレッドが終わると、
                            // 以後の`call`がすべて失敗する
                            let _ = catch_unwind(AssertUnwindSafe(|| task(&mut conn)));
                        }
                        Message::Close(reply) => {
                            let _ = reply.send(conn.close().map_err(|(_, e)| e));
                            return;
                        }
                    }
                }
            })
            .expect("cannot spawn the SQLite thread");
        Self {
            messages,
            _thread: Arc::new(thread),
        }
    }

    /// 接続を保持するスレッドで`f`を実行し、その戻り値を`Ok`で返す
    ///
    /// Futureを途中でdropすると、まだ始まっていない`f`は実行しない。
    /// すでに始まった`f`は最後まで実行し、戻り値を捨てる。
    ///
    /// プロセスが終わると、実行中の`f`は打ち切られる。終了前に[`close`](Self::close)を呼ぶ。
    ///
    /// # Errors
    ///
    /// - `f`がpanicしたとき。接続はその後も使える。
    /// - 接続を[`close`](Self::close)で閉じた後に呼んだとき。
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
            match catch_unwind(AssertUnwindSafe(|| f(conn))) {
                Ok(value) => {
                    let _ = reply.send(Ok(value));
                }
                Err(payload) => {
                    let _ = reply.send(Err(Error::panicked(&*payload)));
                }
            }
        });
        self.messages
            .send(Message::Run(task))
            .map_err(|_| Error(Kind::Closed))?;
        result.await.unwrap_or(Err(Error(Kind::Closed)))
    }

    /// 先に受け付けたクロージャが終わるのを待ってから、接続を閉じる
    ///
    /// ほかの`clone`が残っていても閉じる。すでに閉じていれば、何もせず`Ok`を返す。
    ///
    /// # Errors
    ///
    /// SQLiteが接続を閉じるのに失敗したとき。
    pub async fn close(self) -> Result<(), Error> {
        let (reply, result) = oneshot::channel();
        if self.messages.send(Message::Close(reply)).is_err() {
            return Ok(());
        }
        // 返信がないのは、先に送られた`Close`でスレッドが終わったとき
        result
            .await
            .unwrap_or(Ok(()))
            .map_err(|e| Error(Kind::Close(e)))
    }
}

/// [`AsyncConnection`]の操作が失敗したときのエラー
#[derive(Debug)]
pub struct Error(Kind);

#[derive(Debug)]
enum Kind {
    /// panicのメッセージ。文字列でなければ`None`
    Panicked(Option<String>),
    Closed,
    Close(rusqlite::Error),
}

impl Error {
    fn panicked(payload: &(dyn Any + Send)) -> Self {
        let message = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()));
        Self(Kind::Panicked(message))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Kind::Panicked(Some(message)) => write!(f, "the closure panicked: {message}"),
            Kind::Panicked(None) => write!(f, "the closure panicked"),
            Kind::Closed => write!(f, "the SQLite connection is closed"),
            Kind::Close(_) => write!(f, "cannot close the SQLite connection"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.0 {
            Kind::Close(e) => Some(e),
            Kind::Panicked(_) | Kind::Closed => None,
        }
    }
}
