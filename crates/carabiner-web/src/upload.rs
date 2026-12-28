//! ファイルを含むフォームの読み取り

use axum::extract::multipart::Field;
use axum::http::StatusCode;
use carabiner_domain::{AccountId, Error, MediaKey, Rejection};

use crate::{App, PageError};

/// ファイル以外の項目の大きさの上限。本文の上限の文字数より十分に大きくし、超えた本文も書き直せるように返す。
const MAX_TEXT_BYTES: u64 = 1024 * 1024;

pub enum Upload {
    /// ファイルが選ばれていない
    Empty,
    Stored(MediaKey),
    Refused(Rejection),
}

/// ファイルを、大きさの上限を超えない範囲で読んで保存する
pub async fn store_file(
    app: &App,
    owner: AccountId,
    field: Field<'_>,
    limit: u64,
) -> Result<Upload, PageError> {
    let Some(bytes) = read(field, limit).await? else {
        return Ok(Upload::Refused(Rejection::MediaTooLarge));
    };
    if bytes.is_empty() {
        return Ok(Upload::Empty);
    }
    match app.instance.upload(owner, bytes).await {
        Ok(file) => Ok(Upload::Stored(file.key)),
        Err(Error::Rejected(rejection)) => Ok(Upload::Refused(rejection)),
        Err(error) => Err(error.into()),
    }
}

/// 文字の項目を読む。ブラウザが送る改行を `\n` にそろえる。
pub async fn read_text(field: Field<'_>) -> Result<String, PageError> {
    let bytes = read(field, MAX_TEXT_BYTES)
        .await?
        .ok_or(PageError::Refused(
            StatusCode::PAYLOAD_TOO_LARGE,
            "送信した文章が長すぎます。",
        ))?;
    Ok(String::from_utf8_lossy(&bytes).replace("\r\n", "\n"))
}

/// `limit` を超えたら `None` を返す。そのときも、続く項目を読めるように、残りを捨てながら最後まで読む。
async fn read(mut field: Field<'_>, limit: u64) -> Result<Option<Vec<u8>>, PageError> {
    let mut bytes = Some(Vec::new());
    while let Some(chunk) = field.chunk().await.map_err(|_| BROKEN)? {
        bytes = bytes.filter(|bytes| (bytes.len() + chunk.len()) as u64 <= limit);
        if let Some(bytes) = &mut bytes {
            bytes.extend_from_slice(&chunk);
        }
    }
    Ok(bytes)
}

pub const BROKEN: PageError = PageError::Refused(
    StatusCode::BAD_REQUEST,
    "送信が途中で切れました。通信の状態を確かめて、もう一度試してください。",
);
