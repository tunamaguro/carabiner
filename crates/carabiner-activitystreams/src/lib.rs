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

/// `to`や`cc`に書くと、誰でも見られることを表すIRI
///
/// 受け取る文書では、`as:Public`か`Public`と書かれていることもある。
pub const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";
