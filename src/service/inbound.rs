//! Replies by email. Every member gets a private address per thread
//! (`forum+TOKEN@example.org`) in digests and follow emails, and one per
//! board for starting threads. The app polls one IMAP mailbox, turns each
//! message into a post (waiting for the next delivery like any other), and
//! answers with a short confirmation or the reason it couldn't.
//!
//! A message is accepted only when its token is known AND it comes from that
//! member's own address. Automatic mail (out-of-office, bounces) is ignored.

use super::email_tokens;
use super::members::{self, Member};
use super::uploads::{self, Kind};
use super::{App, AppError, Email, Result, posts};
use crate::domain::reply;
use crate::i18n::trf;
use chrono::{DateTime, Utc};
use mail_parser::MessageParser;

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Became a waiting post.
    Posted { post_id: i64 },
    /// Not for us, or not something to answer (no token, automatic mail).
    Ignored(&'static str),
    /// For us, but refused; the sender was told why.
    Refused(String),
}

/// The plus-address tokens a message was sent to.
fn tokens(msg: &mail_parser::Message<'_>, base_local: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut take = |addr: &str| {
        let addr = addr.trim().trim_matches(['<', '>']).to_lowercase();
        if let Some((local, _)) = addr.split_once('@')
            && let Some((l, t)) = local.split_once('+')
            && l == base_local
            && !t.is_empty()
            && !out.contains(&t.to_string())
        {
            out.push(t.to_string());
        }
    };
    for list in [msg.to(), msg.cc()].into_iter().flatten() {
        // Every mailbox, members of groups included.
        for a in list.mailboxes() {
            if let Some(addr) = a.address() {
                take(addr);
            }
        }
    }
    for name in ["Delivered-To", "X-Original-To", "Envelope-To"] {
        for h in msg.headers().all(name) {
            if let Some(t) = h.value().as_text() {
                take(t);
            }
        }
    }
    out
}

fn is_automatic(msg: &mail_parser::Message<'_>) -> bool {
    let header = |n: &str| {
        msg.headers()
            .value(n)
            .and_then(|h| h.as_text())
            .map(|s| s.trim().to_lowercase())
    };
    header("Auto-Submitted").is_some_and(|v| v != "no")
        || header("Precedence").is_some_and(|v| matches!(v.as_str(), "bulk" | "list" | "junk"))
        || header("X-Autoreply").is_some()
        || header("X-Autorespond").is_some()
        || msg
            .return_address()
            .is_some_and(|r| r.trim().is_empty() || r == "<>")
}

async fn tell(app: &App, to: &str, subject: &str, text: String) {
    let email = Email {
        to: to.to_string(),
        subject: subject.to_string(),
        text,
        ..Default::default()
    };
    if let Err(e) = app.send_mail(email).await {
        tracing::warn!("couldn't answer an emailed post: {e:#}");
    }
}

/// Handles one raw message.
pub async fn process(app: &App, raw: &[u8], now: DateTime<Utc>) -> Result<Outcome> {
    let Some(incoming) = app.cfg.mail.as_ref().and_then(|m| m.incoming.as_ref()) else {
        return Ok(Outcome::Ignored("incoming mail is not configured"));
    };
    let base_local = incoming
        .address
        .split_once('@')
        .map(|(l, _)| l.to_string())
        .unwrap_or_default();
    let Some(msg) = MessageParser::default().parse(raw) else {
        return Ok(Outcome::Ignored("unparseable message"));
    };
    if is_automatic(&msg) {
        return Ok(Outcome::Ignored("automatic message"));
    }
    let from = msg
        .from()
        .and_then(|f| f.first())
        .and_then(|a| a.address())
        .map(|a| a.trim().to_lowercase())
        .unwrap_or_default();
    let mut found = None;
    for t in tokens(&msg, &base_local) {
        if let Some(tok) = email_tokens::find(app, &t).await? {
            found = Some(tok);
            break;
        }
    }
    let Some(tok) = found else {
        return Ok(Outcome::Ignored("no known address token"));
    };
    let member = members::get(app, tok.member_id).await?;
    if from != member.email.to_lowercase() {
        // Someone else used a member's address: don't tell anyone anything.
        tracing::warn!(
            "an emailed post for member {} came from another address",
            member.id
        );
        return Ok(Outcome::Ignored("sender is not the token's member"));
    }
    if !member.is_active() {
        return Ok(Outcome::Ignored("member is not active"));
    }

    let text = msg.body_text(0).map(|t| t.to_string()).unwrap_or_default();
    let mut body = reply::extract(&text);
    let subject = msg.subject().unwrap_or("").to_string();

    let result = match tok.kind.as_str() {
        "reply" => {
            let thread_id = tok.thread_id.unwrap_or(0);
            match posts::get_thread(app, thread_id).await {
                Ok(t) if t.visible_to(&member) => {
                    match post_with_images(app, &member, &msg, &mut body, |app, m, b| {
                        Box::pin(async move { posts::reply_now(app, m, thread_id, &b, now).await })
                    })
                    .await
                    {
                        Ok((p, eta)) => Ok((p, eta, t.title)),
                        Err(e) => Err(e),
                    }
                }
                _ => Err(AppError::Invalid("That thread no longer exists.".into())),
            }
        }
        "new" => {
            let board_id = tok.board_id.unwrap_or(0);
            let title = reply::clean_subject(&subject);
            if title.is_empty() {
                Err(AppError::Invalid(
                    "A new thread needs a title: put it in the email's subject.".into(),
                ))
            } else {
                let full = text.trim().to_string();
                let mut b = reply::extract(&full);
                if b.is_empty() {
                    b = full;
                }
                body = b;
                match post_with_images(app, &member, &msg, &mut body, |app, m, b| {
                    let title = title.clone();
                    Box::pin(async move {
                        let (_, p) =
                            posts::new_thread(app, m, board_id, &title, &b, true, now).await?;
                        let eta = posts::delivery_eta(app, m, now).await?;
                        Ok((p, eta))
                    })
                })
                .await
                {
                    Ok((p, eta)) => Ok((p, eta, title)),
                    Err(e) => Err(e),
                }
            }
        }
        _ => return Ok(Outcome::Ignored("not a posting address")),
    };

    let s = super::settings::load(app).await?;
    let l = member.lang(s.language);
    match result {
        Ok((p, eta, title)) => {
            // Batches, or the member's own hold: it waits a while.
            let text = if eta > now {
                let when = crate::i18n::slot(l, eta, now, app.cfg.tz);
                trf(
                    l,
                    "Your post in \"{}\" on {} arrived. It will be delivered {}.\nUntil then you can edit or withdraw it: {}\n",
                    &[
                        &title,
                        &s.instance_name,
                        &when,
                        &app.cfg.url(&format!("/p/{}/edit", p.id)),
                    ],
                )
            } else {
                trf(
                    l,
                    "Your post in \"{}\" is on {} now:\n{}\n\nYou can edit it there.\n",
                    &[
                        &title,
                        &s.instance_name,
                        &app.cfg.url(&format!("/t/{}#p-{}", p.thread_id, p.id)),
                    ],
                )
            };
            tell(app, &member.email, &trf(l, "Received: {}", &[&title]), text).await;
            Ok(Outcome::Posted { post_id: p.id })
        }
        Err(AppError::Invalid(reason)) | Err(AppError::Forbidden(reason)) => {
            tell(
                app,
                &member.email,
                &trf(l, "Not posted: {}", &[&reply::clean_subject(&subject)]),
                trf(
                    l,
                    "Your email to {} couldn't be posted: {}\n\nNothing was published. You can also write on the forum: {}\n",
                    &[&s.instance_name, &crate::i18n::msgl(l, &reason), &app.cfg.base_url],
                ),
            )
            .await;
            Ok(Outcome::Refused(reason))
        }
        Err(e) => Err(e),
    }
}

type PostFut<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<(posts::Post, DateTime<Utc>)>> + Send + 'a>,
>;

/// Creates the post, then stores attached images and adds them to its text.
async fn post_with_images<'a, F>(
    app: &'a App,
    m: &'a Member,
    msg: &mail_parser::Message<'_>,
    body: &mut String,
    create: F,
) -> Result<(posts::Post, DateTime<Utc>)>
where
    F: FnOnce(&'a App, &'a Member, String) -> PostFut<'a>,
{
    let images: Vec<Vec<u8>> = msg
        .attachments()
        .filter(|a| {
            a.content_type()
                .is_some_and(|ct| ct.ctype().eq_ignore_ascii_case("image"))
        })
        // Transfer-decoded (base64 or quoted-printable) bytes.
        .map(|a| a.decoded().into_owned())
        .take(10)
        .collect();
    if body.trim().is_empty() && images.is_empty() {
        return Err(AppError::Invalid("The email had no text to post.".into()));
    }
    if body.trim().is_empty() {
        body.push_str("(image)");
    }
    let (p, eta) = create(app, m, body.clone()).await?;
    let mut text = p.body_md.clone();
    let mut added = false;
    for bytes in images {
        match uploads::store(
            app,
            m,
            Some(p.id),
            bytes,
            Kind::Post {
                full_quality: false,
            },
            app.now(),
        )
        .await
        {
            Ok(u) => {
                text = format!("{}\n\n![](/uploads/{})", text.trim_end(), u.id);
                added = true;
            }
            Err(e) => tracing::info!("an emailed image was skipped: {e}"),
        }
    }
    if added {
        // Unless it was edited or deleted while the images were worked on.
        sqlx::query(
            "UPDATE posts SET body_md = ? WHERE id = ? AND body_md = ? AND status != 'deleted'",
        )
        .bind(&text)
        .bind(p.id)
        .bind(&p.body_md)
        .execute(&app.db)
        .await?;
    }
    Ok((posts::get_post(app, p.id).await?, eta))
}

// ---------------------------------------------------------------- IMAP polling

pub const POLL: std::time::Duration = std::time::Duration::from_secs(60);

/// Fetches and handles unread messages once. Each handled message is
/// deleted from the mailbox, so it is never posted twice.
pub async fn poll_once(app: &App) -> anyhow::Result<usize> {
    use anyhow::Context;
    use futures::TryStreamExt;
    let Some(cfg) = app.cfg.mail.as_ref().and_then(|m| m.incoming.clone()) else {
        return Ok(0);
    };
    let tcp = tokio::net::TcpStream::connect((cfg.imap_host.as_str(), cfg.imap_port))
        .await
        .with_context(|| format!("connecting to {}:{}", cfg.imap_host, cfg.imap_port))?;
    let mut roots = tokio_rustls::rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // ring keeps the binary static; its lack of post-quantum key exchange is fine here.
    #[allow(deprecated)]
    let tls_cfg = tokio_rustls::rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let name = tokio_rustls::rustls::pki_types::ServerName::try_from(cfg.imap_host.clone())?;
    let tls = tokio_rustls::TlsConnector::from(std::sync::Arc::new(tls_cfg))
        .connect(name, tcp)
        .await
        .context("TLS with the IMAP server")?;
    let mut client = async_imap::Client::new(tls);
    client
        .read_response()
        .await
        .context("no IMAP greeting")?
        .context("reading the IMAP greeting")?;
    let mut session = client
        .login(&cfg.username, &cfg.password)
        .await
        .map_err(|(e, _)| e)
        .context("IMAP login")?;
    session.select(&cfg.mailbox).await?;
    let uids = session.uid_search("UNSEEN").await?;
    let mut handled = 0;
    for uid in uids {
        let fetches: Vec<_> = session
            .uid_fetch(uid.to_string(), "BODY.PEEK[]")
            .await?
            .try_collect()
            .await?;
        for f in &fetches {
            if let Some(raw) = f.body() {
                match process(app, raw, app.now()).await {
                    Ok(o) => tracing::info!("incoming email: {o:?}"),
                    Err(e) => tracing::error!("incoming email failed: {e:#}"),
                }
                handled += 1;
            }
        }
        let _: Vec<_> = session
            .uid_store(uid.to_string(), "+FLAGS (\\Seen \\Deleted)")
            .await?
            .try_collect()
            .await?;
    }
    if handled > 0 {
        let _: Vec<_> = session.expunge().await?.try_collect().await?;
    }
    session.logout().await?;
    Ok(handled)
}

pub async fn run(app: App) {
    if app
        .cfg
        .mail
        .as_ref()
        .and_then(|m| m.incoming.as_ref())
        .is_none()
    {
        return;
    }
    tracing::info!("checking for emailed posts every {} s", POLL.as_secs());
    loop {
        let round = app.clone();
        let work = async move {
            let result = poll_once(&round).await;
            round.jobs.inbox.record(&result, round.now());
            result.map(|_| ())
        };
        let what = "checking the reply mailbox";
        crate::scheduler::guarded(&app, |j| &j.inbox, what, work).await;
        tokio::time::sleep(POLL).await;
    }
}
