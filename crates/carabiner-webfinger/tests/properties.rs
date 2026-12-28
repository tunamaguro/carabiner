use std::collections::BTreeMap;

use carabiner_webfinger::{AcctUri, Jrd, Link, Query};
use proptest::collection::{btree_map, vec};
use proptest::option;
use proptest::prelude::*;
use proptest::sample::Index;

/// `String`の既定の生成器は制御文字を出さないので、`char`から作る
fn text() -> impl Strategy<Value = String> {
    vec(any::<char>(), 0..16).prop_map(String::from_iter)
}

/// `&`と`%`を含まない文字列。フォームの形式で特別な意味を持つ`+`と`=`を多めに含める
fn unencoded_text() -> impl Strategy<Value = String> {
    let c = prop_oneof![Just('+'), Just('='), any::<char>()];
    let c = c.prop_filter("needs encoding", |c| !"&%".contains(*c));
    vec(c, 0..16).prop_map(String::from_iter)
}

fn uri() -> impl Strategy<Value = String> {
    ("[A-Za-z][A-Za-z0-9+.-]{0,8}", text()).prop_map(|(scheme, rest)| scheme + ":" + &rest)
}

fn query() -> impl Strategy<Value = Query> {
    (uri(), vec(text(), 0..4)).prop_map(|(resource, rel)| Query { resource, rel })
}

/// 先頭だけは、エンコードの要らない文字にする
fn user() -> impl Strategy<Value = String> {
    let is_allowed = |c: &char| !c.is_whitespace() && !c.is_control();
    let rest = vec(any::<char>().prop_filter("not allowed", is_allowed), 0..8);
    ("[A-Za-z0-9._~!$&'()*+,;=-]", rest).prop_map(|(first, rest)| first + &String::from_iter(rest))
}

fn host() -> impl Strategy<Value = String> {
    let name = "[A-Za-z0-9-]{1,8}(\\.[A-Za-z0-9-]{1,8}){0,2}";
    (name, option::of(any::<u16>())).prop_map(|(name, port)| match port {
        Some(port) => format!("{name}:{port}"),
        None => name,
    })
}

fn properties() -> impl Strategy<Value = BTreeMap<String, Option<String>>> {
    btree_map(text(), option::of(text()), 0..3)
}

fn link() -> impl Strategy<Value = Link> {
    (
        text(),
        option::of(text()),
        option::of(text()),
        btree_map(text(), text(), 0..3),
        properties(),
    )
        .prop_map(|(rel, media_type, href, titles, properties)| Link {
            rel,
            media_type,
            href,
            titles,
            properties,
        })
}

fn jrd() -> impl Strategy<Value = Jrd> {
    (
        option::of(text()),
        vec(text(), 0..3),
        properties(),
        vec(link(), 0..3),
    )
        .prop_map(|(subject, aliases, properties, links)| Jrd {
            subject,
            aliases,
            properties,
            links,
        })
}

/// すべてのバイトをエンコードする。`is_upper`は、16進数を大文字で書くか
fn encode_all(text: &str, is_upper: bool) -> String {
    text.bytes()
        .map(|b| {
            if is_upper {
                format!("%{b:02X}")
            } else {
                format!("%{b:02x}")
            }
        })
        .collect()
}

fn swap_case(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_lowercase() {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

// 書いた値を読むと、元の値に戻る

proptest! {
    #[test]
    fn queries_round_trip(query in query()) {
        let text = query.to_string();

        prop_assert!(text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~%=&".contains(&b)));
        prop_assert_eq!(text.parse(), Ok(query));
    }

    #[test]
    fn acct_uris_round_trip(user in user(), host in host()) {
        let uri = AcctUri::new(&user, &host).unwrap();

        prop_assert_eq!(uri.user(), user);
        prop_assert_eq!(uri.host(), host.to_ascii_lowercase());
        prop_assert_eq!(uri.to_string().parse(), Ok(uri));
    }

    #[test]
    fn jrds_round_trip(jrd in jrd()) {
        let json = serde_json::to_string(&jrd).unwrap();

        prop_assert_eq!(serde_json::from_str::<Jrd>(&json).unwrap(), jrd);
    }
}

// 仕様が許す表記のゆれは、値を変えない

proptest! {
    #[test]
    fn unneeded_encoding_in_a_query_is_ignored(query in query(), is_upper: bool) {
        let mut text = format!("resource={}", encode_all(&query.resource, is_upper));
        for rel in &query.rel {
            text += &format!("&rel={}", encode_all(rel, is_upper));
        }

        prop_assert_eq!(text.parse(), Ok(query));
    }

    #[test]
    fn values_without_ampersands_or_percent_signs_are_read_as_they_are(
        (scheme, rest) in ("[A-Za-z][A-Za-z0-9+.-]{0,8}", unencoded_text()),
        rel in vec(unencoded_text(), 0..4),
    ) {
        let resource = format!("{scheme}:{rest}");
        let mut text = format!("resource={resource}");
        for rel in &rel {
            text += &format!("&rel={rel}");
        }

        prop_assert_eq!(text.parse(), Ok(Query { resource, rel }));
    }

    #[test]
    fn the_order_of_parameters_and_unknown_ones_are_ignored(
        query in query(),
        unknown in "(x[a-z]{0,3}(=[a-z%=]{0,4})?)?",
        (resource_index, unknown_index) in any::<(Index, Index)>(),
    ) {
        let text = query.to_string();
        let mut parameters: Vec<_> = text.split('&').collect();
        let resource = parameters.remove(0);
        parameters.insert(resource_index.index(parameters.len() + 1), resource);
        parameters.insert(unknown_index.index(parameters.len() + 1), &unknown);

        prop_assert_eq!(parameters.join("&").parse(), Ok(query));
    }

    #[test]
    fn acct_uris_are_normalized(user in user(), host in host(), is_upper: bool) {
        let text = format!("ACCT:{}@{}", encode_all(&user, is_upper), swap_case(&host));

        prop_assert_eq!(text.parse(), AcctUri::new(&user, &host));
    }
}

// 仕様に合わない入力は、パニックせずにエラーになる

proptest! {
    #[test]
    fn arbitrary_input_does_not_panic(text in text(), encoded in "[a=&%:@0-9A-F]{0,16}") {
        for text in [text, encoded] {
            let _ = text.parse::<Query>();
            let _ = text.parse::<AcctUri>();
            let _ = format!("resource={text}").parse::<Query>();
            let _ = format!("acct:{text}").parse::<AcctUri>();
        }
    }

    #[test]
    fn an_accepted_host_stays_in_the_authority_of_a_url(host in text(), ascii in "[ -~]{0,4}") {
        for host in [host, format!("a{ascii}"), format!("a:{ascii}")] {
            if let Ok(uri) = AcctUri::new("alice", &host) {
                let is_safe = |b: u8| b.is_ascii_graphic() && !b"/?#@\\%\"<>".contains(&b);
                prop_assert!(uri.host().bytes().all(is_safe));
            }
        }
    }
}
