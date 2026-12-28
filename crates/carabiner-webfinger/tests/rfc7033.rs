use std::collections::BTreeMap;

use carabiner_webfinger::{AcctUri, Jrd, Link, Query};
use serde_json::json;

fn link(rel: &str, href: &str) -> Link {
    Link {
        href: Some(href.to_owned()),
        ..Link::new(rel)
    }
}

/// RFC 7033の3.1節と4.3節の例
#[test]
fn queries_are_written_as_in_the_rfc() {
    let issuer = "resource=acct%3Acarol%40example.com&rel=http%3A%2F%2Fopenid.net%2Fspecs%2Fconnect%2F1.0%2Fissuer";
    let query = Query {
        resource: "acct:carol@example.com".to_owned(),
        rel: vec!["http://openid.net/specs/connect/1.0/issuer".to_owned()],
    };
    assert_eq!(query.to_string(), issuer);

    let two_rels = "resource=acct%3Abob%40example.com&rel=http%3A%2F%2Fwebfinger.example%2Frel%2Fprofile-page&rel=http%3A%2F%2Fwebfinger.example%2Frel%2Fbusinesscard";
    let query: Query = two_rels.parse().unwrap();
    assert_eq!(query.resource, "acct:bob@example.com");
    assert_eq!(
        query.rel,
        [
            "http://webfinger.example/rel/profile-page",
            "http://webfinger.example/rel/businesscard"
        ]
    );
}

#[test]
fn plus_and_unencoded_characters_are_read_as_they_are() {
    let query: Query = "resource=acct:a+b@example.com&rel=x=y".parse().unwrap();

    assert_eq!(query.resource, "acct:a+b@example.com");
    assert_eq!(query.rel, ["x=y"]);
}

#[test]
fn malformed_queries_are_rejected() {
    let queries = [
        "",
        "rel=self",
        "Resource=acct:a@example.com",
        "resource",
        "resource=",
        "resource=alice",
        "resource=@alice@example.com",
        "resource=:alice",
        "resource=1a:b",
        "resource=acct:a@example.com&resource=acct:a@example.com",
        "resource=acct:a@example.com%",
        "resource=acct:a@example.com%4",
        "resource=acct:a@example.com%4g",
        "resource=acct:a@example.com%+4",
        "resource=acct:a@example.com%FF",
        "resource=acct:a@example.com&rel=%",
    ];
    for query in queries {
        assert!(query.parse::<Query>().is_err(), "{query}");
    }
}

#[test]
fn a_query_selects_links_by_rel() {
    let mut query = Query {
        resource: "acct:bob@example.com".to_owned(),
        rel: Vec::new(),
    };
    assert!(query.selects(&Link::new("self")));

    query.rel = vec!["author".to_owned(), "self".to_owned()];
    assert!(query.selects(&Link::new("self")));
    assert!(!query.selects(&Link::new("copyright")));
}

/// RFC 7565の4節の例
#[test]
fn an_at_sign_in_the_user_is_encoded() {
    let uri = AcctUri::new("juliet@capulet.example", "shoppingsite.example").unwrap();
    let text = "acct:juliet%40capulet.example@shoppingsite.example";

    assert_eq!(uri.to_string(), text);
    assert_eq!(text.parse(), Ok(uri));
}

#[test]
fn acct_uris_distinguish_the_case_of_the_user_only() {
    let uri: AcctUri = "acct:Alice@Example.COM".parse().unwrap();

    assert_eq!(uri.to_string(), "acct:Alice@example.com");
    assert_ne!(Ok(uri), "acct:alice@example.com".parse());
}

#[test]
fn malformed_acct_uris_are_rejected() {
    let uris = [
        "",
        "alice@example.com",
        "https://example.com/@alice",
        "acct:",
        "acct:alice",
        "acct:@example.com",
        "acct:@alice@example.com",
        "acct:%40alice@example.com",
        "acct:%E3%81%82@example.com",
        "acct:alice@bob@example.com",
        "acct:al ice@example.com",
        "acct:al%20ice@example.com",
        "acct:al%00ice@example.com",
        "acct:al%C2%85ice@example.com",
        "acct:al/ice@example.com",
        "acct:al:ice@example.com",
        "acct:al\u{3042}@example.com",
        "acct:al%4@example.com",
        "acct:al%FF@example.com",
        "acct:alice@",
        "acct:alice@example.com/",
        "acct:alice@example.com?a",
        "acct:alice@example.com#a",
        "acct:alice@ex%61mple.com",
        "acct:alice@\u{4f8b}.example",
        "acct:alice@:443",
        "acct:alice@example.com:",
        "acct:alice@example.com:+80",
        "acct:alice@example.com:65536",
        "acct:alice@::1",
        "acct:alice@[]",
        "acct:alice@[::1",
        "acct:alice@[example.com]",
    ];
    for uri in uris {
        assert!(uri.parse::<AcctUri>().is_err(), "{uri}");
    }
}

/// RFC 7033の3.2節の例
#[test]
fn a_jrd_is_read_and_written_as_in_the_rfc() {
    let json = json!({
        "subject": "http://blog.example.com/article/id/314",
        "aliases": [
            "http://blog.example.com/cool_new_thing",
            "http://blog.example.com/steve/article/7"
        ],
        "properties": {
            "http://blgx.example.net/ns/version": "1.3",
            "http://blgx.example.net/ns/ext": null
        },
        "links": [
            { "rel": "copyright", "href": "http://www.example.com/copyright" },
            {
                "rel": "author",
                "href": "http://blog.example.com/author/steve",
                "titles": {
                    "en-us": "The Magical World of Steve",
                    "fr": "Le Monde Magique de Steve"
                },
                "properties": { "http://example.com/role": "editor" }
            }
        ]
    });
    let text = |text: &str| text.to_owned();
    let jrd = Jrd {
        subject: Some(text("http://blog.example.com/article/id/314")),
        aliases: vec![
            text("http://blog.example.com/cool_new_thing"),
            text("http://blog.example.com/steve/article/7"),
        ],
        properties: BTreeMap::from([
            (
                text("http://blgx.example.net/ns/version"),
                Some(text("1.3")),
            ),
            (text("http://blgx.example.net/ns/ext"), None),
        ]),
        links: vec![
            link("copyright", "http://www.example.com/copyright"),
            Link {
                titles: BTreeMap::from([
                    (text("en-us"), text("The Magical World of Steve")),
                    (text("fr"), text("Le Monde Magique de Steve")),
                ]),
                properties: BTreeMap::from([(
                    text("http://example.com/role"),
                    Some(text("editor")),
                )]),
                ..link("author", "http://blog.example.com/author/steve")
            },
        ],
    };

    assert_eq!(serde_json::to_value(&jrd).unwrap(), json);
    assert_eq!(serde_json::from_value::<Jrd>(json).unwrap(), jrd);
}

/// Mastodonの文書にある応答。`template`はRFC 7033にないメンバーである
#[test]
fn a_response_of_mastodon_is_read() {
    let json = r#"{
        "subject": "acct:Gargron@mastodon.social",
        "aliases": [
            "https://mastodon.social/@Gargron",
            "https://mastodon.social/users/Gargron"
        ],
        "links": [
            {
                "rel": "http://webfinger.net/rel/profile-page",
                "type": "text/html",
                "href": "https://mastodon.social/@Gargron"
            },
            {
                "rel": "self",
                "type": "application/activity+json",
                "href": "https://mastodon.social/users/Gargron"
            },
            {
                "rel": "http://ostatus.org/schema/1.0/subscribe",
                "template": "https://mastodon.social/authorize_interaction?uri={uri}"
            }
        ]
    }"#;
    let jrd: Jrd = serde_json::from_str(json).unwrap();

    let subject: AcctUri = jrd.subject.unwrap().parse().unwrap();
    assert_eq!(
        (subject.user(), subject.host()),
        ("Gargron", "mastodon.social")
    );
    let actor = Link {
        media_type: Some("application/activity+json".to_owned()),
        ..link("self", "https://mastodon.social/users/Gargron")
    };
    assert_eq!(jrd.links[1], actor);
    assert_eq!(
        jrd.links[2],
        Link::new("http://ostatus.org/schema/1.0/subscribe")
    );
}

/// 同じ言語の説明が複数あっても、エラーにしてはならない（RFC 7033の4.4.4.4節）
#[test]
fn repeated_titles_are_not_an_error() {
    let json = r#"{ "links": [{ "rel": "author", "titles": { "und": "a", "und": "b" } }] }"#;
    let jrd: Jrd = serde_json::from_str(json).unwrap();

    assert!(jrd.links[0].titles.contains_key("und"));
}

#[test]
fn a_link_without_rel_is_an_error() {
    let json = r#"{ "links": [{ "href": "https://example.com/" }] }"#;

    assert!(serde_json::from_str::<Jrd>(json).is_err());
}

#[test]
fn an_empty_jrd_is_written_without_members() {
    assert_eq!(serde_json::to_string(&Jrd::default()).unwrap(), "{}");
}
