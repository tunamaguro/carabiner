//! carabiner の Web UI
//!
//! [`Instance`] の操作を、ブラウザで使う HTML のページにする。どの操作も JavaScript なしで使える。

use axum::extract::{DefaultBodyLimit, FromRequestParts, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use carabiner_domain::{CurrentUser, Error, Instance, Rejection, Role};

mod account;
mod admin;
mod compose;
mod login;
mod notification;
mod post;
mod settings;
mod upload;
mod view;

/// Web UI のルーターを作る
///
/// `origin` は、利用者がブラウザで開く `https://example.com` の形のオリジンである。末尾の `/` と、既定のポート番号は付けない。
/// `http` のオリジンでは、ログインの Cookie が暗号化されない通信にも載る。
///
/// ほかのルーターと合わせて使える。`/users/`、`/posts/`、`/follows/`、`/inbox`、`/actor`、`/.well-known/` は使わない。
pub fn router(instance: Instance, origin: String) -> axum::Router {
    let app = App { instance, origin };
    let upload = || DefaultBodyLimit::disable();
    let mut router = axum::Router::new()
        .route("/", get(post::home))
        .route("/login", get(login::login_page).post(login::log_in))
        .route("/logout", post(login::log_out))
        .route(
            "/invite/{token}",
            get(login::register_page).post(login::register),
        )
        .route("/invites", get(login::invites).post(login::invite))
        .route(
            "/compose",
            get(compose::page).post(compose::publish).layer(upload()),
        )
        .route("/notifications", get(notification::list))
        .route("/search", get(account::search))
        .route("/accounts/{id}", get(account::by_id))
        .route("/{handle}", get(account::profile))
        .route("/{handle}/{post}", get(post::thread))
        .route(
            "/actions/accounts/{id}/{action}",
            get(account::confirm).post(account::act),
        )
        .route(
            "/actions/posts/{id}/{action}",
            get(post::confirm).post(post::act),
        )
        .route("/settings", get(settings::index))
        .route(
            "/settings/profile",
            get(settings::profile_page)
                .post(settings::change_profile)
                .layer(upload()),
        )
        .route(
            "/settings/password",
            get(settings::password_page).post(settings::change_password),
        )
        .route("/settings/blocks", get(settings::restrictions))
        .route(
            "/settings/blocks/host",
            get(settings::confirm_host).post(settings::restrict_host),
        )
        .route("/settings/blocks/host/lift", post(settings::lift_host))
        .route(
            "/settings/delete",
            get(settings::delete_page).post(settings::delete_account),
        )
        .route("/admin", get(admin::index))
        .route("/admin/accounts", get(admin::accounts))
        .route(
            "/admin/accounts/{id}/{action}",
            get(admin::confirm_account).post(admin::act_on_account),
        )
        .route("/admin/hosts", get(admin::hosts))
        .route(
            "/admin/hosts/block",
            get(admin::confirm_host).post(admin::block_host),
        )
        .route("/admin/hosts/unblock", post(admin::unblock_host))
        .route(
            "/admin/uploads",
            get(admin::upload_limit).post(admin::change_upload_limit),
        )
        .route("/media/{key}", get(media));
    let icon = include_str!("../assets/icon.svg");
    for (path, content_type, content) in [
        ("/assets/style.css", "text/css", view::STYLE),
        ("/assets/icon.svg", "image/svg+xml", icon),
    ] {
        let headers = [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ];
        router = router.route(path, get(move || async move { (headers, content) }));
    }
    router
        .fallback(|| async { NO_PAGE })
        .layer(axum::middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

#[derive(Clone)]
struct App {
    instance: Instance,
    origin: String,
}

const NO_PAGE: PageError = PageError::Refused(StatusCode::NOT_FOUND, "このページはありません。");

/// 他のサイトから送られた変更の要求を断り、応答にブラウザの保護を指示する
async fn guard(
    State(app): State<App>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let is_same_origin = match request.headers().get(header::ORIGIN) {
        Some(origin) => origin == app.origin.as_str(),
        None => request
            .headers()
            .get("sec-fetch-site")
            .is_some_and(|site| site == "same-origin"),
    };
    let is_read = matches!(*request.method(), Method::GET | Method::HEAD);
    let mut response = if is_read || is_same_origin {
        next.run(request).await
    } else {
        PageError::Refused(
            StatusCode::FORBIDDEN,
            "別のサイトからの操作とみなして、受け付けませんでした。このサーバーのページを開き直して、もう一度操作してください。",
        )
        .into_response()
    };
    let content_type = response.headers().get(header::CONTENT_TYPE);
    let is_page = content_type.is_some_and(|kind| kind.as_bytes().starts_with(b"text/html"));
    if response.status().is_client_error() && !is_page {
        // URL やフォームの形が正しくないとき、axum は開発者に向けた英語の文を返す
        response = PageError::Refused(
            response.status(),
            "URL か、送信した内容が正しくありません。",
        )
        .into_response();
    }
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'self'; img-src 'self' http: https:; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
        ),
        (header::CACHE_CONTROL, "private, no-cache"),
    ] {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // 自分のサイトの中では送る。操作のあとに、元のページへ戻すために使う。
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    response
}

async fn media(
    State(app): State<App>,
    axum::extract::Path(key): axum::extract::Path<String>,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    let key = carabiner_domain::MediaKey::parse(&key).ok_or(Rejection::MediaNotFound)?;
    let media = match app.instance.media(&key, None).await {
        // 書きかけの投稿に付けた画像は、アップロードした本人だけが見られる
        Err(Error::Rejected(rejection)) => match login::current_user(&app, &headers).await? {
            Some(user) => app.instance.media(&key, Some(user.account.id)).await?,
            None => return Err(rejection.into()),
        },
        media => media?,
    };
    let content_type = match media.file.format {
        carabiner_domain::MediaFormat::Jpeg => "image/jpeg",
        carabiner_domain::MediaFormat::Png => "image/png",
        carabiner_domain::MediaFormat::Gif => "image/gif",
        carabiner_domain::MediaFormat::WebP => "image/webp",
        carabiner_domain::MediaFormat::Mp4 => "video/mp4",
        carabiner_domain::MediaFormat::WebM => "video/webm",
        carabiner_domain::MediaFormat::Mp3 => "audio/mpeg",
        carabiner_domain::MediaFormat::M4a => "audio/mp4",
        carabiner_domain::MediaFormat::Ogg => "audio/ogg",
    };
    let size = media.size;
    // 範囲が 1 つでなければ、指定がないものとして全体を返す
    let range = headers.get(header::RANGE).and_then(|range| {
        let (first, last) = range
            .to_str()
            .ok()?
            .strip_prefix("bytes=")?
            .split_once('-')?;
        let last: Option<u64> = match last {
            "" => None,
            last => Some(last.parse().ok()?),
        };
        Some(match (first, last) {
            ("", last) => size.saturating_sub(last?)..size,
            (first, None) => first.parse().ok()?..size,
            (first, Some(last)) => first.parse().ok()?..last.saturating_add(1).min(size),
        })
    });
    let (status, content_range) = match &range {
        Some(range) if range.is_empty() => {
            return Err(PageError::Refused(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "ファイルに、指定された範囲はありません。",
            ));
        }
        Some(range) => {
            let content_range = format!("bytes {}-{}/{size}", range.start, range.end - 1);
            let headers = [(header::CONTENT_RANGE, content_range)];
            (StatusCode::PARTIAL_CONTENT, Some(headers))
        }
        None => (StatusCode::OK, None),
    };
    let range = range.unwrap_or(0..size);
    let length = range.end - range.start;
    let content = app.instance.open_media(&media, range).await?;
    let content = futures_util::stream::try_unfold(content, |mut content| async {
        let chunk = content.read().await.inspect_err(|failure| {
            let error = failure as &dyn std::error::Error;
            tracing::error!(error, "cannot read a file");
        })?;
        Ok::<_, carabiner_domain::Failure>(chunk.map(|chunk| (chunk, content)))
    });
    let response = (
        status,
        content_range,
        [(header::CONTENT_LENGTH, length)],
        [
            (header::CONTENT_TYPE, content_type),
            (header::ACCEPT_RANGES, "bytes"),
            // 途中のキャッシュに残ると、投稿を削除したあとも見えてしまう
            (header::CACHE_CONTROL, "private, max-age=86400, immutable"),
            (
                header::CONTENT_SECURITY_POLICY,
                // 動画や音声を直接開くと、ブラウザは、再生するページを作ってこの URL を読み込む
                "default-src 'none'; media-src 'self'; sandbox",
            ),
        ],
        axum::body::Body::from_stream(content),
    );
    Ok(response.into_response())
}

/// ページを表示できなかった理由
enum PageError {
    Domain(Error),
    Refused(StatusCode, &'static str),
}

impl From<Error> for PageError {
    fn from(error: Error) -> Self {
        Self::Domain(error)
    }
}

impl From<Rejection> for PageError {
    fn from(rejection: Rejection) -> Self {
        Self::Domain(rejection.into())
    }
}

impl IntoResponse for PageError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::Domain(Error::Rejected(rejection)) => {
                let status = match rejection {
                    Rejection::AccountNotFound
                    | Rejection::PostNotFound
                    | Rejection::MediaNotFound
                    | Rejection::InviteUnusable => StatusCode::NOT_FOUND,
                    Rejection::NotPermitted => StatusCode::FORBIDDEN,
                    _ => StatusCode::UNPROCESSABLE_ENTITY,
                };
                (status, view::message(rejection))
            }
            Self::Domain(Error::Failed(failure)) => {
                tracing::error!(
                    error = &failure as &dyn std::error::Error,
                    "cannot answer a request"
                );
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "サーバーで問題が起きたため、表示できませんでした。時間をおいて、もう一度試してください。",
                )
            }
            Self::Refused(status, message) => (status, message),
        };
        (status, view::error_page(message)).into_response()
    }
}

/// ログインしている利用者。ログインしていなければ、ページを開く要求はログインのページへ移し、変更の要求は断る。
struct Viewer(CurrentUser);

impl FromRequestParts<App> for Viewer {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        app: &App,
    ) -> Result<Self, Response> {
        match login::current_user(app, &parts.headers).await {
            Ok(Some(user)) => Ok(Self(user)),
            Ok(None) if parts.method == Method::GET => {
                let next = parts.uri.path_and_query().map_or("/", |uri| uri.as_str());
                let query: String = next.bytes().map(|b| format!("%{b:02X}")).collect();
                Err(Redirect::to(&format!("/login?next={query}")).into_response())
            }
            // 移すと、書いた内容が消えてしまう
            Ok(None) => Err(PageError::Refused(
                StatusCode::UNAUTHORIZED,
                "ログインが切れているため、受け付けませんでした。別のタブでログインしてから、このページを再読み込みすると、同じ内容を送り直せます。",
            )
            .into_response()),
            Err(error) => Err(error.into_response()),
        }
    }
}

/// ログインしている管理者。管理者でなければ断る。
struct Admin(CurrentUser);

impl FromRequestParts<App> for Admin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        app: &App,
    ) -> Result<Self, Response> {
        let Viewer(user) = Viewer::from_request_parts(parts, app).await?;
        if user.role != Role::Admin {
            return Err(PageError::from(Rejection::NotPermitted).into_response());
        }
        Ok(Self(user))
    }
}

/// 操作のあとに、操作したページへ戻る。どのページかわからなければ `fallback` へ移る。
fn back(app: &App, headers: &HeaderMap, fallback: &str, fragment: &str) -> Redirect {
    let path = headers
        .get(header::REFERER)
        .and_then(|referer| referer.to_str().ok())
        .and_then(|referer| referer.strip_prefix(&app.origin))
        .filter(|path| path.starts_with('/'))
        .map_or(fallback, |path| path.split('#').next().unwrap_or(path));
    Redirect::to(&format!("{}{path}{fragment}", app.origin))
}

/// 一覧の続きを開く位置
#[derive(serde::Deserialize)]
struct Page {
    before: Option<i64>,
}

const PAGE_SIZE: u32 = 20;
