//! NodeInfo（[仕様](https://nodeinfo.diaspora.software/protocol.html)）で使う型

mod document;
pub use document::{Metadata, NodeInfo, Services, Software, Usage, Users};
mod version;
pub use version::Version;

/// [`NodeInfo`]のURLを知らせるパス
///
/// 応答はWebFingerと同じJRDで、[`Version::rel`]のリンクが[`NodeInfo`]を指す。
pub const WELL_KNOWN_PATH: &str = "/.well-known/nodeinfo";
