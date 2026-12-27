crate::define_id! {
    /// アカウントの ID。このインスタンスのアカウントにも、他のサーバーのアカウントにも付ける。
    AccountId
}

/// このインスタンスのユーザー名。小文字にそろえて持つ。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Username(String);

impl Username {
    pub fn parse(name: &str) -> Result<Self, crate::Rejection> {
        let is_valid = (1..=30).contains(&name.len())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !is_valid {
            return Err(crate::Rejection::InvalidUsername);
        }
        Ok(Self(name.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// サーバーのドメイン。必要ならポート番号を含む。小文字にそろえて持つ。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Host(String);

impl Host {
    pub fn parse(host: &str) -> Option<Self> {
        let (domain, port) = match host.split_once(':') {
            Some((domain, port)) => (domain, Some(port)),
            None => (host, None),
        };
        let is_valid = domain.len() <= 253
            && domain.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            && port.is_none_or(|port| !port.starts_with('+') && port.parse::<u16>().is_ok());
        is_valid.then(|| Self(host.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// アカウントを人が指すための名前。`@user` か `@user@host` と書く。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Handle {
    pub username: String,
    /// `None` なら、このインスタンスのアカウントを指す
    pub host: Option<Host>,
}

impl std::str::FromStr for Handle {
    type Err = crate::Rejection;

    /// 先頭の `@` は省略できる
    fn from_str(handle: &str) -> Result<Self, Self::Err> {
        let handle = handle.strip_prefix('@').unwrap_or(handle);
        let (username, host) = match handle.split_once('@') {
            Some((username, host)) => (
                username,
                Some(Host::parse(host).ok_or(crate::Rejection::AccountNotFound)?),
            ),
            None => (handle, None),
        };
        let is_valid = !username.is_empty()
            && username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
        if !is_valid {
            return Err(crate::Rejection::AccountNotFound);
        }
        Ok(Self {
            username: username.to_owned(),
            host,
        })
    }
}

impl std::fmt::Display for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "@{}", self.username)?;
        if let Some(host) = &self.host {
            write!(f, "@{}", host.as_str())?;
        }
        Ok(())
    }
}

/// アカウントを探すときの手がかり
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountQuery {
    Handle(Handle),
    Url(crate::WebUrl),
}

impl std::str::FromStr for AccountQuery {
    type Err = crate::Rejection;

    fn from_str(query: &str) -> Result<Self, Self::Err> {
        let query = query.trim();
        match crate::WebUrl::parse(query) {
            Some(url) => Ok(Self::Url(url)),
            None => query.parse().map(Self::Handle),
        }
    }
}

/// 投稿し、フォローし、フォローされる主体
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub handle: Handle,
    pub display_name: String,
    pub bio: crate::RichText,
    /// フォローに承認が必要か
    pub approves_followers: bool,
    /// 他のサーバーにあるプロフィールのページ。このインスタンスのアカウントなら `None`。
    pub origin_url: Option<crate::WebUrl>,
}

impl Account {
    pub fn is_local(&self) -> bool {
        self.handle.host.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Member,
    Admin,
}

/// このインスタンスにログインする利用者
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub account_id: AccountId,
    pub role: Role,
    /// [`PasswordHasher`](crate::port::PasswordHasher) が作った文字列
    pub password_hash: String,
}

impl crate::Instance {
    /// 管理者のアカウントを作り、生成したパスワードを返す
    pub async fn create_admin(&self, username: &str) -> Result<(Account, String), crate::Error> {
        let username = Username::parse(username)?;
        let password = self.generate_password();
        let account = Account {
            id: AccountId::new(self.ports.clock.now(), &*self.ports.random),
            handle: Handle {
                username: username.as_str().to_owned(),
                host: None,
            },
            display_name: String::new(),
            bio: crate::RichText::default(),
            approves_followers: false,
            origin_url: None,
        };
        let user = User {
            account_id: account.id,
            role: Role::Admin,
            password_hash: self.ports.password_hasher.hash(password.clone()).await?,
        };
        if !self.ports.store.insert_user(&account, &user).await? {
            return Err(crate::Rejection::UsernameTaken.into());
        }
        Ok((account, password))
    }

    /// 既存の利用者を管理者にする
    pub async fn promote_to_admin(&self, username: &str) -> Result<(), crate::Error> {
        let account = self.local_account(username).await?;
        self.ports.store.set_role(account.id, Role::Admin).await?;
        Ok(())
    }

    /// 利用者のパスワードを作り直し、新しいパスワードを返す
    pub async fn reset_password(&self, username: &str) -> Result<String, crate::Error> {
        let account = self.local_account(username).await?;
        let password = self.generate_password();
        let hash = self.ports.password_hasher.hash(password.clone()).await?;
        self.ports
            .store
            .set_password_hash(account.id, &hash)
            .await?;
        Ok(password)
    }

    /// このインスタンスのアカウントをユーザー名で探す
    pub async fn local_account(&self, username: &str) -> Result<Account, crate::Error> {
        let handle = Handle {
            username: Username::parse(username)?.as_str().to_owned(),
            host: None,
        };
        self.ports
            .store
            .find_account_by_handle(&handle)
            .await?
            .ok_or(crate::Rejection::AccountNotFound.into())
    }

    pub async fn account(&self, id: AccountId) -> Result<Account, crate::Error> {
        self.ports
            .store
            .find_account(id)
            .await?
            .ok_or(crate::Rejection::AccountNotFound.into())
    }

    /// アカウントをハンドルか URL で探す。まだ知らないアカウントなら、他のサーバーに問い合わせる。
    pub async fn look_up_account(&self, query: &AccountQuery) -> Result<Account, crate::Error> {
        let query = match query {
            AccountQuery::Handle(handle) => {
                let host = handle.host.clone().filter(|host| *host != self.ports.host);
                let is_local = host.is_none();
                let handle = Handle {
                    username: if is_local {
                        handle.username.to_ascii_lowercase()
                    } else {
                        handle.username.clone()
                    },
                    host,
                };
                if let Some(account) = self.ports.store.find_account_by_handle(&handle).await? {
                    return Ok(account);
                }
                if is_local {
                    return Err(crate::Rejection::AccountNotFound.into());
                }
                AccountQuery::Handle(handle)
            }
            AccountQuery::Url(_) => query.clone(),
        };
        self.ports
            .directory
            .find(&query)
            .await?
            .ok_or(crate::Rejection::AccountNotFound.into())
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
}
