/// Activity Streams 2.0
///
/// ## Ref
/// - https://www.w3.org/TR/2017/REC-activitystreams-core-20170523/
/// - https://www.w3.org/TR/2017/REC-activitystreams-vocabulary-20170523/
use serde::{Deserialize, Serialize};

macro_rules! object_kind {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(#[$first_meta:meta])*
            $first:ident
            $(, $(#[$rest_meta:meta])* $rest:ident)*
            $(,)?
        }
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        $(#[$meta])*
        $vis enum $name {
            $(#[$first_meta])*
            $first,
            $($(#[$rest_meta])* $rest),*
        }

        impl $name {
            $vis fn as_str(self) -> &'static str {
                match self {
                    Self::$first => stringify!($first),
                    $(Self::$rest => stringify!($rest)),*
                }
            }
        }

        impl core::str::FromStr for $name {
            type Err = &'static str;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    stringify!($first) => Ok(Self::$first),
                    $(stringify!($rest) => Ok(Self::$rest),)*
                    _ => Err(concat!(
                        "expected one of: ",
                        stringify!($first)
                        $(, ", ", stringify!($rest))*
                    )),
                }
            }
        }
    };
}
object_kind!(
    /// Actor types
    /// https://www.w3.org/TR/activitystreams-vocabulary/#actor-types
    #[derive(Default)]
    pub enum ActorKind {
        /// Describes a software application
        /// https://www.w3.org/TR/activitystreams-vocabulary/#dfn-application
        Application,
        /// Represents a formal or informal collective of Actors
        /// https://www.w3.org/TR/activitystreams-vocabulary/#dfn-group
        Group,
        /// Represents an organization
        /// https://www.w3.org/TR/activitystreams-vocabulary/#dfn-organization
        Organization,
        /// Represents an individual person
        /// https://www.w3.org/TR/activitystreams-vocabulary/#dfn-person
        #[default]
        Person,
        /// Represents a service of any kind
        /// https://www.w3.org/TR/activitystreams-vocabulary/#dfn-service
        Service,
    }
);

/// https://www.w3.org/TR/activitypub/#actor-objects
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Actor {
    #[serde(rename = "type")]
    pub kind: ActorKind,
    /// Actor objectのアドレス
    pub id: String,
    /// https://www.w3.org/TR/activitypub/#inbox
    pub inbox: String,
    /// https://www.w3.org/TR/activitypub/#outbox
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outbox: Option<String>,
    /// ハンドル名
    /// https://www.w3.org/TR/activitypub/#preferredUsername
    #[serde(rename = "preferredUsername", skip_serializing_if = "Option::is_none")]
    pub preferred_username: Option<String>,
    /// https://www.w3.org/TR/activitypub/#following
    #[serde(skip_serializing_if = "Option::is_none")]
    pub following: Option<String>,
    /// https://www.w3.org/TR/activitypub/#followers
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followers: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoints: Option<ServerEndpoints>,
    #[serde(rename = "publicKey", skip_serializing_if = "Option::is_none")]
    pub public_key: Option<ActorPublicKey>,
}

/// https://www.w3.org/TR/activitypub/#endpoints
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerEndpoints {
    #[serde(rename = "sharedInbox", skip_serializing_if = "Option::is_none")]
    pub shared_inbox: Option<String>,
}

/// https://w3c-ccg.github.io/security-vocab/#Key
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActorPublicKey {
    pub id: String,
    pub owner: String,
    #[serde(rename = "publicKeyPem")]
    pub public_key_pem: String,
}

object_kind!(
    /// MultiKey type
    #[derive(Default)]
    pub enum MultiKeyKind {
        #[default]
        Multikey,
    }
);

/// https://www.w3.org/TR/cid-1.0/#Multikey
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Multikey {
    #[serde(rename = "type")]
    pub kind: MultiKeyKind,
    pub id: String,
    pub controller: String,
    #[serde(rename = "publicKeyMultibase")]
    pub public_key_multibase: String,
}

object_kind!(
    /// Follow type
    #[derive(Default)]

    pub enum FollowKind {
        #[default]
        Follow,
    }
);

/// Follow activity
/// https://www.w3.org/TR/activitypub/#follow-activity-inbox
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Follow {
    #[serde(rename = "type")]
    pub kind: FollowKind,
    pub id: String,
    pub actor: String,
    pub object: String,
}

object_kind!(
    /// Accept type
    #[derive(Default)]

    pub enum AcceptKind {
        #[default]
        Accept,
    }
);

/// Accept Follow activity
/// https://www.w3.org/TR/activitypub/#accept-activity-inbox
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Accept<T> {
    #[serde(rename = "type")]
    pub kind: AcceptKind,
    pub id: String,
    pub actor: String,
    pub object: T,
}

object_kind!(
    /// Reject type
    #[derive(Default)]

    pub enum RejectKind {
        #[default]
        Reject,
    }
);

/// Reject activity
/// https://www.w3.org/TR/activitypub/#reject-activity-inbox
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Reject<T> {
    #[serde(rename = "type")]
    pub kind: RejectKind,
    pub id: String,
    pub actor: String,
    pub object: T,
}

object_kind!(
    /// Undo type
    #[derive(Default)]

    pub enum UndoKind {
        #[default]
        Undo,
    }
);

/// Undo activity
/// https://www.w3.org/TR/activitypub/#undo-activity-inbox
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Undo<T> {
    #[serde(rename = "type")]
    pub kind: UndoKind,
    pub id: String,
    pub actor: String,
    pub object: T,
}

/// Mastodon等はinboxに来たActivityへ`@context`があることを要求するので、それ用のラッパー
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WithContext<T> {
    #[serde(rename = "@context")]
    pub context: &'static [&'static str],
    #[serde(flatten)]
    pub inner: T,
}

const AS2_CONTEXT: &str = "https://www.w3.org/ns/activitystreams";
const SECURITY_CONTEXT: &str = "https://w3id.org/security/v1";

impl<T> WithContext<T> {
    pub const fn actor(inner: T) -> Self {
        const CONTEXT: &'static [&str] = &[AS2_CONTEXT, SECURITY_CONTEXT];
        WithContext { context: CONTEXT, inner }
    }

    pub const fn activity(inner: T) -> Self {
        const CONTEXT: &'static [&str] = &[AS2_CONTEXT];
        WithContext { context: CONTEXT, inner }
    }
}
