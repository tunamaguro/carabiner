use serde::de::Error;
use serde_json::{Map, Value};

use crate::property::{Element, Properties, Property, check_size};
use crate::{
    Activity, Actor, Collection, CollectionPage, Link, Object, Place, Profile, Question,
    Relationship, Tombstone, Type,
};

macro_rules! object_or_link {
    ($($name:ident,)*) => {
        /// `Object`か`Link`を値にするプロパティの値の1つ
        ///
        /// 型の分からない文書を読むときにも使う。
        /// どの構造体で読むかは`type`で決める。`type`がないか、知らない型なら`Object`になる。
        #[derive(Debug, Clone, PartialEq)]
        pub enum ObjectOrLink {
            /// 参照先のIRIだけを書いた値
            Iri(String),
            $($name(Box<$name>),)*
        }

        $(
            impl From<$name> for ObjectOrLink {
                fn from(value: $name) -> Self {
                    Self::$name(Box::new(value))
                }
            }
        )*

        impl serde::Serialize for ObjectOrLink {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                match self {
                    Self::Iri(iri) => serializer.serialize_str(iri),
                    $(Self::$name(value) => value.serialize(serializer),)*
                }
            }
        }
    };
}

object_or_link! {
    Link,
    Object,
    Activity,
    Question,
    Actor,
    Collection,
    CollectionPage,
    Relationship,
    Place,
    Profile,
    Tombstone,
}

impl ObjectOrLink {
    /// 指しているもののIRI
    ///
    /// `Link`では`href`、`Object`とその派生型では`id`を返す。
    pub fn iri(&self) -> Option<&str> {
        match self {
            Self::Iri(iri) => Some(iri),
            Self::Link(link) => link.href.as_deref(),
            _ => self.as_object()?.id.as_deref(),
        }
    }

    /// 埋め込まれた`Object`か、その派生型に共通のプロパティ
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Self::Iri(_) | Self::Link(_) => None,
            Self::Object(object) => Some(object),
            Self::Activity(activity) => Some(activity),
            Self::Question(question) => Some(question),
            Self::Actor(actor) => Some(actor),
            Self::Collection(collection) => Some(collection),
            Self::CollectionPage(page) => Some(page),
            Self::Relationship(relationship) => Some(relationship),
            Self::Place(place) => Some(place),
            Self::Profile(profile) => Some(profile),
            Self::Tombstone(tombstone) => Some(tombstone),
        }
    }

    fn read_map(map: Map<String, Value>) -> Self {
        let types: Vec<Type> = map
            .get("type")
            .cloned()
            .map(Property::read)
            .unwrap_or_default();
        // `Link`を含むものは、ほかの型を含んでいても`Link`とする決まりである
        if types.contains(&Type::Link) || types.contains(&Type::Mention) {
            return read_as::<Link>(map);
        }
        let known = types.iter().find(|name| !matches!(name, Type::Other(_)));
        match known.unwrap_or(&Type::Object) {
            Type::Activity
            | Type::IntransitiveActivity
            | Type::Accept
            | Type::TentativeAccept
            | Type::Add
            | Type::Arrive
            | Type::Create
            | Type::Delete
            | Type::Follow
            | Type::Ignore
            | Type::Join
            | Type::Leave
            | Type::Like
            | Type::Offer
            | Type::Invite
            | Type::Reject
            | Type::TentativeReject
            | Type::Remove
            | Type::Undo
            | Type::Update
            | Type::View
            | Type::Listen
            | Type::Read
            | Type::Move
            | Type::Travel
            | Type::Announce
            | Type::Block
            | Type::Flag
            | Type::Dislike => read_as::<Activity>(map),
            Type::Question => read_as::<Question>(map),
            Type::Application | Type::Group | Type::Organization | Type::Person | Type::Service => {
                read_as::<Actor>(map)
            }
            Type::Collection | Type::OrderedCollection => read_as::<Collection>(map),
            Type::CollectionPage | Type::OrderedCollectionPage => read_as::<CollectionPage>(map),
            Type::Relationship => read_as::<Relationship>(map),
            Type::Place => read_as::<Place>(map),
            Type::Profile => read_as::<Profile>(map),
            Type::Tombstone => read_as::<Tombstone>(map),
            Type::Object
            | Type::Article
            | Type::Document
            | Type::Audio
            | Type::Image
            | Type::Video
            | Type::Note
            | Type::Page
            | Type::Event
            | Type::Link
            | Type::Mention
            | Type::Other(_) => read_as::<Object>(map),
        }
    }
}

/// 入れ子の数だけ再帰するので、大きな構造体を[`ObjectOrLink::read_map`]のスタックに置かないように分ける
#[inline(never)]
fn read_as<T: Properties + Into<ObjectOrLink>>(mut map: Map<String, Value>) -> ObjectOrLink {
    T::take(&mut map).into()
}

impl From<&str> for ObjectOrLink {
    fn from(iri: &str) -> Self {
        Self::Iri(iri.to_owned())
    }
}

impl From<String> for ObjectOrLink {
    fn from(iri: String) -> Self {
        Self::Iri(iri)
    }
}

impl Element for ObjectOrLink {
    fn read(value: Value) -> Option<Self> {
        match value {
            Value::String(iri) => Some(Self::Iri(iri)),
            Value::Object(map) => Some(Self::read_map(map)),
            _ => None,
        }
    }
}

impl<'de> serde::Deserialize<'de> for ObjectOrLink {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if let Value::Object(document) = &value {
            check_size(document)?;
        }
        Self::read(value).ok_or_else(|| D::Error::custom("expected a string or a JSON object"))
    }
}
