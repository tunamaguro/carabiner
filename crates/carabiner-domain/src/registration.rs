use std::time::Duration;

use crate::{AccountId, Effects, Error, Rejection, Token, Username};

/// メールアドレスを確かめるまでの期限
const CONFIRMATION_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

/// 新しい利用者の受け付け方
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationMode {
    /// 招待された人だけが登録できる
    Invite,
    /// 誰でも申請でき、管理者かモデレーターが承認する。招待された人は、承認なしで登録できる。
    Approval,
    /// 誰でも、メールアドレスを確かめればすぐに登録できる。招待された人も登録できる。
    Open,
    /// 誰も登録できない
    Closed,
}

impl RegistrationMode {
    /// 招待がなくても申請できるか。申請には、メールを送れることが要る。
    pub fn takes_applications(self) -> bool {
        matches!(self, Self::Approval | Self::Open)
    }
}

/// メールの宛先
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailAddress(String);

impl EmailAddress {
    /// 明らかな書き間違いだけを断る。届くかどうかは、送って確かめる。
    pub fn parse(address: &str) -> Result<Self, Rejection> {
        let address = address.trim();
        let is_valid = address.len() <= 254
            && !address
                .contains(|c: char| c.is_whitespace() || c.is_control() || "<>,;".contains(c))
            && address.split_once('@').is_some_and(|(user, domain)| {
                !user.is_empty() && domain.contains('.') && crate::Host::parse(domain).is_some()
            });
        if !is_valid {
            return Err(Rejection::InvalidEmailAddress);
        }
        Ok(Self(address.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 登録の申請をした人に送る知らせ
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub to: EmailAddress,
    pub content: MailContent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailContent {
    /// [`Instance::confirm_application`](crate::Instance::confirm_application) に渡すトークンを届けて、
    /// メールアドレスが本人のものか確かめる
    ConfirmAddress(Token),
    Approved(Username),
    Rejected(Username),
}

crate::define_id! {
    /// 登録の申請の ID
    ApplicationId
}

/// 登録の申請。承認するか断ると、メールアドレスも含めて消える。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Application {
    pub id: ApplicationId,
    pub username: Username,
    pub email: EmailAddress,
    /// 登録したい理由など、承認する人に宛てた文章
    pub message: String,
    /// [`PasswordHasher`](crate::port::PasswordHasher) が作った文字列
    pub password_hash: String,
}

/// 登録の申請に書く内容
#[derive(Debug, Clone)]
pub struct ApplicationForm {
    pub username: String,
    pub password: String,
    pub email: String,
    pub message: String,
}

/// メールアドレスを確かめたあとの状態
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmed {
    WaitingForApproval,
    /// 登録が済み、ログインした
    Registered(Token),
}

impl crate::Instance {
    /// 登録を申請する。書かれたアドレスに、確認のメールを送る。
    pub async fn apply(&self, form: ApplicationForm) -> Result<(), Error> {
        let mode = self.ports.store.settings().await?.registration;
        if !mode.takes_applications() {
            return Err(Rejection::RegistrationClosed.into());
        }
        if self.ports.mailer.is_none() {
            return Err(Rejection::MailNotConfigured.into());
        }
        let username = Username::parse(&form.username)?;
        let email = EmailAddress::parse(&form.email)?;
        if form.password.chars().count() < 8 {
            return Err(Rejection::PasswordTooShort.into());
        }
        if form.message.chars().count() > 1000 {
            return Err(Rejection::MessageTooLong.into());
        }
        if self.ports.store.is_username_used(&username).await? {
            return Err(Rejection::UsernameTaken.into());
        }
        let application = Application {
            id: ApplicationId::new(self.ports.clock.now(), &*self.ports.random),
            username,
            email: email.clone(),
            message: form.message.trim().to_owned(),
            password_hash: self.ports.password_hasher.hash(form.password).await?,
        };
        let token = self.new_token();
        let effects = Effects {
            mails: vec![Mail {
                to: email,
                content: MailContent::ConfirmAddress(token.clone()),
            }],
            ..Effects::default()
        };
        let store = &self.ports.store;
        if !store
            .insert_application(&application, &token, effects)
            .await?
        {
            return Err(Rejection::AlreadyApplied.into());
        }
        Ok(())
    }

    /// 申請した人のメールアドレスを確かめたことにする。確かめたあとに、もう一度呼んでもよい。
    pub async fn confirm_application(&self, token: &Token) -> Result<Confirmed, Error> {
        let store = &self.ports.store;
        let application = store
            .find_application_by_token(token)
            .await?
            .ok_or(Rejection::ApplicationNotFound)?;
        match store.settings().await?.registration {
            crate::RegistrationMode::Open => {
                let user = self.register_applicant(&application, Effects::default());
                let user = match user.await {
                    // 同じメールアドレスで、別の名前を申請し直せるようにする
                    Err(Error::Rejected(Rejection::UsernameTaken)) => {
                        let id = application.id;
                        store.delete_application(id, Effects::default()).await?;
                        return Err(Rejection::UsernameTaken.into());
                    }
                    user => user?,
                };
                let session = self.new_session(user.account_id, &user.password_hash);
                Ok(Confirmed::Registered(session.await?))
            }
            crate::RegistrationMode::Approval => {
                store.confirm_application(application.id).await?;
                Ok(Confirmed::WaitingForApproval)
            }
            _ => Err(Rejection::RegistrationClosed.into()),
        }
    }

    /// メールアドレスを確かめた申請を、古い順に返す
    pub async fn applications(&self, moderator: AccountId) -> Result<Vec<Application>, Error> {
        self.require_moderator(moderator).await?;
        Ok(self.ports.store.list_applications().await?)
    }

    /// 申請した人を利用者にして、メールで知らせる
    pub async fn approve_application(
        &self,
        moderator: AccountId,
        id: ApplicationId,
    ) -> Result<(), Error> {
        let application = self.confirmed_application(moderator, id).await?;
        let mode = self.ports.store.settings().await?.registration;
        if mode == RegistrationMode::Closed {
            return Err(Rejection::RegistrationClosed.into());
        }
        let content = MailContent::Approved(application.username.clone());
        let effects = answer(&application, content);
        self.register_applicant(&application, effects).await?;
        Ok(())
    }

    /// 申請を断り、メールで知らせる
    pub async fn reject_application(
        &self,
        moderator: AccountId,
        id: ApplicationId,
    ) -> Result<(), Error> {
        let application = self.confirmed_application(moderator, id).await?;
        let content = MailContent::Rejected(application.username.clone());
        let effects = answer(&application, content);
        Ok(self.ports.store.delete_application(id, effects).await?)
    }

    async fn confirmed_application(
        &self,
        moderator: AccountId,
        id: ApplicationId,
    ) -> Result<Application, Error> {
        let applications = self.applications(moderator).await?;
        let mut applications = applications.into_iter();
        applications
            .find(|application| application.id == id)
            .ok_or(Rejection::ApplicationNotFound.into())
    }

    async fn register_applicant(
        &self,
        application: &Application,
        effects: Effects,
    ) -> Result<crate::User, Error> {
        let account = self.new_account(&application.username);
        let user = crate::User::new(
            account.id,
            crate::Role::Member,
            application.password_hash.clone(),
        );
        let store = &self.ports.store;
        if !store
            .insert_applied_user(&account, &user, application.id, effects)
            .await?
        {
            return Err(Rejection::UsernameTaken.into());
        }
        Ok(user)
    }

    pub(crate) async fn delete_unconfirmed_applications(&self) -> Result<(), Error> {
        let before = self.ports.clock.now() - CONFIRMATION_LIFETIME;
        let store = &self.ports.store;
        Ok(store.delete_unconfirmed_applications(before).await?)
    }
}

fn answer(application: &Application, content: MailContent) -> Effects {
    Effects {
        mails: vec![Mail {
            to: application.email.clone(),
            content,
        }],
        ..Effects::default()
    }
}
