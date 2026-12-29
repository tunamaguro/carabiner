use serde_json::value::RawValue;

use crate::json::{Properties, Written, object, raw, string};
use crate::{Activity, Actor, Key, Note};

/// JSONオブジェクト1つの文書
///
/// 読むときは、何として扱うかを選ぶ。その扱いに欠かせない値がない文書では、`None`になる。
///
/// ```
/// use carabiner_activitystreams::{Activity, ActivityKind, Document, Reference};
///
/// let body = r#"{
///     "type": "Follow",
///     "id": "https://example.net/follows/1",
///     "actor": { "type": "Person", "id": "https://example.net/users/bob" },
///     "object": "https://example.com/users/alice"
/// }"#;
/// let received: Document = serde_json::from_str(body)?;
/// let follow = received.activity().expect("the document is a Follow");
/// assert_eq!(follow.actor, "https://example.net/users/bob");
///
/// let accept = Document::from(Activity {
///     to: vec![follow.actor],
///     ..Activity::new(
///         ActivityKind::Accept,
///         "https://example.com/accepts/1".to_owned(),
///         "https://example.com/users/alice".to_owned(),
///         Reference::Embedded(received),
///     )
/// });
/// println!("{}", accept.as_str());
/// # Ok::<_, serde_json::Error>(())
/// ```
///
/// `serde_json`でだけ読み書きできる。`#[serde(flatten)]`や`#[serde(untagged)]`を付けたものの中では読めない。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(transparent)]
pub struct Document {
    /// [`Properties`]として読めることを確かめてある
    json: Box<RawValue>,
    #[serde(skip)]
    id: Option<String>,
}

impl Document {
    /// 件数も中身も知らせない一覧
    pub fn ordered_collection(id: &str) -> Self {
        Self::sent(object([
            ("id", raw(id)),
            ("type", raw("OrderedCollection")),
        ]))
    }

    pub fn as_str(&self) -> &str {
        self.json.get()
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn activity(&self) -> Option<Activity> {
        Activity::read(&self.properties())
    }

    pub fn note(&self) -> Option<Note> {
        Note::read(&self.properties())
    }

    pub fn actor(&self) -> Option<Actor> {
        Actor::read(&self.properties())
    }

    /// 鍵のIDを取得したときに、鍵を持つ[`Actor`]ではなく、鍵だけを返すサーバーがある
    pub fn key(&self) -> Option<Key> {
        Key::read(&self.properties())
    }

    fn properties(&self) -> Properties<'_> {
        Properties::read(&self.json).expect("the JSON was checked when the document was made")
    }

    fn read(json: Box<RawValue>) -> Option<Self> {
        let id = Properties::read(&json)?.string("id");
        Some(Self { json, id })
    }

    /// 埋め込んだものも含めて、このcrateが書く拡張をすべて定義する`@context`を付ける
    fn sent(mut properties: Written) -> Self {
        let context = serde_json::json!([
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/v1",
            {
                "sensitive": "as:sensitive",
                "manuallyApprovesFollowers": "as:manuallyApprovesFollowers",
                "gts": "https://gotosocial.org/ns#",
                "hidesToPublicFromUnauthedWeb": "gts:hidesToPublicFromUnauthedWeb",
                "hidesCcPublicFromUnauthedWeb": "gts:hidesCcPublicFromUnauthedWeb",
                "misskey": "https://misskey-hub.net/ns#",
                "_misskey_reaction": "misskey:_misskey_reaction",
            },
        ]);
        properties.insert("@context", raw(&context));
        Self::embedded(properties)
    }

    fn embedded(properties: Written) -> Self {
        Self::read(raw(&properties)).expect("the JSON is an object")
    }
}

impl<'de> serde::Deserialize<'de> for Document {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let document = Self::read(Box::deserialize(deserializer)?);
        document.ok_or_else(|| serde::de::Error::custom("the document is not a JSON object"))
    }
}

/// ほかのオブジェクトの指し方
#[derive(Debug, Clone)]
pub enum Reference {
    Iri(String),
    Embedded(Document),
}

impl Reference {
    /// 削除した投稿の跡。[`ActivityKind::Delete`](crate::ActivityKind::Delete)の対象に使う
    pub fn tombstone(id: &str) -> Self {
        let tombstone = object([("id", raw(id)), ("type", raw("Tombstone"))]);
        Self::Embedded(Document::embedded(tombstone))
    }

    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Iri(iri) => Some(iri),
            Self::Embedded(document) => document.id(),
        }
    }

    pub(crate) fn read(value: &RawValue) -> Option<Self> {
        let iri = string(value).map(Self::Iri);
        iri.or_else(|| Document::read(value.to_owned()).map(Self::Embedded))
    }
}

macro_rules! write_as_document {
    ($($name:ident),*) => {$(
        impl From<$name> for Document {
            fn from(value: $name) -> Self {
                Self::sent(value.write())
            }
        }

        impl From<$name> for Reference {
            fn from(value: $name) -> Self {
                Self::Embedded(Document::embedded(value.write()))
            }
        }
    )*};
}

write_as_document!(Activity, Note, Actor);
