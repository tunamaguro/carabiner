use std::sync::Arc;

use crate::port;

/// 一つの carabiner のサーバー。利用者と他のサーバーからの操作を受け付ける。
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
    pub password_hasher: Arc<dyn port::PasswordHasher>,
    pub clock: Arc<dyn port::Clock>,
    pub random: Arc<dyn port::Random>,
}

impl Instance {
    pub fn new(ports: Ports) -> Self {
        Self { ports }
    }
}
