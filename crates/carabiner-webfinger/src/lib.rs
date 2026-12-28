#![doc = include_str!("../README.md")]

mod acct;
pub use acct::AcctUri;
mod error;
pub use error::Error;
mod jrd;
pub use jrd::{Jrd, Link};
mod percent;
mod query;
pub use query::Query;

pub const WELL_KNOWN_PATH: &str = "/.well-known/webfinger";

pub const JRD_MEDIA_TYPE: &str = "application/jrd+json";
