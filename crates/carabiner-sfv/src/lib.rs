//! HTTPの構造化フィールド（[RFC 9651](https://www.rfc-editor.org/rfc/rfc9651)）のパーサーとシリアライザー

mod base64;
mod error;
pub use error::Error;
mod map;
pub use map::OrderedMap;
mod parse;
mod serialize;
mod value;
pub use value::{BareItem, Decimal, Integer, Key, SfString, Token};

/// [`Item`]か[`InnerList`]に付くパラメーター
pub type Parameters = OrderedMap<BareItem>;

/// トップレベルの値の1つ。キーと[`Member`]の、順序を保つ対応表
pub type Dictionary = OrderedMap<Member>;

/// トップレベルの値の1つ。0個以上の[`Member`]の並び
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct List {
    pub members: Vec<Member>,
}

/// トップレベルの値の1つ。[`List`]、[`Dictionary`]、[`InnerList`]の要素にもなる
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub bare_item: BareItem,
    pub params: Parameters,
}

/// [`List`]か[`Dictionary`]の要素になる、[`Item`]の並び
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InnerList {
    pub items: Vec<Item>,
    pub params: Parameters,
}

/// [`List`]か[`Dictionary`]の要素
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Member {
    Item(Item),
    InnerList(InnerList),
}

impl Item {
    /// パラメーターのない値を作る
    pub fn new(bare_item: impl Into<BareItem>) -> Self {
        Self {
            bare_item: bare_item.into(),
            params: Parameters::new(),
        }
    }
}

impl From<Item> for Member {
    fn from(item: Item) -> Self {
        Self::Item(item)
    }
}

impl From<InnerList> for Member {
    fn from(inner_list: InnerList) -> Self {
        Self::InnerList(inner_list)
    }
}
