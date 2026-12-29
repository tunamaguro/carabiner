use crate::json::{object, raw};
use crate::{ActivityKind, Reference};

#[derive(Debug, Clone)]
pub struct Activity {
    pub kind: ActivityKind,
    pub id: String,
    pub actor: String,
    pub object: Reference,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub published: Option<String>,
    /// リアクションの絵文字。確かめていないので、絵文字ではない文字列のこともある
    pub emoji: Option<String>,
}

impl Activity {
    pub fn new(kind: ActivityKind, id: String, actor: String, object: Reference) -> Self {
        Self {
            kind,
            id,
            actor,
            object,
            to: Vec::new(),
            cc: Vec::new(),
            published: None,
            emoji: None,
        }
    }

    pub(crate) fn read(properties: &crate::json::Properties<'_>) -> Option<Self> {
        let content = || Some(properties.text("content")).filter(|text| !text.is_empty());
        Some(Self {
            kind: properties.kind(ActivityKind::from_name)?,
            id: properties.string("id")?,
            actor: properties.iri("actor")?,
            object: properties.items("object").find_map(Reference::read)?,
            to: properties.iris("to").collect(),
            cc: properties.iris("cc").collect(),
            published: properties.string("published"),
            emoji: properties.string("_misskey_reaction").or_else(content),
        })
    }

    pub(crate) fn write(&self) -> crate::json::Written {
        object([
            ("id", raw(&self.id)),
            ("type", raw(self.kind.as_str())),
            ("actor", raw(&self.actor)),
            (
                "object",
                match &self.object {
                    Reference::Iri(iri) => raw(iri),
                    Reference::Embedded(document) => raw(document),
                },
            ),
            ("to", raw(&self.to)),
            ("cc", raw(&self.cc)),
            ("published", raw(&self.published)),
            // Misskeyは`_misskey_reaction`を、ほかのサーバーは`content`を読む
            ("content", raw(&self.emoji)),
            ("_misskey_reaction", raw(&self.emoji)),
        ])
    }
}
