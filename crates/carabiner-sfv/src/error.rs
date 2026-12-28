use std::fmt;

/// フィールドの値を読めなかったとき、または値が仕様の範囲にないときのエラー
///
/// 読めなかったときのメッセージには、すべての行を`, `でつないだ値の先頭から数えた位置（0始まりのバイト数）が付く。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(Kind);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Syntax {
        message: &'static str,
        position: usize,
    },
    InvalidValue(&'static str),
}

impl Error {
    pub(crate) fn syntax(message: &'static str, position: usize) -> Self {
        Self(Kind::Syntax { message, position })
    }

    pub(crate) fn invalid_value(message: &'static str) -> Self {
        Self(Kind::InvalidValue(message))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Kind::Syntax { message, position } => write!(f, "{message} at byte {position}"),
            Kind::InvalidValue(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}
