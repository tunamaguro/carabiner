use std::{fmt, net::Ipv6Addr, str::FromStr};

use crate::{
    Error,
    percent::{self, is_sub_delim, is_unreserved},
};

/// アカウントを指すURI（[RFC 7565](https://www.rfc-editor.org/rfc/rfc7565)）。`acct:user@host`と書く
///
/// 仕様のとおり、ユーザー名の大文字と小文字は区別し、ホストの大文字と小文字は区別しない。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AcctUri {
    user: String,
    host: String,
}

impl AcctUri {
    /// `user`はパーセントエンコーディングをしていない値、`host`は[`host`](Self::host)と同じ形の値
    ///
    /// # Errors
    ///
    /// - `user`が空のとき、空白か制御文字を含むとき、エンコードの必要な文字で始まるとき。
    /// - `host`がホストの形でないとき。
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

    /// パーセントエンコーディングを解いたユーザー名。`@`や`/`も含みうる
    pub fn user(&self) -> &str {
        &self.user
    }

    /// 小文字にそろえたホスト。国際化ドメイン名はPunycodeで表す
    ///
    /// 仕様の文法にはないが、開発用のサーバーも指せるように、ポート番号が付くことを許す。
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
    let (name, port) = match host.rsplit_once(':') {
        // `[::1]`の中の`:`は、ポート番号との区切りではない
        Some((name, port)) if !host.ends_with(']') => (name, Some(port)),
        _ => (host, None),
    };
    let is_name = match name.strip_prefix('[').and_then(|n| n.strip_suffix(']')) {
        Some(address) => address.parse::<Ipv6Addr>().is_ok(),
        None => !name.is_empty() && name.bytes().all(is_literal),
    };
    let is_port = port
        .is_none_or(|port| port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok());
    is_name && is_port
}
