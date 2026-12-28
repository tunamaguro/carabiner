use std::borrow::Cow;

use crate::Error;

/// パラメーターの付かない値
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BareItem {
    Integer(Integer),
    Decimal(Decimal),
    String(SfString),
    Token(Token),
    ByteSequence(Vec<u8>),
    Boolean(bool),
    /// 1970-01-01T00:00:00Zからの秒数。うるう秒は数えない
    Date(Integer),
    /// ASCII以外の文字も含められる、利用者に見せるための文字列
    ///
    /// 相手から受け取った値は、制御文字を含めてどんな文字も含みうる。
    DisplayString(String),
}

impl From<Integer> for BareItem {
    fn from(value: Integer) -> Self {
        Self::Integer(value)
    }
}

impl From<Decimal> for BareItem {
    fn from(value: Decimal) -> Self {
        Self::Decimal(value)
    }
}

impl From<SfString> for BareItem {
    fn from(value: SfString) -> Self {
        Self::String(value)
    }
}

impl From<Token> for BareItem {
    fn from(value: Token) -> Self {
        Self::Token(value)
    }
}

impl From<Vec<u8>> for BareItem {
    fn from(value: Vec<u8>) -> Self {
        Self::ByteSequence(value)
    }
}

impl From<bool> for BareItem {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}

/// 15桁の整数の最大値
const MAX_15_DIGITS: i64 = 999_999_999_999_999;

/// 15桁以内の整数
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Integer(i64);

impl TryFrom<i64> for Integer {
    type Error = Error;

    fn try_from(value: i64) -> Result<Self, Error> {
        if !(-MAX_15_DIGITS..=MAX_15_DIGITS).contains(&value) {
            return Err(Error::invalid_value("the integer has more than 15 digits"));
        }
        Ok(Self(value))
    }
}

impl From<Integer> for i64 {
    fn from(value: Integer) -> Self {
        value.0
    }
}

/// 整数部が12桁以内、小数部が3桁以内の小数
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decimal {
    thousandths: i64,
}

impl Decimal {
    /// `thousandths`を1000で割った値を作る
    pub(crate) fn from_thousandths(thousandths: i64) -> Result<Self, Error> {
        if !(-MAX_15_DIGITS..=MAX_15_DIGITS).contains(&thousandths) {
            return Err(Error::invalid_value(
                "the integer part of the decimal has more than 12 digits",
            ));
        }
        Ok(Self { thousandths })
    }

    pub(crate) fn thousandths(self) -> i64 {
        self.thousandths
    }
}

impl TryFrom<f64> for Decimal {
    type Error = Error;

    /// 小数第3位までに丸める。ちょうど中間の値は、末尾が偶数になる側に丸める
    fn try_from(value: f64) -> Result<Self, Error> {
        if !value.is_finite() || value.abs() >= 1e12 {
            return Err(Error::invalid_value(
                "the decimal is not a number whose integer part has at most 12 digits",
            ));
        }
        // 1000倍して丸めると、2進数の誤差で0.5015のような中間の値を取り違える。
        // `f64`の10進表記は末尾に余分な0がないので、4桁目以降は文字列のまま5と比べられる。
        let text = value.abs().to_string();
        let (integer, fraction) = text.split_once('.').unwrap_or((&text, ""));
        let (fraction, rest) = fraction.split_at(fraction.len().min(3));
        let thousandths: i64 = format!("{integer}{fraction:0<3}")
            .parse()
            .expect("at most 15 digits fit in i64");
        let rounds_up = rest > "5" || (rest == "5" && thousandths % 2 == 1);
        let thousandths = thousandths + i64::from(rounds_up);
        Self::from_thousandths(if value < 0.0 {
            -thousandths
        } else {
            thousandths
        })
    }
}

impl From<Decimal> for f64 {
    fn from(value: Decimal) -> Self {
        value.thousandths as f64 / 1000.0
    }
}

macro_rules! text_type {
    ($(#[$attribute:meta])* $name:ident, $is_valid:ident, $error:literal) => {
        $(#[$attribute])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub struct $name(Cow<'static, str>);

        impl $name {
            /// ソースコードに書いた文字列から作る
            ///
            /// # Panics
            ///
            /// 使えない文字を含むとき。`const`の中で呼ぶと、コンパイルエラーになる。
            pub const fn from_static(text: &'static str) -> Self {
                assert!($is_valid(text.as_bytes()), $error);
                Self(Cow::Borrowed(text))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = Error;

            fn try_from(text: String) -> Result<Self, Error> {
                if !$is_valid(text.as_bytes()) {
                    return Err(Error::invalid_value($error));
                }
                Ok(Self(Cow::Owned(text)))
            }
        }

        impl TryFrom<&str> for $name {
            type Error = Error;

            fn try_from(text: &str) -> Result<Self, Error> {
                Self::try_from(text.to_owned())
            }
        }
    };
}

text_type!(
    /// [`Dictionary`](crate::Dictionary)か[`Parameters`](crate::Parameters)のキー
    ///
    /// 英小文字か`*`で始まり、英小文字、数字、`_`、`-`、`.`、`*`が続く。
    Key,
    is_key,
    "the key does not start with a lowercase letter or `*`, or has an invalid character"
);

text_type!(
    /// ASCIIの印字可能な文字（空白を含む）だけの文字列
    SfString,
    is_string,
    "the string has a character that is not printable ASCII"
);

text_type!(
    /// 引用符で囲まずに書く短い語
    ///
    /// 英字か`*`で始まり、英数字と一部の記号が続く。
    Token,
    is_token,
    "the token does not start with a letter or `*`, or has an invalid character"
);

const fn is_key(text: &[u8]) -> bool {
    let [b'a'..=b'z' | b'*', rest @ ..] = text else {
        return false;
    };
    let mut rest = rest;
    while let [c, tail @ ..] = rest {
        if !is_key_char(*c) {
            return false;
        }
        rest = tail;
    }
    true
}

const fn is_string(text: &[u8]) -> bool {
    let mut rest = text;
    while let [c, tail @ ..] = rest {
        if !matches!(c, b' '..=b'~') {
            return false;
        }
        rest = tail;
    }
    true
}

const fn is_token(text: &[u8]) -> bool {
    let [b'A'..=b'Z' | b'a'..=b'z' | b'*', rest @ ..] = text else {
        return false;
    };
    let mut rest = rest;
    while let [c, tail @ ..] = rest {
        if !is_token_char(*c) {
            return false;
        }
        rest = tail;
    }
    true
}

pub(crate) const fn is_key_char(c: u8) -> bool {
    matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'*')
}

/// RFC 9110の`tchar`と、`:`と`/`
pub(crate) const fn is_token_char(c: u8) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
                | b':'
                | b'/'
        )
}
