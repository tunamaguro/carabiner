mod peer;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::{Method, Request, StatusCode};
use base64::Engine;
use carabiner_activitypub::{Client, ClientConfig, FederationStore, RemoteActor, Server};
use carabiner_domain::port::{
    Accounts, Administration, Directory, Follows, MediaRecords, Posts, Users,
};
use carabiner_domain::{
    Account, AccountId, Attachment, AttachmentKind, Avatar, Draft, DraftAttachment, Effects,
    Follow, FollowId, FollowState, Host, Instance, Media, MediaFormat, MediaKey, Post, PostId,
    PostView, RichText, StoredMedia, Visibility, WebUrl,
};
use carabiner_job_queue::{JobStore, RusqliteQueue};
use carabiner_store::SqliteStore;
use serde_json::{Value, json};
use tower::ServiceExt;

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

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type Failure = carabiner_domain::Failure;

/// 連合では使わない外部の仕組み
struct Unused;

impl carabiner_domain::port::PasswordHasher for Unused {
    fn hash(&self, _: String) -> BoxFuture<'_, Result<String, Failure>> {
        unimplemented!()
    }

    fn verify(&self, _: String, _: String) -> BoxFuture<'_, Result<bool, Failure>> {
        unimplemented!()
    }
}

impl carabiner_domain::port::MediaCleaner for Unused {
    fn clean(
        &self,
        _: Vec<u8>,
    ) -> BoxFuture<'_, Result<Option<carabiner_domain::CleanMedia>, Failure>> {
        unimplemented!()
    }
}

impl carabiner_domain::port::Blobs for Unused {
    fn put<'a>(&'a self, _: &'a MediaKey, _: Vec<u8>) -> BoxFuture<'a, Result<(), Failure>> {
        unimplemented!()
    }

    fn get<'a>(
        &'a self,
        _: &'a MediaKey,
        _: std::ops::Range<u64>,
    ) -> BoxFuture<'a, Result<Option<Box<dyn carabiner_domain::port::BlobReader>>, Failure>> {
        unimplemented!()
    }

    fn delete<'a>(&'a self, _: &'a MediaKey) -> BoxFuture<'a, Result<(), Failure>> {
        unimplemented!()
    }
}

struct App {
    bob: AccountId,
    clock: Arc<TestClock>,
    store: SqliteStore,
    client: Arc<Client>,
    instance: Instance,
    server: Server,
    queue: RusqliteQueue,
}

impl App {
    /// `bob`（ID は 1）がいる `origin` のサーバー
    async fn new(origin: &str, allows_insecure_peers: bool) -> Self {
        let clock = Arc::new(TestClock(NOW.into()));
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let conn = carabiner_rusqlite::AsyncConnection::new(conn);
        let store = SqliteStore::new(conn.clone());
        store.migrate().await.unwrap();
        let bob = AccountId::from_i64(1);
        let user = carabiner_domain::User {
            account_id: bob,
            role: carabiner_domain::Role::Member,
            password_hash: String::new(),
            failed_logins: 0,
            last_login_at: None,
            read_notification: None,
        };
        let account = account(1, "bob");
        assert!(store.insert_user(&account, &user).await.unwrap());
        let client = Client::new(ClientConfig {
            origin: origin.to_owned(),
            allows_insecure_peers,
            store: Arc::new(store.clone()),
            federation_store: Arc::new(store.clone()),
            clock: clock.clone(),
            random: Arc::new(SystemRandom),
        })
        .expect("cannot create the client");
        let client = Arc::new(client);
        let instance = Instance::new(carabiner_domain::Ports {
            host: client.host().clone(),
            store: Arc::new(store.clone()),
            directory: client.clone(),
            media_cleaner: Arc::new(Unused),
            blobs: Arc::new(Unused),
            password_hasher: Arc::new(Unused),
            mailer: None,
            clock: clock.clone(),
            random: Arc::new(SystemRandom),
        });
        let queue = RusqliteQueue::new(conn);
        let server = Server::new(client.clone(), instance.clone(), Arc::new(queue.clone()));
        Self {
            bob,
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
        let events = app.store.event_worker(Arc::new(app.server.clone()));
        let jobs = app.server.worker(Arc::new(app.queue.clone()));
        tokio::spawn(async move { tokio::join!(events.run(), jobs.run()) });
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

    /// 他のサーバーの投稿を、保存されていれば返す
    async fn find_received(&self, uri: &str) -> Option<PostView> {
        let id = self.store.find_post_id(uri).await.unwrap()?;
        self.store.find_post(id, None).await.unwrap()
    }

    async fn wait_for_received(&self, uri: &str) -> PostView {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(view) = self.find_received(uri).await {
                    return view;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the post was not saved")
    }

    async fn is_following(&self, follower: AccountId, followee: AccountId) -> bool {
        let follow = self.store.find_follow(follower, followee).await.unwrap();
        follow.is_some_and(|follow| follow.state == FollowState::Accepted)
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
        let inserted = self.store.insert_follow(&follow, Effects::default()).await;
        assert!(inserted.unwrap());
        follow
    }

    async fn publish(&self, text: &str, visibility: Visibility) -> Post {
        let draft = Draft {
            warning: String::new(),
            text: text.to_owned(),
            visibility,
            in_reply_to: None,
            attachments: Vec::new(),
        };
        self.instance.publish(self.bob, draft).await.unwrap()
    }
}

const BOB_URI: &str = "http://carabiner.example/users/1";

fn account(id: i64, username: &str) -> Account {
    Account {
        id: AccountId::from_i64(id),
        handle: username.parse().unwrap(),
        display_name: String::new(),
        bio: RichText::default(),
        avatar: None,
        approves_followers: false,
        shown_to_visitors: carabiner_domain::VisitorAccess::PublicOnly,
        suspended: false,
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
    let account = self::account(2, "alice@peer.example");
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
    // どの投稿も bob にメンションしているので、受け取っていれば通知がある
    let notifications = app.instance.notifications(app.bob, None, 10).await.unwrap();
    assert!(notifications.notifications.is_empty());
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

    assert_eq!(status, StatusCode::ACCEPTED);
    let deliveries = peer.wait_for_deliveries(1).await;
    let accept = deliveries[0].json();
    assert_eq!(deliveries[0].path, "/users/alice/inbox");
    assert_eq!(accept["type"], "Accept");
    assert_eq!(accept["actor"], BOB_URI);
    assert_eq!(accept["object"]["id"], follow["id"]);
}

fn undo(peer: &Peer, name: &str, object: impl Into<Value>) -> Value {
    json!({
        "id": format!("{}/undo/{}", peer.origin, PostId::new(SystemTime::now(), &SystemRandom).as_i64()),
        "type": "Undo",
        "actor": peer.uri(name),
        "object": object.into(),
    })
}

#[tokio::test]
async fn only_the_latest_follow_can_be_undone() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let first = follow_activity(&peer, "alice");
    let mut second = first.clone();
    second["id"] = json!(format!("{}/follows/def", peer.origin));
    for follow in [&first, &second] {
        app.receive(&peer, "alice", follow).await;
    }
    let alice = app.look_up(&peer.uri("alice")).await.unwrap().id;

    app.receive(&peer, "alice", &undo(&peer, "alice", first))
        .await;
    assert!(app.is_following(alice, app.bob).await);

    app.receive(&peer, "alice", &undo(&peer, "alice", second))
        .await;
    assert!(!app.is_following(alice, app.bob).await);
}

#[tokio::test]
async fn a_remote_follow_stays_pending_until_it_is_accepted() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let alice = app.look_up(&peer.uri("alice")).await.unwrap();

    app.instance.follow(app.bob, alice.id).await.unwrap();
    let follow = peer.wait_for_deliveries(1).await[0].json();
    assert_eq!(follow["type"], "Follow");
    assert_eq!(follow["object"], peer.uri("alice"));
    assert!(!app.is_following(app.bob, alice.id).await);

    let accept = json!({
        "id": format!("{}/accepts/1", peer.origin),
        "type": "Accept",
        "actor": peer.uri("alice"),
        "object": follow,
    });
    app.receive(&peer, "alice", &accept).await;

    assert!(app.is_following(app.bob, alice.id).await);
}

#[tokio::test]
async fn unfollowing_undoes_the_follow_on_the_other_server() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let alice = app.look_up(&peer.uri("alice")).await.unwrap().id;
    app.instance.follow(app.bob, alice).await.unwrap();
    let follow = peer.wait_for_deliveries(1).await[0].json();

    app.instance.unfollow(app.bob, alice).await.unwrap();

    let undo = peer.wait_for_deliveries(2).await[1].json();
    assert_eq!(undo["type"], "Undo");
    assert_eq!(undo["object"]["id"], follow["id"]);
}

async fn mention_alice(app: &App, peer: &Peer) -> Post {
    let text = format!("hi @alice@{}", peer.host());
    app.publish(&text, Visibility::Public).await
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
        (
            json!({ "to": [followers_of_another] }),
            Some(Visibility::Direct),
        ),
        (json!({ "to": [BOB_URI] }), Some(Visibility::Direct)),
    ];

    for (i, (mut audience, expected)) in audiences.into_iter().enumerate() {
        let uri = format!("{}/notes/{i}", peer.origin);
        audience["id"] = json!(uri);
        let activity = create_activity(&peer, "alice", audience);

        let status = app.receive(&peer, "alice", &activity).await;

        assert_eq!(status, StatusCode::ACCEPTED);
        let stored = app.find_received(&uri).await;
        let visibility = stored.map(|view| view.post.visibility);
        assert_eq!(visibility, expected, "{activity}");
    }
}

#[tokio::test]
async fn a_direct_post_reaches_only_the_accounts_it_mentions() {
    let app = App::start().await;
    let (mentioned, follower) = (Peer::start().await, Peer::start().await);
    for peer in [&mentioned, &follower] {
        peer.add_actor("alice");
        let alice = app.look_up(&peer.uri("alice")).await.unwrap().id;
        app.add_follow(alice, app.bob).await;
    }

    let text = format!("hi @alice@{}", mentioned.host());
    app.publish(&text, Visibility::Direct).await;
    let create = &mentioned.wait_for_deliveries(1).await[0].json();
    app.publish("hello", Visibility::Public).await;

    let note = &create["object"];
    let to = json!([mentioned.uri("alice")]);
    assert_eq!((&note["to"], &note["cc"]), (&to, &json!([])));
    assert_eq!((&create["to"], &create["cc"]), (&to, &json!([])));
    let create = follower.wait_for_deliveries(1).await[0].json();
    assert_eq!(create["object"]["content"], "<p>hello</p>");
}

#[tokio::test]
async fn an_edit_is_delivered_as_an_update() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let post = mention_alice(&app, &peer).await;
    peer.wait_for_deliveries(1).await;
    app.clock.0.fetch_add(60, Ordering::Relaxed);

    let edit = carabiner_domain::Edit {
        warning: "spoiler".to_owned(),
        text: "edited".to_owned(),
    };
    app.instance
        .edit_post(app.bob, post.id, edit)
        .await
        .unwrap();

    // 編集でメンションを消しても、投稿を受け取った相手には届く
    let update = peer.wait_for_deliveries(2).await[1].json();
    assert_eq!(update["type"], "Update");
    let note = &update["object"];
    assert_eq!(note["id"], format!("{ORIGIN}/posts/{}", post.id.as_i64()));
    assert_eq!(note["content"], "<p>edited</p>");
    assert_eq!(note["summary"], "spoiler");
    assert_eq!(note["sensitive"], true);
    assert_eq!(note["updated"], "2026-12-28T00:01:00.000Z");
}

#[tokio::test]
async fn an_edit_reaches_only_those_who_can_see_the_post() {
    let app = App::start().await;
    let (mentioned, stranger) = (Peer::start().await, Peer::start().await);
    for peer in [&mentioned, &stranger] {
        peer.add_actor("alice");
        app.look_up(&peer.uri("alice")).await.unwrap();
    }
    let text = format!("secret @alice@{}", mentioned.host());
    let post = app.publish(&text, Visibility::Direct).await;
    let uri = format!("{ORIGIN}/posts/{}", post.id.as_i64());
    let reply = create_activity(&stranger, "alice", json!({ "inReplyTo": uri }));
    app.receive(&stranger, "alice", &reply).await;
    let reply_uri = reply["object"]["id"].as_str().unwrap();
    assert!(app.find_received(reply_uri).await.is_some());

    let edit = carabiner_domain::Edit {
        warning: String::new(),
        text: "edited secret".to_owned(),
    };
    app.instance
        .edit_post(app.bob, post.id, edit)
        .await
        .unwrap();
    mentioned.wait_for_deliveries(2).await;
    let text = format!("hello @alice@{}", stranger.host());
    app.publish(&text, Visibility::Public).await;

    let first = stranger.wait_for_deliveries(1).await[0].json();
    assert_eq!(first["type"], "Create");
}

#[tokio::test]
async fn an_edit_that_arrives_while_its_post_waits_for_the_parent_is_kept() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let note = json!({
        "inReplyTo": format!("{}/notes/gone", peer.origin),
        "published": "2026-12-27T00:00:00Z",
    });
    let create = create_activity(&peer, "alice", note);
    app.receive(&peer, "alice", &create).await;
    let mut edited = create["object"].clone();
    edited["content"] = json!("edited");
    edited["updated"] = json!("2026-12-27T00:01:00Z");

    let update = activity(&peer, "alice", "Update", edited);
    app.receive(&peer, "alice", &update).await;

    let jobs = app.server.worker(Arc::new(app.queue.clone()));
    tokio::spawn(async move { jobs.run().await });
    let uri = create["object"]["id"].as_str().unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while app.wait_for_received(uri).await.post.body.text() != "edited" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the edit was lost");
}

#[tokio::test]
async fn a_received_edit_by_the_author_replaces_the_post() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    peer.add_actor("mallory");
    let published = json!({ "published": "2026-12-27T00:00:00Z" });
    let create = create_activity(&peer, "alice", published);
    app.receive(&peer, "alice", &create).await;
    let uri = create["object"]["id"].as_str().unwrap();
    let edit = |name: &str, content: &str, updated: Option<&str>| {
        let mut note = create["object"].clone();
        note["attributedTo"] = json!(peer.uri(name));
        note["content"] = json!(content);
        note["updated"] = json!(updated);
        activity(&peer, name, "Update", note)
    };
    let latest = "2026-12-27T00:02:00Z";
    let edits = [
        ("mallory", "forged", Some(latest), "hi"),
        // 編集していない投稿の、投票の数などの更新
        ("alice", "unedited", None, "hi"),
        ("alice", "edited", Some(latest), "edited"),
        // 前の編集が、遅れて届いた
        ("alice", "outdated", Some("2026-12-27T00:01:00Z"), "edited"),
    ];

    for (name, content, updated, expected) in edits {
        app.receive(&peer, name, &edit(name, content, updated))
            .await;

        let post = app.find_received(uri).await.unwrap().post;
        assert_eq!(post.body.text(), expected, "{content}");
    }

    let post = app.find_received(uri).await.unwrap().post;
    let edited_at = UNIX_EPOCH + Duration::from_secs(NOW - 24 * 60 * 60 + 120);
    assert_eq!(post.edited_at, Some(edited_at));
}

#[tokio::test]
async fn a_received_warning_hides_the_content() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let notes = [
        (json!({ "sensitive": false, "summary": null }), None),
        (json!({ "summary": "<p>spoiler</p>" }), Some("spoiler")),
        (json!({ "sensitive": true }), Some("")),
        // 題名のある投稿の `summary` は要約である
        (
            json!({ "type": "Article", "name": "Title", "summary": "summary" }),
            None,
        ),
    ];

    for (i, (mut note, expected)) in notes.into_iter().enumerate() {
        let uri = format!("{}/notes/{i}", peer.origin);
        note["id"] = json!(uri);
        app.receive(&peer, "alice", &create_activity(&peer, "alice", note))
            .await;

        let post = app.find_received(&uri).await.unwrap().post;
        assert_eq!(post.warning.as_deref(), expected);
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

    let fetched = app.wait_for_received(&parent_uri).await;
    let parent_id = fetched.post.id;
    let reply = app.find_received(&format!("{}/notes/1", peer.origin)).await;
    assert_eq!(reply.unwrap().post.in_reply_to, Some(parent_id));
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

    let reply = app
        .wait_for_received(&format!("{}/notes/1", peer.origin))
        .await;
    assert_eq!(reply.post.body.text(), "hi");
}

#[tokio::test]
async fn a_server_that_refuses_rfc9421_receives_cavage_from_then_on() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    peer.answer_inbox_with([401]);

    mention_alice(&app, &peer).await;
    peer.wait_for_deliveries(2).await;
    mention_alice(&app, &peer).await;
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

    mention_alice(&app, &peer).await;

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

    mention_alice(&app, &peer).await;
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

fn activity(peer: &Peer, name: &str, kind: &str, object: impl Into<Value>) -> Value {
    json!({
        "id": format!("{}/{kind}/1", peer.origin),
        "type": kind,
        "actor": peer.uri(name),
        "object": object.into(),
    })
}

#[tokio::test]
async fn a_received_reaction_or_boost_can_be_undone_by_its_uri() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let post = app.publish("hello", Visibility::Public).await.id;
    let uri = format!("{ORIGIN}/posts/{}", post.as_i64());
    let count = async || {
        let view = app.instance.view_post(post, None).await.unwrap();
        (view.reactions.len(), view.boosts)
    };

    let mut emoji = activity(&peer, "alice", "EmojiReact", &*uri);
    emoji["content"] = json!("🎉");
    let received = [
        (activity(&peer, "alice", "Like", &*uri), (1, 0)),
        (emoji, (1, 0)),
        (activity(&peer, "alice", "Announce", &*uri), (0, 1)),
    ];
    for (activity, expected) in received {
        app.receive(&peer, "alice", &activity).await;
        assert_eq!(count().await, expected, "{activity}");

        // 同じことを別のアクティビティでもう一度していれば、両方を取り消すまで残る
        let mut again = activity.clone();
        again["id"] = json!(format!("{}/again", activity["id"].as_str().unwrap()));
        app.receive(&peer, "alice", &again).await;
        for (activity, expected) in [(&activity, expected), (&again, (0, 0))] {
            let undo = undo(&peer, "alice", activity["id"].clone());
            app.receive(&peer, "alice", &undo).await;
            assert_eq!(count().await, expected, "{activity}");
        }
    }
}

#[tokio::test]
async fn a_post_boosted_by_a_followed_account_is_fetched() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    peer.add_actor("carol");
    let alice = app.look_up(&peer.uri("alice")).await.unwrap().id;
    app.add_follow(app.bob, alice).await;
    let boosted = create_activity(&peer, "carol", json!({ "tag": [] }))["object"].clone();
    let uri = boosted["id"].as_str().unwrap().to_owned();
    peer.serve("/notes/1", ACTIVITY_JSON, boosted);

    let boost = activity(&peer, "alice", "Announce", &*uri);
    app.receive(&peer, "alice", &boost).await;

    let boosted = tokio::time::timeout(Duration::from_secs(20), async {
        while app.wait_for_received(&uri).await.boosts == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    boosted.await.expect("the boost was not saved");
}

#[tokio::test]
async fn what_a_user_does_to_a_remote_post_is_delivered_to_its_author() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let create = create_activity(&peer, "alice", json!({}));
    app.receive(&peer, "alice", &create).await;
    let uri = create["object"]["id"].as_str().unwrap();
    let post = app.find_received(uri).await.unwrap().post.id;

    app.instance.react(app.bob, post, None).await.unwrap();
    let like = peer.wait_for_deliveries(1).await[0].json();
    app.instance.boost(app.bob, post).await.unwrap();
    let boost = peer.wait_for_deliveries(2).await[1].json();
    // 続けてブーストし直しても、相手が覚えている前のブーストを取り消す
    app.instance.cancel_boost(app.bob, post).await.unwrap();
    app.instance.boost(app.bob, post).await.unwrap();
    let deliveries = peer.wait_for_deliveries(4).await;
    let undo = deliveries[2..].iter().map(peer::Received::json);
    let undo = undo.into_iter().find(|activity| activity["type"] == "Undo");
    let undo = undo.expect("the first boost must be undone");

    assert_eq!(
        (&like["type"], &like["object"]),
        (&json!("Like"), &json!(uri))
    );
    assert_eq!(boost["type"], "Announce");
    assert_eq!(boost["object"], uri);
    assert_eq!(undo["object"]["id"], boost["id"]);
}

#[tokio::test]
async fn a_deleted_post_is_deleted_on_the_server_that_received_it() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let post = mention_alice(&app, &peer).await;
    peer.wait_for_deliveries(1).await;

    app.instance.delete_post(app.bob, post.id).await.unwrap();

    let delete = peer.wait_for_deliveries(2).await[1].json();
    assert_eq!(delete["type"], "Delete");
    let uri = format!("{ORIGIN}/posts/{}", post.id.as_i64());
    assert_eq!(delete["object"]["id"], uri);
}

#[tokio::test]
async fn a_remote_post_can_be_deleted_only_by_its_author() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    peer.add_actor("mallory");
    let create = create_activity(&peer, "alice", json!({}));
    app.receive(&peer, "alice", &create).await;
    let uri = create["object"]["id"].as_str().unwrap();

    for (name, is_kept) in [("mallory", true), ("alice", false)] {
        let delete = activity(&peer, name, "Delete", uri);
        app.receive(&peer, name, &delete).await;
        assert_eq!(app.find_received(uri).await.is_some(), is_kept);
    }
    // 遅れて届いた投稿で、削除した投稿が戻らない
    app.receive(&peer, "alice", &create).await;
    assert!(app.find_received(uri).await.is_none());
}

#[tokio::test]
async fn a_deleted_account_is_announced_and_gone() {
    let app = App::start().await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let alice = app.look_up(&peer.uri("alice")).await.unwrap().id;
    app.add_follow(alice, app.bob).await;
    app.publish("hello", Visibility::Public).await;
    peer.wait_for_deliveries(1).await;

    let event = carabiner_domain::Event::AccountDeleted(app.bob);
    let effects = Effects {
        events: vec![event],
        ..Effects::default()
    };
    app.store
        .mark_account_deleted(app.bob, effects)
        .await
        .unwrap();

    let delete = peer.wait_for_deliveries(2).await[1].json();
    assert_eq!(
        (&delete["type"], &delete["object"]),
        (&json!("Delete"), &json!(BOB_URI))
    );
    let request = Request::get("/users/1").body(axum::body::Body::empty());
    assert_eq!(app.request(request.unwrap()).await, StatusCode::GONE);
}

#[tokio::test]
async fn a_remote_account_can_change_and_delete_itself() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let id = app.look_up(&peer.uri("alice")).await.unwrap().id;
    let mut document = peer.actor_document("alice");
    document["name"] = json!("Alice");
    document["icon"] = json!({ "type": "Image", "url": "https://media.example/alice.png" });

    let update = activity(&peer, "alice", "Update", document);
    app.receive(&peer, "alice", &update).await;

    let account = app.store.find_account(id).await.unwrap().unwrap();
    let avatar = WebUrl::parse("https://media.example/alice.png").map(Avatar::Remote);
    assert_eq!((&*account.display_name, account.avatar), ("Alice", avatar));

    let delete = activity(&peer, "alice", "Delete", peer.uri("alice"));
    app.receive(&peer, "alice", &delete).await;

    assert_eq!(app.store.find_account(id).await.unwrap(), None);
}

#[tokio::test]
async fn a_block_by_a_remote_account_removes_the_follows() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let alice = app.look_up(&peer.uri("alice")).await.unwrap().id;
    app.add_follow(alice, app.bob).await;
    app.add_follow(app.bob, alice).await;

    let block = activity(&peer, "alice", "Block", BOB_URI);
    app.receive(&peer, "alice", &block).await;

    assert!(!app.is_following(alice, app.bob).await);
    assert!(!app.is_following(app.bob, alice).await);
}

#[tokio::test]
async fn an_excluded_host_is_neither_heard_nor_contacted() {
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let host = Host::parse(peer.host()).unwrap();
    let [open, blocked, unlisted, listed] = [(); 4].map(|()| App::new(ORIGIN, true));
    let (open, blocked, unlisted, listed) = tokio::join!(open, blocked, unlisted, listed);
    blocked.store.block_host(&host).await.unwrap();
    listed.store.allow_host(&host).await.unwrap();
    for app in [&unlisted, &listed] {
        let settings = carabiner_domain::Settings {
            only_allowed_hosts: true,
            ..Default::default()
        };
        app.store.save_settings(&settings).await.unwrap();
    }

    for (app, is_excluded) in [
        (blocked, true),
        (unlisted, true),
        (open, false),
        (listed, false),
    ] {
        let follow = follow_activity(&peer, "alice");
        let status = app.receive(&peer, "alice", &follow).await;

        let found = app.look_up(&peer.uri("alice")).await;
        assert_eq!(status == StatusCode::FORBIDDEN, is_excluded);
        assert_eq!(found.is_none(), is_excluded);
        assert_eq!(peer.received().is_empty(), is_excluded);
    }
}

#[tokio::test]
async fn an_account_with_a_handle_on_a_blocked_host_is_refused() {
    let app = App::new(ORIGIN, true).await;
    let server = Peer::start().await;
    let domain = Peer::start().await;
    server.add_actor("alice");
    let on_domain = format!("alice@{}", domain.host());
    let on_server = format!("alice@{}", server.host());
    server.serve_webfinger(&on_server, &on_domain, &server.uri("alice"));
    domain.serve_webfinger(&on_domain, &on_domain, &server.uri("alice"));
    assert!(app.look_up(&server.uri("alice")).await.is_some());
    let host = Host::parse(domain.host()).unwrap();
    app.store.block_host(&host).await.unwrap();

    let follow = follow_activity(&server, "alice");
    let status = app.receive(&server, "alice", &follow).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_unrelated_post_is_ignored_without_fetching_what_it_answers() {
    let app = App::start().await;
    let stranger = Peer::start().await;
    let third = Peer::start().await;
    stranger.add_actor("mallory");
    let note = json!({ "tag": [], "inReplyTo": format!("{}/notes/0", third.origin) });
    let create = create_activity(&stranger, "mallory", note);

    app.receive(&stranger, "mallory", &create).await;
    // 先に届いた投稿のジョブが残っていれば、これより前に始まる
    stranger.add_actor("alice");
    let note = json!({ "id": format!("{}/notes/2", stranger.origin), "inReplyTo": format!("{}/notes/3", stranger.origin) });
    let related = create_activity(&stranger, "alice", note);
    app.receive(&stranger, "alice", &related).await;
    app.wait_for_received(related["object"]["id"].as_str().unwrap())
        .await;

    let uri = create["object"]["id"].as_str().unwrap();
    assert_eq!(app.store.find_post_id(uri).await.unwrap(), None);
    assert!(third.received().is_empty());
}

#[tokio::test]
async fn images_are_attached_with_their_descriptions() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let file = StoredMedia {
        key: MediaKey::parse("0123456789abcdef0123456789abcdef").unwrap(),
        format: MediaFormat::Png,
    };
    let media = Media {
        file: file.clone(),
        owner: app.bob,
        size: 1,
        uploaded_at: SystemTime::now(),
    };
    app.store.insert_media(&media, None).await.unwrap();
    let draft = Draft {
        warning: String::new(),
        text: String::new(),
        visibility: Visibility::Public,
        in_reply_to: None,
        attachments: vec![DraftAttachment {
            media: file.key,
            description: "a cat".to_owned(),
        }],
    };
    let post = app.instance.publish(app.bob, draft).await.unwrap();
    let request = Request::get(format!("/posts/{}", post.id.as_i64()));
    let (_, note) = app
        .get(request.body(axum::body::Body::empty()).unwrap())
        .await;
    let attachment = json!({
        "type": "Document",
        "mediaType": "image/png",
        "url": format!("{ORIGIN}/media/0123456789abcdef0123456789abcdef"),
        "name": "a cat",
    });
    assert_eq!(note["attachment"], json!([attachment]));

    let received = create_activity(&peer, "alice", json!({ "attachment": note["attachment"] }));
    app.receive(&peer, "alice", &received).await;

    let uri = received["object"]["id"].as_str().unwrap();
    let post = app.find_received(uri).await.unwrap().post;
    let expected = Attachment::Remote {
        url: WebUrl::parse(attachment["url"].as_str().unwrap()).unwrap(),
        kind: AttachmentKind::Image,
        description: "a cat".to_owned(),
    };
    assert_eq!(post.attachments, [expected]);
}

/// 表せない内容があると分かれば、表示する側は元の投稿へのリンクを出せる
#[tokio::test]
async fn a_post_with_content_that_cannot_be_shown_is_marked_as_partial() {
    let app = App::new(ORIGIN, true).await;
    let peer = Peer::start().await;
    peer.add_actor("alice");
    let quoted = format!("{}/notes/quoted", peer.origin);
    let notes = [
        (json!({}), "hi", false),
        (json!({ "type": "Question" }), "hi", true),
        (json!({ "type": "Article", "name": "Title" }), "Title", true),
        (json!({ "quoteUri": quoted }), "hi", true),
    ];

    for (i, (mut note, text, is_partial)) in notes.into_iter().enumerate() {
        let uri = format!("{}/notes/{i}", peer.origin);
        note["id"] = json!(uri);
        app.receive(&peer, "alice", &create_activity(&peer, "alice", note))
            .await;

        let post = app.find_received(&uri).await.unwrap().post;
        assert_eq!((post.body.text(), post.is_partial), (text, is_partial));
    }
}

#[tokio::test]
async fn a_browser_is_sent_to_the_page_for_people() {
    let app = App::new(ORIGIN, true).await;
    let post = app.publish("hello", Visibility::Public).await.id.as_i64();
    let pages = [
        ("/users/1".to_owned(), format!("{ORIGIN}/@bob")),
        (format!("/posts/{post}"), format!("{ORIGIN}/@bob/{post}")),
    ];

    for (path, page) in pages {
        let request = Request::get(path).header("accept", "text/html,application/xhtml+xml");
        let request = request.body(axum::body::Body::empty()).unwrap();
        let response = app.server.router().oneshot(request).await.unwrap();

        assert_eq!(response.headers()["location"], page);
    }
}
