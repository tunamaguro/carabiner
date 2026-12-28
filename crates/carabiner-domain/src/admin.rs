use crate::{Account, AccountId, Error, Host, Rejection, Role};

/// 管理者が決める、サーバー全体の設定
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// アップロードできるファイル 1 つの大きさの上限
    pub max_upload_bytes: u64,
    /// 利用者 1 人がアップロードできるファイルの大きさの合計の上限。`None` なら上限を設けない。
    pub max_total_upload_bytes: Option<u64>,
    pub registration: crate::RegistrationMode,
    /// 許可リストのホストとだけ連合するか
    pub only_allowed_hosts: bool,
    /// インスタンスを紹介する文章
    pub description: String,
    /// 利用者に守ってもらう規則
    pub rules: String,
}

/// このインスタンスの利用者と、その役割
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalUser {
    pub account: Account,
    pub role: Role,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_upload_bytes: 10 * 1024 * 1024,
            max_total_upload_bytes: None,
            registration: crate::RegistrationMode::Invite,
            only_allowed_hosts: false,
            description: String::new(),
            rules: String::new(),
        }
    }
}

impl crate::Instance {
    pub async fn settings(&self) -> Result<Settings, Error> {
        Ok(self.ports.store.settings().await?)
    }

    pub async fn change_settings(&self, admin: AccountId, settings: Settings) -> Result<(), Error> {
        self.require_admin(admin).await?;
        let former = self.ports.store.settings().await?.registration;
        if settings.registration != former
            && settings.registration.takes_applications()
            && self.ports.mailer.is_none()
        {
            return Err(Rejection::MailNotConfigured.into());
        }
        let texts = [&settings.description, &settings.rules];
        if texts.iter().any(|text| text.chars().count() > 10_000) {
            return Err(Rejection::MessageTooLong.into());
        }
        Ok(self.ports.store.save_settings(&settings).await?)
    }

    /// 利用者を凍結する。凍結した利用者はログインできず、プロフィールと投稿は誰にも見えなくなる。
    ///
    /// モデレーターは、管理者を凍結できない。
    pub async fn suspend(&self, moderator: AccountId, target: AccountId) -> Result<(), Error> {
        if moderator == target {
            return Err(Rejection::CannotSuspendSelf.into());
        }
        self.set_suspended(moderator, target, true).await
    }

    pub async fn unsuspend(&self, moderator: AccountId, target: AccountId) -> Result<(), Error> {
        self.set_suspended(moderator, target, false).await
    }

    async fn set_suspended(
        &self,
        moderator: AccountId,
        target: AccountId,
        suspended: bool,
    ) -> Result<(), Error> {
        let role = self.require_moderator(moderator).await?;
        match self.ports.store.find_user(target).await? {
            None => Err(Rejection::AccountNotFound.into()),
            Some(target) if target.role == Role::Admin && role != Role::Admin => {
                Err(Rejection::NotPermitted.into())
            }
            Some(_) => Ok(self.ports.store.set_suspended(target, suspended).await?),
        }
    }

    /// 利用者をモデレーターにするか、モデレーターから外す。管理者の役割は変えられない。
    pub async fn set_moderator(
        &self,
        admin: AccountId,
        target: AccountId,
        is_moderator: bool,
    ) -> Result<(), Error> {
        self.require_admin(admin).await?;
        let role = if is_moderator {
            Role::Moderator
        } else {
            Role::Member
        };
        match self.ports.store.find_user(target).await? {
            None => Err(Rejection::AccountNotFound.into()),
            Some(user) if user.role == Role::Admin => Err(Rejection::NotPermitted.into()),
            Some(_) => Ok(self.ports.store.set_role(target, role).await?),
        }
    }

    /// 利用者のパスワードを作り直し、新しいパスワードを返す
    pub async fn reset_password_as_admin(
        &self,
        admin: AccountId,
        target: AccountId,
    ) -> Result<String, Error> {
        self.require_admin(admin).await?;
        if self.ports.store.find_user(target).await?.is_none() {
            return Err(Rejection::AccountNotFound.into());
        }
        self.replace_password(target).await
    }

    /// 凍結した利用者も含めて、このインスタンスの利用者を返す
    pub async fn local_users(&self, moderator: AccountId) -> Result<Vec<LocalUser>, Error> {
        self.require_moderator(moderator).await?;
        Ok(self.ports.store.list_local_users().await?)
    }

    /// ホストとそのサブドメインとの連合を遮断する
    ///
    /// そのホストのアカウントとのフォローはすべて外れ、遮断を解いても戻らない。
    pub async fn block_host(&self, admin: AccountId, host: &Host) -> Result<(), Error> {
        self.require_admin(admin).await?;
        if host.covers(&self.ports.host) {
            return Err(Rejection::InvalidHost.into());
        }
        Ok(self.ports.store.block_host(host).await?)
    }

    pub async fn unblock_host(&self, admin: AccountId, host: &Host) -> Result<(), Error> {
        self.require_admin(admin).await?;
        Ok(self.ports.store.unblock_host(host).await?)
    }

    pub async fn blocked_hosts(&self, admin: AccountId) -> Result<Vec<Host>, Error> {
        self.require_admin(admin).await?;
        Ok(self.ports.store.blocked_hosts().await?)
    }

    /// 許可リストに加える。[`Settings::only_allowed_hosts`] を選んだときに、連合の相手をこのリストに限る。
    pub async fn allow_host(&self, admin: AccountId, host: &Host) -> Result<(), Error> {
        self.require_admin(admin).await?;
        Ok(self.ports.store.allow_host(host).await?)
    }

    pub async fn disallow_host(&self, admin: AccountId, host: &Host) -> Result<(), Error> {
        self.require_admin(admin).await?;
        Ok(self.ports.store.disallow_host(host).await?)
    }

    pub async fn allowed_hosts(&self, admin: AccountId) -> Result<Vec<Host>, Error> {
        self.require_admin(admin).await?;
        Ok(self.ports.store.allowed_hosts().await?)
    }

    /// このホストと連合してよいか。遮断と許可リストの両方に従う。
    pub async fn federates_with(&self, host: &Host) -> Result<bool, Error> {
        Ok(federates_with(&*self.ports.store, host).await?)
    }

    /// 管理者かモデレーターなら、その役割を返す
    pub(crate) async fn require_moderator(&self, account: AccountId) -> Result<Role, Error> {
        match self.ports.store.find_user(account).await? {
            Some(user) if user.role != Role::Member => Ok(user.role),
            _ => Err(Rejection::NotPermitted.into()),
        }
    }

    pub(crate) async fn require_admin(&self, account: AccountId) -> Result<(), Error> {
        match self.ports.store.find_user(account).await? {
            Some(user) if user.role == Role::Admin => Ok(()),
            _ => Err(Rejection::NotPermitted.into()),
        }
    }
}

/// [`Instance::federates_with`](crate::Instance::federates_with) を、ほかのポートがなくても調べる
pub async fn federates_with(
    store: &dyn crate::port::Store,
    host: &Host,
) -> Result<bool, crate::Failure> {
    let covers = |hosts: Vec<Host>| hosts.iter().any(|listed| listed.covers(host));
    if covers(store.blocked_hosts().await?) {
        return Ok(false);
    }
    Ok(!store.settings().await?.only_allowed_hosts || covers(store.allowed_hosts().await?))
}
