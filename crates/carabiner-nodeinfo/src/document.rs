use serde::{Deserialize, Serialize};

use crate::Version;

/// 知らないメンバーは無視して読む。`services`と`metadata`は、なければ空として読む
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeInfo {
    pub version: Version,
    pub software: Software,
    /// 1つ以上入れる。ActivityPubは`activitypub`と書く
    pub protocols: Vec<String>,
    #[serde(default)]
    pub services: Services,
    pub open_registrations: bool,
    pub usage: Usage,
    #[serde(default)]
    pub metadata: Metadata,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Software {
    /// 英小文字、数字、`-`だけで書く
    pub name: String,
    pub version: String,
    /// ソースコードのURL。[`Version::V2_0`]の文書では`None`にする
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// サーバーではなく、ソフトウェアのホームページのURL。[`Version::V2_0`]の文書では`None`にする
    #[serde(skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
}

/// サービスは、`rss2.0`や`atom1.0`のような、スキーマにある名前で書く
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Services {
    /// 投稿を取り込めるサービス
    pub inbound: Vec<String>,
    /// 投稿を送り出せるサービス
    pub outbound: Vec<String>,
}

/// このサーバーの利用者と、その投稿だけを数える。公開しない数は`None`にする
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub users: Users,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_posts: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_comments: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Users {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// 過去180日にログインした利用者の数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_halfyear: Option<u64>,
    /// 過去30日にログインした利用者の数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_month: Option<u64>,
}

/// 仕様はメンバーを定めていない。Mastodonなどが書く、サーバーの名前と説明だけを扱う
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Metadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_description: Option<String>,
}
