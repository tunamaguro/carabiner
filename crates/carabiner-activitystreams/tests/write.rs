use carabiner_activitystreams::{
    Activity, ActivityKind, Actor, ActorKind, Document, Key, Media, Mention, Note, NoteKind,
    PUBLIC, Reference,
};
use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use serde_json::json;

const ALICE: &str = "https://a.example/alice";
const NOTE: &str = "https://a.example/notes/1";

fn written(document: &Document) -> serde_json::Value {
    serde_json::to_value(document).expect("JSON")
}

fn send(kind: ActivityKind, object: Reference) -> Document {
    let id = "https://a.example/activities/1".to_owned();
    Activity::new(kind, id, ALICE.to_owned(), object).into()
}

#[test]
fn a_post_is_written_in_the_form_servers_read() {
    let note = Note {
        to: vec![PUBLIC.to_owned()],
        mentions: vec![Mention {
            href: ALICE.to_owned(),
            name: "@alice@a.example".to_owned(),
        }],
        attachments: vec![Media {
            kind: "Document".to_owned(),
            url: NOTE.to_owned(),
            media_type: Some("image/png".to_owned()),
            description: "a cat".to_owned(),
        }],
        ..Note::new(NoteKind::Note, NOTE.to_owned(), ALICE.to_owned())
    };
    let create = written(&send(ActivityKind::Create, note.into()));
    let expected = json!({
        "type": "Note", "id": NOTE, "attributedTo": ALICE, "to": [PUBLIC], "content": "", "sensitive": false,
        "tag": [{ "type": "Mention", "href": ALICE, "name": "@alice@a.example" }],
        "attachment": [{ "type": "Document", "url": NOTE, "mediaType": "image/png", "name": "a cat" }],
    });
    assert_eq!(create["object"], expected);
}

#[test]
fn an_actor_is_written_in_the_form_servers_read() {
    let actor = Actor {
        shared_inbox: Some(NOTE.to_owned()),
        hides_to_public_from_unauthed_web: Some(true),
        public_keys: vec![Key {
            id: NOTE.to_owned(),
            owner: ALICE.to_owned(),
            public_key_pem: "PEM".to_owned(),
        }],
        ..Actor::new(ActorKind::Person, ALICE.to_owned(), ALICE.to_owned())
    };
    let mut actor = written(&actor.into());
    actor["@context"].take();
    let expected = json!({
        "@context": null, "type": "Person", "id": ALICE, "inbox": ALICE,
        "endpoints": { "sharedInbox": NOTE },
        "manuallyApprovesFollowers": false,
        "hidesToPublicFromUnauthedWeb": true,
        "publicKey": { "id": NOTE, "owner": ALICE, "publicKeyPem": "PEM" },
    });
    assert_eq!(actor, expected);
}

#[test]
fn a_sent_document_defines_the_extensions_it_uses() {
    let context = written(&Document::ordered_collection(NOTE))["@context"].take();
    assert_eq!(context[0], "https://www.w3.org/ns/activitystreams");
    // `publicKey`を定義する
    assert_eq!(context[1], "https://w3id.org/security/v1");
    for name in [
        "sensitive",
        "manuallyApprovesFollowers",
        "hidesToPublicFromUnauthedWeb",
        "hidesCcPublicFromUnauthedWeb",
        "_misskey_reaction",
    ] {
        assert!(context[2][name].is_string(), "{name}");
    }
}

#[test]
fn a_sent_document_is_embedded_as_it_was_sent() {
    let follow = send(ActivityKind::Follow, Reference::Iri(NOTE.to_owned()));
    let undo = send(ActivityKind::Undo, Reference::Embedded(follow.clone()));
    assert_eq!(written(&undo)["object"], written(&follow));
}

#[test]
fn a_deleted_post_is_a_tombstone() {
    let delete = send(ActivityKind::Delete, Reference::tombstone(NOTE));
    let expected = json!({ "type": "Tombstone", "id": NOTE });
    assert_eq!(written(&delete)["object"], expected);
}

prop_compose! {
    fn media()(kind in ".*", url in ".+", media_type in option::of(".+"), description in ".*") -> Media {
        Media { kind, url, media_type, description }
    }
}

prop_compose! {
    fn note()(
        [id, attributed_to] in [".+", ".+"],
        [to, cc] in [vec(".+", 0..3), vec(".+", 0..3)],
        [name, summary, content] in [".*", ".*", ".*"],
        sensitive: bool,
        mentions in vec((".+", ".*").prop_map(|(href, name)| Mention { href, name }), 0..3),
        attachments in vec(media(), 0..3),
        [in_reply_to, published, updated, url] in [(); 4].map(|()| option::of(".+")),
    ) -> Note {
        Note {
            to, cc, name, summary, content, sensitive, mentions, attachments, in_reply_to, published,
            updated, url,
            ..Note::new(NoteKind::Question, id, attributed_to)
        }
    }
}

prop_compose! {
    fn actor()(
        [id, inbox, name, summary] in [".+", ".+", ".*", ".*"],
        [shared_inbox, outbox, followers, preferred_username, url] in [(); 5].map(|()| option::of(".+")),
        icon in option::of(media()),
        manually_approves_followers: bool,
        [hides_to, hides_cc]: [Option<bool>; 2],
        public_keys in vec(
            (".+", ".+", ".+").prop_map(|(id, owner, public_key_pem)| Key { id, owner, public_key_pem }),
            0..3,
        ),
    ) -> Actor {
        Actor {
            shared_inbox, outbox, followers, preferred_username, name, summary, icon, url,
            manually_approves_followers, public_keys,
            hides_to_public_from_unauthed_web: hides_to,
            hides_cc_public_from_unauthed_web: hides_cc,
            ..Actor::new(ActorKind::Service, id, inbox)
        }
    }
}

proptest! {
    #[test]
    fn a_written_note_is_read_back(note in note()) {
        prop_assert_eq!(Document::from(note.clone()).note(), Some(note));
    }

    #[test]
    fn a_written_actor_is_read_back(actor in actor()) {
        prop_assert_eq!(Document::from(actor.clone()).actor(), Some(actor));
    }

    #[test]
    fn a_written_activity_is_read_back(
        [id, actor, object] in [".+", ".+", ".+"],
        [to, cc] in [vec(".+", 0..3), vec(".+", 0..3)],
        [published, emoji] in [option::of(".+"), option::of(".+")],
    ) {
        let activity = Activity {
            to: to.clone(),
            cc: cc.clone(),
            published: published.clone(),
            emoji: emoji.clone(),
            ..Activity::new(ActivityKind::Like, id.clone(), actor.clone(), Reference::Iri(object.clone()))
        };
        let read = Document::from(activity).activity().expect("an activity");
        prop_assert_eq!(read.kind, ActivityKind::Like);
        prop_assert_eq!(read.object.id(), Some(&*object));
        prop_assert_eq!([read.id, read.actor], [id, actor]);
        prop_assert_eq!([read.to, read.cc], [to, cc]);
        prop_assert_eq!([read.published, read.emoji], [published, emoji]);
    }
}
