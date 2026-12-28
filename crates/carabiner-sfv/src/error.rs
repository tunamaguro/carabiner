use std::fmt;

/// フィールドの値を読めなかったとき、または値が仕様の範囲にないときのエラー
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(Kind);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Syntax {
        message: &'static str,
        line: usize,
        column: usize,
    },
    InvalidValue(&'static str),
}

impl Error {
    /// `line`と`column`は1から数える
    pub(crate) fn syntax(message: &'static str, line: usize, column: usize) -> Self {
        Self(Kind::Syntax {
            message,
            line,
            column,
        })
    }

    pub(crate) fn invalid_value(message: &'static str) -> Self {
        Self(Kind::InvalidValue(message))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Kind::Syntax {
                message,
                line,
                column,
            } => write!(f, "{message} at line {line}, column {column}"),
            Kind::InvalidValue(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}
