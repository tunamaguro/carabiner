use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_lc_rs::encoding::{AsDer, PublicKeyX509Der};
use aws_lc_rs::signature::{KeyPair, RSA_PKCS1_SHA256, RsaKeyPair};
use axum::http::{HeaderMap, Method, Request, Uri};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde_json::{Value, json};

pub const ACTIVITY_JSON: &str = "application/activity+json";

/// 手元で動く、他のサーバーの代わり
#[derive(Clone)]
pub struct Peer {
    pub origin: String,
    key: Arc<Mutex<Arc<RsaKeyPair>>>,
    documents: Arc<Mutex<HashMap<String, Document>>>,
    inbox_answers: Arc<Mutex<VecDeque<u16>>>,
    received: Arc<Mutex<Vec<Received>>>,
}

#[derive(Clone)]
struct Document {
    content_type: &'static str,
    body: Value,
}

#[derive(Debug, Clone)]
pub struct Received {
    pub method: Method,
    pub path: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Received {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("the body is not JSON")
    }

    pub fn has_rfc9421_signature(&self) -> bool {
        self.headers.contains_key("signature-input")
    }
}

impl Peer {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = Self {
            origin: format!("http://{}", listener.local_addr().unwrap()),
            key: Arc::new(Mutex::new(Arc::new(generate_key()))),
            documents: Arc::default(),
            inbox_answers: Arc::default(),
            received: Arc::default(),
        };
        let state = peer.clone();
        let app = axum::Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: axum::body::Bytes| async move {
                state.answer(method, uri, headers, body.to_vec())
            },
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        peer
    }

    fn answer(
        &self,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Vec<u8>,
    ) -> axum::response::Response {
        let path = uri.path_and_query().unwrap().to_string();
        let is_post = method == Method::POST;
        self.received.lock().unwrap().push(Received {
            method,
            path: path.clone(),
            headers,
            body,
        });
        if is_post {
            let status = self.inbox_answers.lock().unwrap().pop_front();
            return axum::http::Response::builder()
                .status(status.unwrap_or(202))
                .body(axum::body::Body::empty())
                .unwrap();
        }
        let response = axum::http::Response::builder();
        match self.documents.lock().unwrap().get(&path) {
            Some(Document { content_type, body }) => response
                .header("content-type", *content_type)
                .body(body.to_string().into()),
            None => response.status(404).body(axum::body::Body::empty()),
        }
        .unwrap()
    }

    pub fn host(&self) -> &str {
        self.origin.strip_prefix("http://").unwrap()
    }

    pub fn uri(&self, name: &str) -> String {
        format!("{}/users/{name}", self.origin)
    }

    pub fn serve(&self, path: &str, content_type: &'static str, body: Value) {
        let document = Document { content_type, body };
        self.documents
            .lock()
            .unwrap()
            .insert(path.to_owned(), document);
    }

    pub fn actor_document(&self, name: &str) -> Value {
        let uri = self.uri(name);
        let key = Arc::clone(&self.key.lock().unwrap());
        let der: PublicKeyX509Der<'_> = key.public_key().as_der().unwrap();
        let pem = BASE64_STANDARD.encode(der.as_ref());
        json!({
            "id": uri,
            "type": "Person",
            "preferredUsername": name,
            "inbox": format!("{uri}/inbox"),
            "followers": format!("{uri}/followers"),
            "publicKey": {
                "id": format!("{uri}#main-key"),
                "owner": uri,
                "publicKeyPem": format!("-----BEGIN PUBLIC KEY-----\n{pem}\n-----END PUBLIC KEY-----\n"),
            },
        })
    }

    pub fn serve_webfinger(&self, asked: &str, subject: &str, actor_uri: &str) {
        self.serve(
            &format!("/.well-known/webfinger?resource=acct:{asked}"),
            "application/jrd+json",
            json!({
                "subject": format!("acct:{subject}"),
                "links": [{ "rel": "self", "type": ACTIVITY_JSON, "href": actor_uri }],
            }),
        );
    }

    pub fn add_actor(&self, name: &str) {
        self.serve(
            &format!("/users/{name}"),
            ACTIVITY_JSON,
            self.actor_document(name),
        );
        let handle = format!("{name}@{}", self.host());
        self.serve_webfinger(&handle, &handle, &self.uri(name));
    }

    pub fn rotate_key(&self) {
        *self.key.lock().unwrap() = Arc::new(generate_key());
    }

    pub fn answer_inbox_with(&self, statuses: impl IntoIterator<Item = u16>) {
        self.inbox_answers.lock().unwrap().extend(statuses);
    }

    pub fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }

    pub fn deliveries(&self) -> Vec<Received> {
        let mut received = self.received();
        received.retain(|request| request.method == Method::POST);
        received
    }

    pub async fn wait_for_deliveries(&self, count: usize) -> Vec<Received> {
        tokio::time::timeout(Duration::from_secs(20), async {
            while self.deliveries().len() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the peer did not receive the expected number of deliveries");
        self.deliveries()
    }

    /// 仕様から直接組み立てた RFC 9421 の署名を付ける
    pub fn sign(&self, plan: SignaturePlan) -> Request<axum::body::Body> {
        let SignaturePlan {
            method,
            path,
            body,
            key_id,
            covered,
            created,
            target_origin,
        } = plan;
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, body.as_bytes());
        let digest = format!("sha-256=:{}:", BASE64_STANDARD.encode(digest));
        let mut base = String::new();
        for component in &covered {
            let value = match *component {
                "@method" => method.to_string(),
                "@target-uri" => format!("{target_origin}{path}"),
                "content-digest" => digest.clone(),
                other => panic!("the test cannot cover {other}"),
            };
            base.push_str(&format!("\"{component}\": {value}\n"));
        }
        let components: Vec<String> = covered.iter().map(|name| format!("\"{name}\"")).collect();
        let created = created.map_or(String::new(), |at| format!(";created={at}"));
        let params = format!("({}){created};keyid=\"{key_id}\"", components.join(" "));
        base.push_str(&format!("\"@signature-params\": {params}"));
        let signature = self.sign_message(&base);
        Request::builder()
            .method(method)
            .uri(path)
            .header("content-digest", digest)
            .header("signature-input", format!("sig1={params}"))
            .header("signature", format!("sig1=:{signature}:"))
            .body(body.into())
            .unwrap()
    }

    /// 仕様から直接組み立てた draft-cavage の署名を付ける
    pub fn sign_with_cavage(
        &self,
        name: &str,
        activity: &Value,
        covered: &str,
        date: &str,
    ) -> Request<axum::body::Body> {
        let body = activity.to_string();
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, body.as_bytes());
        let digest = format!("SHA-256={}", BASE64_STANDARD.encode(digest));
        let lines: Vec<String> = covered
            .split(' ')
            .map(|name| match name {
                "(request-target)" => "(request-target): post /inbox".to_owned(),
                "host" => format!("host: {}", crate::ORIGIN.strip_prefix("http://").unwrap()),
                "date" => format!("date: {date}"),
                "digest" => format!("digest: {digest}"),
                other => panic!("the test cannot cover {other}"),
            })
            .collect();
        let signature = self.sign_message(&lines.join("\n"));
        let key_id = format!("{}#main-key", self.uri(name));
        Request::post("/inbox")
            .header("date", date)
            .header("digest", digest)
            .header(
                "signature",
                format!(
                    r#"keyId="{key_id}",algorithm="rsa-sha256",headers="{covered}",signature="{signature}""#
                ),
            )
            .body(body.into())
            .unwrap()
    }

    fn sign_message(&self, message: &str) -> String {
        let key = Arc::clone(&self.key.lock().unwrap());
        let mut signature = vec![0; key.public_modulus_len()];
        let rng = aws_lc_rs::rand::SystemRandom::new();
        key.sign(&RSA_PKCS1_SHA256, &rng, message.as_bytes(), &mut signature)
            .unwrap();
        BASE64_STANDARD.encode(signature)
    }
}

/// 署名の作り方。テストは、断られるはずの部分だけを変える。
pub struct SignaturePlan {
    pub method: Method,
    pub path: String,
    pub body: String,
    pub key_id: String,
    pub covered: Vec<&'static str>,
    pub created: Option<u64>,
    pub target_origin: &'static str,
}

impl SignaturePlan {
    pub fn post(key_owner: &str, activity: &Value) -> Self {
        Self {
            method: Method::POST,
            path: "/inbox".to_owned(),
            body: activity.to_string(),
            key_id: format!("{key_owner}#main-key"),
            covered: vec!["@method", "@target-uri", "content-digest"],
            created: Some(crate::NOW),
            target_origin: crate::ORIGIN,
        }
    }

    pub fn get(key_owner: &str, path: &str) -> Self {
        Self {
            method: Method::GET,
            path: path.to_owned(),
            body: String::new(),
            covered: vec!["@method", "@target-uri"],
            ..Self::post(key_owner, &Value::Null)
        }
    }
}

fn generate_key() -> RsaKeyPair {
    RsaKeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048).unwrap()
}
