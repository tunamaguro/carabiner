use carabiner_domain::port::BlobReader;
use carabiner_domain::{Failure, MediaKey};
use rusty_s3::S3Action as _;

use crate::BoxFuture;

const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// S3 互換のサービスに接続するための設定
pub struct S3Settings {
    /// `https://s3.ap-northeast-1.amazonaws.com` のような、バケット名を含まない URL
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
    /// `true` ならバケット名を URL のパスに、`false` ならホスト名に入れる
    pub path_style: bool,
}

/// S3 互換のサービスのバケットに、キーを名前とするオブジェクトとして保存する
pub struct S3Blobs {
    client: reqwest::Client,
    bucket: rusty_s3::Bucket,
    credentials: rusty_s3::Credentials,
}

impl S3Blobs {
    /// 設定の形だけを確かめる。サービスには接続しない。
    pub fn new(settings: S3Settings) -> Result<Self, Failure> {
        let style = if settings.path_style {
            rusty_s3::UrlStyle::Path
        } else {
            rusty_s3::UrlStyle::VirtualHost
        };
        Ok(Self {
            // 読み出しは、受け取る人の速さに合わせて続くので、全体の時間を制限しない
            client: reqwest::Client::builder()
                .read_timeout(TIMEOUT)
                .build()
                .map_err(Failure::new)?,
            bucket: rusty_s3::Bucket::new(
                settings.endpoint.parse().map_err(Failure::new)?,
                style,
                settings.bucket,
                settings.region,
            )
            .map_err(Failure::new)?,
            credentials: rusty_s3::Credentials::new(settings.access_key, settings.secret_key),
        })
    }
}

impl carabiner_domain::port::Blobs for S3Blobs {
    fn put<'a>(&'a self, key: &'a MediaKey, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let url = self
                .bucket
                .put_object(Some(&self.credentials), key.as_str())
                .sign(TIMEOUT);
            self.client
                .put(url)
                .timeout(TIMEOUT)
                .body(bytes)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                // 署名を含む URL を、ログに残さない
                .map_err(|error| Failure::new(error.without_url()))?;
            Ok(())
        })
    }

    fn get<'a>(
        &'a self,
        key: &'a MediaKey,
        range: std::ops::Range<u64>,
    ) -> BoxFuture<'a, Result<Option<Box<dyn BlobReader>>, Failure>> {
        Box::pin(async move {
            let url = self
                .bucket
                .get_object(Some(&self.credentials), key.as_str())
                .sign(TIMEOUT);
            let fetch = async {
                let range = format!("bytes={}-{}", range.start, range.end - 1);
                let request = self.client.get(url).header("range", range);
                let response = request.send().await?;
                if response.status() == reqwest::StatusCode::NOT_FOUND {
                    return Ok(None);
                }
                response.error_for_status().map(Some)
            };
            match fetch.await {
                Ok(None) => Ok(None),
                Ok(Some(response)) if response.status() == reqwest::StatusCode::PARTIAL_CONTENT => {
                    Ok(Some(Box::new(ObjectReader(response)) as Box<dyn BlobReader>))
                }
                Ok(Some(_)) => Err(Failure::new("the service does not support range requests")),
                Err(error) => Err(Failure::new(reqwest::Error::without_url(error))),
            }
        })
    }

    fn delete<'a>(&'a self, key: &'a MediaKey) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            let url = self
                .bucket
                .delete_object(Some(&self.credentials), key.as_str())
                .sign(TIMEOUT);
            let response = self
                .client
                .delete(url)
                .timeout(TIMEOUT)
                .send()
                .await
                .map_err(|error| Failure::new(error.without_url()))?;
            // 既にないオブジェクトに 404 を返すサービスがある
            if response.status() != reqwest::StatusCode::NOT_FOUND {
                response
                    .error_for_status()
                    .map_err(|error| Failure::new(error.without_url()))?;
            }
            Ok(())
        })
    }
}

struct ObjectReader(reqwest::Response);

impl BlobReader for ObjectReader {
    fn read(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Failure>> {
        Box::pin(async move {
            match self.0.chunk().await {
                Ok(chunk) => Ok(chunk.map(Vec::from)),
                Err(error) => Err(Failure::new(error.without_url())),
            }
        })
    }
}
