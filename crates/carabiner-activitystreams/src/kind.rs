macro_rules! kinds {
    ($name:ident { $($kind:ident),* $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($kind),*
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$kind => stringify!($kind)),*
                }
            }

            pub(crate) fn from_name(name: &str) -> Option<Self> {
                match name {
                    $(stringify!($kind) => Some(Self::$kind),)*
                    _ => None,
                }
            }
        }
    };
}

kinds!(ActivityKind {
    Create,
    Update,
    Delete,
    Follow,
    Accept,
    Reject,
    Like,
    EmojiReact,
    Announce,
    Undo,
    Block,
});

kinds!(NoteKind {
    Note,
    Question,
    Article,
    Page,
    Image,
    Audio,
    Video,
    Event,
});

kinds!(ActorKind {
    Person,
    Service,
    Application,
    Group,
    Organization,
});
