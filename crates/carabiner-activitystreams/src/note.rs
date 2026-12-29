use crate::NoteKind;
use crate::json::{Properties, Written, href, object, raw};

/// 投稿。文章がなければ空になる
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub kind: NoteKind,
    pub id: String,
    pub attributed_to: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    /// 題名
    pub name: String,
    /// HTML。[`NoteKind::Note`]と[`NoteKind::Question`]では注意書き、ほかの種類では要約のことが多い
    pub summary: String,
    /// HTML
    pub content: String,
    pub sensitive: bool,
    pub mentions: Vec<Mention>,
    pub attachments: Vec<Media>,
    pub in_reply_to: Option<String>,
    pub published: Option<String>,
    pub updated: Option<String>,
    /// 人が見るページ
    pub url: Option<String>,
    /// ほかの投稿を引用しているか。書くときは無視する
    pub is_quote: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    /// 相手の[`Actor`](crate::Actor)のID
    pub href: String,
    /// `@alice@example.com`のような呼び名
    pub name: String,
}

/// 添付ファイルかアイコン
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    /// 書かれた`type`。画像や動画でも、`Document`と書くサーバーが多い
    pub kind: String,
    pub url: String,
    pub media_type: Option<String>,
    /// 代替テキスト
    pub description: String,
}

impl Note {
    pub fn new(kind: NoteKind, id: String, attributed_to: String) -> Self {
        Self {
            kind,
            id,
            attributed_to,
            to: Vec::new(),
            cc: Vec::new(),
            name: String::new(),
            summary: String::new(),
            content: String::new(),
            sensitive: false,
            mentions: Vec::new(),
            attachments: Vec::new(),
            in_reply_to: None,
            published: None,
            updated: None,
            url: None,
            is_quote: false,
        }
    }

    pub(crate) fn read(properties: &Properties<'_>) -> Option<Self> {
        let mentions = properties.items("tag").filter_map(|tag| {
            let tag = Properties::read(tag)?;
            tag.kind(|kind| (kind == "Mention").then_some(()))?;
            Some(Mention {
                href: tag.string("href")?,
                name: tag.text("name"),
            })
        });
        let quotes = ["quote", "quoteUri", "quoteUrl", "_misskey_quote"];
        Some(Self {
            kind: properties.kind(NoteKind::from_name)?,
            id: properties.string("id")?,
            attributed_to: properties.iri("attributedTo")?,
            to: properties.iris("to").collect(),
            cc: properties.iris("cc").collect(),
            name: properties.text("name"),
            summary: properties.text("summary"),
            content: properties.text("content"),
            sensitive: properties.flag("sensitive") == Some(true),
            mentions: mentions.collect(),
            attachments: properties
                .items("attachment")
                .filter_map(Media::read)
                .collect(),
            in_reply_to: properties.iri("inReplyTo"),
            published: properties.string("published"),
            updated: properties.string("updated"),
            url: properties.page(),
            is_quote: quotes
                .iter()
                .any(|name| properties.items(name).next().is_some()),
        })
    }

    pub(crate) fn write(&self) -> Written {
        let mentions = self.mentions.iter().map(|mention| {
            object([
                ("type", raw("Mention")),
                ("href", raw(&mention.href)),
                ("name", raw(&mention.name)),
            ])
        });
        let attachments = self.attachments.iter().map(Media::write);
        let mut note = object([
            ("id", raw(&self.id)),
            ("type", raw(self.kind.as_str())),
            ("attributedTo", raw(&self.attributed_to)),
            ("to", raw(&self.to)),
            ("cc", raw(&self.cc)),
            ("name", raw(&self.name)),
            ("summary", raw(&self.summary)),
            ("sensitive", raw(&self.sensitive)),
            ("tag", raw(&Vec::from_iter(mentions))),
            ("attachment", raw(&Vec::from_iter(attachments))),
            ("inReplyTo", raw(&self.in_reply_to)),
            ("published", raw(&self.published)),
            ("updated", raw(&self.updated)),
            ("url", raw(&self.url)),
        ]);
        // Akkomaは、本文が必ずあるものとして通知を作る
        note.insert("content", raw(&self.content));
        note
    }
}

impl Media {
    pub(crate) fn read(file: &serde_json::value::RawValue) -> Option<Self> {
        let file = Properties::read(file)?;
        let media_type = |properties: &Properties<'_>| {
            let media_type = properties.string("mediaType");
            media_type.or_else(|| properties.string("mimeType"))
        };
        let link = file.items("url").find(|link| href(link).is_some());
        let summary = Some(file.text("summary")).filter(|text| !text.is_empty());
        Some(Self {
            kind: file.string("type").unwrap_or_default(),
            url: link.and_then(href).or_else(|| file.string("href"))?,
            media_type: media_type(&file).or_else(|| media_type(&Properties::read(link?)?)),
            description: summary.unwrap_or_else(|| file.text("name")),
        })
    }

    pub(crate) fn write(&self) -> Written {
        object([
            ("type", raw(&self.kind)),
            ("url", raw(&self.url)),
            ("mediaType", raw(&self.media_type)),
            ("name", raw(&self.description)),
        ])
    }
}
