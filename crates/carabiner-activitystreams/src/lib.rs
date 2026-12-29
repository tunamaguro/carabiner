#![doc = include_str!("../README.md")]

mod activity;
pub use activity::Activity;
mod actor;
pub use actor::{Actor, Key};
mod document;
pub use document::{Document, Reference};
mod json;
mod kind;
pub use kind::{ActivityKind, ActorKind, NoteKind};
mod note;
pub use note::{Media, Mention, Note};

/// 文書のメディアタイプ
pub const MEDIA_TYPE: &str = "application/activity+json";

/// ActivityPubが、取得の`Accept`と配送の`Content-Type`に使うように求めるメディアタイプ
///
/// 受け取る側は、[`MEDIA_TYPE`]と同じものとして扱う決まりである。
pub const LD_MEDIA_TYPE: &str =
    r#"application/ld+json; profile="https://www.w3.org/ns/activitystreams""#;

/// 宛先に書くと、誰でも見られる。届いた宛先は[`is_public`]で調べる
pub const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";

/// 宛先の`iri`が[`PUBLIC`]か、それを略した書き方か
pub fn is_public(iri: &str) -> bool {
    matches!(iri, PUBLIC | "as:Public" | "Public")
}
