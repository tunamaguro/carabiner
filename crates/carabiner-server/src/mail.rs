//! SMTP でメールを送る

use carabiner_domain::{Failure, MailContent};
use lettre::AsyncTransport as _;

/// メールを送るための設定
#[derive(Debug, Clone, clap::Args)]
pub struct MailConfig {
    /// メールを渡すサーバー。`smtps://<ユーザー>:<パスワード>@<ホスト>` か、`smtp://<ユーザー>:<パスワード>@<ホスト>:587?tls=required`
    #[arg(
        long,
        env = "CARABINER_SMTP_URL",
        hide_env_values = true,
        required = false
    )]
    pub smtp_url: String,
    /// 差出人。`carabiner <noreply@carabiner.example>` のように書く。
    #[arg(long, env = "CARABINER_MAIL_FROM", required = false)]
    pub mail_from: lettre::message::Mailbox,
}

pub struct SmtpMailer {
    transport: lettre::AsyncSmtpTransport<lettre::Tokio1Executor>,
    from: lettre::message::Mailbox,
    origin: String,
    host: String,
}

impl SmtpMailer {
    /// 設定の形だけを確かめる。サーバーには接続しない。
    pub fn new(config: &MailConfig, origin: &str, host: &str) -> Result<Self, crate::BoxError> {
        let transport =
            lettre::AsyncSmtpTransport::<lettre::Tokio1Executor>::from_url(&config.smtp_url)?;
        let own_name = lettre::transport::smtp::extension::ClientId::Domain(host.to_owned());
        Ok(Self {
            transport: transport.hello_name(own_name).build(),
            from: config.mail_from.clone(),
            origin: origin.to_owned(),
            host: host.to_owned(),
        })
    }
}

impl carabiner_domain::port::Mailer for SmtpMailer {
    fn send<'a>(
        &'a self,
        mail: &'a carabiner_domain::Mail,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), Failure>> + Send + 'a>> {
        let Self { origin, host, .. } = self;
        let (subject, body) = match &mail.content {
            MailContent::ConfirmAddress(token) => (
                "メールアドレスの確認",
                format!(
                    "{host} への登録の申請を受け付けました。\n\
                    次のページを開いて、メールアドレスの確認を終えてください。\n\n\
                    {origin}/register/{}\n\n\
                    24 時間以内に確認しないと、申請は取り消されます。\n\
                    申請した覚えがなければ、このメールを無視してください。\n",
                    token.as_str(),
                ),
            ),
            MailContent::Approved(username) => (
                "登録が承認されました",
                format!(
                    "{host} への登録が承認されました。\n\
                    ユーザー名 {} と、申請のときに決めたパスワードでログインできます。\n\n\
                    {origin}/login\n",
                    username.as_str(),
                ),
            ),
            MailContent::Rejected(username) => (
                "登録は承認されませんでした",
                format!(
                    "{host} へのユーザー名 {} での登録は、承認されませんでした。\n\
                    申請の内容とメールアドレスは、サーバーから消しました。\n",
                    username.as_str(),
                ),
            ),
        };
        Box::pin(async move {
            let message = lettre::Message::builder()
                .from(self.from.clone())
                .to(mail.to.as_str().parse().map_err(Failure::new)?)
                .subject(format!("{subject}（{host}）"))
                .header(lettre::message::header::ContentType::TEXT_PLAIN)
                .body(body)
                .map_err(Failure::new)?;
            self.transport.send(message).await.map_err(Failure::new)?;
            Ok(())
        })
    }
}
