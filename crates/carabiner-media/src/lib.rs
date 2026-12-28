//! アップロードされたファイルの保存
//!
//! `carabiner-domain` の [`Blobs`](carabiner_domain::port::Blobs) を実装する。

mod file;
mod s3;

pub use file::FileBlobs;
pub use s3::{S3Blobs, S3Settings};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;
