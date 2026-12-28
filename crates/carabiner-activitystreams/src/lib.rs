//! [Activity Streams 2.0](https://www.w3.org/TR/activitystreams-core/)の文書を読み書きする型
//!
//! [Activity Vocabulary](https://www.w3.org/TR/activitystreams-vocabulary/)のうち、独自のプロパティを持つ型を構造体にした。
//! `Note`や`Create`のように独自のプロパティがない型は、継承元の構造体と[`Type`]で表す。

mod object_or_link;
pub use object_or_link::ObjectOrLink;
mod property;
mod types;
pub use types::Type;
mod vocabulary;
pub use vocabulary::{
    Activity, Actor, Collection, CollectionPage, Endpoints, Link, Object, Place, Profile, Question,
    Relationship, Tombstone,
};

/// `@context`に書くURL
pub const CONTEXT: &str = "https://www.w3.org/ns/activitystreams";

/// Activity Streamsの文書のメディアタイプ
pub const MEDIA_TYPE: &str = "application/activity+json";

/// ActivityPubが、取得の`Accept`と配送の`Content-Type`に使うように求めるメディアタイプ
///
/// 受け取る側は、[`MEDIA_TYPE`]と同じものとして扱う決まりである。
pub const LD_MEDIA_TYPE: &str =
    r#"application/ld+json; profile="https://www.w3.org/ns/activitystreams""#;

/// `to`や`cc`に書くと、誰でも見られることを表すIRI
pub const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";

/// `iri`が[`PUBLIC`]を指すか
///
/// JSON-LDの処理をせずに読む文書では、`as:Public`か`Public`とも書かれる。ActivityPubは、3つの書き方のどれも受け付けるように求めている。
pub fn is_public(iri: &str) -> bool {
    matches!(iri, PUBLIC | "as:Public" | "Public")
}
