use std::error::Error as StdError;
use std::fmt;

type BoxError = Box<dyn StdError + Send + Sync>;

#[derive(Debug)]
pub struct Error {
    kind: Kind,
    inner: Option<BoxError>,
}

impl Error {
    pub(crate) fn database_error<E: Into<BoxError>>(e: E) -> Self {
        Self {
            kind: Kind::Database,
            inner: Some(e.into()),
        }
    }
    pub(crate) fn invalid_migration<E: Into<BoxError>>(e: E) -> Self {
        Self {
            kind: Kind::InvalidMigration,
            inner: Some(e.into()),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            Kind::Database => write!(f, "database operation failed"),
            Kind::InvalidMigration => {
                if let Some(e) = self.inner.as_ref() {
                    write!(f, "migration failed: {}", e)
                } else {
                    write!(f, "migration failed: invalid migration")
                }
            }
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.inner.as_ref().map(|e| &**e as _)
    }
}

#[derive(Debug)]
enum Kind {
    InvalidMigration,
    Database,
}
