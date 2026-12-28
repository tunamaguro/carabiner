use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 問い合わせへの応答になるJSON（JSON Resource Descriptor）
///
/// 知らないメンバーは無視して読む。空のメンバーは書かない。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Jrd {
    /// 説明する対象のURI。問い合わせた`resource`と違うことがある
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// `subject`と同じ対象を指す、ほかのURI
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// 対象についての情報。キーは情報の種類を表すURI
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Option<String>>,
    /// 同じ`rel`のリンクが複数あれば、前にあるものほど優先度が高い
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
}

/// 対象から別のリソースへのリンク
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    /// リンクの種類。URIか、`self`のようにIANAに登録された名前
    pub rel: String,
    /// リンク先のメディアタイプ
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// リンク先のURI
    #[serde(skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    /// 人に見せる説明。キーは言語タグで、言語がわからなければ`und`
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub titles: BTreeMap<String, String>,
    /// リンクについての情報。キーは情報の種類を表すURI
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Option<String>>,
}

impl Link {
    /// `rel`だけを持つリンクを作る
    pub fn new(rel: impl Into<String>) -> Self {
        Self {
            rel: rel.into(),
            media_type: None,
            href: None,
            titles: BTreeMap::new(),
            properties: BTreeMap::new(),
        }
    }
}
