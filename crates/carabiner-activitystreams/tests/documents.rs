use carabiner_activitystreams::{Collection, Object, ObjectOrLink, PUBLIC, is_public};
use serde_json::json;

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
    // tokioのワーカーのスレッドの既定（2 MiB）の半分で試す
    let thread = std::thread::Builder::new().stack_size(1024 * 1024);
    let handle = thread.spawn(move || {
        let value: ObjectOrLink = serde_json::from_str(&json).unwrap();
        assert_eq!(value.clone(), value);
        assert!(serde_json::to_string(&value).unwrap().len() > json.len());
    });
    handle.unwrap().join().unwrap();
}

#[test]
fn public_is_written_in_three_ways() {
    for iri in [PUBLIC, "as:Public", "Public"] {
        assert!(is_public(iri), "{iri}");
    }
    assert!(!is_public("https://example.com/users/alice/followers"));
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
