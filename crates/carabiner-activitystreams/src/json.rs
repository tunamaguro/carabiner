//! 値の意味は、`type`ではなくプロパティの位置で決まる。同じ値のいろいろな書き方は、ここで1つにそろえる。

use std::collections::BTreeMap;

use serde_json::value::RawValue;

/// 読むJSONオブジェクトのプロパティ
///
/// 値は、名前を指定して読むまで解釈しない。文書の深さと、読まないプロパティの中身は、スタックもメモリも使わない。
pub(crate) struct Properties<'a>(BTreeMap<String, &'a RawValue>);

impl<'a> Properties<'a> {
    pub(crate) fn read(object: &'a RawValue) -> Option<Self> {
        // 使えない値を並べた文書で、捨てるだけのエラーを作る時間を省く
        if !object.get().starts_with('{') {
            return None;
        }
        serde_json::from_str(object.get()).ok().map(Self)
    }

    /// 1つなら配列で包まない書き方もあるので、単独の値は、要素が1つの配列とみなす
    pub(crate) fn items(&self, name: &str) -> impl Iterator<Item = &'a RawValue> {
        let items = match self.0.get(name).copied() {
            Some(array) if array.get().starts_with('[') => {
                serde_json::from_str(array.get()).unwrap_or_default()
            }
            value => Vec::from_iter(value),
        };
        items.into_iter().filter(|value| value.get() != "null")
    }

    pub(crate) fn flag(&self, name: &str) -> Option<bool> {
        self.0.get(name)?.get().parse().ok()
    }

    pub(crate) fn string(&self, name: &str) -> Option<String> {
        self.items(name).find_map(string)
    }

    /// IRI。オブジェクトが埋め込まれていれば、その`id`
    pub(crate) fn iris(&self, name: &str) -> impl Iterator<Item = String> {
        self.items(name)
            .filter_map(|value| string(value).or_else(|| Properties::read(value)?.string("id")))
    }

    pub(crate) fn iri(&self, name: &str) -> Option<String> {
        self.iris(name).next()
    }

    /// 人が読む文章。`contentMap`のように、言語ごとにだけ書かれていれば、そのうちの1つ
    pub(crate) fn text(&self, name: &str) -> String {
        let plain = self
            .items(name)
            .find_map(|text| string(text).or_else(|| Properties::read(text)?.string("@value")));
        let translated = || {
            let translations = Properties::read(self.0.get(&format!("{name}Map"))?)?;
            translations.0.into_values().find_map(string)
        };
        plain.or_else(translated).unwrap_or_default()
    }

    /// 人が見るページのURL。動画では、動画のファイルへの`Link`も`url`に並んでいる
    pub(crate) fn page(&self) -> Option<String> {
        self.items("url").find_map(|link| {
            let media_type = Properties::read(link).and_then(|link| link.string("mediaType"));
            let is_page = media_type.is_none_or(|media_type| media_type == "text/html");
            href(link).filter(|_| is_page)
        })
    }

    /// `type`のうち、`from_name`が知っている最初のもの
    pub(crate) fn kind<T>(&self, from_name: impl Fn(&str) -> Option<T>) -> Option<T> {
        self.items("type")
            .find_map(|kind| from_name(&string(kind)?))
    }
}

/// 空の文字列は、値がないのと同じに扱う
pub(crate) fn string(value: &RawValue) -> Option<String> {
    /// `\ud800`のような、文字にならない部分だけを置き換える。`String`として読むと、文章全体を失う
    struct Lossy;

    impl serde::de::Visitor<'_> for Lossy {
        type Value = String;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a string")
        }

        fn visit_bytes<E>(self, text: &[u8]) -> Result<String, E> {
            Ok(String::from_utf8_lossy(text).into_owned())
        }
    }

    if !value.get().starts_with('"') {
        return None;
    }
    let mut json = serde_json::Deserializer::from_str(value.get());
    let text = serde::Deserializer::deserialize_bytes(&mut json, Lossy);
    text.ok().filter(|text| !text.is_empty())
}

/// リンク先のURL。`Link`でも、URLの文字列だけでも書ける
pub(crate) fn href(link: &RawValue) -> Option<String> {
    string(link).or_else(|| Properties::read(link)?.string("href"))
}

/// 書くJSONオブジェクトのプロパティ
pub(crate) type Written = BTreeMap<&'static str, Box<RawValue>>;

/// 値のないプロパティは書かない
pub(crate) fn object<const N: usize>(properties: [(&'static str, Box<RawValue>); N]) -> Written {
    let mut properties = Written::from(properties);
    properties.retain(|_, value| !matches!(value.get(), "null" | "[]" | r#""""#));
    properties
}

pub(crate) fn raw(value: &(impl serde::Serialize + ?Sized)) -> Box<RawValue> {
    serde_json::value::to_raw_value(value).expect("the value has no map with non-string keys")
}
