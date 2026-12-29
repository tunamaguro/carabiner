//! NodeInfo（[仕様](https://nodeinfo.diaspora.software/protocol.html)）で使う型

mod document;
pub use document::{Metadata, NodeInfo, Services, Software, Usage, Users};
mod version;
pub use version::Version;

/// ここで答えるJRDに、[`NodeInfo`]のURLを[`Version::rel`]のリンクとして入れる
pub const WELL_KNOWN_PATH: &str = "/.well-known/nodeinfo";
