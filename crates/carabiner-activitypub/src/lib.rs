//! 他のサーバーと ActivityPub で連合するアダプター
//!
//! URI、inbox、署名の鍵など、プロトコルに固有の情報はこの crate だけが扱う。
//! ドメインには、このサーバーでの ID に置き換えて渡す。

mod store;
pub use store::{FederationStore, RemoteActor, Signer};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;
