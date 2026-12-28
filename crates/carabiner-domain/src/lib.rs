//! carabiner のドメイン
//!
//! マイクロブログの規則と、利用者や他のサーバーから受ける操作を持つ。操作は [`Instance`] のメソッドである。
//!
//! DB、通信、連合のプロトコルなどの外部の仕組みは、[`port`] の trait を実装して外側から渡す。
//! この crate は、それらの型や形式を一切知らない。

mod account;
pub use account::{
    Account, AccountId, AccountQuery, AccountView, Avatar, AvatarChange, Handle, Host,
    ProfileChange, Relationship, Username, VisitorAccess,
};
mod admin;
pub use admin::{LocalUser, Settings, federates_with};
mod bookmark;
pub use bookmark::{Bookmark, BookmarkId};
mod boost;
pub use boost::{Boost, BoostId};
mod effect;
pub use effect::{
    Effects, Event, Notification, NotificationId, NotificationKind, NotificationPage,
    NotificationView,
};
mod error;
pub use error::{Error, Failure, Rejection};
mod follow;
pub use follow::{Follow, FollowEntry, FollowId, FollowList, FollowState};
mod instance;
pub use instance::{Instance, Ports};
mod media;
pub use media::{
    Attachment, AttachmentKind, CleanMedia, Media, MediaFormat, MediaKey, StoredMedia,
};
pub mod port;
mod post;
pub use post::{
    AuthorRelation, Draft, DraftAttachment, Edit, Post, PostId, PostView, ReactionCount, Thread,
    Visibility,
};
mod reaction;
pub use reaction::{Emoji, Reaction, ReactionId};
mod registration;
pub use registration::{
    Application, ApplicationForm, ApplicationId, Confirmed, EmailAddress, Mail, MailContent,
    RegistrationMode,
};
mod restriction;
pub use restriction::{MutedWord, Restriction, RestrictionKind, RestrictionTarget};
mod text;
pub use text::{RichText, Span, SpanKind, WebUrl};
mod timeline;
pub use timeline::{Position, Timeline, TimelineEntry};
mod user;
pub use user::{CurrentUser, Invite, News, Role, Session, Token, User};

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 作った時刻の順に並ぶ ID の型を定義する
///
/// 上位 47 ビットが UNIX 時刻のミリ秒、下位 16 ビットが乱数である。
macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(i64);

        impl $name {
            pub fn new(at: std::time::SystemTime, random: &dyn crate::port::Random) -> Self {
                let millis = at
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.as_millis());
                let mut low = [0; 2];
                random.fill(&mut low);
                let high = i64::try_from(millis).unwrap_or(i64::MAX).min(i64::MAX >> 16);
                Self(high << 16 | i64::from(u16::from_be_bytes(low)))
            }

            /// ID を作るときに渡した時刻
            pub fn created_at(self) -> std::time::SystemTime {
                let millis = u64::try_from(self.0 >> 16).unwrap_or(0);
                std::time::UNIX_EPOCH + std::time::Duration::from_millis(millis)
            }

            pub fn from_i64(id: i64) -> Self {
                Self(id)
            }

            pub fn as_i64(self) -> i64 {
                self.0
            }
        }
    };
}
use define_id;
