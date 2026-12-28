use std::collections::BTreeMap;

use serde::Serialize;
use serde::ser::SerializeMap;
use serde_json::{Map, Value};

use crate::Type;

/// 値が1つでも配列で書くプロパティ
///
/// JSON-LDとしては、1つの値と、要素が1つの配列は同じ意味である。片方しか読めない実装に備えて、W3Cの例の書き方に合わせる。
const LISTS: [&str; 10] = [
    "attachment",
    "tag",
    "to",
    "bto",
    "cc",
    "bcc",
    "items",
    "orderedItems",
    "oneOf",
    "anyOf",
];

/// 1つの文書に含められるJSONオブジェクトの数
///
/// `{}`の2バイトが1 KB近い構造体になるので、制限しないと、文書の約300倍のメモリを使わせることができる。
const MAX_OBJECTS: usize = 10_000;

/// 読む前の文書が大きすぎないかを確かめる
pub(crate) fn check_size<E: serde::de::Error>(document: &Map<String, Value>) -> Result<(), E> {
    fn count(value: &Value) -> usize {
        match value {
            Value::Array(values) => values.iter().map(count).sum(),
            Value::Object(map) => count_in(map),
            _ => 0,
        }
    }
    fn count_in(map: &Map<String, Value>) -> usize {
        1 + map.values().map(count).sum::<usize>()
    }
    if count_in(document) > MAX_OBJECTS {
        return Err(E::custom("the document has too many objects"));
    }
    Ok(())
}

/// JSONオブジェクトの一部か全部を占める、プロパティの組
pub(crate) trait Properties: Sized {
    /// 自分のプロパティを`map`から取り出す
    fn take(map: &mut Map<String, Value>) -> Self;

    fn write<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error>;
}

/// 残りのプロパティすべて
impl Properties for Map<String, Value> {
    fn take(map: &mut Map<String, Value>) -> Self {
        std::mem::take(map)
    }

    fn write<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
        self.iter()
            .try_for_each(|(key, value)| map.serialize_entry(key, value))
    }
}

/// プロパティの値の全体。値がなければプロパティを書かない。
pub(crate) trait Property: Default {
    /// 型に合わない値は、ないものとして扱う
    fn read(value: Value) -> Self;

    fn write<M: SerializeMap>(&self, map: &mut M, key: &str) -> Result<(), M::Error>;
}

impl<T: Element> Property for Option<T> {
    fn read(value: Value) -> Self {
        T::read(value)
    }

    fn write<M: SerializeMap>(&self, map: &mut M, key: &str) -> Result<(), M::Error> {
        match self {
            Some(value) => map.serialize_entry(key, value),
            None => Ok(()),
        }
    }
}

impl<T: Element> Property for Vec<T> {
    fn read(value: Value) -> Self {
        let mut values: Vec<T> = match value {
            Value::Array(values) => values.into_iter().filter_map(T::read).collect(),
            value => T::read(value).into_iter().collect(),
        };
        // `collect`は、元の配列の領域をそのまま使うことがある
        values.shrink_to_fit();
        values
    }

    fn write<M: SerializeMap>(&self, map: &mut M, key: &str) -> Result<(), M::Error> {
        match self.as_slice() {
            [] => Ok(()),
            [value] if !LISTS.contains(&key) => map.serialize_entry(key, value),
            values => map.serialize_entry(key, values),
        }
    }
}

/// 言語タグごとの文字列
impl Property for BTreeMap<String, String> {
    fn read(value: Value) -> Self {
        let Value::Object(texts) = value else {
            return Self::new();
        };
        let texts = texts.into_iter();
        texts
            .filter_map(|(language, text)| Some((language, String::read(text)?)))
            .collect()
    }

    fn write<M: SerializeMap>(&self, map: &mut M, key: &str) -> Result<(), M::Error> {
        if self.is_empty() {
            return Ok(());
        }
        map.serialize_entry(key, self)
    }
}

/// プロパティの値の1つ
///
/// `Deserialize`で入れ子の値を読むと、階層ごとに[`Value`]を作り直し、時間が深さに比例して増える。
/// そのため、[`Value`]から直接読む。
pub(crate) trait Element: Serialize + Sized {
    /// 型に合わなければ`None`を返す
    fn read(value: Value) -> Option<Self>;
}

impl Element for String {
    fn read(value: Value) -> Option<Self> {
        match value {
            Value::String(text) => Some(text),
            _ => None,
        }
    }
}

/// `@context`が数値の型を決めているので、数値を文字列で書いた文書も正しい
impl Element for u64 {
    fn read(value: Value) -> Option<Self> {
        value.as_u64().or_else(|| value.as_str()?.parse().ok())
    }
}

impl Element for f64 {
    fn read(value: Value) -> Option<Self> {
        let number = value.as_f64().or_else(|| value.as_str()?.parse().ok());
        // JSONに書けない無限大とNaNも、文字列なら書けてしまう
        number.filter(|number| number.is_finite())
    }
}

impl Element for Type {
    fn read(value: Value) -> Option<Self> {
        value.as_str().map(Self::from)
    }
}

impl Element for Value {
    fn read(value: Value) -> Option<Self> {
        (!value.is_null()).then_some(value)
    }
}
