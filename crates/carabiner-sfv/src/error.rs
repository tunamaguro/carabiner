use std::fmt;

/// フィールドの値を読めなかったとき、または値が仕様の範囲にないときのエラー
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(Kind);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Syntax {
        message: &'static str,
        line_index: usize,
        position: usize,
    },
    InvalidValue(&'static str),
}

impl Error {
    pub(crate) fn syntax(message: &'static str, line_index: usize, position: usize) -> Self {
        Self(Kind::Syntax {
            message,
            line_index,
            position,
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
                line_index,
                position,
            } => write!(
                f,
                "{message} at line {}, column {}",
                line_index + 1,
                position + 1
            ),
            Kind::InvalidValue(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}
