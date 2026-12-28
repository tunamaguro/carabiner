use std::{fmt, str::FromStr};

use crate::{
    Error,
    percent::{self, is_sub_delim, is_unreserved},
};

/// `acct:user@host`の形で、アカウントを指すURI
///
/// `==`は、ユーザー名の大文字と小文字を区別し、ホストの大文字と小文字を区別しない。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AcctUri {
    user: String,
    host: String,
}

impl AcctUri {
    /// パーセントエンコーディングしていないユーザー名と、[`host`](Self::host)と同じ形のホストから作る
    ///
    /// # Errors
    ///
    /// - `user`が空のとき。
    /// - `user`が、空白か制御文字を含むとき。
    /// - `user`が、`日本`のようにパーセントエンコーディングの要る文字で始まるとき。
    /// - `host`が、[`host`](Self::host)で説明する形でないとき。
    pub fn new(user: &str, host: &str) -> Result<Self, Error> {
        if !user.bytes().next().is_some_and(is_literal) {
            return Err(Error(
                "the user is empty or starts with a character that must be percent-encoded",
            ));
        }
        if user.contains(|c: char| c.is_whitespace() || c.is_control()) {
            return Err(Error("the user contains a space or a control character"));
        }
        if !is_host(host) {
            return Err(Error("the host is invalid"));
        }
        Ok(Self {
            user: user.to_owned(),
            host: host.to_ascii_lowercase(),
        })
    }

    /// パーセントエンコーディングしていないユーザー名。`@`や`/`を含むこともある
    pub fn user(&self) -> &str {
        &self.user
    }

    /// 小文字にそろえたホスト。国際化ドメイン名は、Punycodeにしたものだけを受け付ける
    ///
    /// RFC 7565の文法にはないが、`localhost:3000`のような開発用のサーバーも指せるように、ポート番号を受け付ける。
    /// carabinerはIPv6アドレスのホストを扱わないので、`[::1]`のようなホストは受け付けない。
    pub fn host(&self) -> &str {
        &self.host
    }
}

impl FromStr for AcctUri {
    type Err = Error;

    fn from_str(uri: &str) -> Result<Self, Error> {
        let account = match uri.split_once(':') {
            Some((scheme, account)) if scheme.eq_ignore_ascii_case("acct") => account,
            _ => return Err(Error("the scheme is not `acct`")),
        };
        let (user, host) = account
            .split_once('@')
            .ok_or(Error("the acct URI has no host"))?;
        if !user.bytes().all(|b| is_literal(b) || b == b'%') {
            return Err(Error(
                "the user contains a character that must be percent-encoded",
            ));
        }
        Self::new(&percent::decode(user)?, host)
    }
}

impl fmt::Display for AcctUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("acct:")?;
        percent::encode(f, &self.user, is_literal)?;
        write!(f, "@{}", self.host)
    }
}

fn is_literal(byte: u8) -> bool {
    is_unreserved(byte) || is_sub_delim(byte)
}

fn is_host(host: &str) -> bool {
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    let is_name = !name.is_empty() && name.bytes().all(is_literal);
    let is_port = port
        .is_none_or(|port| port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok());
    is_name && is_port
}
