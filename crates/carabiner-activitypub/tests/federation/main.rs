mod fake_store;
mod peer;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::{Method, Request, StatusCode};
use base64::Engine;
use carabiner_activitypub::{Client, ClientConfig, FederationStore, RemoteActor, Server};
use carabiner_domain::port::{Directory, Federation, Follows, Posts};
use carabiner_domain::{
    Account, AccountId, Draft, Event, Follow, FollowId, FollowState, Instance, Post, PostId,
    RichText, Visibility,
};
use carabiner_job_queue::{JobStore, RusqliteQueue};
use serde_json::{Value, json};
use tower::ServiceExt;

use fake_store::FakeStore;
use peer::{ACTIVITY_JSON, Peer, SignaturePlan};

const ORIGIN: &str = "http://carabiner.example";
/// 2026-12-28T00:00:00Z
const NOW: u64 = 1_798_416_000;
const PUBLIC: &str = "https://www.w3.org/ns/activitystreams#Public";

struct TestClock(AtomicU64);

impl carabiner_domain::port::Clock for TestClock {
    fn now(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(self.0.load(Ordering::Relaxed))
    }
}

struct SystemRandom;

impl carabiner_domain::port::Random for SystemRandom {
    fn fill(&self, buf: &mut [u8]) {
        aws_lc_rs::rand::fill(buf).expect("the system has no random source");
    }
}

struct UnusedHasher;

impl carabiner_domain::port::PasswordHasher for UnusedHasher {
    fn hash(
        &self,
        _: String,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<String, carabiner_domain::Failure>> + Send + '_>,
    > {
        unimplemented!("federation does not hash passwords")
    }
}

struct App {
    bob: AccountId,
    clock: Arc<TestClock>,
    store: Arc<FakeStore>,
    client: Arc<Client>,
    instance: Instance,
    server: Server,
    queue: RusqliteQueue,
}

impl App {
    /// `bob`（ID は 1）がいる `origin` のサーバー
    async fn new(origin: &str, allows_insecure_peers: bool) -> Self {
        let clock = Arc::new(TestClock(NOW.into()));
        let store = Arc::new(FakeStore::default());
        store.add_account(local_account(1, "bob"));
        let client = Client::new(ClientConfig {
            origin: origin.to_owned(),
            allows_insecure_peers,
            store: store.clone(),
            federation_store: store.clone(),
            clock: clock.clone(),
            random: Arc::new(SystemRandom),
        })
        .expect("cannot create the client");
        let client = Arc::new(client);
        let instance = Instance::new(carabiner_domain::Ports {
            host: client.host().clone(),
            store: store.clone(),
            directory: client.clone(),
            password_hasher: Arc::new(UnusedHasher),
            clock: clock.clone(),
            random: Arc::new(SystemRandom),
        });
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let queue = RusqliteQueue::new(carabiner_rusqlite::AsyncConnection::new(conn));
        queue.migrate().await.unwrap();
        let server = Server::new(client.clone(), instance.clone(), Arc::new(queue.clone()));
        Self {
            bob: AccountId::from_i64(1),
            clock,
            store,
            client,
            instance,
            server,
            queue,
        }
    }

    async fn start() -> Self {
        let app = Self::new(ORIGIN, true).await;
        let worker = app.server.worker(Arc::new(app.queue.clone()));
        tokio::spawn(async move { worker.run().await });
        app
    }

    async fn request(&self, request: Request<axum::body::Body>) -> StatusCode {
        self.server
            .router()
            .oneshot(request)
            .await
            .unwrap()
            .status()
    }

    async fn get(&self, request: Request<axum::body::Body>) -> (StatusCode, Value) {
        let response = self.server.router().oneshot(request).await.unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX);
        let body = serde_json::from_slice(&body.await.unwrap()).unwrap_or_default();
        (status, body)
    }

    async fn receive(&self, peer: &Peer, name: &str, activity: &Value) -> StatusCode {
        let plan = SignaturePlan::post(&peer.uri(name), activity);
        self.request(peer.sign(plan)).await
    }

    /// 保存された出来事を、本番のジョブと同じように伝える
    async fn announce_events(&self) {
        for event in self.store.take_events() {
            self.server.announce(event).await.unwrap();
        }
    }

    async fn wait_for_posts(&self, count: usize) -> Vec<Post> {
        tokio::time::timeout(Duration::from_secs(20), async {
            while self.store.posts().len() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the posts were not saved");
        self.store.posts()
    }

    async fn look_up(&self, query: &str) -> Option<Account> {
        self.client.find(&query.parse().unwrap()).await.unwrap()
    }

    async fn add_follow(&self, follower: AccountId, followee: AccountId) -> Follow {
        let follow = Follow {
            id: FollowId::new(SystemTime::now(), &SystemRandom),
            follower,
            followee,
            state: FollowState::Accepted,
        };
        assert!(self.store.insert_follow(&follow, None).await.unwrap());
        follow
    }

    async fn publish(&self, text: &str, visibility: Visibility) -> Post {
        let draft = Draft {
            text: text.to_owned(),
            visibility,
            in_reply_to: None,
        };
        self.instance.publish(self.bob, draft).await.unwrap()
    }
}

const BOB_URI: &str = "http://carabiner.example/users/1";

fn local_account(id: i64, username: &str) -> Account {
    Account {
        id: AccountId::from_i64(id),
        handle: username.parse().unwrap(),
        display_name: String::new(),
        bio: RichText::default(),
        approves_followers: false,
        origin_url: None,
    }
}

fn follow_activity(peer: &Peer, name: &str) -> Value {
    json!({
        "id": format!("{}/follows/abc", peer.origin),
        "type": "Follow",
        "actor": peer.uri(name),
        "object": BOB_URI,
    })
}

/// `name` から `bob` へのメンションを含む、公開の投稿
fn create_activity(peer: &Peer, name: &str, note: Value) -> Value {
    let mut object = json!({
        "id": format!("{}/notes/1", peer.origin),
        "type": "Note",
        "attributedTo": peer.uri(name),
        "content": "<p>hi</p>",
        "to": [PUBLIC],
        "tag": [{ "type": "Mention", "href": BOB_URI, "name": "@bob@carabiner.example" }],
    });
    for (key, value) in note.as_object().unwrap() {
        object[key] = value.clone();
    }
    json!({
        "id": format!("{}/activity", object["id"].as_str().unwrap()),
        "type": "Create",
        "actor": peer.uri(name),
        "object": object,
    })
}

/// 署名は、このリポジトリのコードを使わずに `openssl dgst -sha256 -sign` で作った
#[tokio::test]
async fn an_activity_signed_with_openssl_is_accepted() {
    const RFC9421: &[(&str, &str)] = &[
        (
            "content-digest",
            "sha-256=:74YaGZ0yMBnlUChNWPfJecE5fax+LhWjddKOT9hx6Zw=:",
        ),
        (
            "signature-input",
            r#"sig1=("@method" "@target-uri" "content-digest");created=1798416000;keyid="https://peer.example/users/alice#main-key""#,
        ),
        (
            "signature",
            "sig1=:0SvkQ6kbrwMj0PGetSM5E+FDrGhFZ5hf35fyFRH0qnqEyKm2KJ8UZemzTAQtFkY+UFOfF6qrVdhtv1n7fD3P1TdbQQkXVwLM4bQaLpqRnqdMzU36pO/hhXJAjUGrlc5eFLvoNNYEOAd/W0T9ActtEvSVtqo/oX+O2jGW9XV0vrv5T2OpqVhgBClZOu4qKz4RABoIxN109bRMEpE5h9Z4sJi7uZSsbA8HeFNnHZt7xzCZxVyxQ66TWorwl773+hIwppmfyZnB6BAheuwftwG1AVU4P0Iw0ucFboSJ1UXftyl0E3pusULi25IAv/RTTGL9DrQgLxOYNtaCtuERN0s7uA==:",
        ),
    ];
    const CAVAGE: &[(&str, &str)] = &[
        ("date", "Mon, 28 Dec 2026 00:00:00 GMT"),
        (
            "digest",
            "SHA-256=74YaGZ0yMBnlUChNWPfJecE5fax+LhWjddKOT9hx6Zw=",
        ),
        ("content-type", "application/activity+json"),
        (
            "signature",
            r#"keyId="https://peer.example/users/alice#main-key",algorithm="rsa-sha256",headers="(request-target) host date digest content-type",signature="mZCVSsz/lDHgiMCtaupoIr8xPLRJFI5myrqhTnnTa6iZr+W4JI5dlU/fZyF/jLYLJ3SGt9UT0v4IEl+qm0gQBTeqR0tdpnsmEvn5UO1glbF1QWVtZP+BsXhoKppdk4h2frqiSH4OGhOWCVnzK/FFvpE+xSpNoZJss0DhjfBCdRY2VhLsuBbqYV49Z7RvnASFZiyEcbZld7mO5CyhQh2sf6sXzGuSy/WBiscmpHljFAFiaTB5sVZb1mZEo3ln5fFsKFLflBHkoItSxyZ7CZrT7T66Rns3DuIy3I4vyuui9KwYN2oCtC8jaY/HtZjan0EMPpv87IwdiwKXAV7WXIp3og==""#,
        ),
    ];
    const PUBLIC_KEY: &str = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA1NK/Ckd8W86mVSAJCH8YyUcQQKpdSCsua3pTmSczvnt9IJfhUYWdgmzBynNFsljL7BZNyaZEyjIWwJTtJBYUH/Y+VYGvRUxhVX0LATtQCl064jCilT24kfHl/vpkoV3DtsaPadLkfI0CEYjAGHnLhoJJOyTOTr28tZkxmVWgCEqlAHan433phNH5brCZeDuH0Tvs9gzDuwXYEmWJJPs2VvXcRFHnNzeEHRBFrSCBqZtMDHDE6XRYYQww78kB286b8TYvOQMFxhKG9p144uYTDKt6DqQ6gcs5j9R+Y1P3W5qZM4D8Byo8+8o1ve69atIitPiAGplH/4OcqrJ9VdsOXwIDAQAB";
    const BODY: &str = r#"{"id":"https://peer.example/likes/1","type":"Like","actor":"https://peer.example/users/alice","object":"https://carabiner.example/posts/1"}"#;
    let app = App::new("https://carabiner.example", false).await;
    let actor = RemoteActor {
        uri: "https://peer.example/users/alice".to_owned(),
        inbox: "https://peer.example/users/alice/inbox".to_owned(),
        shared_inbox: None,
        followers: None,
        key_id: "https://peer.example/users/alice#main-key".to_owned(),
        public_key: base64::prelude::BASE64_STANDARD.decode(PUBLIC_KEY).unwrap(),
        fetched_at: SystemTime::now(),
    };
    let account = local_account(2, "alice@peer.example");
    app.store.save_actor(&account, &actor).await.unwrap();

    for headers in [RFC9421, CAVAGE] {
        let mut request = Request::post("/inbox");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let status = app.request(request.body(BODY.into()).unwrap()).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{headers:?}");
    }
}

#[tokio::test]
async fn a_signature_must_cover_the_whole_request() {
    const CAVAGE: &str = "(request-target) host date digest";
    const DATE: &str = "Mon, 28 Dec 2026 00:00:00 GMT";
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let activity = follow_activity(&peer, "alice");
    let rfc9421 = |change: fn(&mut SignaturePlan)| {
        let mut plan = SignaturePlan::post(&peer.uri("alice"), &activity);
        change(&mut plan);
        peer.sign(plan)
    };
    let cavage = |covered, date| peer.sign_with_cavage("alice", &activity, covered, date);
    let with_another_body = |mut request: Request<axum::body::Body>| {
        let mut another = activity.clone();
        another["id"] = json!(format!("{}/follows/xyz", peer.origin));
        *request.body_mut() = another.to_string().into();
        request
    };

    for valid in [rfc9421(|_| {}), cavage(CAVAGE, DATE)] {
        assert_eq!(app.request(valid).await, StatusCode::ACCEPTED);
    }
    let refused = [
        (
            "unsigned",
            Request::post("/inbox")
                .body(activity.to_string().into())
                .unwrap(),
        ),
        (
            "no method",
            rfc9421(|plan| plan.covered.retain(|name| *name != "@method")),
        ),
        (
            "no target",
            rfc9421(|plan| plan.covered.retain(|name| *name != "@target-uri")),
        ),
        (
            "no digest",
            rfc9421(|plan| plan.covered.retain(|name| *name != "content-digest")),
        ),
        ("no created", rfc9421(|plan| plan.created = None)),
        ("too old", rfc9421(|plan| plan.created = Some(NOW - 3601))),
        (
            "from the future",
            rfc9421(|plan| plan.created = Some(NOW + 3601)),
        ),
        (
            "for another server",
            rfc9421(|plan| plan.target_origin = "http://other.example"),
        ),
        ("another body", with_another_body(rfc9421(|_| {}))),
        ("cavage: no target", cavage("host date digest", DATE)),
        (
            "cavage: no host",
            cavage("(request-target) date digest", DATE),
        ),
        (
            "cavage: no date",
            cavage("(request-target) host digest", DATE),
        ),
        (
            "cavage: no digest",
            cavage("(request-target) host date", DATE),
        ),
        (
            "cavage: too old",
            cavage(CAVAGE, "Sun, 27 Dec 2026 22:59:59 GMT"),
        ),
        (
            "cavage: another body",
            with_another_body(cavage(CAVAGE, DATE)),
        ),
    ];
    for (name, request) in refused {
        assert_eq!(
            app.request(request).await,
            StatusCode::UNAUTHORIZED,
            "{name}"
        );
    }
}

#[tokio::test]
async fn the_signer_cannot_speak_for_others() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let elsewhere = "http://other.example/1";
    let create = |note| create_activity(&peer, "alice", note);
    let mut of_another_actor = create(json!({}));
    of_another_actor["actor"] = json!(peer.uri("mallory"));
    let mut on_another_server = create(json!({}));
    on_another_server["id"] = json!(elsewhere);
    let forged = [
        of_another_actor,
        on_another_server,
        create(json!({ "id": elsewhere })),
        create(json!({ "attributedTo": peer.uri("mallory") })),
    ];

    for activity in forged {
        let status = app.receive(&peer, "alice", &activity).await;

        // 断ると、ほかの人のアクティビティを転送した相手が、送り直し続ける
        assert_eq!(status, StatusCode::ACCEPTED, "{activity}");
    }
    assert!(app.store.posts().is_empty());
}

#[tokio::test]
async fn a_key_on_another_server_than_its_owner_is_refused() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    let attacker = Peer::start().await;
    let key_id = format!("{}/key", attacker.origin);
    let mut actor = peer.actor_document("alice");
    actor["publicKey"]["id"] = json!(key_id);
    peer.add_actor("alice");
    peer.serve("/users/alice", ACTIVITY_JSON, actor);
    attacker.serve(
        "/key",
        ACTIVITY_JSON,
        json!({ "id": key_id, "owner": peer.uri("alice") }),
    );
    let mut plan = SignaturePlan::post(&peer.uri("alice"), &follow_activity(&peer, "alice"));
    plan.key_id = key_id;

    let status = app.request(peer.sign(plan)).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_replaced_key_is_fetched_again() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    app.receive(&peer, "alice", &follow_activity(&peer, "alice"))
        .await;

    peer.rotate_key();
    peer.add_actor("alice");
    app.clock.0.fetch_add(10 * 60, Ordering::Relaxed);
    let status = app
        .receive(&peer, "alice", &follow_activity(&peer, "alice"))
        .await;

    assert_eq!(status, StatusCode::ACCEPTED);
}

#[tokio::test]
async fn a_deletion_by_an_actor_that_is_already_gone_is_accepted() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    let uri = peer.uri("gone");
    let activity =
        json!({ "id": format!("{uri}#delete"), "type": "Delete", "actor": uri, "object": uri });

    assert_eq!(
        app.receive(&peer, "gone", &activity).await,
        StatusCode::ACCEPTED
    );
}

#[tokio::test]
async fn a_follow_is_answered_with_an_accept_that_names_it() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let follow = follow_activity(&peer, "alice");

    let status = app.receive(&peer, "alice", &follow).await;
    app.announce_events().await;

    assert_eq!(status, StatusCode::ACCEPTED);
    let deliveries = peer.wait_for_deliveries(1).await;
    let accept = deliveries[0].json();
    assert_eq!(deliveries[0].path, "/users/alice/inbox");
    assert_eq!(accept["type"], "Accept");
    assert_eq!(accept["actor"], BOB_URI);
    assert_eq!(accept["object"]["id"], follow["id"]);
}

#[tokio::test]
async fn an_undone_follow_no_longer_exists() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let follow = follow_activity(&peer, "alice");
    app.receive(&peer, "alice", &follow).await;
    assert_eq!(app.store.follows().len(), 1);

    let undo = json!({
        "id": format!("{}#undo", follow["id"].as_str().unwrap()),
        "type": "Undo",
        "actor": peer.uri("alice"),
        "object": follow,
    });
    app.receive(&peer, "alice", &undo).await;

    assert!(app.store.follows().is_empty());
}

#[tokio::test]
async fn a_remote_follow_stays_pending_until_it_is_accepted() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let alice = app.look_up(&peer.uri("alice")).await.unwrap();

    app.instance.follow(app.bob, alice.id).await.unwrap();
    app.announce_events().await;
    let follow = peer.wait_for_deliveries(1).await[0].json();
    assert_eq!(follow["type"], "Follow");
    assert_eq!(follow["object"], peer.uri("alice"));
    assert_eq!(app.store.follows()[0].state, FollowState::Pending);

    let accept = json!({
        "id": format!("{}/accepts/1", peer.origin),
        "type": "Accept",
        "actor": peer.uri("alice"),
        "object": follow,
    });
    app.receive(&peer, "alice", &accept).await;

    assert_eq!(app.store.follows()[0].state, FollowState::Accepted);
}

#[tokio::test]
async fn unfollowing_undoes_the_follow_on_the_other_server() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let alice = app.look_up(&peer.uri("alice")).await.unwrap().id;
    app.instance.follow(app.bob, alice).await.unwrap();
    app.announce_events().await;
    let follow = peer.wait_for_deliveries(1).await[0].json();

    app.instance.unfollow(app.bob, alice).await.unwrap();
    app.announce_events().await;

    let undo = peer.wait_for_deliveries(2).await[1].json();
    assert_eq!(undo["type"], "Undo");
    assert_eq!(undo["object"]["id"], follow["id"]);
}

/// `alice` へのメンションを投稿する。出来事は、まだ伝えていない。
async fn mention(app: &App, peer: &Peer) -> PostId {
    let text = format!("hi @alice@{}", peer.host());
    let post = app.publish(&text, Visibility::Public).await;
    app.store.take_events();
    post.id
}

#[tokio::test]
async fn a_followers_only_post_is_served_only_to_a_follower() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    for name in ["alice", "stranger"] {
        peer.add_actor(name);
    }
    let alice = app.look_up(&peer.uri("alice")).await.unwrap().id;
    app.add_follow(alice, app.bob).await;
    let post = app.publish("secret", Visibility::Followers).await;
    let path = format!("/posts/{}", post.id.as_i64());

    let unsigned = Request::get(&path).body(axum::body::Body::empty()).unwrap();
    let stranger = peer.sign(SignaturePlan::get(&peer.uri("stranger"), &path));
    let follower = peer.sign(SignaturePlan::get(&peer.uri("alice"), &path));

    assert_eq!(app.request(unsigned).await, StatusCode::NOT_FOUND);
    assert_eq!(app.request(stranger).await, StatusCode::NOT_FOUND);
    let (status, note) = app.get(follower).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(note["content"], "<p>secret</p>");
}

#[tokio::test]
async fn a_post_for_anyone_is_served_with_its_audience() {
    let app = App::new(ORIGIN, true).await;
    let followers = format!("{BOB_URI}/followers");
    let audiences = [
        (Visibility::Public, json!([PUBLIC]), json!([followers])),
        (Visibility::Unlisted, json!([followers]), json!([PUBLIC])),
    ];

    for (visibility, to, cc) in audiences {
        let post = app.publish("hello", visibility).await;
        let path = format!("/posts/{}", post.id.as_i64());
        let request = Request::get(&path).body(axum::body::Body::empty());
        let (status, note) = app.get(request.unwrap()).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(note["id"], format!("{ORIGIN}{path}"));
        assert_eq!((&note["to"], &note["cc"]), (&to, &cc));
    }
}

#[tokio::test]
async fn a_received_post_is_never_shown_wider_than_its_audience() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let followers = format!("{}/followers", peer.uri("alice"));
    let followers_of_another = format!("{}/followers", peer.uri("mallory"));
    let audiences = [
        (json!({ "to": PUBLIC }), Some(Visibility::Public)),
        (json!({ "to": ["as:Public"] }), Some(Visibility::Public)),
        (json!({ "to": ["Public"] }), Some(Visibility::Public)),
        (
            json!({ "to": [], "cc": [PUBLIC] }),
            Some(Visibility::Unlisted),
        ),
        (json!({ "to": [followers] }), Some(Visibility::Followers)),
        (json!({ "to": [followers_of_another] }), None),
        // ダイレクト
        (json!({ "to": [BOB_URI] }), None),
    ];

    for (i, (mut audience, expected)) in audiences.into_iter().enumerate() {
        let text = format!("post {i}");
        audience["id"] = json!(format!("{}/notes/{i}", peer.origin));
        audience["content"] = json!(text);
        let activity = create_activity(&peer, "alice", audience);

        let status = app.receive(&peer, "alice", &activity).await;

        assert_eq!(status, StatusCode::ACCEPTED);
        let posts = app.store.posts();
        let stored = posts.iter().find(|post| post.body.text() == text);
        assert_eq!(stored.map(|post| post.visibility), expected, "{activity}");
    }
}

#[tokio::test]
async fn the_post_that_a_received_reply_answers_is_fetched() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    peer.add_actor("carol");
    let parent_uri = format!("{}/notes/parent", peer.origin);
    let parent = create_activity(
        &peer,
        "carol",
        json!({
            "id": parent_uri,
            "tag": [],
            "content": "parent",
            "published": "2020-01-01T00:00:00Z",
        }),
    );
    peer.serve("/notes/parent", ACTIVITY_JSON, parent["object"].clone());

    let reply = create_activity(&peer, "alice", json!({ "inReplyTo": parent_uri }));
    app.receive(&peer, "alice", &reply).await;

    let posts = app.wait_for_posts(2).await;
    let reply = posts.iter().find(|post| post.in_reply_to.is_some());
    let parent_id = reply.unwrap().in_reply_to.unwrap();
    let fetched = app.store.find_post(parent_id, None).await.unwrap().unwrap();
    assert_eq!(fetched.post.body.text(), "parent");
    assert_eq!(fetched.author.handle.username, "carol");
    // 投稿は ID の順に並ぶので、古い投稿の ID は、取得した時刻ではなく公開された時刻から作る
    let published_at = UNIX_EPOCH + Duration::from_secs(1_577_836_800);
    let next_second = PostId::new(published_at + Duration::from_secs(1), &SystemRandom);
    assert!(parent_id < next_second);
}

#[tokio::test]
async fn a_reply_to_a_post_that_no_longer_exists_is_kept() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let gone = format!("{}/notes/gone", peer.origin);

    let reply = create_activity(&peer, "alice", json!({ "inReplyTo": gone }));
    app.receive(&peer, "alice", &reply).await;

    assert_eq!(app.wait_for_posts(1).await[0].body.text(), "hi");
}

#[tokio::test]
async fn a_server_that_refuses_rfc9421_receives_cavage_from_then_on() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let first = mention(&app, &peer).await;
    let second = mention(&app, &peer).await;
    peer.answer_inbox_with([401]);

    app.server
        .announce(Event::PostPublished(first))
        .await
        .unwrap();
    peer.wait_for_deliveries(2).await;
    app.server
        .announce(Event::PostPublished(second))
        .await
        .unwrap();
    let deliveries = peer.wait_for_deliveries(3).await;

    let formats: Vec<bool> = deliveries
        .iter()
        .map(|delivery| delivery.has_rfc9421_signature())
        .collect();
    assert_eq!(formats, [true, false, false]);
    assert_eq!(deliveries[0].body, deliveries[1].body);
}

#[tokio::test]
async fn a_delivery_is_retried_until_the_server_refuses_it() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    // 最初の配送は、二つの形式の署名を両方とも断られる
    peer.answer_inbox_with([401, 401, 404]);

    let post = mention(&app, &peer).await;
    app.server
        .announce(Event::PostPublished(post))
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(20), async {
        while app.queue.failed_jobs(1).await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the delivery was not given up");
    assert_eq!(peer.deliveries().len(), 3);
}

/// 受け取る側として、送った署名を仕様から組み立て直して確かめる
#[tokio::test]
async fn every_request_is_signed_with_the_published_key() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");

    let post = mention(&app, &peer).await;
    app.server
        .announce(Event::PostPublished(post))
        .await
        .unwrap();
    peer.wait_for_deliveries(1).await;

    let mut signers = Vec::new();
    for request in peer.received() {
        let input = request.headers["signature-input"].to_str().unwrap();
        let params = input.strip_prefix("sig1=").unwrap();
        let mut base = format!(
            "\"@method\": {}\n\"@target-uri\": {}{}\n",
            request.method, peer.origin, request.path
        );
        if request.method == Method::POST {
            let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &request.body);
            let digest = base64::prelude::BASE64_STANDARD.encode(digest);
            base.push_str(&format!("\"content-digest\": sha-256=:{digest}:\n"));
        }
        base.push_str(&format!("\"@signature-params\": {params}"));
        let signature = request.headers["signature"].to_str().unwrap();
        let signature = signature.strip_prefix("sig1=:").unwrap().strip_suffix(':');
        let signature = base64::prelude::BASE64_STANDARD.decode(signature.unwrap());

        let (_, key_id) = params.split_once("keyid=\"").unwrap();
        let owner = key_id.strip_suffix("#main-key\"").unwrap();
        let path = owner.strip_prefix(ORIGIN).unwrap();
        let actor = Request::get(path).body(axum::body::Body::empty()).unwrap();
        let (_, actor) = app.get(actor).await;
        let pem = actor["publicKey"]["publicKeyPem"].as_str().unwrap();
        let key: String = pem.lines().filter(|line| !line.starts_with('-')).collect();
        aws_lc_rs::signature::UnparsedPublicKey::new(
            &aws_lc_rs::signature::RSA_PKCS1_2048_8192_SHA256,
            base64::prelude::BASE64_STANDARD.decode(key).unwrap(),
        )
        .verify(base.as_bytes(), &signature.unwrap())
        .expect("the signature does not match the published key");
        signers.push((request.method, path.to_owned()));
    }
    assert!(signers.contains(&(Method::GET, "/actor".to_owned())));
    assert!(signers.contains(&(Method::POST, "/users/1".to_owned())));
}

#[tokio::test]
async fn only_development_connects_to_private_addresses() {
    for allows_insecure_peers in [false, true] {
        let app = App::new("https://carabiner.example", allows_insecure_peers).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let query = format!("https://localhost:{port}/users/alice")
            .parse()
            .unwrap();

        let connection = tokio::spawn(async move { listener.accept().await.map(drop) });
        let found = app.client.find(&query).await;

        assert!(found.is_err());
        assert_eq!(connection.is_finished(), allows_insecure_peers);
    }
}

#[tokio::test]
async fn a_document_that_its_server_does_not_vouch_for_is_not_used() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    let attacker = Peer::start().await;
    peer.add_actor("alice");
    attacker.serve("/users/alice", ACTIVITY_JSON, peer.actor_document("alice"));
    peer.add_actor("upload");
    peer.serve(
        "/users/upload",
        "application/json",
        peer.actor_document("upload"),
    );

    assert!(app.look_up(&peer.uri("alice")).await.is_some());
    assert_eq!(app.look_up(&attacker.uri("alice")).await, None);
    assert_eq!(app.look_up(&peer.uri("upload")).await, None);
}

/// `server` のアクターが、`domain` のハンドルを名乗る
#[tokio::test]
async fn an_actor_gets_a_handle_of_another_host_only_if_that_host_confirms_it() {
    let app = App::new(ORIGIN, true).await;
    let server = Peer::start().await;
    let domain = Peer::start().await;
    for name in ["alice", "mallory"] {
        server.add_actor(name);
        let on_server = format!("{name}@{}", server.host());
        let on_domain = format!("{name}@{}", domain.host());
        server.serve_webfinger(&on_server, &on_domain, &server.uri(name));
    }
    let alice = format!("alice@{}", domain.host());
    domain.serve_webfinger(&alice, &alice, &server.uri("alice"));
    domain.add_actor("mallory");

    let confirmed = app.look_up(&server.uri("alice")).await.unwrap();
    assert_eq!(confirmed.handle.to_string(), format!("@{alice}"));
    assert_eq!(app.look_up(&server.uri("mallory")).await, None);
}

#[tokio::test]
async fn webfinger_points_to_an_actor() {
    let app = App::new(ORIGIN, true).await;
    let resources = [
        ("acct:bob@carabiner.example", "/users/1"),
        ("http://carabiner.example/users/1", "/users/1"),
        ("acct:carabiner.example@carabiner.example", "/actor"),
    ];

    for (resource, path) in resources {
        let request = Request::get(format!("/.well-known/webfinger?resource={resource}"));
        let (_, found) = app
            .get(request.body(axum::body::Body::empty()).unwrap())
            .await;
        assert_eq!(found["links"][0]["href"], format!("{ORIGIN}{path}"));

        let request = Request::get(path).body(axum::body::Body::empty()).unwrap();
        let (_, actor) = app.get(request).await;
        assert_eq!(actor["id"], format!("{ORIGIN}{path}"));
    }
}
