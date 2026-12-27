use crate::{AccountId, Error, Rejection};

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
    /// ファイルを受け取って保存する。投稿かプロフィールで使わなければ、1 日後に消える。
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
            .find_media(key)
            .await?
            .filter(|media| media.owner == owner)
            .map(|media| media.file)
            .ok_or(Rejection::MediaNotFound.into())
    }

    /// 保存したファイルの形式と中身を返す。凍結か削除したアカウントのファイルは返さない。
    pub async fn media(&self, key: &MediaKey) -> Result<CleanMedia, Error> {
        let media = self
            .ports
            .store
            .find_media(key)
            .await?
            .ok_or(Rejection::MediaNotFound)?;
        if self.account(media.owner).await.is_err() {
            return Err(Rejection::MediaNotFound.into());
        }
        let bytes = self
            .ports
            .blobs
            .get(key)
            .await?
            .ok_or(Rejection::MediaNotFound)?;
        Ok(CleanMedia {
            format: media.file.format,
            bytes,
        })
    }

    /// 期限の過ぎたログインと招待と、使われなかったファイルを消す。定期的に呼ぶ。
    pub async fn clean_up(&self) -> Result<(), Error> {
        let now = self.ports.clock.now();
        self.ports.store.delete_expired(now).await?;
        let day_ago = now - std::time::Duration::from_secs(24 * 60 * 60);
        for key in self.ports.store.unused_media(day_ago).await? {
            self.ports.blobs.delete(&key).await?;
            self.ports.store.delete_media(&key).await?;
        }
        Ok(())
    }
}
