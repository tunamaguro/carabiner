use std::error::Error as StdError;
use std::fmt;

use crate::{AppliedMigration, Migration};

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
    /// 手元のマイグレーションと適用履歴が分岐しているときのエラー
    ///
    /// `local`と`applied`には、最初に食い違った組を渡す。
    pub(crate) fn diverged_migration(local: &Migration, applied: &AppliedMigration) -> Self {
        use std::cmp::Ordering;

        let local_name = format!("{}_{}", local.version, local.description);
        let applied_name = format!("{}_{}", applied.version, applied.description);
        Self::invalid_migration(match local.version.cmp(&applied.version) {
            Ordering::Less => format!(
                "`{local_name}` is not applied, but the newer `{applied_name}` is already applied. \
                 change its version to one newer than every applied migration"
            ),
            Ordering::Greater => format!(
                "`{applied_name}` is applied to the database, but does not exist locally. \
                 restore the missing migration"
            ),
            Ordering::Equal if local.query_checksum() != applied.checksum => format!(
                "the query of `{local_name}` has changed since it was applied as `{applied_name}`. \
                 restore the original query and add a new migration for the change"
            ),
            Ordering::Equal => format!(
                "`{applied_name}` is already applied, but it is named `{local_name}` locally. \
                 restore the original description"
            ),
        })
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
