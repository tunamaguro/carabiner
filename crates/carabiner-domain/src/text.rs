/// 位置を示した装飾を持つ文章
///
/// 投稿の本文と自己紹介を、書かれた場所や形式によらずこの形で持つ。
/// 許した装飾しか表せないので、外から受け取った文章に危険な内容が紛れても表示に出ない。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RichText {
    text: String,
    spans: Vec<Span>,
}

/// 文章のうち、`start` から `end` の手前までのバイト範囲に付いた装飾
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: SpanKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanKind {
    Link(WebUrl),
    Mention(crate::AccountId),
}

/// `http` か `https` の URL
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WebUrl(String);

impl WebUrl {
    pub fn parse(url: &str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let is_web = scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http");
        let has_host = !rest.is_empty() && !rest.starts_with(['/', '?', '#']);
        let is_clean = !url.contains(|c: char| c.is_whitespace() || c.is_control());
        (is_web && has_host && is_clean).then(|| Self(url.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl RichText {
    /// 範囲が文字の境界にない装飾、空の装飾、前の装飾と重なる装飾は捨てる
    pub fn new(text: String, mut spans: Vec<Span>) -> Self {
        spans.sort_by_key(|span| span.start);
        let mut end = 0;
        spans.retain(|span| {
            let is_valid = span.start >= end
                && text
                    .get(span.start..span.end)
                    .is_some_and(|covered| !covered.is_empty());
            if is_valid {
                end = span.end;
            }
            is_valid
        });
        Self { text, spans }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// 前から順に並び、重ならない
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// 文章を前から順に、装飾のない部分とある部分に分ける
    pub fn segments(&self) -> impl Iterator<Item = (&str, Option<&SpanKind>)> {
        let mut plain_start = 0;
        let mut segments = Vec::with_capacity(self.spans.len() * 2 + 1);
        for span in &self.spans {
            segments.push((&self.text[plain_start..span.start], None));
            segments.push((&self.text[span.start..span.end], Some(&span.kind)));
            plain_start = span.end;
        }
        segments.push((&self.text[plain_start..], None));
        segments.into_iter().filter(|(text, _)| !text.is_empty())
    }
}

/// 利用者が書いた文章から見つけた、装飾の候補
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Token {
    Url(WebUrl),
    Handle(crate::Handle),
}

/// 文章から URL と `@user`、`@user@host` を探し、バイト範囲と一緒に前から順に返す
pub(crate) fn find_tokens(text: &str) -> Vec<(std::ops::Range<usize>, Token)> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let follows_word = text[..at]
            .chars()
            .next_back()
            .is_some_and(|before| before.is_ascii_alphanumeric() || "_/@".contains(before));
        let found = if follows_word {
            None
        } else if rest.starts_with("https://") || rest.starts_with("http://") {
            let end = rest
                .find(|c: char| {
                    c.is_whitespace() || c.is_control() || "<>\"「」『』（）、。".contains(c)
                })
                .unwrap_or(rest.len());
            let mut url = rest[..end].trim_end_matches(['.', ',', ':', ';', '!', '?', '\'']);
            while url.ends_with(')') && url.matches(')').count() > url.matches('(').count() {
                url = &url[..url.len() - 1];
            }
            WebUrl::parse(url).map(|parsed| (url.len(), Token::Url(parsed)))
        } else if c == '@' {
            let end = rest[1..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || "_-.@:".contains(c)))
                .map_or(rest.len(), |end| end + 1);
            let handle = rest[..end].trim_end_matches(['.', '-', ':']);
            handle
                .parse()
                .ok()
                .map(|parsed| (handle.len(), Token::Handle(parsed)))
        } else {
            None
        };
        match found {
            Some((len, token)) => {
                tokens.push((at..at + len, token));
                at += len;
            }
            None => at += c.len_utf8(),
        }
    }
    tokens
}
