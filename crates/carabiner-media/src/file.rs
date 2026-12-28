use std::io::Write as _;

use carabiner_domain::port::BlobReader;
use carabiner_domain::{Failure, MediaKey};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

use crate::BoxFuture;

const CHUNK_BYTES: usize = 64 * 1024;

/// 一つのディレクトリに、キーを名前とするファイルとして保存する
///
/// ディレクトリがなければ、最初に保存するときに作る。
pub struct FileBlobs {
    directory: std::path::PathBuf,
}

impl FileBlobs {
    pub fn new(directory: impl Into<std::path::PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }
}

impl carabiner_domain::port::Blobs for FileBlobs {
    fn put<'a>(&'a self, key: &'a MediaKey, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), Failure>> {
        let path = self.directory.join(key.as_str());
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                if let Some(directory) = path.parent() {
                    std::fs::create_dir_all(directory)?;
                }
                let partial = path.with_extension("partial");
                let mut file = std::fs::File::create(&partial)?;
                file.write_all(&bytes)?;
                file.sync_all()?;
                std::fs::rename(partial, path)
            })
            .await
            .map_err(Failure::new)?
            .map_err(Failure::new)
        })
    }

    fn get<'a>(
        &'a self,
        key: &'a MediaKey,
        range: std::ops::Range<u64>,
    ) -> BoxFuture<'a, Result<Option<Box<dyn BlobReader>>, Failure>> {
        Box::pin(async move {
            let open = async {
                let mut file = tokio::fs::File::open(self.directory.join(key.as_str())).await?;
                file.seek(std::io::SeekFrom::Start(range.start)).await?;
                Ok::<_, std::io::Error>(file.take(range.end.saturating_sub(range.start)))
            };
            match open.await {
                Ok(file) => Ok(Some(Box::new(FileReader(file)) as Box<dyn BlobReader>)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(Failure::new(error)),
            }
        })
    }

    fn delete<'a>(&'a self, key: &'a MediaKey) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let path = self.directory.join(key.as_str());
            // 保存の途中で止まったときは、書きかけのファイルだけが残っている
            for path in [path.with_extension("partial"), path] {
                match tokio::fs::remove_file(path).await {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(Failure::new(error));
                    }
                    _ => {}
                }
            }
            Ok(())
        })
    }
}

struct FileReader(tokio::io::Take<tokio::fs::File>);

impl BlobReader for FileReader {
    fn read(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Failure>> {
        Box::pin(async move {
            let mut chunk = Vec::with_capacity(CHUNK_BYTES);
            let length = self.0.read_buf(&mut chunk).await.map_err(Failure::new)?;
            Ok((length > 0).then_some(chunk))
        })
    }
}
