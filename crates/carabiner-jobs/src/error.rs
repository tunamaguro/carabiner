use std::error::Error as StdError;
use std::fmt;

/// ジョブの登録に失敗したときのエラー
#[derive(Debug)]
pub struct Error {
    message: &'static str,
    source: Box<dyn StdError + Send + Sync>,
}

impl Error {
    pub(crate) fn database(e: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        Self {
            message: "database operation failed",
            source: e.into(),
        }
    }

    pub(crate) fn serialize(e: serde_json::Error) -> Self {
        Self {
            message: "cannot serialize the job arguments",
            source: e.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&*self.source)
    }
}
