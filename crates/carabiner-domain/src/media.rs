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
    Mp4,
    WebM,
    Mp3,
    M4a,
    Ogg,
}

impl MediaFormat {
    pub fn kind(self) -> AttachmentKind {
        match self {
            Self::Jpeg | Self::Png | Self::Gif | Self::WebP => AttachmentKind::Image,
            Self::Mp4 | Self::WebM => AttachmentKind::Video,
            Self::Mp3 | Self::M4a | Self::Ogg => AttachmentKind::Audio,
        }
    }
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
        let settings = self.ports.store.settings().await?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > settings.max_upload_bytes {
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
        let max_total = settings.max_total_upload_bytes;
        if !self.ports.store.insert_media(&media, max_total).await? {
            return Err(Rejection::StorageFull.into());
        }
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

    /// 保存したファイルを探す。凍結か削除したアカウントのファイルは見つからない。
    ///
    /// 投稿にもプロフィールにも使っていないファイルは、アップロードした本人だけが見つけられる。
    pub async fn media(&self, key: &MediaKey, viewer: Option<AccountId>) -> Result<Media, Error> {
        let media = self
            .ports
            .store
            .find_media(key, viewer)
            .await?
            .ok_or(Rejection::MediaNotFound)?;
        if self.account(media.owner).await.is_err() {
            return Err(Rejection::MediaNotFound.into());
        }
        Ok(media)
    }

    /// 見つけたファイルの中身のうち、`range` のバイトを読み始める
    pub async fn open_media(
        &self,
        media: &Media,
        range: std::ops::Range<u64>,
    ) -> Result<Box<dyn crate::port::BlobReader>, Error> {
        self.ports
            .blobs
            .get(&media.file.key, range)
            .await?
            .ok_or(Rejection::MediaNotFound.into())
    }

    /// 利用者がアップロードしたファイルの大きさの合計
    pub async fn total_upload_bytes(&self, owner: AccountId) -> Result<u64, Error> {
        Ok(self.ports.store.total_upload_bytes(owner).await?)
    }

    /// 期限の過ぎたログイン、招待、登録の申請と、使われなかったファイルを消す。定期的に呼ぶ。
    pub async fn clean_up(&self) -> Result<(), Error> {
        let now = self.ports.clock.now();
        self.ports.store.delete_expired(now).await?;
        self.delete_unconfirmed_applications().await?;
        let uploaded_before = now - UPLOAD_LIFETIME - CLEAN_UP_MARGIN;
        for key in self.ports.store.unused_media(uploaded_before).await? {
            self.ports.blobs.delete(&key).await?;
            self.ports.store.delete_media(&key).await?;
        }
        Ok(())
    }
}
