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
    PasswordTooShort,
    WrongCredentials,
    AccountSuspended,
    TooManyAttempts,
    InviteUnusable,
    RegistrationClosed,
    InvalidEmailAddress,
    AlreadyApplied,
    ApplicationNotFound,
    MailNotConfigured,
    MessageTooLong,
    NotPermitted,
    AccountNotFound,
    PostNotFound,
    EmptyPost,
    PostTooLong,
    TooManyAttachments,
    DescriptionTooLong,
    DisplayNameTooLong,
    BioTooLong,
    CannotFollowSelf,
    CannotFollowBlocked,
    CannotBoost,
    CannotRestrictSelf,
    CannotSuspendSelf,
    MediaNotFound,
    MediaTooLarge,
    StorageFull,
    UnsupportedMedia,
    InvalidHost,
    InvalidWord,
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
            Self::PasswordTooShort => "a password must be at least 8 characters",
            Self::WrongCredentials => "the username or the password is wrong",
            Self::AccountSuspended => "the account is suspended",
            Self::InviteUnusable => "the invite does not exist, has expired, or was already used",
            Self::TooManyAttempts => "too many wrong passwords, try again later",
            Self::RegistrationClosed => "this server does not accept this kind of registration",
            Self::InvalidEmailAddress => "the email address is not valid",
            Self::AlreadyApplied => "there is already an application with this email address",
            Self::ApplicationNotFound => "the application does not exist or has expired",
            Self::MailNotConfigured => "this server is not configured to send mail",
            Self::MessageTooLong => "the text is too long",
            Self::NotPermitted => "the user is not permitted to do this",
            Self::AccountNotFound => "the account does not exist",
            Self::PostNotFound => "the post does not exist",
            Self::EmptyPost => "a post must have a text or an attachment",
            Self::PostTooLong => {
                "a post must not be longer than 5000 characters, including its warning"
            }
            Self::TooManyAttachments => "a post must not have more than 4 attachments",
            Self::DescriptionTooLong => "a description must not be longer than 1500 characters",
            Self::DisplayNameTooLong => "a display name must not be longer than 50 characters",
            Self::BioTooLong => "a bio must not be longer than 1000 characters",
            Self::CannotFollowSelf => "an account cannot follow itself",
            Self::CannotFollowBlocked => "an account cannot follow an account that blocks it",
            Self::CannotBoost => "a post that is not open to everyone cannot be boosted",
            Self::CannotRestrictSelf => "an account cannot block or mute itself",
            Self::CannotSuspendSelf => "an administrator cannot suspend their own account",
            Self::MediaNotFound => "the uploaded file does not exist",
            Self::MediaTooLarge => "the file is larger than the limit of this server",
            Self::StorageFull => "the user has no storage left for the file",
            Self::UnsupportedMedia => "the file is not of a kind that can be used here",
            Self::InvalidHost => "the host name is not valid",
            Self::InvalidWord => "a muted word must be 1 to 100 characters",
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
