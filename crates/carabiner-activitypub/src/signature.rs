//! HTTP 署名（RFC 9421 と draft-cavage-http-signatures-12）

use aws_lc_rs::signature::RsaKeyPair;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, header};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;

/// 署名の時刻と今の時刻のずれを許す秒数
const MAX_CLOCK_SKEW: u64 = 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Rfc9421,
    Cavage,
}

pub(crate) struct SigningKey {
    pub(crate) id: String,
    pub(crate) key_pair: RsaKeyPair,
}

impl SigningKey {
    /// 相手が署名を確かめるための、アクターの `publicKey`
    pub(crate) fn public_document(&self, owner: &str) -> serde_json::Value {
        let public_key = aws_lc_rs::signature::KeyPair::public_key(&self.key_pair);
        let der: aws_lc_rs::encoding::PublicKeyX509Der<'_> =
            aws_lc_rs::encoding::AsDer::as_der(public_key)
                .expect("a parsed public key can be encoded");
        let mut pem = "-----BEGIN PUBLIC KEY-----\n".to_owned();
        for (i, c) in BASE64_STANDARD.encode(der.as_ref()).chars().enumerate() {
            if i > 0 && i % 64 == 0 {
                pem.push('\n');
            }
            pem.push(c);
        }
        pem.push_str("\n-----END PUBLIC KEY-----\n");
        serde_json::json!({ "id": self.id, "owner": owner, "publicKeyPem": pem })
    }

    /// 要求に付ける、署名とそれに必要なヘッダーを作る
    pub(crate) fn sign(
        &self,
        format: Format,
        method: &Method,
        url: &url::Url,
        body: Option<&str>,
        now: std::time::SystemTime,
    ) -> HeaderMap {
        let digest = body.map(|body| sha256_base64(body.as_bytes()));
        let sign = |message: &str| {
            let mut signature = vec![0; self.key_pair.public_modulus_len()];
            self.key_pair
                .sign(
                    &aws_lc_rs::signature::RSA_PKCS1_SHA256,
                    &aws_lc_rs::rand::SystemRandom::new(),
                    message.as_bytes(),
                    &mut signature,
                )
                .expect("a 2048-bit RSA key can sign any message");
            BASE64_STANDARD.encode(signature)
        };

        let mut headers = Vec::new();
        match format {
            Format::Rfc9421 => {
                let mut base = format!("\"@method\": {method}\n\"@target-uri\": {url}\n");
                let mut components = r#""@method" "@target-uri""#.to_owned();
                if let Some(digest) = digest {
                    let digest = format!("sha-256=:{digest}:");
                    base.push_str(&format!("\"content-digest\": {digest}\n"));
                    components.push_str(r#" "content-digest""#);
                    headers.push((HeaderName::from_static("content-digest"), digest));
                }
                let created = unix_seconds(now);
                let params = format!(r#"({components});created={created};keyid="{}""#, self.id);
                let signature = sign(&format!("{base}\"@signature-params\": {params}"));
                headers.push((
                    HeaderName::from_static("signature-input"),
                    format!("sig1={params}"),
                ));
                headers.push((
                    HeaderName::from_static("signature"),
                    format!("sig1=:{signature}:"),
                ));
            }
            Format::Cavage => {
                let date = httpdate::fmt_http_date(now);
                let mut message = format!(
                    "(request-target): {} {}\nhost: {}\ndate: {date}",
                    method.as_str().to_ascii_lowercase(),
                    &url[url::Position::BeforePath..url::Position::AfterQuery],
                    &url[url::Position::BeforeHost..url::Position::AfterPort],
                );
                let mut covered = "(request-target) host date".to_owned();
                headers.push((header::DATE, date));
                if let Some(digest) = digest {
                    let digest = format!("SHA-256={digest}");
                    message.push_str(&format!("\ndigest: {digest}"));
                    covered.push_str(" digest");
                    headers.push((HeaderName::from_static("digest"), digest));
                }
                headers.push((
                    HeaderName::from_static("signature"),
                    format!(
                        r#"keyId="{}",algorithm="rsa-sha256",headers="{covered}",signature="{}""#,
                        self.id,
                        sign(&message)
                    ),
                ));
            }
        }
        headers
            .into_iter()
            .map(|(name, value)| {
                let value = HeaderValue::try_from(value);
                (name, value.expect("a URL and base64 are visible ASCII"))
            })
            .collect()
    }
}

/// 受け取った要求のうち、署名が覆う部分
pub(crate) struct Request<'a> {
    /// このサーバーを公開しているオリジン。`Host` ヘッダーは送り手が選べるので使わない。
    pub(crate) origin: &'a str,
    pub(crate) method: &'a Method,
    pub(crate) path_and_query: &'a str,
    pub(crate) headers: &'a HeaderMap,
    pub(crate) body: &'a [u8],
}

/// 鍵でまだ確かめていない署名
///
/// 署名が要求の必要な部分を覆っていることと、本文のダイジェストと時刻が正しいことは、確かめてある。
pub(crate) struct UnverifiedSignature {
    pub(crate) key_id: String,
    message: String,
    signature: Vec<u8>,
}

impl UnverifiedSignature {
    /// 断るときは、その理由を返す
    pub(crate) fn read(
        request: &Request<'_>,
        now: std::time::SystemTime,
    ) -> Result<Self, &'static str> {
        if request.headers.contains_key("signature-input") {
            Self::read_rfc9421(request, unix_seconds(now))
        } else {
            Self::read_cavage(request, unix_seconds(now))
        }
    }

    pub(crate) fn is_signed_by(&self, public_key: &[u8]) -> bool {
        aws_lc_rs::signature::UnparsedPublicKey::new(
            &aws_lc_rs::signature::RSA_PKCS1_2048_8192_SHA256,
            public_key,
        )
        .verify(self.message.as_bytes(), &self.signature)
        .is_ok()
    }

    fn read_rfc9421(request: &Request<'_>, now: i64) -> Result<Self, &'static str> {
        let dictionary = |name| {
            let value = header_value(request.headers, name)?;
            sfv::Parser::new(&value).parse::<sfv::Dictionary>().ok()
        };
        let inputs = dictionary("signature-input").ok_or("Signature-Input is malformed")?;
        let Some((label, sfv::ListEntry::InnerList(input))) = inputs.first() else {
            return Err("Signature-Input has no signature");
        };
        let signatures = dictionary("signature").ok_or("Signature is malformed")?;
        let signature = match signatures.get(label) {
            Some(sfv::ListEntry::Item(sfv::Item {
                bare_item: sfv::BareItem::ByteSequence(signature),
                ..
            })) => signature.clone(),
            _ => return Err("Signature does not have the signature of Signature-Input"),
        };

        let Some(sfv::BareItem::String(key_id)) = input.params.get("keyid") else {
            return Err("the signature has no keyid");
        };
        if let Some(algorithm) = input.params.get("alg")
            && !matches!(algorithm, sfv::BareItem::String(name) if name.as_str() == "rsa-v1_5-sha256")
        {
            return Err("the signature algorithm is not rsa-v1_5-sha256");
        }
        let Some(sfv::BareItem::Integer(created)) = input.params.get("created") else {
            return Err("the signature has no created");
        };
        check_time(i64::from(*created), now)?;
        if let Some(sfv::BareItem::Integer(expires)) = input.params.get("expires")
            && i64::from(*expires) < now
        {
            return Err("the signature has expired");
        }

        let (scheme, authority) = split_origin(request.origin);
        let (path, query) = match request.path_and_query.split_once('?') {
            Some((path, query)) => (path, query),
            None => (request.path_and_query, ""),
        };
        let mut covered = Vec::new();
        let mut message = String::new();
        for component in &input.items {
            let sfv::BareItem::String(name) = &component.bare_item else {
                return Err("a covered component is not a string");
            };
            if !component.params.is_empty() {
                return Err("a covered component has an unsupported parameter");
            }
            let name = name.as_str();
            let value = match name {
                "@method" => request.method.to_string(),
                "@target-uri" => format!("{}{}", request.origin, request.path_and_query),
                "@scheme" => scheme.to_owned(),
                "@authority" => authority.to_owned(),
                "@path" => path.to_owned(),
                "@query" => format!("?{query}"),
                _ => header_value(request.headers, name)
                    .ok_or("a covered component is missing or unsupported")?,
            };
            message.push_str(&format!("\"{name}\": {value}\n"));
            covered.push(name);
        }
        if !covered.contains(&"@method") || !covered.contains(&"@target-uri") {
            return Err("the signature does not cover @method and @target-uri");
        }
        if covered.contains(&"content-digest") {
            let digests = dictionary("content-digest").ok_or("Content-Digest is malformed")?;
            let Some(sfv::ListEntry::Item(sfv::Item {
                bare_item: sfv::BareItem::ByteSequence(digest),
                ..
            })) = digests.get("sha-256")
            else {
                return Err("Content-Digest has no sha-256");
            };
            if BASE64_STANDARD.encode(digest) != sha256_base64(request.body) {
                return Err("Content-Digest does not match the body");
            }
        } else if request.method == Method::POST {
            return Err("the signature does not cover content-digest");
        }

        let params = vec![sfv::ListEntry::InnerList(input.clone())];
        let params = sfv::FieldType::serialize(&params).expect("the list has one member");
        message.push_str(&format!("\"@signature-params\": {params}"));
        Ok(Self {
            key_id: key_id.as_str().to_owned(),
            message,
            signature,
        })
    }

    fn read_cavage(request: &Request<'_>, now: i64) -> Result<Self, &'static str> {
        const MALFORMED: &str = "Signature is malformed";

        let header =
            header_value(request.headers, "signature").ok_or("the request is not signed")?;
        let mut params = std::collections::HashMap::new();
        let mut rest = header.trim();
        while !rest.is_empty() {
            let (name, after) = rest.split_once('=').ok_or(MALFORMED)?;
            let (value, after) = match after.strip_prefix('"') {
                Some(quoted) => quoted.split_once('"').ok_or(MALFORMED)?,
                None => after.split_at(after.find(',').unwrap_or(after.len())),
            };
            params.insert(name.trim(), value);
            rest = after.trim_start_matches([',', ' ']);
        }
        let key_id = *params.get("keyId").ok_or("the signature has no keyId")?;
        let signature = params.get("signature").ok_or(MALFORMED)?;
        let signature = BASE64_STANDARD.decode(signature).map_err(|_| MALFORMED)?;
        // `(created)` と `(expires)` は、hs2019 の署名だけが使える
        let is_hs2019 = match params.get("algorithm") {
            None | Some(&"hs2019") => true,
            Some(&"rsa-sha256") => false,
            Some(_) => return Err("the signature algorithm is not rsa-sha256"),
        };
        let time_param = |name| -> Option<i64> {
            let value = params.get(name).filter(|_| is_hs2019)?;
            value.parse().ok()
        };

        let covered = params.get("headers").copied().unwrap_or_default();
        let covered = covered.to_ascii_lowercase();
        let covered: Vec<&str> = covered.split_whitespace().collect();
        let mut lines = Vec::new();
        let mut is_time_covered = false;
        for name in &covered {
            let value = match *name {
                "(request-target)" => format!(
                    "{} {}",
                    request.method.as_str().to_ascii_lowercase(),
                    request.path_and_query
                ),
                "host" => split_origin(request.origin).1.to_owned(),
                "(created)" => {
                    let created = time_param("created").ok_or("(created) has no value")?;
                    check_time(created, now)?;
                    is_time_covered = true;
                    created.to_string()
                }
                "(expires)" => {
                    let expires = time_param("expires").ok_or("(expires) has no value")?;
                    if expires < now {
                        return Err("the signature has expired");
                    }
                    expires.to_string()
                }
                _ => header_value(request.headers, name).ok_or("a covered header is missing")?,
            };
            if *name == "date" {
                let date = httpdate::parse_http_date(&value).map_err(|_| "Date is malformed")?;
                check_time(unix_seconds(date), now)?;
                is_time_covered = true;
            }
            lines.push(format!("{name}: {value}"));
        }
        if !covered.contains(&"(request-target)") || !covered.contains(&"host") {
            return Err("the signature does not cover (request-target) and host");
        }
        if !is_time_covered {
            return Err("the signature does not cover date or (created)");
        }
        if covered.contains(&"digest") {
            let digests = header_value(request.headers, "digest").unwrap_or_default();
            let digest = digests.split(',').find_map(|digest| {
                let (algorithm, value) = digest.trim().split_once('=')?;
                algorithm.eq_ignore_ascii_case("sha-256").then_some(value)
            });
            if digest != Some(&sha256_base64(request.body)) {
                return Err("Digest does not match the body");
            }
        } else if request.method == Method::POST {
            return Err("the signature does not cover digest");
        }

        Ok(Self {
            key_id: key_id.to_owned(),
            message: lines.join("\n"),
            signature,
        })
    }
}

fn check_time(signed_at: i64, now: i64) -> Result<(), &'static str> {
    if signed_at.abs_diff(now) > MAX_CLOCK_SKEW {
        return Err("the time of the signature is too far from now");
    }
    Ok(())
}

fn unix_seconds(time: std::time::SystemTime) -> i64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

pub(crate) fn sha256_base64(body: &[u8]) -> String {
    BASE64_STANDARD.encode(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, body))
}

/// 同じ名前のヘッダーが複数あれば、署名の仕様のとおり `, ` でつなぐ
fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let mut values = Vec::new();
    for value in headers.get_all(name) {
        values.push(value.to_str().ok()?.trim());
    }
    (!values.is_empty()).then(|| values.join(", "))
}

pub(crate) fn split_origin(origin: &str) -> (&str, &str) {
    origin
        .split_once("://")
        .expect("the origin was built from a URL")
}
