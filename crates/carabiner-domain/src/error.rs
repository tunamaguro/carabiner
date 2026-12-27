/// 操作が失敗した理由
#[derive(Debug)]
pub enum Error {
    /// 操作した人の入力や権限が規則に合わない
    Rejected(Rejection),
    /// 外部の仕組みが失敗した
    Failed(Failure),
}

/// 操作を断った理由
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    InvalidUsername,
    UsernameTaken,
    AccountNotFound,
    PostNotFound,
    EmptyPost,
    PostTooLong,
    CannotFollowSelf,
}

/// 外部の仕組みの失敗。原因は `source()` でたどれる。
#[derive(Debug)]
pub struct Failure(Box<dyn std::error::Error + Send + Sync>);

impl Failure {
    /// ポートを実装するときに使う
    pub fn new(cause: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self(cause.into())
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an external system failed")
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.0)
    }
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidUsername => {
                "a username must be 1 to 30 characters of ASCII letters, digits, and `_`"
            }
            Self::UsernameTaken => "the username is already used",
            Self::AccountNotFound => "the account does not exist",
            Self::PostNotFound => "the post does not exist",
            Self::EmptyPost => "a post must not be empty",
            Self::PostTooLong => "a post must not be longer than 5000 characters",
            Self::CannotFollowSelf => "an account cannot follow itself",
        })
    }
}

impl std::error::Error for Rejection {}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(rejection) => rejection.fmt(f),
            Self::Failed(failure) => failure.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Rejected(_) => None,
            Self::Failed(failure) => failure.source(),
        }
    }
}

impl From<Rejection> for Error {
    fn from(rejection: Rejection) -> Self {
        Self::Rejected(rejection)
    }
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}
