//! WebFinger（[RFC 7033](https://www.rfc-editor.org/rfc/rfc7033)）で使う型

mod acct;
pub use acct::AcctUri;
mod error;
pub use error::Error;
mod jrd;
pub use jrd::{Jrd, Link};
mod percent;
mod query;
pub use query::Query;

/// 問い合わせを受け付けるパス
pub const WELL_KNOWN_PATH: &str = "/.well-known/webfinger";

/// [`Jrd`]のメディアタイプ
pub const JRD_MEDIA_TYPE: &str = "application/jrd+json";
