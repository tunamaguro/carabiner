use std::borrow::Cow;
use std::fmt;
use std::sync::{Arc, mpsc};

use tokio::sync::oneshot;

type Task = Box<dyn FnOnce(&mut rusqlite::Connection) + Send>;

enum Message {
    Run(Task),
    Close(oneshot::Sender<()>),
}

/// 専用のスレッドが保持する[`rusqlite::Connection`]への非同期のハンドル
#[derive(Debug, Clone)]
pub struct AsyncConnection {
    messages: mpsc::Sender<Message>,
    _thread: Arc<std::thread::JoinHandle<()>>,
}

impl AsyncConnection {
    /// スレッドを起動し、`conn`をそのスレッドに移す
    pub fn new(mut conn: rusqlite::Connection) -> Self {
        let (messages, queue) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("rusqlite".to_owned())
            .spawn(move || {
                for message in queue {
                    match message {
                        Message::Run(task) => task(&mut conn),
                        Message::Close(reply) => {
                            drop(conn);
                            let _ = reply.send(());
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
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(conn)));
            let _ = reply.send(result.map_err(|payload| Error::panicked(&*payload)));
        });
        let _ = self.messages.send(Message::Run(task));
        result.await.unwrap_or(Err(Error(Kind::Closed)))
    }

    /// 先に受け付けたクロージャが終わるのを待ってから、接続を閉じる
    ///
    /// ほかの`clone`が残っていても閉じる。
    pub async fn close(self) {
        let (reply, closed) = oneshot::channel();
        let _ = self.messages.send(Message::Close(reply));
        let _ = closed.await;
    }
}

/// [`AsyncConnection::call`]が失敗したときのエラー
#[derive(Debug)]
pub struct Error(Kind);

#[derive(Debug)]
enum Kind {
    Panicked(Cow<'static, str>),
    Closed,
}

impl Error {
    fn panicked(payload: &(dyn std::any::Any + Send)) -> Self {
        let message = if let Some(message) = payload.downcast_ref::<&'static str>() {
            Cow::Borrowed(*message)
        } else if let Some(message) = payload.downcast_ref::<String>() {
            Cow::Owned(message.clone())
        } else {
            Cow::Borrowed("non-string panic payload")
        };
        Self(Kind::Panicked(message))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Kind::Panicked(message) => write!(f, "the closure panicked: {message}"),
            Kind::Closed => write!(f, "the SQLite connection is closed"),
        }
    }
}

impl std::error::Error for Error {}
