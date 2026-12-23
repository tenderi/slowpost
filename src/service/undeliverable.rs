//! Addresses that mail can't or mustn't go to, as reported by the mail
//! service. Digests, follow emails and reminders skip them, because a sender
//! who keeps writing to dead addresses ends up in everyone's spam folder.
//! Emails someone has just asked for (sign-in and confirmation links) still
//! go out: a wrong report must not lock anyone out.

use super::members::{self, Member};
use super::{App, Email, Result, settings};
use crate::db::ts;
use crate::domain::ses::{Notice, Report};
use crate::i18n::trf;
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Stopped {
    pub email: String,
    /// "bounce" or "complaint".
    pub reason: String,
    pub detail: String,
    pub at: String,
}

impl Stopped {
    pub fn complaint(&self) -> bool {
        self.reason == "complaint"
    }
}

const CONFIRM: &str = "ses_confirm_url";

/// Whether `given` is the secret in the address the reports are sent to.
pub fn is_secret(app: &App, given: &str) -> bool {
    let secret = app.cfg.mail.as_ref().and_then(|m| m.bounce_secret.as_ref());
    // Comparing hashes tells nothing about the secret through its timing.
    secret.is_some_and(|s| super::sha256_hex(s) == super::sha256_hex(given))
}

pub async fn receive(app: &App, notice: Notice, now: DateTime<Utc>) -> Result<()> {
    match notice {
        Notice::Confirm { url } => {
            tracing::warn!("Amazon SNS asks to confirm the bounce reports: see Admin, Members");
            settings::set_state(app, CONFIRM, &url).await?;
        }
        Notice::Stop(reports) => {
            confirmed(app).await?;
            for r in reports {
                stop(app, &r, now).await?;
            }
        }
        // Even SNS's own greeting shows that the reports arrive.
        Notice::Nothing => confirmed(app).await?,
    }
    Ok(())
}

async fn confirmed(app: &App) -> Result<()> {
    if confirm_url(app).await?.is_some() {
        settings::set_state(app, CONFIRM, "").await?;
    }
    Ok(())
}

/// The link that turns the reports on, while Amazon waits for it.
pub async fn confirm_url(app: &App) -> Result<Option<String>> {
    let url = settings::get_state(app, CONFIRM).await?;
    Ok(url.filter(|u| !u.is_empty()))
}

/// Stops mail to an address, and tells the admins the first time.
async fn stop(app: &App, r: &Report, now: DateTime<Utc>) -> Result<()> {
    // Someone who mistyped their address while joining isn't a member, and
    // nothing is kept about them.
    let Some(m) = members::by_email(app, &r.email).await? else {
        return Ok(());
    };
    let reason = if r.complaint { "complaint" } else { "bounce" };
    let added = sqlx::query(
        "INSERT INTO undeliverable (email, reason, detail, at) VALUES (?, ?, ?, ?)
         ON CONFLICT (email) DO NOTHING",
    )
    .bind(&m.email)
    .bind(reason)
    .bind(&r.detail)
    .bind(ts(now))
    .execute(&app.db)
    .await?;
    if added.rows_affected() == 0 {
        if r.complaint {
            // The weightier of the two: signing in doesn't undo it.
            sqlx::query("UPDATE undeliverable SET reason = 'complaint' WHERE email = ?")
                .bind(&m.email)
                .execute(&app.db)
                .await?;
        }
        return Ok(());
    }
    tracing::warn!("mail to member {} stopped: {reason}", m.id);
    if m.is_active() {
        tell_admins(app, &m, r).await?;
    }
    Ok(())
}

async fn tell_admins(app: &App, about: &Member, r: &Report) -> Result<()> {
    let s = settings::load(app).await?;
    for admin in members::list(app).await? {
        if !admin.is_admin()
            || !admin.is_active()
            || admin.id == about.id
            || get(app, &admin).await?.is_some()
        {
            continue;
        }
        let l = admin.lang(s.language);
        let link = app.cfg.url("/admin/members");
        let text = if r.complaint {
            trf(
                l,
                "Hello {},\n\nAn email to {} was marked as spam, so the forum no longer sends them digests, follow emails or reminders. They see a note about it on the forum and can start the emails again there.\n\n{}\n",
                &[&admin.display_name, &about.display_name, &link],
            )
        } else {
            trf(
                l,
                "Hello {},\n\nEmail to {} comes back, so the forum no longer sends them digests, follow emails or reminders. They see a note about it on the forum. If they don't visit, ask them some other way for an address that works.\n\nWhat the other mail server said: {}\n\n{}\n",
                &[
                    &admin.display_name,
                    &about.display_name,
                    &if r.detail.is_empty() { "-" } else { &r.detail },
                    &link,
                ],
            )
        };
        let email = Email {
            to: admin.email.clone(),
            subject: trf(l, "Email to {} doesn't arrive", &[&about.display_name]),
            text,
            ..Default::default()
        };
        if let Err(e) = app.mailer.send(email).await {
            tracing::warn!("couldn't tell admin {} about a bounce: {e:#}", admin.id);
        }
    }
    Ok(())
}

/// Why mail to this member's address has stopped, if it has.
pub async fn get(app: &App, m: &Member) -> Result<Option<Stopped>> {
    Ok(
        sqlx::query_as("SELECT email, reason, detail, at FROM undeliverable WHERE email = ?")
            .bind(&m.email)
            .fetch_optional(&app.db)
            .await?,
    )
}

pub async fn all(app: &App) -> Result<Vec<Stopped>> {
    Ok(
        sqlx::query_as("SELECT email, reason, detail, at FROM undeliverable ORDER BY at")
            .fetch_all(&app.db)
            .await?,
    )
}

/// Mail to the member's address may go out again. If it still doesn't
/// arrive, the next report stops it again.
pub async fn resume(app: &App, m: &Member) -> Result<()> {
    sqlx::query("DELETE FROM undeliverable WHERE email = ?")
        .bind(&m.email)
        .execute(&app.db)
        .await?;
    Ok(())
}
