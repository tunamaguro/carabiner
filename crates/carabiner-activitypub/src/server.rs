use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use carabiner_domain::{
    Account, AccountId, Error, Failure, FollowId, Handle, Instance, Post, PostId, PostView,
    RichText, Visibility, WebUrl,
};
use carabiner_job_queue::{Attempt, Enqueue, Job, JobFailure, Json, NewJob};
use serde_json::{Value, json};

use crate::client::{
    ACTIVITY_JSON, KnownActor, MAX_BODY_BYTES, PeerError, is_same_origin, items, page_url,
    parse_remote_uri, uri_of,
};
use crate::signature::{Request, UnverifiedSignature};
use crate::{Client, PUBLIC, Signer};

/// 一度にさかのぼって取得する返信元の数の上限。相手のサーバーは、終わりのない返信の連なりを作れる。
const MAX_FETCHED_ANCESTORS: usize = 20;
/// 返信元を取得する時間の上限
const FETCH_TIMEOUT: Duration = Duration::from_secs(90);
/// 返信元のサーバーと通信できないときに、返信の保存を待たせて試し直す回数
const MAX_FETCH_ATTEMPTS: u32 = 3;
const MAX_MENTIONS: usize = 100;
/// 保存した鍵で確かめられない署名が続いても、同じ鍵はこの間隔でしか取得し直さない
const KEY_REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);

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
        let fetches = std::num::NonZeroUsize::new(4).expect("4 is not zero");
        carabiner_job_queue::Worker::new(jobs, self.clone())
            .register::<Json<crate::announce::Deliver>>(deliveries)
            .register::<Json<ReceivePost>>(fetches)
    }

    /// 要求に署名したアクターを返す
    ///
    /// 知らない鍵と、保存した鍵では確かめられない署名の鍵は、持ち主のサーバーから取得する。
    /// 取得したばかりの鍵は、取得し直さない。
    async fn verify(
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
        let store = &self.client.federation_store;
        if let Some(id) = store.find_account_id_by_key(&signature.key_id).await?
            && let Some(actor) = store.find_actor(id).await?
        {
            if signature.is_signed_by(&actor.public_key) {
                return Ok(KnownActor { id, actor });
            }
            let elapsed = now.duration_since(actor.fetched_at).unwrap_or_default();
            if elapsed < KEY_REFRESH_INTERVAL {
                return Err(MISMATCH);
            }
        }
        let known = self.client.fetch_key_owner(&signature.key_id).await?;
        if !signature.is_signed_by(&known.actor.public_key) {
            return Err(MISMATCH);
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

    /// 署名を確かめたアクティビティを処理する。扱わない種類のものは無視する。
    async fn receive(&self, sender: &KnownActor, activity: &Value) -> Result<(), PeerError> {
        const FORGED: PeerError =
            PeerError::Unacceptable("the activity does not belong to the signer");

        let is_own = |uri: &str| is_same_origin(uri, &sender.actor.uri);
        let id = activity["id"].as_str();
        if uri_of(&activity["actor"]) != Some(&sender.actor.uri) || !id.is_none_or(is_own) {
            return Err(FORGED);
        }
        let object = &activity["object"];
        match activity["type"].as_str() {
            Some("Create") => {
                if !uri_of(object).is_some_and(is_own) {
                    return Err(FORGED);
                }
                match object.as_str() {
                    Some(uri) => self.enqueue(uri, None).await?,
                    None => {
                        let Some(post) = self.read_note(object, sender).await? else {
                            return Ok(());
                        };
                        if self.find_missing_parent(&post).await?.is_some() {
                            self.enqueue(&post.uri, Some(object)).await?;
                        } else {
                            self.save_post(post).await?;
                        }
                    }
                }
            }
            Some("Follow") => {
                let id = id.ok_or(PeerError::Unacceptable("the follow has no ID"))?;
                let followee = uri_of(object).unwrap_or_default();
                if let Some(followee) = self.client.find_local_account(followee).await? {
                    self.client
                        .federation_store
                        .save_follow_uri(sender.id, followee.id, id)
                        .await?;
                    self.instance.receive_follow(sender.id, followee.id).await?;
                }
            }
            Some("Undo") if object["type"] == "Follow" => {
                let follower = uri_of(&object["actor"]);
                if follower != Some(&sender.actor.uri) || !object["id"].as_str().is_none_or(is_own)
                {
                    return Err(FORGED);
                }
                let followee = uri_of(&object["object"]).unwrap_or_default();
                if let Some(followee) = self.client.find_local_account(followee).await? {
                    self.instance
                        .receive_unfollow(sender.id, followee.id)
                        .await?;
                }
            }
            Some(answer @ ("Accept" | "Reject")) => {
                let follow = uri_of(object).unwrap_or_default();
                if let Some(id) = self.client.local_id(follow, "follows") {
                    let id = FollowId::from_i64(id);
                    if answer == "Accept" {
                        self.instance.receive_accept(id, sender.id).await?;
                    } else {
                        self.instance.receive_reject(id, sender.id).await?;
                    }
                }
            }
            _ => tracing::debug!(?id, r#type = ?activity["type"], "ignored an activity"),
        }
        Ok(())
    }

    /// 他のサーバーの文書から投稿を読み取る。受け取らない種類の投稿なら `None` を返す。
    async fn read_note(
        &self,
        note: &Value,
        author: &KnownActor,
    ) -> Result<Option<ReceivedPost>, PeerError> {
        if note["type"] != "Note" {
            return Ok(None);
        }
        let uri = note["id"].as_str().unwrap_or_default();
        let attributed_to = items(&note["attributedTo"]).first().and_then(uri_of);
        if !is_same_origin(uri, &author.actor.uri) || attributed_to != Some(&author.actor.uri) {
            return Err(PeerError::Unacceptable(
                "the note does not belong to the author",
            ));
        }

        let is_addressed = |field: &str, is_match: &dyn Fn(&str) -> bool| {
            items(&note[field]).iter().filter_map(uri_of).any(is_match)
        };
        let is_public = |uri: &str| matches!(uri, PUBLIC | "as:Public" | "Public");
        let is_followers = |uri: &str| Some(uri) == author.actor.followers.as_deref();
        let visibility = if is_addressed("to", &is_public) {
            Visibility::Public
        } else if is_addressed("cc", &is_public) {
            Visibility::Unlisted
        } else if is_addressed("to", &is_followers) || is_addressed("cc", &is_followers) {
            Visibility::Followers
        } else {
            // 相手が選んだ範囲より広く見せないように、ドメインで表せない公開範囲の投稿は受け取らない
            tracing::debug!(uri, "ignored a note with an unsupported audience");
            return Ok(None);
        };

        struct Mentioned {
            id: AccountId,
            uri: String,
            page: Option<WebUrl>,
        }
        let mut mentioned = Vec::new();
        let tags = items(&note["tag"]).iter();
        let mentioned_uris = tags
            .filter(|tag| tag["type"] == "Mention")
            .filter_map(|tag| tag["href"].as_str());
        for uri in mentioned_uris.take(MAX_MENTIONS) {
            let account = match self.client.find_local_account(uri).await? {
                Some(account) => Some(account),
                None => match self.client.federation_store.find_account_id(uri).await? {
                    Some(id) => self.client.store.find_account(id).await?,
                    None => None,
                },
            };
            if let Some(account) = account {
                mentioned.push(Mentioned {
                    id: account.id,
                    uri: uri.to_owned(),
                    page: account.origin_url,
                });
            }
        }
        let body = crate::html::parse(note["content"].as_str().unwrap_or_default(), |href| {
            let is_linked = |mentioned: &&Mentioned| {
                mentioned.uri == href
                    || mentioned.page.as_ref().map(|page| page.as_str()) == Some(href)
            };
            mentioned.iter().find(is_linked).map(|found| found.id)
        });
        let mut mentions: Vec<AccountId> = mentioned.iter().map(|found| found.id).collect();
        mentions.sort_unstable();
        mentions.dedup();
        mentions.retain(|id| *id != author.id);

        let now = self.client.clock.now();
        let published_at = note["published"]
            .as_str()
            .and_then(|time| time.parse::<jiff::Timestamp>().ok())
            .and_then(|time| SystemTime::try_from(time).ok())
            .map_or(now, |time| time.clamp(UNIX_EPOCH, now));
        let parent =
            uri_of(&note["inReplyTo"]).and_then(|uri| match self.client.local_id(uri, "posts") {
                Some(id) => Some(Parent::Local(PostId::from_i64(id))),
                None => parse_remote_uri(uri).map(|_| Parent::Remote(uri.to_owned())),
            });
        Ok(Some(ReceivedPost {
            uri: uri.to_owned(),
            author: author.id,
            body,
            visibility,
            mentions,
            published_at,
            parent,
            origin_url: page_url(note, uri),
        }))
    }

    /// 他のサーバーにあり、まだ保存していない返信元の URI
    async fn find_missing_parent<'a>(
        &self,
        post: &'a ReceivedPost,
    ) -> Result<Option<&'a str>, PeerError> {
        let Some(Parent::Remote(uri)) = &post.parent else {
            return Ok(None);
        };
        let is_saved = match self.client.federation_store.find_post_id(uri).await? {
            Some(id) => self.client.store.find_post(id, None).await?.is_some(),
            None => false,
        };
        Ok((!is_saved).then_some(uri))
    }

    async fn save_post(&self, post: ReceivedPost) -> Result<(), PeerError> {
        let in_reply_to = match post.parent {
            None => None,
            Some(Parent::Local(id)) => Some(id),
            Some(Parent::Remote(uri)) => {
                // 取得できなかった返信元の時刻は分からないので、返信より少し前とみなす
                let before = post.published_at - Duration::from_secs(1);
                Some(self.reserve_post_id(&uri, before).await?)
            }
        };
        let post = Post {
            id: self.reserve_post_id(&post.uri, post.published_at).await?,
            author: post.author,
            body: post.body,
            visibility: post.visibility,
            in_reply_to,
            mentions: post.mentions,
            published_at: post.published_at,
            origin_url: post.origin_url,
        };
        self.instance.receive_post(&post).await?;
        Ok(())
    }

    async fn reserve_post_id(
        &self,
        uri: &str,
        mut published_at: SystemTime,
    ) -> Result<PostId, PeerError> {
        loop {
            let candidate = PostId::new(published_at, &*self.client.random);
            // 同じ時刻の ID を使い切られていても、空いている ID に必ずたどり着くようにする
            published_at += Duration::from_millis(1);
            let store = &self.client.federation_store;
            if let Some(id) = store.reserve_post_id(uri, candidate).await? {
                return Ok(id);
            }
        }
    }

    async fn enqueue(&self, uri: &str, note: Option<&Value>) -> Result<(), PeerError> {
        let job = ReceivePost {
            uri: uri.to_owned(),
            note: note.cloned(),
        };
        let job = NewJob {
            max_attempts: 5,
            timeout: FETCH_TIMEOUT + Duration::from_secs(30),
            unique_key: Some(format!("activitypub_receive_post:{uri}")),
            ..NewJob::new(Json(job)).map_err(Failure::new)?
        };
        Ok(self.jobs.enqueue(job).await.map_err(Failure::new)?)
    }
}

/// 他のサーバーの文書から読み取った投稿
struct ReceivedPost {
    uri: String,
    author: AccountId,
    body: RichText,
    visibility: Visibility,
    mentions: Vec<AccountId>,
    published_at: SystemTime,
    parent: Option<Parent>,
    origin_url: Option<WebUrl>,
}

enum Parent {
    Local(PostId),
    /// 他のサーバーの投稿の URI
    Remote(String),
}

/// 投稿を、まだ保存していない返信元と一緒に保存する
#[derive(serde::Serialize, serde::Deserialize)]
struct ReceivePost {
    uri: String,
    /// 投稿者が届けた文書。なければ `uri` から取得する。
    note: Option<Value>,
}

impl Job for ReceivePost {
    const QUEUE_NAME: &'static str = "activitypub_receive_post";
    type Context = Server;

    async fn call(self, server: Server, attempt: &dyn Attempt) -> Result<(), JobFailure> {
        let deadline = tokio::time::Instant::now() + FETCH_TIMEOUT;
        let client = &server.client;
        let read = async |uri: &str, note: Option<Value>| {
            let note = match note {
                Some(note) => note,
                None => client.fetch(uri).await?,
            };
            let author = items(&note["attributedTo"]).first().and_then(uri_of);
            let author = author.ok_or(PeerError::Unacceptable("the note has no author"))?;
            let known = match client.federation_store.find_account_id(author).await? {
                Some(id) => {
                    let actor = client.federation_store.find_actor(id).await?;
                    actor.map(|actor| KnownActor { id, actor })
                }
                None => None,
            };
            let author = match known {
                Some(known) => known,
                None => {
                    client
                        .save_actor(&client.fetch(author).await?, None)
                        .await?
                }
            };
            server.read_note(&note, &author).await
        };
        let received = async {
            let first = tokio::time::timeout_at(deadline, read(&self.uri, self.note)).await;
            let Some(first) = first.map_err(Failure::new)?? else {
                return Ok(());
            };
            let mut thread = vec![first];
            while thread.len() <= MAX_FETCHED_ANCESTORS
                && let Some(last) = thread.last()
                && let Some(uri) = server.find_missing_parent(last).await?
            {
                match tokio::time::timeout_at(deadline, read(uri, None)).await {
                    Ok(Ok(Some(parent))) if parent.uri == uri => thread.push(parent),
                    Ok(Err(PeerError::Failed(failure)))
                        if attempt.number() < MAX_FETCH_ATTEMPTS =>
                    {
                        return Err(failure.into());
                    }
                    // 消されたか、見せてもらえないか、届かない返信元は、ないものとして扱う
                    _ => break,
                }
            }
            // ID は、それぞれの投稿の時刻から作る。保存は、返信元が関わりのある投稿だと分かるように、返信を先にする。
            for post in &thread {
                server.reserve_post_id(&post.uri, post.published_at).await?;
            }
            for post in thread {
                server.save_post(post).await?;
            }
            Ok(())
        };
        match received.await {
            Ok(()) => Ok(()),
            // 知らされた投稿が消されているか見せてもらえないのは、よくあることなので、失敗にしない
            Err(PeerError::Gone) => Ok(()),
            Err(PeerError::Unacceptable(reason)) => {
                tracing::debug!(uri = self.uri, reason, "cannot use the post");
                Ok(())
            }
            Err(PeerError::Failed(failure)) => Err(failure.into()),
        }
    }
}

impl IntoResponse for PeerError {
    fn into_response(self) -> Response {
        match self {
            Self::Gone => (StatusCode::UNAUTHORIZED, "the key does not exist").into_response(),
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

async fn inbox(
    State(server): State<Server>,
    uri: Uri,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<StatusCode, Response> {
    let activity: Value = serde_json::from_slice(&body)
        .map_err(|_| (StatusCode::BAD_REQUEST, "the body is not JSON").into_response())?;
    let sender = match server.verify(&Method::POST, &uri, &headers, &body).await {
        Ok(sender) => sender,
        // 消えたアカウントの鍵は取得できない。断ると、相手は削除の通知を送り続ける。
        Err(PeerError::Gone) if activity["type"] == "Delete" => return Ok(StatusCode::ACCEPTED),
        Err(e) => return Err(e.into_response()),
    };
    match server.receive(&sender, &activity).await {
        // 相手は、ほかの人の返信や削除を、自分の署名で転送することがある。断ると、送り直し続ける。
        Err(PeerError::Unacceptable(reason)) => tracing::debug!(reason, "ignored an activity"),
        received => received.map_err(IntoResponse::into_response)?,
    }
    Ok(StatusCode::ACCEPTED)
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

async fn actor(State(server): State<Server>, Path(id): Path<i64>) -> Result<Response, PeerError> {
    let uri = server.client.account_uri(AccountId::from_i64(id));
    let Some(account) = server.client.find_local_account(&uri).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let Account {
        handle,
        display_name,
        bio,
        ..
    } = account;
    let name = if display_name.is_empty() {
        handle.username.clone()
    } else {
        display_name
    };
    let key = server
        .client
        .signing_key(Signer::Account(account.id))
        .await?;
    Ok(activity_response(&json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/v1",
            { "manuallyApprovesFollowers": "as:manuallyApprovesFollowers" },
        ],
        "id": uri,
        "type": "Person",
        "preferredUsername": handle.username,
        "name": name,
        "summary": crate::html::render(&bio, |_| None),
        "inbox": format!("{uri}/inbox"),
        "outbox": format!("{uri}/outbox"),
        "followers": format!("{uri}/followers"),
        "endpoints": { "sharedInbox": format!("{}/inbox", server.client.origin) },
        "manuallyApprovesFollowers": account.approves_followers,
        "publicKey": key.public_document(&uri),
    })))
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

fn activity_response(document: &Value) -> Response {
    let headers = [(header::CONTENT_TYPE, ACTIVITY_JSON)];
    (headers, document.to_string()).into_response()
}
