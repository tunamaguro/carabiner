use std::time::Duration;

use crate::{Account, AccountId, Effects, Error, Event, Rejection, Username};

const SESSION_LIFETIME: Duration = Duration::from_secs(90 * 24 * 60 * 60);
const INVITE_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// 待たずにパスワードを間違えられる回数
const FREE_ATTEMPTS: u32 = 5;
/// さらに間違えたときに待つ時間。間違えるたびに倍にする。
const FIRST_WAIT: Duration = Duration::from_secs(30);
/// 総当たりには遅すぎ、狙われた本人が締め出される時間としては短い長さにする
const LONGEST_WAIT: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Member,
    /// 利用者を凍結し、登録の申請に答えられる
    Moderator,
    Admin,
}

/// このインスタンスにログインする利用者
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub account_id: AccountId,
    pub role: Role,
    /// [`PasswordHasher`](crate::port::PasswordHasher) が作った文字列
    pub password_hash: String,
    /// 続けてパスワードを間違えた回数。正しいパスワードを受け取ると 0 に戻る。
    pub failed_logins: u32,
    /// 最後にパスワードを受け取った時刻
    pub last_login_at: Option<std::time::SystemTime>,
    /// 利用者が見た、最も新しい通知
    pub read_notification: Option<crate::NotificationId>,
}

impl User {
    pub(crate) fn new(account_id: AccountId, role: Role, password_hash: String) -> Self {
        Self {
            account_id,
            role,
            password_hash,
            failed_logins: 0,
            last_login_at: None,
            read_notification: None,
        }
    }
}

/// ログインしている利用者
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentUser {
    pub account: Account,
    pub role: Role,
}

/// 利用者がまだ対応していないものがあるか
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct News {
    /// 見ていない通知
    pub notifications: bool,
    /// 承認を待っている、自分へのフォローの申請
    pub follow_requests: bool,
    /// 承認を待っている、登録の申請。答えられない利用者では、いつも `false` になる。
    pub applications: bool,
}

/// 持っている人だけが使える、推測できない文字列
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn parse(token: &str) -> Option<Self> {
        let is_valid = token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit());
        is_valid.then(|| Self(token.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

/// ログインした状態
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub account_id: AccountId,
    pub expires_at: std::time::SystemTime,
}

/// 一度だけ使える、登録への招待
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    pub token: Token,
    pub invited_by: AccountId,
    pub expires_at: std::time::SystemTime,
}

impl crate::Instance {
    /// 管理者のアカウントを作り、生成したパスワードを返す
    pub async fn create_admin(&self, username: &str) -> Result<(Account, String), Error> {
        let password = self.generate_password();
        let account = self.new_account(&Username::parse(username)?);
        let hash = self.ports.password_hasher.hash(password.clone()).await?;
        let user = User::new(account.id, Role::Admin, hash);
        if !self.ports.store.insert_user(&account, &user).await? {
            return Err(Rejection::UsernameTaken.into());
        }
        Ok((account, password))
    }

    /// 既存の利用者を管理者にする
    pub async fn promote_to_admin(&self, username: &str) -> Result<(), Error> {
        let account = self.local_account(username).await?;
        Ok(self.ports.store.set_role(account.id, Role::Admin).await?)
    }

    /// 利用者のパスワードを作り直し、新しいパスワードを返す
    pub async fn reset_password(&self, username: &str) -> Result<String, Error> {
        let account = self.local_account(username).await?;
        self.replace_password(account.id).await
    }

    pub(crate) async fn replace_password(&self, account: AccountId) -> Result<String, Error> {
        let password = self.generate_password();
        let hash = self.ports.password_hasher.hash(password.clone()).await?;
        self.ports.store.set_password_hash(account, &hash).await?;
        Ok(password)
    }

    /// 自分のパスワードを変える。ほかの場所でのログインはすべて切れ、新しいログインを返す。
    pub async fn change_password(
        &self,
        account: AccountId,
        current: &str,
        new: &str,
    ) -> Result<Token, Error> {
        self.check_password(account, current).await?;
        if new.chars().count() < 8 {
            return Err(Rejection::PasswordTooShort.into());
        }
        let hash = self.ports.password_hasher.hash(new.to_owned()).await?;
        self.ports.store.set_password_hash(account, &hash).await?;
        self.new_session(account, &hash).await
    }

    pub async fn log_in(&self, username: &str, password: &str) -> Result<Token, Error> {
        let handle = crate::Handle {
            username: username.to_owned(),
            host: None,
        };
        let Some(account) = self.ports.store.find_account_by_handle(&handle).await? else {
            // 応答の速さから、ユーザー名があるかどうかがわからないようにする
            self.ports.password_hasher.hash(password.to_owned()).await?;
            return Err(Rejection::WrongCredentials.into());
        };
        let hash = self.verified_hash(account.id, password).await?;
        if account.suspended {
            return Err(Rejection::AccountSuspended.into());
        }
        self.new_session(account.id, &hash).await
    }

    pub async fn log_out(&self, token: &Token) -> Result<(), Error> {
        Ok(self.ports.store.delete_session(token).await?)
    }

    /// トークンからログインしている利用者を調べる。使っている間は、ログインの期限を延ばす。
    pub async fn current_user(&self, token: &Token) -> Result<Option<CurrentUser>, Error> {
        let now = self.ports.clock.now();
        let Some(session) = self.ports.store.find_session(token).await? else {
            return Ok(None);
        };
        if session.expires_at <= now {
            return Ok(None);
        }
        let store = &self.ports.store;
        let (Some(user), Some(account)) = (
            store.find_user(session.account_id).await?,
            store.find_account(session.account_id).await?,
        ) else {
            return Ok(None);
        };
        if account.suspended {
            return Ok(None);
        }
        if session.expires_at < now + SESSION_LIFETIME / 2 {
            store.extend_session(token, now + SESSION_LIFETIME).await?;
        }
        Ok(Some(CurrentUser {
            account,
            role: user.role,
        }))
    }

    /// 利用者がまだ対応していないものがあるかを調べる
    pub async fn news(&self, account: AccountId) -> Result<News, Error> {
        let store = &self.ports.store;
        let user = store
            .find_user(account)
            .await?
            .ok_or(Rejection::AccountNotFound)?;
        // 新しい通知だけを見れば足りる。ミュートした言葉を含む通知が続いても見つかるように、少し余分に調べる。
        let latest = self.notifications(account, None, 5).await?.notifications;
        Ok(News {
            notifications: latest
                .first()
                .is_some_and(|view| Some(view.notification.id) > user.read_notification),
            follow_requests: !store.list_follow_requests(account, 1).await?.is_empty(),
            applications: user.role != Role::Member && !store.list_applications().await?.is_empty(),
        })
    }

    /// 招待を作る。どの利用者でも作れる。
    pub async fn invite(&self, invited_by: AccountId) -> Result<Invite, Error> {
        self.require_invites().await?;
        let invite = Invite {
            token: self.new_token(),
            invited_by,
            expires_at: self.ports.clock.now() + INVITE_LIFETIME,
        };
        self.ports.store.insert_invite(&invite).await?;
        Ok(invite)
    }

    /// 招待を使って登録し、ログインする
    pub async fn register(
        &self,
        invite: &Token,
        username: &str,
        password: &str,
    ) -> Result<Token, Error> {
        if password.chars().count() < 8 {
            return Err(Rejection::PasswordTooShort.into());
        }
        self.check_invite(invite).await?;
        let account = self.new_account(&Username::parse(username)?);
        let hash = self.ports.password_hasher.hash(password.to_owned()).await?;
        let user = User::new(account.id, Role::Member, hash);
        if !self
            .ports
            .store
            .insert_invited_user(&account, &user, invite)
            .await?
        {
            self.check_invite(invite).await?;
            return Err(Rejection::UsernameTaken.into());
        }
        self.new_session(account.id, &user.password_hash).await
    }

    /// 招待がまだ使えるか確かめる
    pub async fn check_invite(&self, invite: &Token) -> Result<(), Error> {
        self.require_invites().await?;
        match self.ports.store.find_invite(invite).await? {
            Some(invite) if invite.expires_at > self.ports.clock.now() => Ok(()),
            _ => Err(Rejection::InviteUnusable.into()),
        }
    }

    async fn require_invites(&self) -> Result<(), Error> {
        match self.ports.store.settings().await?.registration {
            crate::RegistrationMode::Closed => Err(Rejection::RegistrationClosed.into()),
            _ => Ok(()),
        }
    }

    /// 自分のアカウントを削除する
    ///
    /// すぐにログインも閲覧もできなくなる。ユーザー名は、その後も新しい登録には使えない。
    pub async fn delete_account(&self, account: AccountId, password: &str) -> Result<(), Error> {
        self.check_password(account, password).await?;
        let effects = Effects {
            events: vec![Event::AccountDeleted(account)],
            ..Effects::default()
        };
        Ok(self
            .ports
            .store
            .mark_account_deleted(account, effects)
            .await?)
    }

    /// 削除したアカウントの投稿、フォロー、リアクションなどを消す。二度呼んでもよい。
    ///
    /// このインスタンスのアカウントなら、削除を他のサーバーに伝え終えてから呼ぶ。
    pub async fn purge_account(&self, account: AccountId) -> Result<(), Error> {
        Ok(self.ports.store.purge_account(account).await?)
    }

    /// 他のサーバーのアカウントが削除された
    pub async fn receive_deleted_account(&self, account: AccountId) -> Result<(), Error> {
        self.ports
            .store
            .mark_account_deleted(account, Effects::default())
            .await?;
        self.purge_account(account).await
    }

    /// ログインしている人に、パスワードをもう一度確かめる
    ///
    /// ほかの人がログインを試し続けていても、本人が操作できるように、試した回数を数えない。
    async fn check_password(&self, account: AccountId, password: &str) -> Result<(), Error> {
        let user = self.ports.store.find_user(account).await?;
        let hash = user.ok_or(Rejection::WrongCredentials)?.password_hash;
        let hasher = &self.ports.password_hasher;
        if !hasher.verify(password.to_owned(), hash).await? {
            return Err(Rejection::WrongCredentials.into());
        }
        Ok(())
    }

    /// パスワードが正しければ、保存されているハッシュを返す
    ///
    /// 間違いが続くと、次に試せるまでの時間を延ばしていく。
    async fn verified_hash(&self, account: AccountId, password: &str) -> Result<String, Error> {
        let store = &self.ports.store;
        let user = loop {
            let user = store.find_user(account).await?;
            let user = user.ok_or(Rejection::WrongCredentials)?;
            let now = self.ports.clock.now();
            let wait = match user.failed_logins {
                0..FREE_ATTEMPTS => Duration::ZERO,
                failures => {
                    (FIRST_WAIT * 2_u32.saturating_pow(failures - FREE_ATTEMPTS)).min(LONGEST_WAIT)
                }
            };
            if user.last_login_at.is_some_and(|last| now < last + wait) {
                return Err(Rejection::TooManyAttempts.into());
            }
            // 同時に試しても数え漏らさないように、確かめる前に失敗として数える
            if store
                .count_failed_login(account, user.failed_logins, now)
                .await?
            {
                break user;
            }
        };
        if !self
            .ports
            .password_hasher
            .verify(password.to_owned(), user.password_hash.clone())
            .await?
        {
            return Err(Rejection::WrongCredentials.into());
        }
        store.clear_failed_logins(account).await?;
        Ok(user.password_hash)
    }

    pub(crate) fn new_token(&self) -> Token {
        Token(self.random_hex::<32>())
    }

    pub(crate) async fn new_session(
        &self,
        account_id: AccountId,
        hash: &str,
    ) -> Result<Token, Error> {
        let token = self.new_token();
        let session = Session {
            account_id,
            expires_at: self.ports.clock.now() + SESSION_LIFETIME,
        };
        if !self
            .ports
            .store
            .insert_session(&token, &session, hash)
            .await?
        {
            return Err(Rejection::WrongCredentials.into());
        }
        Ok(token)
    }

    pub(crate) fn new_account(&self, username: &Username) -> Account {
        Account {
            id: AccountId::new(self.ports.clock.now(), &*self.ports.random),
            handle: crate::Handle {
                username: username.as_str().to_owned(),
                host: None,
            },
            display_name: String::new(),
            bio: crate::RichText::default(),
            avatar: None,
            approves_followers: false,
            shown_to_visitors: crate::VisitorAccess::default(),
            suspended: false,
            origin_url: None,
        }
    }

    fn generate_password(&self) -> String {
        // 読み間違えやすい文字を除いた 32 文字なので、1 バイトの下位 5 ビットで偏りなく選べる
        const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
        let mut bytes = [0; 24];
        self.ports.random.fill(&mut bytes);
        bytes
            .iter()
            .map(|b| char::from(LETTERS[usize::from(b % 32)]))
            .collect()
    }

    pub(crate) fn random_hex<const N: usize>(&self) -> String {
        let mut bytes = [0; N];
        self.ports.random.fill(&mut bytes);
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}
