macro_rules! types {
    ($($name:ident,)*) => {
        /// `type`の値
        ///
        /// 文字列からは`From`で作る。Activity Vocabularyにない型は`Other`になる。
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum Type {
            $($name,)*
            Other(String),
        }

        impl Type {
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$name => stringify!($name),)*
                    Self::Other(name) => name,
                }
            }
        }

        impl From<&str> for Type {
            fn from(name: &str) -> Self {
                match name {
                    $(stringify!($name) => Self::$name,)*
                    _ => Self::Other(name.to_owned()),
                }
            }
        }
    };
}

types! {
    Object,
    Link,
    Activity,
    IntransitiveActivity,
    Collection,
    OrderedCollection,
    CollectionPage,
    OrderedCollectionPage,

    Accept,
    TentativeAccept,
    Add,
    Arrive,
    Create,
    Delete,
    Follow,
    Ignore,
    Join,
    Leave,
    Like,
    Offer,
    Invite,
    Reject,
    TentativeReject,
    Remove,
    Undo,
    Update,
    View,
    Listen,
    Read,
    Move,
    Travel,
    Announce,
    Block,
    Flag,
    Dislike,
    Question,

    Application,
    Group,
    Organization,
    Person,
    Service,

    Relationship,
    Article,
    Document,
    Audio,
    Image,
    Video,
    Note,
    Page,
    Event,
    Place,
    Mention,
    Profile,
    Tombstone,
}

impl serde::Serialize for Type {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}
