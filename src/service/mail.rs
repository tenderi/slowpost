//! Outgoing email: sign-in links and digests. Without a `[mail]` section in
//! the config, messages go to the log, which is enough to try the forum out.

use crate::config::{MailConfig, Security};
use anyhow::Context;
use async_trait::async_trait;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Email {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    /// Where replies go, e.g. a thread's reply-by-email address.
    pub reply_to: Option<String>,
    /// One-click unsubscribe URL (RFC 8058), for digests and follow emails.
    pub unsubscribe: Option<String>,
}

#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send(&self, email: Email) -> anyhow::Result<()>;
}

/// Writes each message to the log instead of sending it.
pub struct LogMailer;

#[async_trait]
impl Mailer for LogMailer {
    async fn send(&self, e: Email) -> anyhow::Result<()> {
        tracing::warn!(
            "no [mail] in the config, so this email was not sent.\nTo: {}\nSubject: {}\n\n{}",
            e.to,
            e.subject,
            e.text
        );
        Ok(())
    }
}

/// Keeps messages in memory (tests).
#[derive(Default)]
pub struct FakeMailer {
    pub sent: Mutex<Vec<Email>>,
    pub fail: Mutex<bool>,
}

impl FakeMailer {
    pub fn take(&self) -> Vec<Email> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }
}

#[async_trait]
impl Mailer for FakeMailer {
    async fn send(&self, e: Email) -> anyhow::Result<()> {
        if *self.fail.lock().unwrap() {
            anyhow::bail!("mail relay unreachable");
        }
        self.sent.lock().unwrap().push(e);
        Ok(())
    }
}

/// How long sending one email may take.
const SEND_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

pub struct SmtpMailer {
    transport: lettre::AsyncSmtpTransport<lettre::Tokio1Executor>,
    from: lettre::message::Mailbox,
}

impl SmtpMailer {
    pub fn new(cfg: &MailConfig) -> anyhow::Result<SmtpMailer> {
        use lettre::AsyncSmtpTransport as T;
        use lettre::transport::smtp::authentication::Credentials;
        let mut b = match cfg.security {
            Security::Tls => T::<lettre::Tokio1Executor>::relay(&cfg.smtp_host)?,
            Security::Starttls => T::<lettre::Tokio1Executor>::starttls_relay(&cfg.smtp_host)?,
            Security::None => T::<lettre::Tokio1Executor>::builder_dangerous(&cfg.smtp_host),
        }
        .port(cfg.smtp_port)
        .timeout(Some(std::time::Duration::from_secs(30)));
        if !cfg.smtp_username.is_empty() {
            b = b.credentials(Credentials::new(
                cfg.smtp_username.clone(),
                cfg.smtp_password.clone(),
            ));
        }
        Ok(SmtpMailer {
            transport: b.build(),
            from: cfg.from.parse().context("mail.from")?,
        })
    }
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send(&self, e: Email) -> anyhow::Result<()> {
        use lettre::AsyncTransport;
        use lettre::message::{MultiPart, SinglePart, header::ContentType};
        let mut b = lettre::Message::builder()
            .from(self.from.clone())
            .to(e.to.parse().context("recipient address")?)
            .subject(e.subject);
        if let Some(r) = &e.reply_to {
            b = b.reply_to(r.parse().context("reply-to address")?);
        }
        if let Some(u) = &e.unsubscribe {
            b = b
                .header(ListUnsubscribe(format!("<{u}>")))
                .header(ListUnsubscribePost);
        }
        let msg = match e.html {
            Some(html) => b.multipart(
                MultiPart::alternative()
                    .singlepart(
                        SinglePart::builder()
                            .header(ContentType::TEXT_PLAIN)
                            .body(e.text),
                    )
                    .singlepart(
                        SinglePart::builder()
                            .header(ContentType::TEXT_HTML)
                            .body(html),
                    ),
            )?,
            None => b.header(ContentType::TEXT_PLAIN).body(e.text)?,
        };
        // The transport's own limit covers only the connecting. A server that
        // goes quiet later would hold up the scheduler for good.
        tokio::time::timeout(SEND_WAIT, self.transport.send(msg))
            .await
            .context("the mail server stopped answering")??;
        Ok(())
    }
}

#[derive(Clone)]
struct ListUnsubscribe(String);

impl lettre::message::header::Header for ListUnsubscribe {
    fn name() -> lettre::message::header::HeaderName {
        lettre::message::header::HeaderName::new_from_ascii_str("List-Unsubscribe")
    }
    fn parse(s: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(ListUnsubscribe(s.to_string()))
    }
    fn display(&self) -> lettre::message::header::HeaderValue {
        lettre::message::header::HeaderValue::new(Self::name(), self.0.clone())
    }
}

#[derive(Clone)]
struct ListUnsubscribePost;

impl lettre::message::header::Header for ListUnsubscribePost {
    fn name() -> lettre::message::header::HeaderName {
        lettre::message::header::HeaderName::new_from_ascii_str("List-Unsubscribe-Post")
    }
    fn parse(_: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(ListUnsubscribePost)
    }
    fn display(&self) -> lettre::message::header::HeaderValue {
        lettre::message::header::HeaderValue::new(Self::name(), "List-Unsubscribe=One-Click".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that takes the connection and then says nothing. The clock
    /// jumps ahead whenever everyone is waiting.
    #[tokio::test(start_paused = true)]
    async fn a_silent_mail_server_is_given_up_on() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut c = cfg(Security::None);
        c.smtp_host = "127.0.0.1".into();
        c.smtp_port = server.local_addr().unwrap().port();
        let mailer = SmtpMailer::new(&c).unwrap();
        let quiet = async {
            let _held = server.accept().await;
            std::future::pending::<()>().await
        };
        let sent = mailer.send(Email {
            to: "anna@example.org".into(),
            subject: "Hi".into(),
            text: "Hi".into(),
            ..Default::default()
        });
        tokio::select! {
            r = sent => assert!(r.is_err()),
            () = quiet => unreachable!(),
            () = tokio::time::sleep(2 * SEND_WAIT) => panic!("still waiting"),
        }
    }

    fn cfg(security: Security) -> MailConfig {
        MailConfig {
            from: "Forum <forum@example.org>".into(),
            smtp_host: "smtp.example.org".into(),
            smtp_port: 587,
            smtp_username: "u".into(),
            smtp_password: "p".into(),
            security,
            incoming: None,
            bounce_secret: None,
        }
    }

    #[tokio::test]
    async fn builds_transports_and_fakes() {
        for s in [Security::Tls, Security::Starttls, Security::None] {
            assert!(SmtpMailer::new(&cfg(s)).is_ok());
        }
        let mut bad = cfg(Security::Tls);
        bad.from = "not an address".into();
        assert!(SmtpMailer::new(&bad).is_err());

        let f = FakeMailer::default();
        let e = Email {
            to: "a@b.c".into(),
            subject: "s".into(),
            text: "t".into(),
            ..Default::default()
        };
        f.send(e.clone()).await.unwrap();
        assert_eq!(f.take(), vec![e.clone()]);
        *f.fail.lock().unwrap() = true;
        assert!(f.send(e.clone()).await.is_err());
        LogMailer.send(e).await.unwrap();
    }
}
