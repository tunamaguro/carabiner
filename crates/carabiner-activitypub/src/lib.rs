//! 他のサーバーと ActivityPub で連合するアダプター
//!
//! URI、inbox、署名の鍵など、プロトコルに固有の情報はこの crate だけが扱う。
//! ドメインには、このサーバーでの ID に置き換えて渡す。
//!
//! [`Client`] は他のサーバーに問い合わせ、[`Server`] は他のサーバーからの要求に答える。

mod announce;
mod client;
pub use client::{Client, ClientConfig};
mod html;
mod inbox;
mod server;
pub use server::Server;
mod signature;
mod store;
pub use store::{FederationStore, ReceivedActivity, RemoteActor, Signer};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// ActivityStreams の語彙で、すべての人を表す宛先
const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
