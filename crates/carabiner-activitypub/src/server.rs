use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use carabiner_domain::{AccountId, Error, Failure, FollowId, Handle, Instance, PostId, PostView};
use carabiner_job_queue::{Enqueue, Json};
use serde_json::{Value, json};

use crate::client::{ACTIVITY_JSON, KnownActor, MAX_BODY_BYTES, PeerError, parse_remote_uri};
use crate::inbox::{ReceivePost, inbox};
use crate::signature::{Request, UnverifiedSignature};
use crate::{Client, Signer};

/// 保存した鍵で確かめられない署名が続いても、同じ鍵はこの間隔でしか取得し直さない
const KEY_REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// 相手がアクティビティを送り直し続ける時間より、十分に長くする
const CANCELLATION_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// 他のサーバーからの要求に答え、このインスタンスの出来事を他のサーバーに伝える
#[derive(Clone)]
pub struct Server {
    pub(crate) client: Arc<Client>,
    pub(crate) instance: Instance,
    pub(crate) jobs: Arc<dyn Enqueue>,
}

impl Server {
    /// `jobs` に登録したジョブは、[`worker`](Self::worker) が実行する
    pub fn new(client: Arc<Client>, instance: Instance, jobs: Arc<dyn Enqueue>) -> Self {
        Self {
            client,
            instance,
            jobs,
        }
    }

    /// 他のサーバーからの要求を受け付ける。パスを変えずに公開する。
    pub fn router(&self) -> axum::Router {
        // 見る人によって答えが変わるので、途中のサーバーに保存させない
        let restricted = axum::Router::new()
            .route("/posts/{id}", get(note))
            .route("/posts/{id}/create", get(create))
            .route("/follows/{id}", get(follow))
            .layer(axum::middleware::map_response(
                async |mut response: Response| {
                    response.headers_mut().insert(
                        header::CACHE_CONTROL,
                        header::HeaderValue::from_static("private, no-store"),
                    );
                    response
                },
            ));
        axum::Router::new()
            .route("/.well-known/webfinger", get(webfinger))
            .route("/actor", get(instance_actor))
            .route("/actor/outbox", get(collection))
            .route("/inbox", post(inbox))
            .route("/users/{id}", get(actor))
            .route("/users/{id}/inbox", post(inbox))
            .route("/users/{id}/outbox", get(collection))
            .route("/users/{id}/followers", get(collection))
            .merge(restricted)
            .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY_BYTES))
            .with_state(self.clone())
    }

    /// 配送と取得のジョブを実行する `Worker` を作る
    pub fn worker(
        &self,
        jobs: Arc<dyn carabiner_job_queue::JobStore>,
    ) -> carabiner_job_queue::Worker<Self> {
        let deliveries = std::num::NonZeroUsize::new(16).expect("16 is not zero");
        // 答えないサーバーを待つ間も、ほかの投稿を取得できる数にする
        let fetches = std::num::NonZeroUsize::new(16).expect("16 is not zero");
        carabiner_job_queue::Worker::new(jobs, self.clone())
            .register::<Json<crate::announce::Deliver>>(deliveries)
            .register::<Json<ReceivePost>>(fetches)
    }

    /// 遅れて届くアクティビティに備えた取り消しの記録のうち、もう要らないものを消す。定期的に呼ぶ。
    pub async fn clean_up(&self) -> Result<(), Failure> {
        let cancelled_before = self.client.clock.now() - CANCELLATION_LIFETIME;
        self.client
            .federation_store
            .forget_cancelled_activities(cancelled_before)
            .await
    }

    /// 要求に署名したアクターを返す
    ///
    /// 知らない鍵と、保存した鍵では確かめられない署名の鍵は、持ち主のサーバーから取得する。
    /// 取得したばかりの鍵は、取得し直さない。
    pub(crate) async fn verify(
        &self,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<KnownActor, PeerError> {
        let request = Request {
            origin: &self.client.origin,
            method,
            path_and_query: uri.path_and_query().map_or("/", |path| path.as_str()),
            headers,
            body,
        };
        const MISMATCH: PeerError = PeerError::Unacceptable("the signature does not match the key");

        let now = self.client.clock.now();
        let signature =
            UnverifiedSignature::read(&request, now).map_err(PeerError::Unacceptable)?;
        if let Some(key_url) = parse_remote_uri(&signature.key_id)
            && self.client.is_blocked(&key_url).await?
        {
            return Err(PeerError::Blocked);
        }
        let store = &self.client.federation_store;
        let mut saved = None;
        if let Some(id) = store.find_account_id_by_key(&signature.key_id).await?
            && let Some(actor) = store.find_actor(id).await?
        {
            let elapsed = now.duration_since(actor.fetched_at).unwrap_or_default();
            if signature.is_signed_by(&actor.public_key) {
                saved = Some(KnownActor { id, actor });
            } else if elapsed < KEY_REFRESH_INTERVAL {
                return Err(MISMATCH);
            }
        }
        let known = match saved {
            Some(known) => known,
            None => {
                let known = self.client.fetch_key_owner(&signature.key_id).await?;
                if !signature.is_signed_by(&known.actor.public_key) {
                    return Err(MISMATCH);
                }
                known
            }
        };
        // 鍵のあるサーバーとハンドルのホストは、違うことがある
        let account = self.client.store.find_account(known.id).await?;
        if let Some(host) = account.and_then(|account| account.handle.host)
            && !self.instance.federates_with(&host).await?
        {
            return Err(PeerError::Blocked);
        }
        Ok(known)
    }

    /// 要求した相手が見られる、このインスタンスの投稿を返す
    ///
    /// 署名を確かめられない要求は、署名のない要求と同じに扱う。
    async fn find_visible_post(
        &self,
        id: PostId,
        uri: &Uri,
        headers: &HeaderMap,
    ) -> Result<Option<PostView>, PeerError> {
        let viewed = match self.instance.view_post(id, None).await {
            Err(Error::Rejected(_)) if headers.contains_key("signature") => {
                match self.verify(&Method::GET, uri, headers, b"").await {
                    Ok(viewer) => self.instance.view_post(id, Some(viewer.id)).await,
                    Err(error) => {
                        tracing::debug!(?error, "cannot verify the signature of a request");
                        return Ok(None);
                    }
                }
            }
            viewed => viewed,
        };
        match viewed {
            Ok(view) => Ok(Some(view).filter(|view| view.author.is_local())),
            Err(Error::Rejected(_)) => Ok(None),
            Err(Error::Failed(failure)) => Err(failure.into()),
        }
    }
}

impl IntoResponse for PeerError {
    fn into_response(self) -> Response {
        match self {
            Self::Gone => (StatusCode::UNAUTHORIZED, "the key does not exist").into_response(),
            Self::Blocked => StatusCode::FORBIDDEN.into_response(),
            Self::Unacceptable(reason) => {
                tracing::debug!(reason, "refused a request");
                (StatusCode::UNAUTHORIZED, reason).into_response()
            }
            Self::Failed(failure) => {
                tracing::warn!(error = ?failure, "cannot process a request");
                StatusCode::SERVICE_UNAVAILABLE.into_response()
            }
        }
    }
}

async fn webfinger(
    State(server): State<Server>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Response, PeerError> {
    let Some(resource) = query.get("resource") else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let client = &server.client;
    let host = client.host.as_str();
    let instance_uri = format!("{}/actor", client.origin);
    let handle: Option<Handle> = resource
        .strip_prefix("acct:")
        .and_then(|handle| handle.parse().ok())
        .filter(|handle: &Handle| handle.host.as_ref() == Some(&client.host));

    let is_instance = *resource == instance_uri
        || handle
            .as_ref()
            .is_some_and(|handle| handle.username == host);
    let found = if is_instance {
        Some((host.to_owned(), instance_uri))
    } else {
        let account = match handle {
            Some(handle) => match server.instance.local_account(&handle.username).await {
                Ok(account) => Some(account),
                Err(Error::Rejected(_)) => None,
                Err(Error::Failed(failure)) => return Err(failure.into()),
            },
            None => client.find_local_account(resource).await?,
        };
        account.map(|account| (account.handle.username, client.account_uri(account.id)))
    };
    let Some((username, actor_uri)) = found else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let document = json!({
        "subject": format!("acct:{username}@{host}"),
        "aliases": [actor_uri],
        "links": [{ "rel": "self", "type": ACTIVITY_JSON, "href": actor_uri }],
    });
    let headers = [
        (header::CONTENT_TYPE, "application/jrd+json"),
        (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
    ];
    Ok((headers, document.to_string()).into_response())
}

async fn instance_actor(State(server): State<Server>) -> Result<Response, PeerError> {
    let origin = &server.client.origin;
    let uri = format!("{origin}/actor");
    let key = server.client.signing_key(Signer::Instance).await?;
    Ok(activity_response(&json!({
        "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
        "id": uri,
        "type": "Application",
        "preferredUsername": server.client.host.as_str(),
        "inbox": format!("{origin}/inbox"),
        "outbox": format!("{origin}/actor/outbox"),
        "publicKey": key.public_document(&uri),
    })))
}

async fn actor(
    State(server): State<Server>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Response, PeerError> {
    let id = AccountId::from_i64(id);
    let client = &server.client;
    if let Some(account) = client.find_local_account(&client.account_uri(id)).await? {
        if is_browser(&headers) {
            return Ok(Redirect::to(&server.page_of(&account)).into_response());
        }
        return Ok(activity_response(&server.actor_document(&account).await?));
    }
    // 削除したアカウントの鍵は残っている。404 では、相手は一時的な失敗とみなすことがある。
    let key = client
        .federation_store
        .find_signing_key(Signer::Account(id))
        .await?;
    let is_deleted = key.is_some() && client.store.find_account(id).await?.is_none();
    Ok(if is_deleted {
        StatusCode::GONE.into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    })
}

/// outbox とフォロワーの一覧。中身は公開しない。
async fn collection(State(server): State<Server>, uri: Uri) -> Result<Response, PeerError> {
    let (owner, _) = uri.path().rsplit_once('/').unwrap_or_default();
    let account_uri = format!("{}{owner}", server.client.origin);
    let account = server.client.find_local_account(&account_uri).await?;
    if owner != "/actor" && account.is_none() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    Ok(activity_response(&json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}{}", server.client.origin, uri.path()),
        "type": "OrderedCollection",
    })))
}

async fn note(
    State(server): State<Server>,
    Path(id): Path<i64>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response, PeerError> {
    let id = PostId::from_i64(id);
    let Some(view) = server.find_visible_post(id, &uri, &headers).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    if is_browser(&headers) {
        let page = format!("{}/{}", server.page_of(&view.author), id.as_i64());
        return Ok(Redirect::to(&page).into_response());
    }
    let mut note = server.note_document(&view).await?;
    note["@context"] = "https://www.w3.org/ns/activitystreams".into();
    Ok(activity_response(&note))
}

async fn create(
    State(server): State<Server>,
    Path(id): Path<i64>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response, PeerError> {
    let id = PostId::from_i64(id);
    let Some(view) = server.find_visible_post(id, &uri, &headers).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    Ok(activity_response(&server.create_document(&view).await?))
}

/// フォローの申請は、申請された相手にだけ見せる
async fn follow(
    State(server): State<Server>,
    Path(id): Path<i64>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<Response, PeerError> {
    let Ok(viewer) = server.verify(&Method::GET, &uri, &headers, b"").await else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let id = FollowId::from_i64(id);
    let found = server.client.store.find_follow_by_id(id).await?;
    Ok(match found.filter(|follow| follow.followee == viewer.id) {
        Some(follow) => activity_response(&server.follow_document(&follow, &viewer.actor.uri)),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

/// 人がブラウザで開いたか
fn is_browser(headers: &HeaderMap) -> bool {
    let accept = headers.get(header::ACCEPT);
    let accept = accept.and_then(|accept| accept.to_str().ok());
    accept.is_some_and(|accept| {
        accept.contains("text/html")
            && !accept.contains(ACTIVITY_JSON)
            && !accept.contains("application/ld+json")
    })
}

fn activity_response(document: &Value) -> Response {
    let headers = [
        (header::CONTENT_TYPE, ACTIVITY_JSON),
        (header::VARY, "Accept"),
    ];
    (headers, document.to_string()).into_response()
}
