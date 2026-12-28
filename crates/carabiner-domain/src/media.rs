use std::time::Duration;

use crate::{AccountId, Error, Rejection};

/// アップロードしたファイルを、投稿かプロフィールに使えるようになってから、使えなくなるまでの時間
const UPLOAD_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

/// 期限の直前に使い始めたファイルを、保存し終える前に消さないための余裕
const CLEAN_UP_MARGIN: Duration = Duration::from_secs(60 * 60);

/// 保存したファイルを指す、推測できない文字列
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MediaKey(String);

impl MediaKey {
    pub fn parse(key: &str) -> Option<Self> {
        let is_valid =
            key.len() == 32 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        is_valid.then(|| Self(key.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 受け付けるファイルの形式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaFormat {
    Jpeg,
    Png,
    Gif,
    WebP,
}

/// このサーバーに保存したファイル
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMedia {
    pub key: MediaKey,
    pub format: MediaFormat,
}

/// 利用者がアップロードしたファイルの記録
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    pub file: StoredMedia,
    pub owner: AccountId,
    pub size: u64,
    pub uploaded_at: std::time::SystemTime,
}

/// 撮影場所などの情報を取り除いたファイル
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanMedia {
    pub format: MediaFormat,
    pub bytes: Vec<u8>,
}

/// 読み始められるファイル
pub struct OpenedMedia {
    pub format: MediaFormat,
    pub content: Box<dyn crate::port::BlobReader>,
}

/// 投稿に付いたファイル
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attachment {
    Stored {
        file: StoredMedia,
        /// 代替テキスト。なければ空にする。
        description: String,
    },
    /// 他のサーバーにあるファイル。このサーバーには保存しない。
    Remote {
        url: crate::WebUrl,
        kind: AttachmentKind,
        description: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Image,
    Video,
    Audio,
    Other,
}

impl crate::Instance {
    /// ファイルを受け取って保存する。1 日以内に投稿かプロフィールに使わなければ、使えなくなり、やがて消える。
    pub async fn upload(&self, owner: AccountId, bytes: Vec<u8>) -> Result<StoredMedia, Error> {
        let limit = self.ports.store.settings().await?.max_upload_bytes;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
            return Err(Rejection::MediaTooLarge.into());
        }
        let clean = self
            .ports
            .media_cleaner
            .clean(bytes)
            .await?
            .ok_or(Rejection::UnsupportedMedia)?;
        let media = Media {
            file: StoredMedia {
                key: MediaKey(self.random_hex::<16>()),
                format: clean.format,
            },
            owner,
            size: u64::try_from(clean.bytes.len()).unwrap_or(u64::MAX),
            uploaded_at: self.ports.clock.now(),
        };
        // 途中で止まっても消し残しが出ないように、記録を先に保存する
        self.ports.store.insert_media(&media).await?;
        self.ports.blobs.put(&media.file.key, clean.bytes).await?;
        Ok(media.file)
    }

    pub(crate) async fn owned_media(
        &self,
        owner: AccountId,
        key: &MediaKey,
    ) -> Result<StoredMedia, Error> {
        self.ports
            .store
            .find_media(key, Some(owner))
            .await?
            .filter(|media| {
                media.owner == owner && media.uploaded_at + UPLOAD_LIFETIME > self.ports.clock.now()
            })
            .map(|media| media.file)
            .ok_or(Rejection::MediaNotFound.into())
    }

    /// 保存したファイルを開く。凍結か削除したアカウントのファイルは開けない。
    ///
    /// 投稿にもプロフィールにも使っていないファイルは、アップロードした本人だけが開ける。
    pub async fn media(
        &self,
        key: &MediaKey,
        viewer: Option<AccountId>,
    ) -> Result<OpenedMedia, Error> {
        let media = self
            .ports
            .store
            .find_media(key, viewer)
            .await?
            .ok_or(Rejection::MediaNotFound)?;
        if self.account(media.owner).await.is_err() {
            return Err(Rejection::MediaNotFound.into());
        }
        let content = self
            .ports
            .blobs
            .get(key)
            .await?
            .ok_or(Rejection::MediaNotFound)?;
        Ok(OpenedMedia {
            format: media.file.format,
            content,
        })
    }

    /// 期限の過ぎたログインと招待と、使われなかったファイルを消す。定期的に呼ぶ。
    pub async fn clean_up(&self) -> Result<(), Error> {
        let now = self.ports.clock.now();
        self.ports.store.delete_expired(now).await?;
        let uploaded_before = now - UPLOAD_LIFETIME - CLEAN_UP_MARGIN;
        for key in self.ports.store.unused_media(uploaded_before).await? {
            self.ports.blobs.delete(&key).await?;
            self.ports.store.delete_media(&key).await?;
        }
        Ok(())
    }
}
