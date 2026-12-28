use std::sync::Arc;

use crate::port;

/// 一つの carabiner のサーバー。利用者と他のサーバーからの操作を受け付ける。
///
/// `receive_` で始まる操作は、他のサーバーで起きたことを受け取る。受け入れない内容は無視し、エラーにしない。
/// 同じ内容を二度受け取っても、一度だけ受け取ったときと同じ結果になる。
#[derive(Clone)]
pub struct Instance {
    pub(crate) ports: Ports,
}

/// [`Instance`] が使う外部の仕組みと設定
#[derive(Clone)]
pub struct Ports {
    /// このインスタンスのホスト
    pub host: crate::Host,
    pub store: Arc<dyn port::Store>,
    pub directory: Arc<dyn port::Directory>,
    pub media_cleaner: Arc<dyn port::MediaCleaner>,
    pub blobs: Arc<dyn port::Blobs>,
    /// `None` なら、メールの要る登録方式を選べない
    pub mailer: Option<Arc<dyn port::Mailer>>,
    pub password_hasher: Arc<dyn port::PasswordHasher>,
    pub clock: Arc<dyn port::Clock>,
    pub random: Arc<dyn port::Random>,
}

impl Instance {
    pub fn new(ports: Ports) -> Self {
        Self { ports }
    }
}
