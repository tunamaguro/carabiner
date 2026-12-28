use std::collections::HashMap;

use carabiner_domain::{AccountId, RichText, Span, SpanKind, WebUrl};

const MAX_TEXT_BYTES: usize = 100_000;

/// 他のサーバーの HTML から、文字、改行、リンク、メンションだけを取り出す
///
/// 長すぎる文章は、途中で切る。
///
/// `find_mentioned` には、リンク先がメンションした相手を指すときに、その相手を返す関数を渡す。
pub(crate) fn parse(html: &str, find_mentioned: impl Fn(&str) -> Option<AccountId>) -> RichText {
    struct OpenLink {
        /// リンクの最初の文字の位置
        start: Option<usize>,
        kind: SpanKind,
    }

    let mut emitter = html5gum::DefaultEmitter::default();
    emitter.naively_switch_states(true);

    let mut text = String::new();
    let mut spans = Vec::new();
    let mut link: Option<OpenLink> = None;
    let mut hidden_element = None;
    let mut pre_depth = 0_usize;
    // 次の文字の前に入れる空白。文字が続かなければ捨てるので、前後と行末に空白は残らない。
    let mut line_breaks = 0;
    let mut has_space = false;

    'tokens: for Ok(token) in html5gum::Tokenizer::new_with_emitter(html, emitter) {
        let (name, start_tag) = match token {
            html5gum::Token::StartTag(tag) => (tag.name.clone(), Some(tag)),
            html5gum::Token::EndTag(tag) => (tag.name, None),
            html5gum::Token::String(chunk) if hidden_element.is_none() => {
                for c in String::from_utf8_lossy(&chunk).chars() {
                    if c == '\n' && pre_depth > 0 {
                        line_breaks += 1;
                        continue;
                    }
                    if c.is_ascii_whitespace() && pre_depth == 0 {
                        has_space = true;
                        continue;
                    }
                    let c = if c == '\t' { ' ' } else { c };
                    if c.is_control() {
                        continue;
                    }
                    if text.len() + line_breaks >= MAX_TEXT_BYTES {
                        break 'tokens;
                    }
                    if !text.is_empty() {
                        if line_breaks > 0 {
                            text.extend(std::iter::repeat_n('\n', line_breaks));
                        } else if has_space {
                            text.push(' ');
                        }
                    }
                    line_breaks = 0;
                    has_space = false;
                    if let Some(link) = &mut link {
                        link.start.get_or_insert(text.len());
                    }
                    text.push(c);
                }
                continue;
            }
            _ => continue,
        };

        if hidden_element.is_some() {
            if start_tag.is_none() && hidden_element.as_ref() == Some(&name) {
                hidden_element = None;
            }
            continue;
        }
        match &**name {
            b"script" | b"style" | b"title" | b"textarea" | b"iframe" | b"noembed"
            | b"noframes" | b"noscript" | b"template" => {
                hidden_element = start_tag.map(|_| name);
            }
            b"br" => line_breaks += 1,
            b"p" => line_breaks = line_breaks.max(2),
            b"div" | b"li" | b"ul" | b"ol" | b"blockquote" | b"pre" | b"tr" | b"hr" | b"h1"
            | b"h2" | b"h3" | b"h4" | b"h5" | b"h6" => {
                line_breaks = line_breaks.max(1);
                if **name == b"pre"[..] {
                    pre_depth = match start_tag {
                        Some(_) => pre_depth + 1,
                        None => pre_depth.saturating_sub(1),
                    };
                }
            }
            b"a" => {
                if let Some(OpenLink {
                    start: Some(start),
                    kind,
                }) = link.take()
                {
                    let end = text.len();
                    spans.push(Span { start, end, kind });
                }
                let href = start_tag
                    .as_ref()
                    .and_then(|tag| tag.attributes.get(&b"href"[..]));
                if let Some(href) = href {
                    let href = String::from_utf8_lossy(href);
                    let kind = match find_mentioned(&href) {
                        Some(account) => Some(SpanKind::Mention(account)),
                        None => WebUrl::parse(&href).map(SpanKind::Link),
                    };
                    link = kind.map(|kind| OpenLink { start: None, kind });
                }
            }
            _ => {}
        }
    }
    if let Some(OpenLink {
        start: Some(start),
        kind,
    }) = link
    {
        let end = text.len();
        spans.push(Span { start, end, kind });
    }
    RichText::new(text, spans)
}

/// メンションをリンクとして書くための情報
pub(crate) struct MentionLink {
    pub(crate) href: String,
    pub(crate) username: String,
}

/// Mastodon と同じ形の HTML にする
///
/// `links` にないメンションは、ただの文字として書く。
pub(crate) fn render(body: &RichText, links: &HashMap<AccountId, MentionLink>) -> String {
    if body.text().is_empty() {
        return String::new();
    }
    let mut html = "<p>".to_owned();
    for (segment, kind) in body.segments() {
        let mention = match kind {
            Some(SpanKind::Mention(id)) => links.get(id),
            _ => None,
        };
        if let Some(MentionLink { href, username }) = mention {
            html.push_str(&format!(
                r#"<span class="h-card" translate="no"><a href="{}" class="u-url mention">@<span>{}</span></a></span>"#,
                escape(href),
                escape(username),
            ));
        } else if let Some(SpanKind::Link(url)) = kind {
            html.push_str(&format!(
                r#"<a href="{}" target="_blank" rel="nofollow noopener noreferrer" translate="no">{}</a>"#,
                escape(url.as_str()),
                escape(segment),
            ));
        } else {
            let escaped = escape(&segment.replace('\r', ""));
            let mut rest = &*escaped;
            while let Some(at) = rest.find('\n') {
                let after = rest[at..].trim_start_matches('\n');
                html.push_str(&rest[..at]);
                html.push_str(if rest.len() - at - after.len() == 1 {
                    "<br />"
                } else {
                    "</p><p>"
                });
                rest = after;
            }
            html.push_str(rest);
        }
    }
    html.push_str("</p>");
    html
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use carabiner_domain::{AccountId, RichText, Span, SpanKind, WebUrl};

    const ALICE: &str = "https://peer.example/@alice";

    /// 装飾を `[文字](種類)` と書いた文字列にする
    fn describe(html: &str) -> String {
        let body = super::parse(html, |href| (href == ALICE).then(|| AccountId::from_i64(7)));
        let segments = body.segments().map(|(text, kind)| match kind {
            None => text.to_owned(),
            Some(SpanKind::Link(url)) => format!("[{text}]({})", url.as_str()),
            Some(SpanKind::Mention(id)) => format!("[{text}]({})", id.as_i64()),
        });
        segments.collect()
    }

    #[test]
    fn a_post_of_mastodon_keeps_its_text_links_and_mentions() {
        let html = concat!(
            r#"<p>hi <span class="h-card" translate="no"><a href="https://peer.example/@alice" class="u-url mention">@<span>alice</span></a></span> "#,
            r#"see <a href="https://example.com/a?b=1&amp;c=2" target="_blank" rel="nofollow noopener" translate="no"><span class="invisible">https://</span><span class="">example.com/a?b=1&amp;c=2</span><span class="invisible"></span></a><br />line two</p>"#,
            r#"<p>second para &lt;3</p>"#,
        );

        assert_eq!(
            describe(html),
            "hi [@alice](7) see [https://example.com/a?b=1&c=2](https://example.com/a?b=1&c=2)\nline two\n\nsecond para <3"
        );
    }

    #[test]
    fn hostile_html_leaves_only_harmless_text() {
        let cases = [
            ("a<script>alert('<b>x</b>')</script>b", "ab"),
            ("a<style>p { color: red }</style>b", "ab"),
            ("a<script>alert(1)", "a"),
            (r#"<a href="javascript:alert(1)">click</a>"#, "click"),
            ("<img src=x onerror=alert(1)>text", "text"),
            ("a<!-- <p>hidden</p> -->b", "ab"),
            ("a\u{0}\u{7}b", "ab"),
        ];
        for (html, expected) in cases {
            assert_eq!(describe(html), expected, "{html}");
        }
    }

    #[test]
    fn a_local_post_becomes_escaped_html() {
        let text = "<b> & \"@alice\nhttps://a.example/?a=1&b=2\n\nend";
        let span = |covered: &str, kind| {
            let start = text.find(covered).unwrap();
            let end = start + covered.len();
            Span { start, end, kind }
        };
        let url = "https://a.example/?a=1&b=2";
        let body = RichText::new(
            text.to_owned(),
            vec![
                span("@alice", SpanKind::Mention(AccountId::from_i64(7))),
                span(url, SpanKind::Link(WebUrl::parse(url).unwrap())),
            ],
        );

        let alice = super::MentionLink {
            href: ALICE.to_owned(),
            username: "alice".to_owned(),
        };
        let html = super::render(&body, &[(AccountId::from_i64(7), alice)].into());

        assert_eq!(
            html,
            concat!(
                r#"<p>&lt;b&gt; &amp; &quot;<span class="h-card" translate="no"><a href="https://peer.example/@alice" class="u-url mention">@<span>alice</span></a></span><br />"#,
                r#"<a href="https://a.example/?a=1&amp;b=2" target="_blank" rel="nofollow noopener noreferrer" translate="no">https://a.example/?a=1&amp;b=2</a></p><p>end</p>"#,
            )
        );
    }
}
