use carabiner_activitystreams::{Document, Note, is_public};
use proptest::prelude::*;
use serde_json::{Value, json};

const ALICE: &str = "https://a.example/alice";
const NOTE: &str = "https://a.example/notes/1";

fn document(json: Value) -> Document {
    serde_json::from_value(json).expect("a JSON object")
}

fn note(mut properties: Value) -> Note {
    properties["type"] = "Note".into();
    properties["id"] = NOTE.into();
    if properties.get("attributedTo").is_none() {
        properties["attributedTo"] = ALICE.into();
    }
    document(properties).note().expect("a note")
}

#[test]
fn equivalent_forms_are_read_as_the_same_value() {
    let image =
        json!({ "attachment": [{ "url": NOTE, "mediaType": "image/png", "name": "a cat" }] });
    for (form, canonical) in [
        (
            json!({ "attributedTo": [{ "type": "Person", "id": ALICE }, NOTE] }),
            json!({ "attributedTo": ALICE }),
        ),
        (json!({ "to": { "id": ALICE } }), json!({ "to": [ALICE] })),
        (
            json!({ "content": "", "contentMap": { "ja": "本文" } }),
            json!({ "content": "本文" }),
        ),
        (
            json!({ "content": [{ "@value": "本文", "@language": "ja" }] }),
            json!({ "content": "本文" }),
        ),
        (
            json!({ "url": [{ "mediaType": "video/mp4", "href": "https://a.example/1.mp4" }, { "href": NOTE }] }),
            json!({ "url": NOTE }),
        ),
        (
            json!({ "attachment": { "url": [{ "href": NOTE, "mediaType": "image/png" }], "summary": "a cat" } }),
            image.clone(),
        ),
        (
            json!({ "attachment": { "href": NOTE, "mimeType": "image/png", "name": "a cat" } }),
            image,
        ),
        (
            json!({ "tag": [null, "#cat", { "type": "Hashtag", "href": NOTE }, { "type": ["Mention"], "href": ALICE }] }),
            json!({ "tag": { "type": "Mention", "href": ALICE } }),
        ),
        (json!({ "_misskey_quote": NOTE }), json!({ "quote": NOTE })),
    ] {
        assert_eq!(note(form.clone()), note(canonical), "{form}");
    }
}

#[test]
fn text_with_a_broken_character_is_kept() {
    let json = r#"{ "type": "Note", "id": "a", "attributedTo": "b", "content": "cat \ud83d" }"#;
    let document: Document = serde_json::from_str(json).expect("a JSON object");
    let note = document.note().expect("a note");
    assert!(note.content.starts_with("cat "));
}

#[test]
fn the_role_of_a_document_is_found_among_other_types() {
    let person = document(json!({ "type": ["ext:Bot", "Person"], "id": ALICE, "inbox": ALICE }));
    assert!(person.actor().is_some());
    assert!(person.note().is_none());
    assert!(person.activity().is_none());
}

#[test]
fn a_document_without_an_author_is_not_a_note() {
    assert!(
        document(json!({ "type": "Note", "id": NOTE }))
            .note()
            .is_none()
    );
}

#[test]
fn an_activity_of_an_extended_type_has_its_actor_object_and_emoji() {
    let reaction = json!({
        "type": "EmojiReact", "id": NOTE, "actor": { "id": ALICE }, "object": [{ "type": "Note", "id": NOTE }],
        "content": "a", "_misskey_reaction": "b",
    });
    let reaction = document(reaction).activity().expect("a reaction");
    assert_eq!(reaction.actor, ALICE);
    assert_eq!(reaction.object.id(), Some(NOTE));
    assert!(matches!(
        reaction.object,
        carabiner_activitystreams::Reference::Embedded(_)
    ));
    assert_eq!(reaction.emoji.as_deref(), Some("b"));
}

#[test]
fn a_shared_inbox_is_found_outside_endpoints() {
    let actor = json!({ "type": "Person", "id": ALICE, "inbox": ALICE, "sharedInbox": NOTE });
    let actor = document(actor).actor().expect("an actor");
    assert_eq!(actor.shared_inbox.as_deref(), Some(NOTE));
}

#[test]
fn a_key_is_read_alone_or_from_its_owner() {
    let json = json!({ "id": NOTE, "owner": ALICE, "publicKeyPem": "PEM" });
    let owner = document(
        json!({ "type": "Person", "id": ALICE, "inbox": ALICE, "publicKey": [json, NOTE] }),
    );
    let key = carabiner_activitystreams::Key {
        id: NOTE.to_owned(),
        owner: ALICE.to_owned(),
        public_key_pem: "PEM".to_owned(),
    };
    assert_eq!(owner.key(), None);
    assert_eq!(
        owner.actor().expect("an actor").public_keys,
        std::slice::from_ref(&key)
    );
    assert_eq!(document(json).key(), Some(key));
}

#[test]
fn every_spelling_of_public_is_public() {
    assert!(
        [carabiner_activitystreams::PUBLIC, "as:Public", "Public"]
            .into_iter()
            .all(is_public)
    );
    assert!(!is_public(ALICE));
}

#[test]
fn only_a_json_object_is_a_document() {
    for json in ["[]", "null", r#""https://a.example/1""#, r#"{"id": }"#] {
        assert!(serde_json::from_str::<Document>(json).is_err(), "{json}");
    }
}

#[test]
fn a_document_is_saved_as_it_arrived() {
    let json = r#"[{ "ext:b": 1.50, "type": "Note", "ext:a": [{}, 12345678901234567890123] }]"#;
    let documents: Vec<Document> = serde_json::from_str(json).expect("documents");
    assert_eq!(serde_json::to_string(&documents).expect("JSON"), json);
}

#[test]
fn a_deeply_nested_document_does_not_overflow_the_stack() {
    let head = r#"{"type":"Undo","id":"a","actor":"b","object":"#;
    let depth = 1024 * 1024 / (head.len() + 1);
    let json = head.repeat(depth) + "{}" + &"}".repeat(depth);
    let read = move || {
        let document: Document = serde_json::from_str(&json).expect("a JSON object");
        let undo = document.activity().expect("an activity");
        assert!(Document::from(undo).activity().is_some());
    };
    let thread = std::thread::Builder::new().stack_size(1024 * 1024);
    let thread = thread.spawn(read).expect("a thread");
    thread.join().expect("the stack is large enough");
}

fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        ".{0,4}".prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 16, 4, |value| {
        let name = proptest::sample::select(vec!["id", "type", "url", "href", "@value"]);
        prop_oneof![
            proptest::collection::vec(value.clone(), 0..4).prop_map(Value::from),
            proptest::collection::btree_map(name, value, 0..4).prop_map(|object| json!(object)),
        ]
    })
}

proptest! {
    #[test]
    fn a_broken_property_does_not_hide_the_others(
        broken in any_json(),
        names in proptest::sample::subsequence(
            vec![
                "to", "cc", "name", "summary", "contentMap", "sensitive", "tag", "attachment",
                "inReplyTo", "published", "updated", "url", "quote",
            ],
            1..13,
        ),
    ) {
        let mut properties = json!({ "content": "a" });
        for name in names {
            properties[name] = broken.clone();
        }
        prop_assert_eq!(note(properties).content, "a");
    }
}
