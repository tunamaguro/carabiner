//! carabiner のドメイン
//!
//! マイクロブログの規則と、利用者や他のサーバーから受ける操作を持つ。操作は [`Instance`] のメソッドである。
//!
//! DB、通信、連合のプロトコルなどの外部の仕組みは、[`port`] の trait を実装して外側から渡す。
//! この crate は、それらの型や形式を一切知らない。

mod account;
pub use account::{Account, AccountId, AccountQuery, Handle, Host, Role, User, Username};
mod error;
pub use error::{Error, Failure, Rejection};
mod event;
pub use event::Event;
mod follow;
pub use follow::{Follow, FollowId, FollowState};
mod instance;
pub use instance::{Instance, Ports};
pub mod port;
mod post;
pub use post::{Draft, Post, PostId, PostView, Visibility};
mod text;
pub use text::{RichText, Span, SpanKind, WebUrl};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 作った時刻の順に並ぶ ID の型を定義する
///
/// 上位 47 ビットが UNIX 時刻のミリ秒、下位 16 ビットが乱数である。
macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(i64);

        impl $name {
            pub fn new(at: std::time::SystemTime, random: &dyn crate::port::Random) -> Self {
                let millis = at
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.as_millis());
                let mut low = [0; 2];
                random.fill(&mut low);
                let high = i64::try_from(millis).unwrap_or(i64::MAX).min(i64::MAX >> 16);
                Self(high << 16 | i64::from(u16::from_be_bytes(low)))
            }

            pub fn from_i64(id: i64) -> Self {
                Self(id)
            }

            pub fn as_i64(self) -> i64 {
                self.0
            }
        }
    };
}
use define_id;
