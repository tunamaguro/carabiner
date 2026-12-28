use carabiner_activitystreams::ObjectOrLink;
use proptest::collection::{btree_map, vec};
use proptest::prelude::*;
use proptest::sample::select;
use serde_json::{Value, json};

/// 仕様の表にある、プロパティの値の種類
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Texts,
    /// 言語タグごとの文字列
    TextMap,
    Integer,
    Number,
    /// `Object`か`Link`を1つだけ
    Node,
    Nodes,
    /// 1つでも配列で書く`Nodes`
    NodeList,
    Closed,
    Endpoints,
}
use Kind::*;

type Property = (&'static str, Kind);

const OBJECT: &[Property] = &[
    ("id", Text),
    ("name", Text),
    ("nameMap", TextMap),
    ("summary", Text),
    ("summaryMap", TextMap),
    ("content", Text),
    ("contentMap", TextMap),
    ("mediaType", Text),
    ("source", Node),
    ("url", Nodes),
    ("attributedTo", Nodes),
    ("to", NodeList),
    ("bto", NodeList),
    ("cc", NodeList),
    ("bcc", NodeList),
    ("audience", Nodes),
    ("inReplyTo", Nodes),
    ("replies", Node),
    ("likes", Node),
    ("shares", Node),
    ("attachment", NodeList),
    ("tag", NodeList),
    ("icon", Nodes),
    ("image", Nodes),
    ("preview", Nodes),
    ("context", Nodes),
    ("generator", Nodes),
    ("location", Nodes),
    ("published", Text),
    ("updated", Text),
    ("startTime", Text),
    ("endTime", Text),
    ("duration", Text),
];
const LINK: &[Property] = &[
    ("id", Text),
    ("href", Text),
    ("rel", Texts),
    ("mediaType", Text),
    ("hreflang", Text),
    ("name", Text),
    ("nameMap", TextMap),
    ("height", Integer),
    ("width", Integer),
    ("preview", Nodes),
    ("attributedTo", Nodes),
];
const ACTIVITY: &[Property] = &[
    ("actor", Nodes),
    ("object", Nodes),
    ("target", Nodes),
    ("origin", Nodes),
    ("result", Nodes),
    ("instrument", Nodes),
];
const QUESTION: &[Property] = &[("oneOf", NodeList), ("anyOf", NodeList), ("closed", Closed)];
const ACTOR: &[Property] = &[
    ("inbox", Node),
    ("outbox", Node),
    ("following", Node),
    ("followers", Node),
    ("liked", Node),
    ("streams", Nodes),
    ("preferredUsername", Text),
    ("endpoints", Endpoints),
    ("alsoKnownAs", Nodes),
];
const ENDPOINTS: &[Property] = &[
    ("sharedInbox", Text),
    ("proxyUrl", Text),
    ("oauthAuthorizationEndpoint", Text),
    ("oauthTokenEndpoint", Text),
    ("provideClientKey", Text),
    ("signClientKey", Text),
    ("uploadMedia", Text),
];
const COLLECTION: &[Property] = &[
    ("totalItems", Integer),
    ("current", Node),
    ("first", Node),
    ("last", Node),
    ("items", NodeList),
    ("orderedItems", NodeList),
];
const PAGE: &[Property] = &[
    ("partOf", Node),
    ("next", Node),
    ("prev", Node),
    ("startIndex", Integer),
];
const RELATIONSHIP: &[Property] = &[
    ("subject", Node),
    ("object", Nodes),
    ("relationship", Nodes),
];
const PLACE: &[Property] = &[
    ("latitude", Number),
    ("longitude", Number),
    ("accuracy", Number),
    ("altitude", Number),
    ("radius", Number),
    ("units", Text),
];
const PROFILE: &[Property] = &[("describes", Node)];
const TOMBSTONE: &[Property] = &[("formerType", Texts), ("deleted", Text)];

/// 型の名前と、その型で使えるプロパティ
#[rustfmt::skip]
const TYPES: &[(&[&str], &[&[Property]])] = &[
    (
        &["Object", "Article", "Document", "Audio", "Image", "Video", "Note", "Page", "Event", "ext:Type"],
        &[OBJECT],
    ),
    (&["Link", "Mention"], &[LINK]),
    (
        &[
            "Activity", "IntransitiveActivity", "Accept", "TentativeAccept", "Add", "Arrive",
            "Create", "Delete", "Follow", "Ignore", "Join", "Leave", "Like", "Offer", "Invite",
            "Reject", "TentativeReject", "Remove", "Undo", "Update", "View", "Listen", "Read",
            "Move", "Travel", "Announce", "Block", "Flag", "Dislike",
        ],
        &[OBJECT, ACTIVITY],
    ),
    (&["Question"], &[OBJECT, ACTIVITY, QUESTION]),
    (&["Application", "Group", "Organization", "Person", "Service"], &[OBJECT, ACTOR]),
    (&["Collection", "OrderedCollection"], &[OBJECT, COLLECTION]),
    (&["CollectionPage", "OrderedCollectionPage"], &[OBJECT, COLLECTION, PAGE]),
    (&["Relationship"], &[OBJECT, RELATIONSHIP]),
    (&["Place"], &[OBJECT, PLACE]),
    (&["Profile"], &[OBJECT, PROFILE]),
    (&["Tombstone"], &[OBJECT, TOMBSTONE]),
];

fn properties_of(name: &str) -> impl Iterator<Item = Property> {
    let (_, groups) = TYPES
        .iter()
        .find(|(names, _)| names.contains(&name))
        .unwrap();
    groups.iter().copied().flatten().copied()
}

fn text() -> impl Strategy<Value = Value> {
    vec(any::<char>(), 0..8).prop_map(|text| Value::from(String::from_iter(text)))
}

fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        prop::num::f64::NORMAL.prop_map(Value::from),
        text(),
    ];
    leaf.prop_recursive(3, 16, 4, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..4).prop_map(Value::from),
            btree_map("[a-z@:]{0,4}", inner, 0..4).prop_map(|map| json!(map)),
        ]
    })
}

fn node(depth: u32) -> BoxedStrategy<Value> {
    match depth {
        0 => text().boxed(),
        _ => prop_oneof![text(), document(depth - 1)].boxed(),
    }
}

/// 複数の値を持てるプロパティは、2つ以上のときだけ配列で書く
fn one_or_many(value: impl Strategy<Value = Value>) -> impl Strategy<Value = Value> {
    vec(value, 1..4).prop_map(|mut values| match values.len() {
        1 => values.remove(0),
        _ => Value::from(values),
    })
}

fn value(kind: Kind, depth: u32) -> BoxedStrategy<Value> {
    match kind {
        Text => text().boxed(),
        Texts => one_or_many(text()).boxed(),
        TextMap => btree_map("[a-z]{2}", text(), 1..4)
            .prop_map(|map| json!(map))
            .boxed(),
        Integer => any::<u64>().prop_map(Value::from).boxed(),
        Number => prop::num::f64::NORMAL.prop_map(Value::from).boxed(),
        Node => node(depth),
        Nodes => one_or_many(node(depth)).boxed(),
        NodeList => vec(node(depth), 1..4).prop_map(Value::from).boxed(),
        Closed => prop_oneof![any::<bool>().prop_map(Value::from), node(depth)].boxed(),
        Endpoints => object(ENDPOINTS.iter().copied(), 0).boxed(),
    }
}

/// `properties`の一部と、拡張のプロパティを持つJSONオブジェクト
fn object(properties: impl Iterator<Item = Property>, depth: u32) -> impl Strategy<Value = Value> {
    let entry = |(name, kind): Property| {
        let value = value(kind, depth).prop_map(move |value| (name.to_owned(), value));
        prop::option::weighted(0.2, value)
    };
    let entries: Vec<_> = properties.map(entry).collect();
    let extensions = btree_map("ext:[a-z]", any_json(), 0..2);
    (entries, extensions)
        .prop_map(|(entries, extensions)| entries.into_iter().flatten().chain(extensions).collect())
}

/// 仕様の表のとおりの文書
fn document(depth: u32) -> BoxedStrategy<Value> {
    let names: Vec<&str> = TYPES
        .iter()
        .flat_map(|(names, _)| *names)
        .copied()
        .collect();
    (select(names), any::<bool>())
        .prop_flat_map(move |(name, is_extended)| {
            object(properties_of(name), depth).prop_map(move |mut document| {
                document["type"] = if is_extended {
                    json!(["ext:Another", name])
                } else {
                    json!(name)
                };
                document
            })
        })
        .boxed()
}

fn type_of(document: &Value) -> &str {
    let name = &document["type"];
    name.as_str().or_else(|| name[1].as_str()).unwrap()
}

/// 文書と、埋め込まれた文書のすべてのプロパティを書き換える。書かれていないプロパティは`Null`で渡す。
fn rewrite(document: &Value, respell: &impl Fn(Kind, Value) -> Value) -> Value {
    let rewrite_node = |node: &Value| match node {
        Value::Object(_) => rewrite(node, respell),
        _ => node.clone(),
    };
    let mut rewritten = document.clone();
    for (name, kind) in properties_of(type_of(document)) {
        let value = match &document[name] {
            Value::Array(nodes) if kind != Texts => nodes.iter().map(rewrite_node).collect(),
            node if matches!(kind, Node | Nodes) => rewrite_node(node),
            value => value.clone(),
        };
        rewritten[name] = respell(kind, value);
    }
    rewritten
}

fn read(document: &Value) -> ObjectOrLink {
    serde_json::from_value(document.clone()).unwrap()
}

fn write(document: &ObjectOrLink) -> Value {
    serde_json::to_value(document).unwrap()
}

proptest! {
    #[test]
    fn a_document_survives_reading_and_writing(document in document(1)) {
        let read = read(&document);
        prop_assert_eq!(write(&read), document);

        // 仕様にあるプロパティは、どれもフィールドに入る
        let mut extras = vec![match &read {
            ObjectOrLink::Link(link) => &link.extra,
            object => &object.as_object().unwrap().extra,
        }];
        if let ObjectOrLink::Actor(actor) = &read {
            extras.extend(actor.endpoints.as_ref().map(|endpoints| &endpoints.extra));
        }
        for name in extras.into_iter().flat_map(|extra| extra.keys()) {
            prop_assert!(name.starts_with("ext:"), "{} has no field", name);
        }
    }

    #[test]
    fn a_struct_reads_a_document_as_the_enum_does(document in document(1)) {
        macro_rules! compare {
            ($($name:ident),*) => {
                match read(&document) {
                    ObjectOrLink::Iri(_) => unreachable!(),
                    $(ObjectOrLink::$name(expected) => {
                        let read: carabiner_activitystreams::$name = serde_json::from_value(document).unwrap();
                        prop_assert_eq!(read, *expected);
                    })*
                }
            };
        }
        compare!(
            Link, Object, Activity, Question, Actor, Collection, CollectionPage, Relationship,
            Place, Profile, Tombstone
        );
    }

    #[test]
    fn equivalent_spellings_are_equal(document in document(1)) {
        let respelled = rewrite(&document, &|kind, value| match (kind, value) {
            (Texts | Nodes | NodeList | Closed, Value::Array(mut values)) if values.len() == 1 => {
                values.remove(0)
            }
            (Texts | Nodes | NodeList | Closed, value) if !value.is_array() && !value.is_null() => {
                json!([value])
            }
            (Integer | Number, Value::Number(number)) => json!(number.to_string()),
            (_, value) => value,
        });
        prop_assert_eq!(read(&respelled), read(&document));
    }

    #[test]
    fn unreadable_values_are_ignored(document in document(1)) {
        let broken = rewrite(&document, &|kind, value| match (kind, value) {
            (Closed, value) => value,
            (Texts | Nodes | NodeList, Value::Array(mut values)) => {
                values.insert(1, json!([]));
                values.push(json!(1));
                Value::from(values)
            }
            (TextMap, Value::Object(mut texts)) => {
                texts.insert("broken".to_owned(), json!(1));
                Value::from(texts)
            }
            (Integer, Value::Null) => json!(-1),
            (Number, Value::Null) => json!("NaN"),
            (_, Value::Null) => json!(true),
            (_, value) => value,
        });
        prop_assert_eq!(read(&broken), read(&document));
    }

    #[test]
    fn any_object_is_readable(
        document in document(1),
        values in vec((any::<prop::sample::Index>(), any_json()), 0..8),
        name in any_json(),
    ) {
        let mut document = document;
        let properties: Vec<Property> = properties_of(type_of(&document)).collect();
        for (index, value) in values {
            document[index.get(&properties).0] = value;
        }
        prop_assert_eq!(&read(&write(&read(&document))), &read(&document));
        document["type"] = name;
        prop_assert_eq!(&read(&write(&read(&document))), &read(&document));
    }
}
