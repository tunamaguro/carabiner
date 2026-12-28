use carabiner_activitystreams::{
    Activity, Actor, CONTEXT, Collection, Endpoints, Link, Object, ObjectOrLink, PUBLIC, Type,
};
use serde_json::json;

#[test]
fn a_reply_is_written_as_json() {
    let note = Object {
        id: Some("https://example.com/posts/1".into()),
        r#type: vec![Type::Note],
        content: Some("<p>@bob Hi</p>".into()),
        attributed_to: vec!["https://example.com/users/alice".into()],
        in_reply_to: vec!["https://example.net/posts/9".into()],
        to: vec![PUBLIC.into()],
        tag: vec![
            Link {
                r#type: vec![Type::Mention],
                href: Some("https://example.net/users/bob".into()),
                name: Some("@bob@example.net".into()),
                ..Link::default()
            }
            .into(),
        ],
        extra: [("sensitive".to_owned(), json!(false))]
            .into_iter()
            .collect(),
        ..Object::default()
    };
    let create = Activity {
        actor: note.attributed_to.clone(),
        base: Object {
            ld_context: Some(json!([CONTEXT, { "sensitive": "as:sensitive" }])),
            r#type: vec![Type::Create],
            to: note.to.clone(),
            ..Object::default()
        },
        object: vec![note.into()],
        ..Activity::default()
    };

    assert_eq!(
        serde_json::to_value(&create).unwrap(),
        json!({
            "@context": ["https://www.w3.org/ns/activitystreams", { "sensitive": "as:sensitive" }],
            "type": "Create",
            "actor": "https://example.com/users/alice",
            "to": ["https://www.w3.org/ns/activitystreams#Public"],
            "object": {
                "id": "https://example.com/posts/1",
                "type": "Note",
                "content": "<p>@bob Hi</p>",
                "attributedTo": "https://example.com/users/alice",
                "inReplyTo": "https://example.net/posts/9",
                "to": ["https://www.w3.org/ns/activitystreams#Public"],
                "tag": [{
                    "type": "Mention",
                    "href": "https://example.net/users/bob",
                    "name": "@bob@example.net",
                }],
                "sensitive": false,
            },
        })
    );
}

#[test]
fn an_actor_is_read_from_json() {
    let actor: Actor = serde_json::from_value(json!({
        "@context": [CONTEXT, "https://w3id.org/security/v1"],
        "id": "https://example.com/users/alice",
        "type": "Person",
        "preferredUsername": "alice",
        "inbox": "https://example.com/users/alice/inbox",
        "endpoints": { "sharedInbox": "https://example.com/inbox" },
        "publicKey": { "id": "https://example.com/users/alice#main-key" },
    }))
    .unwrap();

    assert_eq!(actor.id.as_deref(), Some("https://example.com/users/alice"));
    assert_eq!(actor.r#type, [Type::Person]);
    assert_eq!(actor.preferred_username.as_deref(), Some("alice"));
    assert_eq!(
        actor.inbox.as_ref().and_then(ObjectOrLink::iri),
        Some("https://example.com/users/alice/inbox")
    );
    assert_eq!(
        actor.endpoints,
        Some(Endpoints {
            shared_inbox: Some("https://example.com/inbox".into()),
            ..Endpoints::default()
        })
    );
    assert_eq!(
        actor.extra["publicKey"]["id"],
        "https://example.com/users/alice#main-key"
    );
}

#[test]
fn an_iri_is_found_in_every_form() {
    let iri = "https://example.com/1";
    for value in [
        json!(iri),
        json!({ "id": iri }),
        json!({ "type": "Create", "id": iri }),
        json!({ "type": "Link", "href": iri }),
    ] {
        let value: ObjectOrLink = serde_json::from_value(value).unwrap();
        assert_eq!(value.iri(), Some(iri));
    }
}

#[test]
fn an_object_with_a_link_type_is_a_link() {
    let value: ObjectOrLink =
        serde_json::from_value(json!({ "type": ["Note", "Mention"] })).unwrap();
    assert!(matches!(value, ObjectOrLink::Link(_)));
}

#[test]
fn the_deepest_json_does_not_overflow_the_stack() {
    // `serde_json`が読める深さの上限
    let depth = 127;
    let json = r#"{"type":"Question","oneOf":"#.repeat(depth - 1) + "{}" + &"}".repeat(depth - 1);
    let value: ObjectOrLink = serde_json::from_str(&json).unwrap();
    assert!(serde_json::to_string(&value.clone()).unwrap().len() > json.len());
}

#[test]
fn a_document_must_be_an_object() {
    assert!(serde_json::from_value::<Object>(json!("https://example.com/1")).is_err());
    assert!(serde_json::from_value::<ObjectOrLink>(json!([])).is_err());
}

#[test]
fn a_document_with_too_many_objects_is_refused() {
    for (count, is_readable) in [(10_000, true), (10_001, false)] {
        let items = vec![json!({}); count - 1];
        let document = json!({ "type": "Collection", "items": items });
        let as_struct = serde_json::from_value::<Collection>(document.clone());
        assert_eq!(as_struct.is_ok(), is_readable);
        let as_enum = serde_json::from_value::<ObjectOrLink>(document);
        assert_eq!(as_enum.is_ok(), is_readable);
    }
}
