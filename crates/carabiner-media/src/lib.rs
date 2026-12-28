//! アップロードされたファイルの加工と保存
//!
//! `carabiner-domain` の [`MediaCleaner`](carabiner_domain::port::MediaCleaner) と
//! [`Blobs`](carabiner_domain::port::Blobs) を実装する。

mod cleaner;
mod file;
mod s3;

pub use cleaner::MetadataCleaner;
pub use file::FileBlobs;
pub use s3::{S3Blobs, S3Settings};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;
