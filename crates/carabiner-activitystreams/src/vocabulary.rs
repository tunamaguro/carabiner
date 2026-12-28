use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::property::{Element, Properties, Property, check_size};
use crate::{ObjectOrLink, Type};

/// 構造体と、JSONとの変換を定義する
///
/// `= "..."`には、JSONでのプロパティの名前を書く。`..base`と`..extra`は、ほかのフィールドにないプロパティをすべて受け持つ。
/// `..base`は継承元で、`Deref`でそのフィールドに直接アクセスできるようにする。
macro_rules! vocabulary {
    ($(
        $(#[$attribute:meta])*
        pub struct $name:ident {
            $(..base: $base:ty,)?
            $($(#[$field_attribute:meta])* pub $field:ident: $type:ty = $key:literal,)*
            $(..extra: $extra:ty,)?
        }
    )*) => {$(
        $(#[$attribute])*
        #[derive(Debug, Clone, PartialEq, Default)]
        pub struct $name {
            $(
                /// 継承元のプロパティ
                pub base: $base,
            )?
            $($(#[$field_attribute])* pub $field: $type,)*
            $(
                /// この構造体にフィールドがないプロパティ
                ///
                /// フィールドのあるプロパティを入れると、同じ名前のプロパティを二重に書いてしまう。
                pub extra: $extra,
            )?
        }

        impl Properties for $name {
            fn take(map: &mut Map<String, Value>) -> Self {
                // 式は書いた順に評価されるので、自分のプロパティを取り出した残りを、継承元などに渡せる
                Self {
                    $($field: map.remove($key).map(Property::read).unwrap_or_default(),)*
                    $(base: <$base>::take(map),)?
                    $(extra: <$extra>::take(map),)?
                }
            }

            fn write<M: serde::ser::SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
                $(<$base>::write(&self.base, map)?;)?
                $(self.$field.write(map, $key)?;)*
                $(<$extra>::write(&self.extra, map)?;)?
                Ok(())
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut map = serializer.serialize_map(None)?;
                self.write(&mut map)?;
                serde::ser::SerializeMap::end(map)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let mut map = Map::deserialize(deserializer)?;
                check_size(&map)?;
                Ok(Self::take(&mut map))
            }
        }

        $(
            impl std::ops::Deref for $name {
                type Target = $base;

                fn deref(&self) -> &Self::Target {
                    &self.base
                }
            }

            impl std::ops::DerefMut for $name {
                fn deref_mut(&mut self) -> &mut Self::Target {
                    &mut self.base
                }
            }
        )?
    )*};
}

vocabulary! {
    /// すべてのオブジェクトに共通のプロパティ
    ///
    /// `Note`、`Article`、`Document`、`Image`、`Event`などの、独自のプロパティがない型にも使う。
    pub struct Object {
        /// JSON-LDの`@context`。文書のいちばん外側のオブジェクトにだけ書く。[`context`](Self::context)とは別のもの。
        pub ld_context: Option<Value> = "@context",
        pub id: Option<String> = "id",
        /// 拡張の型と一緒に、複数書かれることがある
        pub r#type: Vec<Type> = "type",
        /// プレーンテキストの名前か題名
        pub name: Option<String> = "name",
        pub name_map: BTreeMap<String, String> = "nameMap",
        /// 要約のHTML
        pub summary: Option<String> = "summary",
        pub summary_map: BTreeMap<String, String> = "summaryMap",
        /// 本文。`media_type`がなければHTML。
        pub content: Option<String> = "content",
        pub content_map: BTreeMap<String, String> = "contentMap",
        /// `content`の形式
        pub media_type: Option<String> = "mediaType",
        /// `content`の変換元の文書。`content`と`media_type`を持つ[`Object`]で表す。ActivityPubで定義されている。
        pub source: Option<ObjectOrLink> = "source",
        /// このオブジェクトを表すページやファイルの場所。IRIか[`Link`]で表す。
        pub url: Vec<ObjectOrLink> = "url",
        /// 作者など
        pub attributed_to: Vec<ObjectOrLink> = "attributedTo",
        /// 主な宛先
        pub to: Vec<ObjectOrLink> = "to",
        /// ほかの受信者に見せない、主な宛先
        pub bto: Vec<ObjectOrLink> = "bto",
        pub cc: Vec<ObjectOrLink> = "cc",
        /// ほかの受信者に見せない`cc`
        pub bcc: Vec<ObjectOrLink> = "bcc",
        /// 関わりのある人の全体
        pub audience: Vec<ObjectOrLink> = "audience",
        pub in_reply_to: Vec<ObjectOrLink> = "inReplyTo",
        /// 返信の[`Collection`]
        pub replies: Option<ObjectOrLink> = "replies",
        /// このオブジェクトへの`Like`の[`Collection`]。ActivityPubで定義されている。
        pub likes: Option<ObjectOrLink> = "likes",
        /// このオブジェクトへの`Announce`の[`Collection`]。ActivityPubで定義されている。
        pub shares: Option<ObjectOrLink> = "shares",
        /// 添付ファイルなど、このオブジェクトの一部になるもの
        pub attachment: Vec<ObjectOrLink> = "attachment",
        /// メンションなど、このオブジェクトから参照するもの
        pub tag: Vec<ObjectOrLink> = "tag",
        /// 小さく表示するのに向いた、縦横比が1:1の画像
        pub icon: Vec<ObjectOrLink> = "icon",
        pub image: Vec<ObjectOrLink> = "image",
        pub preview: Vec<ObjectOrLink> = "preview",
        /// 同じプロジェクトや会話のものをまとめるための、共通の文脈
        pub context: Vec<ObjectOrLink> = "context",
        /// このオブジェクトを作ったアプリケーションなど
        pub generator: Vec<ObjectOrLink> = "generator",
        pub location: Vec<ObjectOrLink> = "location",
        pub published: Option<String> = "published",
        pub updated: Option<String> = "updated",
        pub start_time: Option<String> = "startTime",
        pub end_time: Option<String> = "endTime",
        /// `PT5S`のような、`xsd:duration`の形式の長さ
        pub duration: Option<String> = "duration",
        ..extra: Map<String, Value>,
    }

    /// ほかの資源への参照。`Mention`にも使う。
    pub struct Link {
        pub id: Option<String> = "id",
        pub r#type: Vec<Type> = "type",
        /// 参照先のURL
        pub href: Option<String> = "href",
        /// 参照先との関係。`canonical`など。
        pub rel: Vec<String> = "rel",
        /// 参照先の形式
        pub media_type: Option<String> = "mediaType",
        /// 参照先の言語
        pub hreflang: Option<String> = "hreflang",
        pub name: Option<String> = "name",
        pub name_map: BTreeMap<String, String> = "nameMap",
        /// 表示するときの高さの目安
        pub height: Option<u64> = "height",
        /// 表示するときの幅の目安
        pub width: Option<u64> = "width",
        pub preview: Vec<ObjectOrLink> = "preview",
        pub attributed_to: Vec<ObjectOrLink> = "attributedTo",
        ..extra: Map<String, Value>,
    }

    /// `Create`や`Follow`などの行動
    ///
    /// `Arrive`などの`IntransitiveActivity`にも使う。そのときは`object`を空にする。
    pub struct Activity {
        ..base: Object,
        pub actor: Vec<ObjectOrLink> = "actor",
        pub object: Vec<ObjectOrLink> = "object",
        /// 追加先や移動先など、「〜へ」に当たるもの
        pub target: Vec<ObjectOrLink> = "target",
        /// 削除元や移動元など、「〜から」に当たるもの
        pub origin: Vec<ObjectOrLink> = "origin",
        pub result: Vec<ObjectOrLink> = "result",
        /// 行動に使った道具
        pub instrument: Vec<ObjectOrLink> = "instrument",
    }

    /// 質問。`one_of`と`any_of`は、どちらか一方だけを書く。
    pub struct Question {
        ..base: Activity,
        /// 1つだけ選べる選択肢
        pub one_of: Vec<ObjectOrLink> = "oneOf",
        /// 複数選べる選択肢
        pub any_of: Vec<ObjectOrLink> = "anyOf",
        /// 回答を締め切ったこと。日時、真偽値、`Object`、`Link`のどれかで表す。
        pub closed: Vec<Value> = "closed",
    }

    /// `Person`、`Service`、`Application`、`Group`、`Organization`
    ///
    /// フィールドのプロパティは、ActivityPubで定義されている。
    pub struct Actor {
        ..base: Object,
        pub inbox: Option<ObjectOrLink> = "inbox",
        pub outbox: Option<ObjectOrLink> = "outbox",
        pub following: Option<ObjectOrLink> = "following",
        pub followers: Option<ObjectOrLink> = "followers",
        /// いいねしたオブジェクトの[`Collection`]
        pub liked: Option<ObjectOrLink> = "liked",
        /// 補足の[`Collection`]
        pub streams: Vec<ObjectOrLink> = "streams",
        pub preferred_username: Option<String> = "preferredUsername",
        pub endpoints: Option<Endpoints> = "endpoints",
        /// 同じ人のほかのアカウント。ActivityPubの勧告のあとで`@context`に追加された。
        pub also_known_as: Vec<ObjectOrLink> = "alsoKnownAs",
    }

    /// [`Actor`]の`endpoints`。ActivityPubで定義されている。
    pub struct Endpoints {
        /// 同じサーバーのアカウント宛ての配送を、まとめて受け取る`inbox`
        pub shared_inbox: Option<String> = "sharedInbox",
        pub proxy_url: Option<String> = "proxyUrl",
        pub oauth_authorization_endpoint: Option<String> = "oauthAuthorizationEndpoint",
        pub oauth_token_endpoint: Option<String> = "oauthTokenEndpoint",
        pub provide_client_key: Option<String> = "provideClientKey",
        pub sign_client_key: Option<String> = "signClientKey",
        pub upload_media: Option<String> = "uploadMedia",
        ..extra: Map<String, Value>,
    }

    /// `Collection`か`OrderedCollection`
    pub struct Collection {
        ..base: Object,
        /// 全体の要素の数。この文書に書かれた要素の数とは限らない。
        pub total_items: Option<u64> = "totalItems",
        /// 最近更新された要素のある[`CollectionPage`]
        pub current: Option<ObjectOrLink> = "current",
        pub first: Option<ObjectOrLink> = "first",
        pub last: Option<ObjectOrLink> = "last",
        /// `Collection`の要素
        pub items: Vec<ObjectOrLink> = "items",
        /// `OrderedCollection`の要素
        pub ordered_items: Vec<ObjectOrLink> = "orderedItems",
    }

    /// `CollectionPage`か`OrderedCollectionPage`
    pub struct CollectionPage {
        ..base: Collection,
        /// このページを含む[`Collection`]
        pub part_of: Option<ObjectOrLink> = "partOf",
        pub next: Option<ObjectOrLink> = "next",
        pub prev: Option<ObjectOrLink> = "prev",
        /// このページの最初の要素の、全体での位置。`OrderedCollectionPage`だけが持つ。
        pub start_index: Option<u64> = "startIndex",
    }

    /// `subject`から見た`object`との関係
    pub struct Relationship {
        ..base: Object,
        pub subject: Option<ObjectOrLink> = "subject",
        pub object: Vec<ObjectOrLink> = "object",
        /// 関係の種類
        pub relationship: Vec<ObjectOrLink> = "relationship",
    }

    pub struct Place {
        ..base: Object,
        pub latitude: Option<f64> = "latitude",
        pub longitude: Option<f64> = "longitude",
        /// 位置の正確さ。0から100までのパーセントで表す。
        pub accuracy: Option<f64> = "accuracy",
        pub altitude: Option<f64> = "altitude",
        /// `latitude`と`longitude`の地点からの半径
        pub radius: Option<f64> = "radius",
        /// `altitude`と`radius`の単位。なければメートル。
        pub units: Option<String> = "units",
    }

    pub struct Profile {
        ..base: Object,
        /// このプロフィールが説明するもの
        pub describes: Option<ObjectOrLink> = "describes",
    }

    /// 削除されたオブジェクトの跡
    pub struct Tombstone {
        ..base: Object,
        /// 削除される前の型
        pub former_type: Vec<Type> = "formerType",
        /// 削除された日時
        pub deleted: Option<String> = "deleted",
    }
}

impl Element for Endpoints {
    fn read(value: Value) -> Option<Self> {
        match value {
            Value::Object(mut map) => Some(Self::take(&mut map)),
            _ => None,
        }
    }
}
