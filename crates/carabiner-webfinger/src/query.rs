use std::{fmt, str::FromStr};

use crate::{Error, Link, percent};

/// 問い合わせのURLの、`?`より後の部分
///
/// `+`は空白ではなく`+`と読む。WebFingerのクエリは、`+`を空白とするフォームの形式ではなく、RFC 3986のパーセントエンコーディングで書くためである。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// 調べる対象のURI
    pub resource: String,
    /// 応答に含めてほしいリンクの[`rel`](Link::rel)。空なら、すべてのリンクを求める
    pub rel: Vec<String>,
}

impl Query {
    /// 応答に`link`を含めるか
    pub fn selects(&self, link: &Link) -> bool {
        self.rel.is_empty() || self.rel.contains(&link.rel)
    }
}

impl FromStr for Query {
    type Err = Error;

    /// 知らないパラメーターは無視する
    ///
    /// # Errors
    ///
    /// - `resource`がちょうど1つでないとき、または`https:`のようなスキームで始まらないとき。
    /// - パーセントエンコーディングが正しくないとき。
    fn from_str(query: &str) -> Result<Self, Error> {
        let mut resource = None;
        let mut rel = Vec::new();
        for parameter in query.split('&') {
            let (name, value) = parameter.split_once('=').unwrap_or((parameter, ""));
            match name {
                "resource" => {
                    if resource.replace(percent::decode(value)?).is_some() {
                        return Err(Error("there is more than one `resource` parameter"));
                    }
                }
                "rel" => rel.push(percent::decode(value)?),
                _ => {}
            }
        }
        let resource = resource.ok_or(Error("there is no `resource` parameter"))?;
        if !has_scheme(&resource) {
            return Err(Error("the `resource` parameter is not a URI"));
        }
        Ok(Self { resource, rel })
    }
}

impl fmt::Display for Query {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("resource=")?;
        percent::encode(f, &self.resource, percent::is_unreserved)?;
        for rel in &self.rel {
            f.write_str("&rel=")?;
            percent::encode(f, rel, percent::is_unreserved)?;
        }
        Ok(())
    }
}

fn has_scheme(uri: &str) -> bool {
    uri.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    })
}
