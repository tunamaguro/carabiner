use std::fmt;

/// [`Query`](crate::Query)か[`AcctUri`](crate::AcctUri)が仕様に合わないときのエラー
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub(crate) &'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Error {}
