use carabiner_nodeinfo::{Metadata, NodeInfo, Services, Software, Usage, Users, Version};
use serde_json::json;

/// スキーマにあるメンバーをすべて持つ文書
#[test]
fn a_full_document_is_read_and_written() {
    let json = json!({
        "version": "2.1",
        "software": {
            "name": "carabiner",
            "version": "0.1.0",
            "repository": "https://example.com/carabiner.git",
            "homepage": "https://example.com/carabiner"
        },
        "protocols": ["activitypub"],
        "services": { "inbound": ["atom1.0"], "outbound": ["rss2.0"] },
        "openRegistrations": true,
        "usage": {
            "users": { "total": 5, "activeHalfyear": 4, "activeMonth": 3 },
            "localPosts": 2,
            "localComments": 1
        },
        "metadata": { "nodeName": "Example", "nodeDescription": "An example" }
    });
    let text = |text: &str| text.to_owned();
    let info = NodeInfo {
        version: Version::V2_1,
        software: Software {
            name: text("carabiner"),
            version: text("0.1.0"),
            repository: Some(text("https://example.com/carabiner.git")),
            homepage: Some(text("https://example.com/carabiner")),
        },
        protocols: vec![text("activitypub")],
        services: Services {
            inbound: vec![text("atom1.0")],
            outbound: vec![text("rss2.0")],
        },
        open_registrations: true,
        usage: Usage {
            users: Users {
                total: Some(5),
                active_halfyear: Some(4),
                active_month: Some(3),
            },
            local_posts: Some(2),
            local_comments: Some(1),
        },
        metadata: Metadata {
            node_name: Some(text("Example")),
            node_description: Some(text("An example")),
        },
    };

    assert_eq!(serde_json::to_value(&info).unwrap(), json);
    assert_eq!(serde_json::from_value::<NodeInfo>(json).unwrap(), info);
}

/// 省けるメンバーがなくても、スキーマが求めるメンバーは空のまま書く
#[test]
fn a_minimal_document_has_every_required_member() {
    let json = json!({
        "version": "2.0",
        "software": { "name": "carabiner", "version": "0.1.0" },
        "protocols": ["activitypub"],
        "services": { "inbound": [], "outbound": [] },
        "openRegistrations": false,
        "usage": { "users": {} },
        "metadata": {}
    });
    let info: NodeInfo = serde_json::from_value(json.clone()).unwrap();

    assert_eq!(serde_json::to_value(&info).unwrap(), json);
}

/// BookWyrmやMastodon 3系は、`services`や`metadata`を書かない
#[test]
fn missing_services_and_metadata_are_read_as_empty() {
    let json = json!({
        "version": "2.0",
        "software": { "name": "example", "version": "1.0" },
        "protocols": ["activitypub"],
        "openRegistrations": false,
        "usage": { "users": {} }
    });
    let info: NodeInfo = serde_json::from_value(json).unwrap();

    assert_eq!(info.services, Services::default());
    assert_eq!(info.metadata, Metadata::default());
}

/// `metadata`のメンバーは、ソフトウェアごとに違う
#[test]
fn unknown_members_are_ignored() {
    let json = json!({
        "version": "2.0",
        "software": { "name": "example", "version": "1.0" },
        "protocols": ["activitypub"],
        "services": { "inbound": [], "outbound": [] },
        "openRegistrations": false,
        "usage": { "users": {} },
        "metadata": { "nodeName": "Example", "maintainer": { "name": "alice" } }
    });
    let info: NodeInfo = serde_json::from_value(json).unwrap();

    assert_eq!(info.metadata.node_name.as_deref(), Some("Example"));
}
