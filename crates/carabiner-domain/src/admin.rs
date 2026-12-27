use crate::{Account, AccountId, Error, Host, Rejection, Role};

/// 管理者が決める、サーバー全体の設定
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// アップロードできるファイル 1 つの大きさの上限
    pub max_upload_bytes: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_upload_bytes: 10 * 1024 * 1024,
        }
    }
}

impl crate::Instance {
    pub async fn settings(&self) -> Result<Settings, Error> {
        Ok(self.ports.store.settings().await?)
    }

    pub async fn change_settings(&self, admin: AccountId, settings: Settings) -> Result<(), Error> {
        self.require_admin(admin).await?;
        Ok(self.ports.store.save_settings(settings).await?)
    }

    /// 利用者を凍結する。凍結した利用者はログインできず、プロフィールと投稿は誰にも見えなくなる。
    pub async fn suspend(&self, admin: AccountId, target: AccountId) -> Result<(), Error> {
        if admin == target {
            return Err(Rejection::CannotSuspendSelf.into());
        }
        self.set_suspended(admin, target, true).await
    }

    pub async fn unsuspend(&self, admin: AccountId, target: AccountId) -> Result<(), Error> {
        self.set_suspended(admin, target, false).await
    }

    async fn set_suspended(
        &self,
        admin: AccountId,
        target: AccountId,
        suspended: bool,
    ) -> Result<(), Error> {
        self.require_admin(admin).await?;
        if self.ports.store.find_user(target).await?.is_none() {
            return Err(Rejection::AccountNotFound.into());
        }
        Ok(self.ports.store.set_suspended(target, suspended).await?)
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

    /// 凍結した利用者も含めて、このインスタンスの利用者のアカウントを返す
    pub async fn local_accounts(&self, admin: AccountId) -> Result<Vec<Account>, Error> {
        self.require_admin(admin).await?;
        Ok(self.ports.store.list_local_accounts().await?)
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

    /// このホストと連合してよいか
    pub async fn federates_with(&self, host: &Host) -> Result<bool, Error> {
        let blocked = self.ports.store.blocked_hosts().await?;
        Ok(!blocked.iter().any(|blocked| blocked.covers(host)))
    }

    pub(crate) async fn require_admin(&self, account: AccountId) -> Result<(), Error> {
        match self.ports.store.find_user(account).await? {
            Some(user) if user.role == Role::Admin => Ok(()),
            _ => Err(Rejection::NotPermitted.into()),
        }
    }
}
