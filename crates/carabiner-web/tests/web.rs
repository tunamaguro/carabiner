use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use carabiner_domain::{Draft, Instance, Settings, Visibility};
use tower::ServiceExt;

mod support;

const ORIGIN: &str = "https://home.example";

async fn instance() -> Instance {
    support::instance("home.example", support::store().await)
}

/// Cookie を覚えるブラウザの代わり
struct Browser {
    router: axum::Router,
    cookie: String,
}

struct Shown {
    status: StatusCode,
    location: String,
    body: String,
}

impl Browser {
    fn new(instance: &Instance) -> Self {
        Self {
            router: carabiner_web::router(instance.clone(), ORIGIN.to_owned()),
            cookie: String::new(),
        }
    }

    async fn logged_in(instance: &Instance, username: &str, password: &str) -> Self {
        let mut browser = Self::new(instance);
        let form = format!("username={username}&password={password}");
        let shown = browser.submit("/login", form).await;
        assert_eq!(shown.location, "/");
        browser
    }

    async fn open(&mut self, path: &str) -> Shown {
        self.send(Request::get(path).body(Body::empty()).unwrap())
            .await
    }

    async fn submit(&mut self, path: &str, form: String) -> Shown {
        let request = Request::post(path)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(form.into());
        self.send(request.unwrap()).await
    }

    /// ファイルを含む投稿のフォームを送る
    async fn compose(&mut self, text: &str, image: &[u8], description: &str) -> Shown {
        let mut body = Vec::new();
        for (name, value) in [
            ("text\"", text.as_bytes()),
            ("visibility\"", b"public"),
            ("description-0\"", description.as_bytes()),
            ("image-0\"; filename=\"image.png\"", image),
        ] {
            let head = format!("--part\r\ncontent-disposition: form-data; name=\"{name}\r\n\r\n");
            body.extend_from_slice(head.as_bytes());
            body.extend_from_slice(value);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"--part--\r\n");
        let request = Request::post("/compose")
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=part")
            .body(body.into());
        self.send(request.unwrap()).await
    }

    async fn send(&mut self, mut request: Request<Body>) -> Shown {
        let cookie = self.cookie.parse().unwrap();
        request.headers_mut().insert(header::COOKIE, cookie);
        let response = self.router.clone().oneshot(request).await.unwrap();
        let text = |name| {
            let value = response.headers().get(name)?;
            Some(value.to_str().unwrap().to_owned())
        };
        if let Some(cookie) = text(header::SET_COOKIE) {
            self.cookie = cookie.split(';').next().unwrap().to_owned();
        }
        let status = response.status();
        let location = text(header::LOCATION).unwrap_or_default();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        Shown {
            status,
            location,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }
}

#[tokio::test]
async fn pages_open_only_while_logged_in() {
    let instance = instance().await;
    let (_, password) = instance.create_admin("alice").await.unwrap();

    let mut browser = Browser::logged_in(&instance, "alice", &password).await;
    assert_eq!(browser.open("/notifications").await.status, StatusCode::OK);

    browser.submit("/logout", String::new()).await;
    let shown = browser.open("/notifications").await;
    assert!(shown.location.starts_with("/login"));
}

#[tokio::test]
async fn request_from_another_site_changes_nothing() {
    let instance = instance().await;
    let (alice, password) = instance.create_admin("alice").await.unwrap();
    let (bob, _) = instance.create_admin("bob").await.unwrap();
    let mut browser = Browser::logged_in(&instance, "alice", &password).await;

    let request = Request::post(format!("/actions/accounts/{}/follow", bob.id.as_i64()))
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::empty());
    let shown = browser.send(request.unwrap()).await;

    assert_eq!(shown.status, StatusCode::FORBIDDEN);
    let view = instance.view_account(bob.id, Some(alice.id)).await.unwrap();
    assert_eq!(view.relationship.following, None);
}

#[tokio::test]
async fn published_image_is_shown_with_its_alternative_text() {
    let instance = instance().await;
    let (_, password) = instance.create_admin("alice").await.unwrap();
    let mut browser = Browser::logged_in(&instance, "alice", &password).await;

    let shown = browser
        .compose("散歩", b"\x89PNG picture", "夕焼けの海")
        .await;
    assert_eq!(shown.location, "/");

    let home = browser.open("/").await.body;
    assert!(home.contains(">夕焼けの海</figcaption>"));
    let url = home.split("<img src=\"").nth(1).unwrap();
    let image = browser.open(url.split('"').next().unwrap()).await;
    assert!(image.body.ends_with("PNG picture"));
}

#[tokio::test]
async fn image_can_be_opened_by_others_only_while_its_post_exists() {
    let instance = instance().await;
    let (alice, password) = instance.create_admin("alice").await.unwrap();
    let mut browser = Browser::logged_in(&instance, "alice", &password).await;
    browser.compose("散歩", b"\x89PNG picture", "").await;
    let home = browser.open("/").await.body;
    let url = home.split("<img src=\"").nth(1).unwrap();
    let url = url.split('"').next().unwrap();
    let mut stranger = Browser::new(&instance);
    assert_eq!(stranger.open(url).await.status, StatusCode::OK);

    let posts = instance.account_timeline(alice.id, None, None, 1).await;
    let post = posts.unwrap().entries[0].view.post.id;
    instance.delete_post(alice.id, post).await.unwrap();

    assert_eq!(stranger.open(url).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn written_html_is_shown_as_text() {
    let instance = instance().await;
    let (_, password) = instance.create_admin("alice").await.unwrap();
    let mut browser = Browser::logged_in(&instance, "alice", &password).await;

    let script = "<script>alert(1)</script>";
    browser
        .compose(script, b"\x89PNG", "\"><script>alert(2)</script>")
        .await;

    let home = browser.open("/").await.body;
    assert!(home.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!home.contains("<script"));
}

#[tokio::test]
async fn invited_person_registers_and_is_not_an_administrator() {
    let instance = instance().await;
    let (alice, _) = instance.create_admin("alice").await.unwrap();
    let invite = instance.invite(alice.id).await.unwrap();
    let mut browser = Browser::new(&instance);

    let path = format!("/invite/{}", invite.token.as_str());
    let shown = browser
        .submit(&path, "username=bob&password=long-password".to_owned())
        .await;

    assert_eq!(shown.location, "/");
    assert_eq!(browser.open("/@bob").await.status, StatusCode::OK);
    assert_eq!(browser.open("/admin").await.status, StatusCode::FORBIDDEN);
    let shown = Browser::new(&instance).open(&path).await;
    assert_eq!(shown.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn refused_post_keeps_what_was_typed() {
    let instance = instance().await;
    let (alice, password) = instance.create_admin("alice").await.unwrap();
    let settings = Settings {
        max_upload_bytes: 10,
        ..instance.settings().await.unwrap()
    };
    instance.change_settings(alice.id, settings).await.unwrap();
    let mut browser = Browser::logged_in(&instance, "alice", &password).await;

    let shown = browser
        .compose("長い文章", b"\x89PNG larger than the limit", "説明文")
        .await;

    assert_eq!(shown.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(shown.body.contains("長い文章"));
    assert!(shown.body.contains("説明文"));
}

#[tokio::test]
async fn part_of_a_file_is_returned_on_request() {
    let instance = instance().await;
    let (_, password) = instance.create_admin("alice").await.unwrap();
    let mut browser = Browser::logged_in(&instance, "alice", &password).await;
    browser.compose("散歩", b"\x89PNG picture", "").await;
    let home = browser.open("/").await.body;
    let url = home.split("<img src=\"").nth(1).unwrap();
    let url = url.split('"').next().unwrap();

    for (range, body) in [
        ("bytes=1-3", "PNG"),
        ("bytes=5-", "picture"),
        ("bytes=-4", "ture"),
    ] {
        let request = Request::get(url).header(header::RANGE, range);
        let shown = browser.send(request.body(Body::empty()).unwrap()).await;
        assert_eq!(shown.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(shown.body, body);
    }
}

#[tokio::test]
async fn reply_to_a_direct_post_is_direct_unless_changed() {
    let instance = instance().await;
    let (alice, password) = instance.create_admin("alice").await.unwrap();
    let draft = Draft {
        warning: String::new(),
        text: "内緒".to_owned(),
        visibility: Visibility::Direct,
        in_reply_to: None,
        attachments: Vec::new(),
    };
    let post = instance.publish(alice.id, draft).await.unwrap();
    let mut browser = Browser::logged_in(&instance, "alice", &password).await;

    let path = format!("/compose?reply_to={}", post.id.as_i64());
    let page = browser.open(&path).await.body;

    assert!(page.contains("<option value=\"direct\" selected>"));
}
