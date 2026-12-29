use serde::{Deserialize, Serialize};

/// [`NodeInfo`](crate::NodeInfo)のスキーマのバージョン
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Version {
    #[serde(rename = "2.0")]
    V2_0,
    #[serde(rename = "2.1")]
    V2_1,
}

impl Version {
    /// [`WELL_KNOWN_PATH`](crate::WELL_KNOWN_PATH)のJRDで、文書のURLを持つリンクの`rel`
    pub fn rel(self) -> &'static str {
        match self {
            Self::V2_0 => "http://nodeinfo.diaspora.software/ns/schema/2.0",
            Self::V2_1 => "http://nodeinfo.diaspora.software/ns/schema/2.1",
        }
    }

    /// 文書を答えるときの`Content-Type`。取得するときの`Accept`は、`application/json`にする
    pub fn media_type(self) -> &'static str {
        match self {
            Self::V2_0 => {
                "application/json; profile=\"http://nodeinfo.diaspora.software/ns/schema/2.0#\""
            }
            Self::V2_1 => {
                "application/json; profile=\"http://nodeinfo.diaspora.software/ns/schema/2.1#\""
            }
        }
    }
}
