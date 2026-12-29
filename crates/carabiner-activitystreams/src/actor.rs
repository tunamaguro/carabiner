use crate::json::{Properties, object, raw, string};
use crate::{ActorKind, Media};

/// アカウント。文章がなければ空になる
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub kind: ActorKind,
    pub id: String,
    pub inbox: String,
    pub shared_inbox: Option<String>,
    pub outbox: Option<String>,
    pub followers: Option<String>,
    /// `@alice@example.com`の`alice`
    pub preferred_username: Option<String>,
    /// 表示名
    pub name: String,
    /// 自己紹介のHTML
    pub summary: String,
    pub icon: Option<Media>,
    /// 人が見るページ
    pub url: Option<String>,
    pub manually_approves_followers: bool,
    /// ログインしていない人に、公開の投稿を見せないか。GoToSocialの拡張
    pub hides_to_public_from_unauthed_web: Option<bool>,
    /// ログインしていない人に、未収載の投稿を見せないか。GoToSocialの拡張
    pub hides_cc_public_from_unauthed_web: Option<bool>,
    /// 使う前に、[`Key::owner`]がこのアクターかを確かめる
    pub public_keys: Vec<Key>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub id: String,
    /// 鍵を持つ[`Actor`]のID。鍵だけを取得したときは、その[`Actor`]も同じ鍵を公開しているかを確かめる
    pub owner: String,
    pub public_key_pem: String,
}

impl Actor {
    pub fn new(kind: ActorKind, id: String, inbox: String) -> Self {
        Self {
            kind,
            id,
            inbox,
            shared_inbox: None,
            outbox: None,
            followers: None,
            preferred_username: None,
            name: String::new(),
            summary: String::new(),
            icon: None,
            url: None,
            manually_approves_followers: false,
            hides_to_public_from_unauthed_web: None,
            hides_cc_public_from_unauthed_web: None,
            public_keys: Vec::new(),
        }
    }

    pub(crate) fn read(properties: &Properties<'_>) -> Option<Self> {
        let endpoints = properties.items("endpoints").find_map(Properties::read);
        let icon = properties.items("icon").find_map(|icon| {
            let url = string(icon).map(|url| Media {
                kind: String::new(),
                url,
                media_type: None,
                description: String::new(),
            });
            url.or_else(|| Media::read(icon))
        });
        let public_keys = properties.items("publicKey");
        Some(Self {
            kind: properties.kind(ActorKind::from_name)?,
            id: properties.string("id")?,
            inbox: properties.iri("inbox")?,
            // `endpoints`に入れない古い書き方もある
            shared_inbox: endpoints.as_ref().unwrap_or(properties).iri("sharedInbox"),
            outbox: properties.iri("outbox"),
            followers: properties.iri("followers"),
            preferred_username: properties.string("preferredUsername"),
            name: properties.text("name"),
            summary: properties.text("summary"),
            icon,
            url: properties.page(),
            manually_approves_followers: properties.flag("manuallyApprovesFollowers") == Some(true),
            hides_to_public_from_unauthed_web: properties.flag("hidesToPublicFromUnauthedWeb"),
            hides_cc_public_from_unauthed_web: properties.flag("hidesCcPublicFromUnauthedWeb"),
            public_keys: public_keys
                .filter_map(|key| Key::read(&Properties::read(key)?))
                .collect(),
        })
    }

    pub(crate) fn write(&self) -> crate::json::Written {
        let endpoints = self.shared_inbox.as_ref();
        let endpoints = endpoints.map(|inbox| object([("sharedInbox", raw(inbox))]));
        let public_keys = self.public_keys.iter().map(|key| {
            object([
                ("id", raw(&key.id)),
                ("owner", raw(&key.owner)),
                ("publicKeyPem", raw(&key.public_key_pem)),
            ])
        });
        object([
            ("id", raw(&self.id)),
            ("type", raw(self.kind.as_str())),
            ("inbox", raw(&self.inbox)),
            ("endpoints", raw(&endpoints)),
            ("outbox", raw(&self.outbox)),
            ("followers", raw(&self.followers)),
            ("preferredUsername", raw(&self.preferred_username)),
            ("name", raw(&self.name)),
            ("summary", raw(&self.summary)),
            ("icon", raw(&self.icon.as_ref().map(Media::write))),
            ("url", raw(&self.url)),
            (
                "manuallyApprovesFollowers",
                raw(&self.manually_approves_followers),
            ),
            (
                "hidesToPublicFromUnauthedWeb",
                raw(&self.hides_to_public_from_unauthed_web),
            ),
            (
                "hidesCcPublicFromUnauthedWeb",
                raw(&self.hides_cc_public_from_unauthed_web),
            ),
            (
                "publicKey",
                // Akkomaは、配列に入れた鍵を読まない
                match &*Vec::from_iter(public_keys) {
                    [key] => raw(key),
                    keys => raw(keys),
                },
            ),
        ])
    }
}

impl Key {
    pub(crate) fn read(properties: &Properties<'_>) -> Option<Self> {
        Some(Self {
            id: properties.string("id")?,
            owner: properties.iri("owner")?,
            public_key_pem: properties.string("publicKeyPem")?,
        })
    }
}
