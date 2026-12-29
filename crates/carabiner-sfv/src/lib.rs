//! HTTPの構造化フィールド（[RFC 9651](https://www.rfc-editor.org/rfc/rfc9651)）のパーサーとシリアライザー

mod error;
pub use error::Error;
mod map;
pub use map::OrderedMap;
mod parse;
mod serialize;
mod value;
pub use value::{BareItem, Decimal, Integer, Key, SfString, Token};

/// RFC 9651の4.2.7節は、`=`の不足と、0ではない余りのビットを受け付けるよう求めている
const BASE64: base64::engine::GeneralPurpose = base64::engine::GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    base64::engine::general_purpose::PAD_INDIFFERENT.with_decode_allow_trailing_bits(true),
);

/// [`Item`]か[`InnerList`]に付くパラメーター
pub type Parameters<'a> = OrderedMap<'a, BareItem<'a>>;

/// トップレベルの値の1つ。キーと[`Member`]の、順序を保つ対応表
pub type Dictionary<'a> = OrderedMap<'a, Member<'a>>;

/// トップレベルの値の1つ。0個以上の[`Member`]の並び
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct List<'a> {
    pub members: Vec<Member<'a>>,
}

/// トップレベルの値の1つ。[`List`]、[`Dictionary`]、[`InnerList`]の要素にもなる
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item<'a> {
    pub bare_item: BareItem<'a>,
    pub params: Parameters<'a>,
}

/// [`List`]か[`Dictionary`]の要素になる、[`Item`]の並び
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InnerList<'a> {
    pub items: Vec<Item<'a>>,
    pub params: Parameters<'a>,
}

/// [`List`]か[`Dictionary`]の要素
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Member<'a> {
    Item(Item<'a>),
    InnerList(InnerList<'a>),
}

impl<'a> Item<'a> {
    /// パラメーターのない値を作る
    pub fn new(bare_item: impl Into<BareItem<'a>>) -> Self {
        Self {
            bare_item: bare_item.into(),
            params: Parameters::new(),
        }
    }
}

impl<'a> From<Item<'a>> for Member<'a> {
    fn from(item: Item<'a>) -> Self {
        Self::Item(item)
    }
}

impl<'a> From<InnerList<'a>> for Member<'a> {
    fn from(inner_list: InnerList<'a>) -> Self {
        Self::InnerList(inner_list)
    }
}
