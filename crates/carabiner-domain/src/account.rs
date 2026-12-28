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

    /// このホストへの制限が `host` に及ぶか
    ///
    /// サブドメインにも及ぶ。ポート番号のないホストへの制限は、どのポート番号にも及ぶ。
    pub fn covers(&self, host: &Self) -> bool {
        let target = if self.0.contains(':') {
            &host.0
        } else {
            host.0.split(':').next().unwrap_or(&host.0)
        };
        target
            .strip_suffix(&*self.0)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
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
    pub avatar: Option<Avatar>,
    /// フォローに承認が必要か
    pub approves_followers: bool,
    pub shown_to_visitors: VisitorAccess,
    /// 管理者かモデレーターが凍結しているか
    pub suspended: bool,
    /// 他のサーバーにあるプロフィールのページ。このインスタンスのアカウントなら `None`。
    pub origin_url: Option<crate::WebUrl>,
}

/// ログインしていない人に見せる、自分の投稿の範囲
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VisitorAccess {
    #[default]
    PublicOnly,
    PublicAndUnlisted,
    Nothing,
}

impl Account {
    pub fn is_local(&self) -> bool {
        self.handle.host.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Avatar {
    Stored(crate::StoredMedia),
    /// 他のサーバーにある画像。このサーバーには保存しない。
    Remote(crate::WebUrl),
}

/// プロフィールのページに表示する内容
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountView {
    pub account: Account,
    /// このサーバーが知っている数。他のサーバーのアカウントでは、実際より少ないことがある。
    pub posts: u64,
    pub followers: u64,
    pub following: u64,
    pub relationship: Relationship,
}

/// 見る人とアカウントの関係。見る人がログインしていなければ、どれも成り立たない。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Relationship {
    /// 見る人からのフォロー
    pub following: Option<crate::FollowState>,
    pub followed_by: bool,
    pub muting: bool,
    pub blocking: bool,
}

/// プロフィールの変更
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileChange {
    pub display_name: String,
    pub bio: String,
    pub avatar: AvatarChange,
    pub approves_followers: bool,
    pub shown_to_visitors: VisitorAccess,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvatarChange {
    Keep,
    Remove,
    Set(crate::MediaKey),
}

impl crate::Instance {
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
            .filter(|account| !account.suspended)
            .ok_or(crate::Rejection::AccountNotFound.into())
    }

    pub async fn account(&self, id: AccountId) -> Result<Account, crate::Error> {
        self.ports
            .store
            .find_account(id)
            .await?
            .filter(|account| !account.suspended)
            .ok_or(crate::Rejection::AccountNotFound.into())
    }

    pub async fn view_account(
        &self,
        id: AccountId,
        viewer: Option<AccountId>,
    ) -> Result<AccountView, crate::Error> {
        self.ports
            .store
            .view_account(id, viewer)
            .await?
            .filter(|view| !view.account.suspended)
            .ok_or(crate::Rejection::AccountNotFound.into())
    }

    /// アカウントをハンドルか URL で探す。まだ知らないアカウントなら、他のサーバーに問い合わせる。
    pub async fn look_up_account(&self, query: &AccountQuery) -> Result<Account, crate::Error> {
        let query = match query {
            AccountQuery::Handle(handle) => {
                let Some(host) = handle.host.clone().filter(|host| *host != self.ports.host) else {
                    return self.local_account(&handle.username).await;
                };
                if !self.federates_with(&host).await? {
                    return Err(crate::Rejection::AccountNotFound.into());
                }
                let handle = Handle {
                    username: handle.username.clone(),
                    host: Some(host),
                };
                if let Some(account) = self.ports.store.find_account_by_handle(&handle).await? {
                    return Ok(account);
                }
                AccountQuery::Handle(handle)
            }
            AccountQuery::Url(_) => query.clone(),
        };
        self.ports
            .directory
            .find(&query)
            .await?
            .filter(|account| !account.suspended)
            .ok_or(crate::Rejection::AccountNotFound.into())
    }

    /// 自分のプロフィールを変える
    pub async fn change_profile(
        &self,
        account: AccountId,
        change: ProfileChange,
    ) -> Result<(), crate::Error> {
        let mut account = self.account(account).await?;
        account.display_name = change
            .display_name
            .trim()
            .replace(|c: char| c.is_control(), "");
        if account.display_name.chars().count() > 50 {
            return Err(crate::Rejection::DisplayNameTooLong.into());
        }
        if change.bio.chars().count() > 1000 {
            return Err(crate::Rejection::BioTooLong.into());
        }
        account.bio = self.compose(&change.bio).await?;
        match change.avatar {
            AvatarChange::Keep => {}
            AvatarChange::Remove => account.avatar = None,
            AvatarChange::Set(key) => {
                let file = self.owned_media(account.id, &key).await?;
                if file.format.kind() != crate::AttachmentKind::Image {
                    return Err(crate::Rejection::UnsupportedMedia.into());
                }
                account.avatar = Some(Avatar::Stored(file));
            }
        }
        account.approves_followers = change.approves_followers;
        account.shown_to_visitors = change.shown_to_visitors;
        let effects = crate::Effects {
            events: vec![crate::Event::ProfileUpdated(account.id)],
            ..crate::Effects::default()
        };
        Ok(self.ports.store.update_profile(&account, effects).await?)
    }
}
