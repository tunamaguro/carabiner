use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode, header};
use base64::Engine;
use carabiner_domain::{Account, AccountId, Failure, Handle, Host, VisitorAccess, WebUrl, port};
use serde_json::Value;
use url::Url;

use crate::signature::{Format, SigningKey, split_origin};
use crate::{BoxFuture, FederationStore, RemoteActor, Signer};

pub(crate) const ACTIVITY_JSON: &str = "application/activity+json";

pub(crate) const MAX_BODY_BYTES: usize = 1024 * 1024;
/// 保存先の索引に入れられる長さに収める
const MAX_URI_BYTES: usize = 2048;
const MAX_REDIRECTS: usize = 3;
const MAX_DISPLAY_NAME_CHARS: usize = 500;
/// RFC 9421 の署名を断ったサーバーに、もう一度 RFC 9421 を試すまでの時間
const RFC9421_RETRY_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// リダイレクトと署名のやり直しを含めた制限時間
const TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

/// 他のサーバーに署名付きの要求を送り、アカウントを探す
///
/// 公開されていないアドレスには接続しない。
pub struct Client {
    /// `https://carabiner.example` のような、末尾に `/` がないオリジン
    pub(crate) origin: String,
    pub(crate) host: Host,
    pub(crate) store: Arc<dyn port::Store>,
    pub(crate) federation_store: Arc<dyn FederationStore>,
    pub(crate) clock: Arc<dyn port::Clock>,
    pub(crate) random: Arc<dyn port::Random>,
    allows_insecure_peers: bool,
    http: reqwest::Client,
    /// RFC 9421 の署名を断り、cavage の署名を受け付けたサーバーと、その時刻
    cavage_hosts: std::sync::Mutex<std::collections::HashMap<String, std::time::SystemTime>>,
}

pub struct ClientConfig {
    /// このサーバーを公開するオリジン。`https://carabiner.example` のように書く。
    ///
    /// 連合を始めたあとは変えられない。
    pub origin: String,
    /// 公開されていないアドレスへの接続と、暗号化しない `http` を許す。開発のときだけ `true` にする。
    pub allows_insecure_peers: bool,
    pub store: Arc<dyn port::Store>,
    pub federation_store: Arc<dyn FederationStore>,
    pub clock: Arc<dyn port::Clock>,
    pub random: Arc<dyn port::Random>,
}

/// 他のサーバーから受け取った内容を使えない理由
#[derive(Debug)]
pub(crate) enum PeerError {
    /// 求めたものが、相手のサーバーにない
    Gone,
    /// 相手のサーバーとの連合を遮断している
    Blocked,
    /// 相手の内容が決まりに合わない。やり直しても変わらない。
    Unacceptable(&'static str),
    /// 通信か保存に失敗した。やり直せば成功するかもしれない。
    Failed(Failure),
}

impl From<Failure> for PeerError {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

impl From<carabiner_domain::Error> for PeerError {
    fn from(error: carabiner_domain::Error) -> Self {
        match error {
            carabiner_domain::Error::Rejected(rejection) => Self::Failed(Failure::new(rejection)),
            carabiner_domain::Error::Failed(failure) => Self::Failed(failure),
        }
    }
}

pub(crate) struct KnownActor {
    pub(crate) id: AccountId,
    pub(crate) actor: RemoteActor,
}

pub(crate) enum Content<'a> {
    Fetch { accept: &'static str },
    Deliver { activity: &'a str },
}

pub(crate) struct PeerResponse {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    url: Url,
    body: Vec<u8>,
}

struct WebFinger {
    subject: Handle,
    actor_uri: String,
}

impl Client {
    /// # Errors
    ///
    /// - `origin` がオリジンの形でないとき。`allows_insecure_peers` が `false` なら、`https` でないときも含む。
    /// - TLS のルート証明書を読み込めないとき。
    pub fn new(config: ClientConfig) -> Result<Self, Failure> {
        let url = Url::parse(&config.origin).map_err(Failure::new)?;
        let origin = url.origin().ascii_serialization();
        let is_origin = url.as_str().strip_suffix('/') == Some(&*origin);
        let is_allowed = match url.scheme() {
            "https" => true,
            "http" => config.allows_insecure_peers,
            _ => false,
        };
        if !is_origin || !is_allowed {
            return Err(Failure::new(
                "the origin must be `https://` followed by a host name",
            ));
        }
        let host = Host::parse(authority(&url))
            .ok_or_else(|| Failure::new("the host of the origin is not a domain name"))?;

        let mut http = reqwest::Client::builder()
            .user_agent(format!("carabiner (+{origin}/)"))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT);
        if !config.allows_insecure_peers {
            http = http.https_only(true).dns_resolver(PublicResolver);
        }
        Ok(Self {
            origin,
            host,
            store: config.store,
            federation_store: config.federation_store,
            clock: config.clock,
            random: config.random,
            allows_insecure_peers: config.allows_insecure_peers,
            http: http.build().map_err(Failure::new)?,
            cavage_hosts: std::sync::Mutex::default(),
        })
    }

    /// このサーバーを公開するオリジン。末尾に `/` は付かず、既定のポート番号は省く。
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// このインスタンスのハンドルに使うホスト
    pub fn host(&self) -> &Host {
        &self.host
    }

    pub(crate) fn account_uri(&self, id: AccountId) -> String {
        format!("{}/users/{}", self.origin, id.as_i64())
    }

    /// `uri` が `{origin}/{kind}/{id}` なら、その ID を返す
    pub(crate) fn local_id(&self, uri: &str, kind: &str) -> Option<i64> {
        let path = uri.strip_prefix(&self.origin)?.strip_prefix('/')?;
        let id = path.strip_prefix(kind)?.strip_prefix('/')?;
        id.parse()
            .ok()
            .filter(|parsed: &i64| parsed.to_string() == id)
    }

    /// このサーバーのアカウントの URI でないか、凍結したアカウントなら `None` を返す
    pub(crate) async fn find_local_account(&self, uri: &str) -> Result<Option<Account>, Failure> {
        let Some(id) = self.local_id(uri, "users") else {
            return Ok(None);
        };
        let account = self.store.find_account(AccountId::from_i64(id)).await?;
        Ok(account.filter(|account| account.is_local() && !account.suspended))
    }

    /// 署名に使う鍵を返す。まだなければ作る。
    pub(crate) async fn signing_key(&self, signer: Signer) -> Result<SigningKey, Failure> {
        let stored = self.federation_store.find_signing_key(signer).await?;
        let pkcs8 = match stored {
            Some(pkcs8) => pkcs8,
            None => {
                let generated = tokio::task::spawn_blocking(|| {
                    use aws_lc_rs::encoding::AsDer;
                    let key_pair =
                        aws_lc_rs::rsa::KeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048)?;
                    let pkcs8: aws_lc_rs::encoding::Pkcs8V1Der<'_> = key_pair.as_der()?;
                    Ok::<_, aws_lc_rs::error::Unspecified>(pkcs8.as_ref().to_vec())
                })
                .await
                .map_err(Failure::new)?
                .map_err(Failure::new)?;
                self.federation_store
                    .save_signing_key(signer, generated)
                    .await?
            }
        };
        let owner = match signer {
            Signer::Instance => format!("{}/actor", self.origin),
            Signer::Account(id) => self.account_uri(id),
        };
        Ok(SigningKey {
            id: format!("{owner}#main-key"),
            key_pair: aws_lc_rs::rsa::KeyPair::from_pkcs8(&pkcs8).map_err(Failure::new)?,
        })
    }

    /// 連合してはいけないホストの URL か。遮断をすり抜けられないように、ホスト名として読めないものも遮断する。
    pub(crate) async fn is_blocked(&self, url: &Url) -> Result<bool, Failure> {
        let Some(host) = Host::parse(authority(url)) else {
            return Ok(true);
        };
        Ok(!carabiner_domain::federates_with(&*self.store, &host).await?)
    }

    /// 署名を付けて送り、リダイレクトをたどった最後の応答を返す
    pub(crate) async fn send(
        &self,
        signer: Signer,
        url: &str,
        content: Content<'_>,
    ) -> Result<PeerResponse, PeerError> {
        let key = self.signing_key(signer).await?;
        let mut url = parse_remote_uri(url).ok_or(PeerError::Unacceptable("the URL is invalid"))?;
        let exchange = async {
            for _ in 0..=MAX_REDIRECTS {
                let is_domain = matches!(url.host(), Some(url::Host::Domain(_)));
                if !self.allows_insecure_peers && !(url.scheme() == "https" && is_domain) {
                    return Err(PeerError::Unacceptable(
                        "the URL must be https with a domain name",
                    ));
                }
                if url.origin().ascii_serialization() == self.origin {
                    return Err(PeerError::Unacceptable("the URL is on this server"));
                }
                if self.is_blocked(&url).await? {
                    return Err(PeerError::Blocked);
                }
                let host = authority(&url).to_owned();
                let now = self.clock.now();
                let needs_cavage = self
                    .cavage_hosts
                    .lock()
                    .expect("no code panics while holding the lock")
                    .get(&host)
                    .and_then(|refused_at| now.duration_since(*refused_at).ok())
                    .is_some_and(|elapsed| elapsed < RFC9421_RETRY_INTERVAL);
                let format = if needs_cavage {
                    Format::Cavage
                } else {
                    Format::Rfc9421
                };
                let is_refused = |response: &reqwest::Response| {
                    matches!(
                        response.status(),
                        StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED
                    )
                };
                let mut response = self.send_once(&key, format, &url, &content).await?;
                if is_refused(&response) {
                    if !needs_cavage {
                        response = self.send_once(&key, Format::Cavage, &url, &content).await?;
                    }
                    let mut cavage_hosts = self
                        .cavage_hosts
                        .lock()
                        .expect("no code panics while holding the lock");
                    if is_refused(&response) {
                        cavage_hosts.remove(&host);
                    } else {
                        cavage_hosts.insert(host, now);
                    }
                }

                let follows_redirect = match response.status().as_u16() {
                    307 | 308 => true,
                    // これらのリダイレクトの先には、本文を送り直さない決まりである
                    301..=303 => matches!(content, Content::Fetch { .. }),
                    _ => false,
                };
                if follows_redirect {
                    url = response
                        .headers()
                        .get(header::LOCATION)
                        .and_then(|location| url.join(location.to_str().ok()?).ok())
                        .ok_or(PeerError::Unacceptable(
                            "the redirect has no valid Location",
                        ))?;
                    continue;
                }

                let status = response.status();
                let headers = std::mem::take(response.headers_mut());
                let mut body = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(Failure::new)? {
                    if body.len() + chunk.len() > MAX_BODY_BYTES {
                        return Err(PeerError::Unacceptable("the response is too large"));
                    }
                    body.extend_from_slice(&chunk);
                }
                return Ok(PeerResponse {
                    status,
                    headers,
                    url,
                    body,
                });
            }
            Err(PeerError::Unacceptable("there are too many redirects"))
        };
        tokio::time::timeout(TOTAL_TIMEOUT, exchange)
            .await
            .map_err(Failure::new)?
    }

    async fn send_once(
        &self,
        key: &SigningKey,
        format: Format,
        url: &Url,
        content: &Content<'_>,
    ) -> Result<reqwest::Response, Failure> {
        let now = self.clock.now();
        let request = match content {
            Content::Fetch { accept } => self
                .http
                .get(url.clone())
                .headers(key.sign(format, &reqwest::Method::GET, url, None, now))
                .header(header::ACCEPT, *accept),
            Content::Deliver { activity } => self
                .http
                .post(url.clone())
                .headers(key.sign(format, &reqwest::Method::POST, url, Some(activity), now))
                .header(header::CONTENT_TYPE, ACTIVITY_JSON)
                .body((*activity).to_owned()),
        };
        request.send().await.map_err(Failure::new)
    }

    /// ActivityPub の文書を取得する
    pub(crate) async fn fetch(&self, uri: &str) -> Result<Value, PeerError> {
        const ACCEPT: &str = r#"application/activity+json, application/ld+json; profile="https://www.w3.org/ns/activitystreams""#;

        let uri = uri.split('#').next().unwrap_or(uri);
        let content = Content::Fetch { accept: ACCEPT };
        let response = self.send(Signer::Instance, uri, content).await?;
        let content_type = response.headers.get(header::CONTENT_TYPE);
        let is_activity = content_type
            .and_then(|content_type| content_type.to_str().ok())
            .is_some_and(is_activity_type);
        let url = response.url.clone();
        let document = response.into_json()?;
        if !is_activity {
            return Err(PeerError::Unacceptable(
                "the content type is not an ActivityPub type",
            ));
        }
        if !document["id"]
            .as_str()
            .is_some_and(|id| is_same_origin(id, url.as_str()))
        {
            return Err(PeerError::Unacceptable(
                "the ID of the document is on another host",
            ));
        }
        Ok(document)
    }

    /// 鍵の ID から、その鍵を公開しているアクターを取得して保存する
    pub(crate) async fn fetch_key_owner(&self, key_id: &str) -> Result<KnownActor, PeerError> {
        let mut document = self.fetch(key_id).await?;
        // 鍵だけの文書を返すサーバーもある
        if let Some(owner) = document["owner"].as_str() {
            document = self.fetch(owner).await?;
        }
        let known = self.save_actor(&document, Some(key_id)).await?;
        if known.actor.key_id != key_id {
            return Err(PeerError::Unacceptable("the owner does not have the key"));
        }
        Ok(known)
    }

    /// 取得した文書からアクターを読み、保存する
    ///
    /// アクターに鍵が複数あれば、ID が `key_id` の鍵を優先する。
    pub(crate) async fn save_actor(
        &self,
        document: &Value,
        key_id: Option<&str>,
    ) -> Result<KnownActor, PeerError> {
        const INVALID: PeerError = PeerError::Unacceptable("the actor document is invalid");

        let is_actor = matches!(
            document["type"].as_str(),
            Some("Person" | "Service" | "Application" | "Group" | "Organization")
        );
        let uri = document["id"]
            .as_str()
            .filter(|_| is_actor)
            .ok_or(INVALID)?;
        let url = parse_remote_uri(uri).ok_or(INVALID)?;
        let shared_inbox = &document["endpoints"]["sharedInbox"];
        for optional in [shared_inbox, &document["followers"]] {
            if optional
                .as_str()
                .is_some_and(|uri| uri.len() > MAX_URI_BYTES)
            {
                return Err(INVALID);
            }
        }
        let own_uri = |value: &Value| {
            let uri = value.as_str()?;
            is_same_origin(uri, url.as_str()).then(|| uri.to_owned())
        };
        let mut keys = items(&document["publicKey"])
            .iter()
            .filter(|key| key["owner"] == uri);
        let first = keys.clone().next();
        let key = keys
            .find(|key| key["id"].as_str() == key_id)
            .or(first)
            .ok_or(INVALID)?;
        let public_key = key["publicKeyPem"]
            .as_str()
            .and_then(|pem| {
                let pem = pem.trim().strip_prefix("-----BEGIN PUBLIC KEY-----")?;
                let mut encoded = pem.strip_suffix("-----END PUBLIC KEY-----")?.to_owned();
                encoded.retain(|c| !c.is_ascii_whitespace());
                base64::prelude::BASE64_STANDARD.decode(encoded).ok()
            })
            .ok_or(INVALID)?;
        let actor = RemoteActor {
            uri: uri.to_owned(),
            inbox: own_uri(&document["inbox"]).ok_or(INVALID)?,
            shared_inbox: own_uri(shared_inbox),
            followers: own_uri(&document["followers"]),
            key_id: own_uri(&key["id"]).ok_or(INVALID)?,
            public_key,
            fetched_at: self.clock.now(),
        };

        let username = document["preferredUsername"].as_str().ok_or(INVALID)?;
        let known_account = match self.federation_store.find_account_id(uri).await? {
            Some(id) => self.store.find_account(id).await?,
            None => None,
        };
        let handle = match known_account {
            Some(account) if account.handle.username == username => account.handle,
            _ => self.confirm_handle(username, uri, &url).await?,
        };

        let display_name = document["name"].as_str().unwrap_or_default();
        let display_name = display_name.chars().filter(|c| !c.is_control());
        let account = Account {
            id: AccountId::new(self.clock.now(), &*self.random),
            handle,
            display_name: display_name.take(MAX_DISPLAY_NAME_CHARS).collect(),
            bio: crate::html::parse(document["summary"].as_str().unwrap_or_default(), |_| None),
            avatar: items(&document["icon"])
                .iter()
                .find_map(file_url)
                .map(carabiner_domain::Avatar::Remote),
            approves_followers: document["manuallyApprovesFollowers"] == true,
            shown_to_visitors: if document["hidesToPublicFromUnauthedWeb"] == true {
                VisitorAccess::Nothing
            } else if document["hidesCcPublicFromUnauthedWeb"] == false {
                VisitorAccess::PublicAndUnlisted
            } else {
                VisitorAccess::PublicOnly
            },
            suspended: false,
            origin_url: page_url(document, uri),
        };
        let id = self.federation_store.save_actor(&account, &actor).await?;
        Ok(KnownActor { id, actor })
    }

    /// アクターが名乗るユーザー名から、正式なハンドルを確かめる
    ///
    /// ハンドルのホストは、アクターの URI のホストと違うことがある。
    /// ハンドルのホストがこのアクターを指し返したときだけ、そのハンドルを認める。
    async fn confirm_handle(
        &self,
        username: &str,
        actor_uri: &str,
        actor_url: &Url,
    ) -> Result<Handle, PeerError> {
        let mut handle: Handle = format!("{username}@{}", authority(actor_url))
            .parse()
            .map_err(|_| PeerError::Unacceptable("the username of the actor is invalid"))?;
        for _ in 0..2 {
            let found = self.webfinger(&handle).await?;
            if found.actor_uri != actor_uri {
                break;
            }
            let is_confirmed = found.subject.host == handle.host
                && found
                    .subject
                    .username
                    .eq_ignore_ascii_case(&handle.username);
            handle = found.subject;
            if is_confirmed {
                return Ok(handle);
            }
        }
        Err(PeerError::Unacceptable(
            "the host of the handle does not point to the actor",
        ))
    }

    async fn webfinger(&self, handle: &Handle) -> Result<WebFinger, PeerError> {
        const INVALID: PeerError = PeerError::Unacceptable("the WebFinger response is invalid");

        let (scheme, _) = split_origin(&self.origin);
        let host = handle.host.as_ref().ok_or(INVALID)?.as_str();
        let url = format!(
            "{scheme}://{host}/.well-known/webfinger?resource=acct:{}@{host}",
            handle.username
        );
        let content = Content::Fetch {
            accept: "application/jrd+json, application/json",
        };
        let response = self.send(Signer::Instance, &url, content).await?;
        let document = response.into_json()?;
        let subject = document["subject"].as_str().ok_or(INVALID)?;
        let subject = subject.strip_prefix("acct:").ok_or(INVALID)?;
        let actor_uri = items(&document["links"])
            .iter()
            .find(|link| {
                link["rel"] == "self" && link["type"].as_str().is_some_and(is_activity_type)
            })
            .and_then(|link| link["href"].as_str())
            .ok_or(INVALID)?;
        Ok(WebFinger {
            subject: subject.parse().map_err(|_| INVALID)?,
            actor_uri: actor_uri.to_owned(),
        })
    }
}

impl port::Directory for Client {
    fn find<'a>(
        &'a self,
        query: &'a carabiner_domain::AccountQuery,
    ) -> BoxFuture<'a, Result<Option<Account>, Failure>> {
        Box::pin(async move {
            let found = async {
                let uri = match query {
                    carabiner_domain::AccountQuery::Handle(handle) => {
                        self.webfinger(handle).await?.actor_uri
                    }
                    carabiner_domain::AccountQuery::Url(url) => {
                        let page = url.as_str().strip_prefix(&self.origin);
                        let page = page.and_then(|path| path.strip_prefix('/'));
                        if let Some(page) = page.filter(|page| page.starts_with('@'))
                            && let Ok(handle) = page.parse::<Handle>()
                        {
                            let account = self.store.find_account_by_handle(&handle).await?;
                            return Ok(account.filter(|account| !account.suspended));
                        }
                        url.as_str().to_owned()
                    }
                };
                if let Some(account) = self.find_local_account(&uri).await? {
                    return Ok(Some(account));
                }
                let known = self.save_actor(&self.fetch(&uri).await?, None).await?;
                Ok(self.store.find_account(known.id).await?)
            };
            match found.await {
                Ok(account) => Ok(account),
                Err(PeerError::Gone | PeerError::Blocked) => Ok(None),
                Err(PeerError::Unacceptable(reason)) => {
                    tracing::debug!(?query, reason, "cannot use what the peer returned");
                    Ok(None)
                }
                Err(PeerError::Failed(failure)) => Err(failure),
            }
        })
    }
}

impl PeerResponse {
    fn into_json(self) -> Result<Value, PeerError> {
        match self.status {
            StatusCode::OK => serde_json::from_slice(&self.body)
                .map_err(|_| PeerError::Unacceptable("the response is not JSON")),
            StatusCode::NOT_FOUND | StatusCode::GONE => Err(PeerError::Gone),
            status if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => Err(
                PeerError::Failed(Failure::new(format!("the peer returned {status}"))),
            ),
            _ => Err(PeerError::Unacceptable("the peer refused the request")),
        }
    }
}

/// 公開されているアドレスだけを返す。接続は、ここで返したアドレスに対してだけ行われる。
struct PublicResolver;

impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let public: Vec<_> = found.filter(|address| is_public(address.ip())).collect();
            if public.is_empty() {
                return Err(format!("{} has no public address", name.as_str()).into());
            }
            Ok(Box::new(public.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn is_public(address: std::net::IpAddr) -> bool {
    match address {
        std::net::IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_documentation()
                || v4.is_multicast()
                || a == 0
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 192 && b == 88 && c == 99)
                || (a == 198 && (18..20).contains(&b))
                || a >= 240)
        }
        std::net::IpAddr::V6(v6) => {
            let segments = v6.segments();
            // IPv4 射影アドレスと NAT64 は、埋め込まれた IPv4 アドレスにつながる
            if matches!(
                segments,
                [0, 0, 0, 0, 0, 0xffff, _, _] | [0x64, 0xff9b, 0, 0, 0, 0, _, _]
            ) {
                let [.., a, b, c, d] = v6.octets();
                return is_public(std::net::Ipv4Addr::new(a, b, c, d).into());
            }
            // グローバルユニキャスト（2000::/3）のうち、Teredo などの特別な用途（2001::/23）、
            // 文書用（2001:db8::/32 と 3fff::/20）、6to4（2002::/16）を除く
            (0x2000..0x4000).contains(&segments[0])
                && !(segments[0] == 0x2001 && (segments[1] < 0x200 || segments[1] == 0xdb8))
                && segments[0] != 0x2002
                && !(segments[0] == 0x3fff && segments[1] < 0x1000)
        }
    }
}

/// ID として保存できる URI だけを受け付ける
pub(crate) fn parse_remote_uri(uri: &str) -> Option<Url> {
    let url = Url::parse(uri).ok()?;
    let is_web = matches!(url.scheme(), "https" | "http") && url.has_host();
    let is_storable = uri.len() <= MAX_URI_BYTES && !uri.contains(char::is_control);
    (is_web && is_storable).then_some(url)
}

pub(crate) fn is_same_origin(uri: &str, other: &str) -> bool {
    match (parse_remote_uri(uri), parse_remote_uri(other)) {
        (Some(uri), Some(other)) => uri.origin() == other.origin(),
        _ => false,
    }
}

/// 一つなら配列で包まない書き方と、配列で並べる書き方を同じに扱う
pub(crate) fn items(value: &Value) -> &[Value] {
    match value {
        Value::Null => &[],
        Value::Array(items) => items,
        item => std::slice::from_ref(item),
    }
}

/// 参照先を、URI だけでも埋め込んだ文書でも書けるので、どちらからも URI を取り出す
pub(crate) fn uri_of(value: &Value) -> Option<&str> {
    value.as_str().or_else(|| value["id"].as_str())
}

/// 人が見るページの URL。書かれていないか、別のサーバーを指していれば `uri` を使う。
pub(crate) fn page_url(document: &Value, uri: &str) -> Option<WebUrl> {
    let page = items(&document["url"])
        .iter()
        .find_map(|link| {
            let is_page = link["mediaType"]
                .as_str()
                .is_none_or(|media_type| media_type == "text/html");
            link.as_str()
                .or_else(|| link["href"].as_str().filter(|_| is_page))
        })
        .filter(|page| is_same_origin(page, uri));
    WebUrl::parse(page.unwrap_or(uri))
}

/// 添付ファイルやアイコンの URL
pub(crate) fn file_url(file: &Value) -> Option<WebUrl> {
    let url = items(&file["url"]).first()?;
    let url = url.as_str().or_else(|| url["href"].as_str())?;
    WebUrl::parse(url).filter(|url| url.as_str().len() <= MAX_URI_BYTES)
}

fn authority(url: &Url) -> &str {
    &url[url::Position::BeforeHost..url::Position::AfterPort]
}

fn is_activity_type(content_type: &str) -> bool {
    content_type.starts_with(ACTIVITY_JSON)
        || (content_type.starts_with("application/ld+json")
            && content_type.contains("https://www.w3.org/ns/activitystreams"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_public_addresses_are_allowed() {
        let addresses = [
            ("1.1.1.1", true),
            ("127.0.0.1", false),
            ("10.1.2.3", false),
            ("169.254.169.254", false),
            ("100.64.0.1", false),
            ("0.0.0.0", false),
            ("2606:4700:4700::1111", true),
            ("::1", false),
            ("fd00::1", false),
            ("fe80::1", false),
            // IPv4 射影アドレスと NAT64
            ("::ffff:1.1.1.1", true),
            ("::ffff:127.0.0.1", false),
            ("64:ff9b::1.1.1.1", true),
            ("64:ff9b::10.0.0.1", false),
            // 127.0.0.1 につながる 6to4
            ("2002:7f00:1::", false),
        ];
        for (address, expected) in addresses {
            assert_eq!(
                super::is_public(address.parse().unwrap()),
                expected,
                "{address}"
            );
        }
    }
}
