use std::borrow::Cow;

use crate::Error;

/// パラメーターの付かない値
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BareItem<'a> {
    Integer(Integer),
    Decimal(Decimal),
    String(SfString<'a>),
    Token(Token<'a>),
    ByteSequence(Vec<u8>),
    Boolean(bool),
    /// 1970-01-01T00:00:00Zからの秒数。うるう秒は数えない
    Date(Integer),
    /// ASCII以外の文字も含められる、利用者に見せるための文字列
    ///
    /// 相手から受け取った値には、制御文字も入りうる。表示する前に、エスケープするか取り除く。
    DisplayString(Cow<'a, str>),
}

impl From<Integer> for BareItem<'_> {
    fn from(value: Integer) -> Self {
        Self::Integer(value)
    }
}

impl From<Decimal> for BareItem<'_> {
    fn from(value: Decimal) -> Self {
        Self::Decimal(value)
    }
}

impl<'a> From<SfString<'a>> for BareItem<'a> {
    fn from(value: SfString<'a>) -> Self {
        Self::String(value)
    }
}

impl<'a> From<Token<'a>> for BareItem<'a> {
    fn from(value: Token<'a>) -> Self {
        Self::Token(value)
    }
}

impl From<Vec<u8>> for BareItem<'_> {
    fn from(value: Vec<u8>) -> Self {
        Self::ByteSequence(value)
    }
}

impl From<bool> for BareItem<'_> {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}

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
    ///
    /// # Errors
    ///
    /// `thousandths`が15桁を超えるとき
    pub fn from_thousandths(thousandths: i64) -> Result<Self, Error> {
        if !(-MAX_15_DIGITS..=MAX_15_DIGITS).contains(&thousandths) {
            return Err(Error::invalid_value(
                "the integer part of the decimal has more than 12 digits",
            ));
        }
        Ok(Self { thousandths })
    }

    pub fn thousandths(self) -> i64 {
        self.thousandths
    }
}

impl From<Decimal> for f64 {
    fn from(value: Decimal) -> Self {
        value.thousandths as f64 / 1000.0
    }
}

macro_rules! text_type {
    ($(#[$attribute:meta])* $name:ident, $start:pat, $is_char:ident, $error:literal) => {
        $(#[$attribute])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub struct $name<'a>(Cow<'a, str>);

        impl<'a> $name<'a> {
            const fn is_valid(text: &[u8]) -> bool {
                let mut rest = text;
                while let [c, tail @ ..] = rest {
                    if !$is_char(*c) {
                        return false;
                    }
                    rest = tail;
                }
                matches!(text, $start)
            }

            /// ソースコードに書いた文字列から作る
            ///
            /// 実行時に決まる文字列には、panicしない`try_from`を使う。
            ///
            /// # Panics
            ///
            /// `text`がこの型で使えない文字列のとき。`const`の値として書けば、コンパイルエラーになる。
            pub const fn from_static(text: &'static str) -> Self {
                assert!(Self::is_valid(text.as_bytes()), $error);
                Self(Cow::Borrowed(text))
            }

            pub(crate) fn new(text: Cow<'a, str>) -> Result<Self, Error> {
                if !Self::is_valid(text.as_bytes()) {
                    return Err(Error::invalid_value($error));
                }
                Ok(Self(text))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name<'_> {
            type Error = Error;

            fn try_from(text: String) -> Result<Self, Error> {
                Self::new(Cow::Owned(text))
            }
        }

        impl<'a> TryFrom<&'a str> for $name<'a> {
            type Error = Error;

            fn try_from(text: &'a str) -> Result<Self, Error> {
                Self::new(Cow::Borrowed(text))
            }
        }
    };
}

text_type!(
    /// [`Dictionary`](crate::Dictionary)か[`Parameters`](crate::Parameters)のキー
    ///
    /// 英小文字か`*`で始まり、英小文字、数字、`_`、`-`、`.`、`*`が続く。
    Key,
    [b'a'..=b'z' | b'*', ..],
    is_key_char,
    "the key does not start with a lowercase letter or `*`, or has an invalid character"
);

text_type!(
    /// ASCIIの印字可能な文字だけの文字列
    ///
    /// スペースは使える。タブ、改行、ASCII以外の文字は使えない。
    SfString,
    _,
    is_string_char,
    "the string has a character that is not printable ASCII"
);

text_type!(
    /// 引用符で囲まずに書く語
    ///
    /// 英字か`*`で始まり、英数字と``!#$%&'*+-.^_`|~:/``の記号が続く。
    Token,
    [b'A'..=b'Z' | b'a'..=b'z' | b'*', ..],
    is_token_char,
    "the token does not start with a letter or `*`, or has an invalid character"
);

pub(crate) const fn is_key_char(c: u8) -> bool {
    matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'*')
}

const fn is_string_char(c: u8) -> bool {
    matches!(c, b' '..=b'~')
}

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
