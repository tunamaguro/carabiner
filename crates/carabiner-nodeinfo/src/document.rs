use serde::{Deserialize, Serialize};

use crate::Version;

/// サーバーのソフトウェアと利用状況を知らせる文書
///
/// 知らないメンバーは無視して読む。`services`と`metadata`は、省くサーバーがあるので、なければ空として読む。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeInfo {
    pub version: Version,
    pub software: Software,
    /// 対応するプロトコル。1つ以上要る。ActivityPubは`activitypub`
    pub protocols: Vec<String>,
    #[serde(default)]
    pub services: Services,
    /// 誰でも登録できるか
    pub open_registrations: bool,
    pub usage: Usage,
    #[serde(default)]
    pub metadata: Metadata,
}

/// サーバーのソフトウェア
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Software {
    /// 名前。使える文字は、英小文字、数字、`-`だけである
    pub name: String,
    pub version: String,
    /// ソースコードのURL。[`Version::V2_0`]の文書には書けない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// ソフトウェアのホームページのURL。[`Version::V2_0`]の文書には書けない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
}

/// 連携する外部のサービス。`rss2.0`や`atom1.0`など
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Services {
    /// 投稿を取り込めるサービス
    pub inbound: Vec<String>,
    /// 投稿を送り出せるサービス
    pub outbound: Vec<String>,
}

/// 利用状況
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub users: Users,
    /// このサーバーの利用者による投稿の数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_posts: Option<u64>,
    /// このサーバーの利用者によるコメントの数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_comments: Option<u64>,
}

/// このサーバーに登録した利用者の数
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Users {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// 過去180日に一度でもログインした利用者の数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_halfyear: Option<u64>,
    /// 過去30日に一度でもログインした利用者の数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_month: Option<u64>,
}

/// ソフトウェアごとに自由に決められる情報
///
/// 仕様はメンバーを定めていない。Mastodonなどが書く、サーバーの名前と説明だけを扱う。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Metadata {
    /// サーバーの名前
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_name: Option<String>,
    /// サーバーの説明
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_description: Option<String>,
}
