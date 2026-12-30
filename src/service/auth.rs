//! Invitations, passwordless sign-in by emailed link, and sessions. Only
//! SHA-256 hashes of tokens are stored, so a copy of the database can't be
//! used to sign in or to join.

use super::alter_egos;
use super::members::{self, Member};
use super::{App, AppError, Email, Result, forbidden, invalid, random_token, settings, sha256_hex};
use crate::db::{parse_ts, ts};
use crate::domain::text;
use crate::i18n::trf;
use chrono::{DateTime, Duration, Utc};

pub const LOGIN_TTL: Duration = Duration::minutes(20);
pub const JOIN_TTL: Duration = Duration::hours(24);
/// At most this many sign-in emails per member per window.
pub const LOGIN_RATE_MAX: i64 = 5;
pub const LOGIN_RATE_WINDOW: Duration = Duration::hours(1);
pub const INVITE_TTL: Duration = Duration::days(7);
/// How long before an unused invite expires its inviter hears about it.
pub const INVITE_REMINDER: Duration = Duration::days(1);
pub const SESSION_TTL: Duration = Duration::days(90);

// ---------------------------------------------------------------- invites

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Invite {
    pub id: i64,
    pub created_by: Option<i64>,
    pub role: String,
    pub created_at: String,
    pub expires_at: String,
    pub used_by: Option<i64>,
    pub revoked_at: Option<String>,
}

impl Invite {
    pub fn is_open(&self, now: DateTime<Utc>) -> bool {
        self.used_by.is_none() && self.revoked_at.is_none() && parse_ts(&self.expires_at) > now
    }
}

macro_rules! invite_cols {
    () => {
        "id, created_by, role, created_at, expires_at, used_by, revoked_at"
    };
}

pub fn invite_url(app: &App, raw: &str) -> String {
    app.cfg.url(&format!("/invite/{raw}"))
}

/// A new single-use invite. `by` is None for one made on the command line.
/// Returns the invite and its raw token, which is shown once and never stored.
pub async fn create_invite(
    app: &App,
    by: Option<&Member>,
    role: &str,
    now: DateTime<Utc>,
) -> Result<(Invite, String)> {
    if let Some(m) = by {
        if role == "admin" && !m.is_admin() {
            return forbidden("Only admins can invite admins.");
        }
        let quota = settings::load(app).await?.invite_quota;
        if quota > 0 && !m.is_admin() {
            let open = open_invites(app, m, now).await?.len() as i64;
            if open >= quota {
                return invalid(format!(
                    "You have {open} open invite(s), the most this forum allows. Revoke one or wait for it to be used."
                ));
            }
        }
    }
    let raw = random_token();
    let mut tx = crate::db::begin(&app.db).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO invites (token_hash, created_by, role, created_at, expires_at) VALUES (?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(sha256_hex(&raw))
    .bind(by.map(|m| m.id))
    .bind(role)
    .bind(ts(now))
    .bind(ts(now + INVITE_TTL))
    .fetch_one(&mut *tx)
    .await?;
    if let Some(m) = by
        && role == "admin"
    {
        let what = super::moderation::action::INVITE_ADMIN;
        super::moderation::record(&mut tx, now, m, what, Default::default(), "").await?;
    }
    tx.commit().await?;
    let inv = sqlx::query_as(concat!(
        "SELECT ",
        invite_cols!(),
        " FROM invites WHERE id = ?"
    ))
    .bind(id)
    .fetch_one(&app.db)
    .await?;
    Ok((inv, raw))
}

pub async fn open_invites(app: &App, m: &Member, now: DateTime<Utc>) -> Result<Vec<Invite>> {
    let all: Vec<Invite> = sqlx::query_as(concat!("SELECT ", invite_cols!(), " FROM invites WHERE created_by = ? AND used_by IS NULL AND revoked_at IS NULL ORDER BY id DESC"))
    .bind(m.id)
    .fetch_all(&app.db)
    .await?;
    Ok(all.into_iter().filter(|i| i.is_open(now)).collect())
}

/// Open invites that make admins and somebody else made, with the maker's
/// name, for admins to see. None for one made on the command line.
pub async fn others_admin_invites(
    app: &App,
    admin: &Member,
    now: DateTime<Utc>,
) -> Result<Vec<(Invite, Option<String>)>> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    let all: Vec<Invite> = sqlx::query_as(concat!(
        "SELECT ",
        invite_cols!(),
        " FROM invites WHERE role = 'admin' AND created_by IS NOT ?",
        " AND used_by IS NULL AND revoked_at IS NULL ORDER BY id DESC"
    ))
    .bind(admin.id)
    .fetch_all(&app.db)
    .await?;
    let mut out = Vec::new();
    for i in all.into_iter().filter(|i| i.is_open(now)) {
        let by = match i.created_by {
            Some(id) => Some(members::get(app, id).await?.display_name),
            None => None,
        };
        out.push((i, by));
    }
    Ok(out)
}

pub async fn revoke_invite(app: &App, me: &Member, id: i64, now: DateTime<Utc>) -> Result<()> {
    let n = sqlx::query(
        "UPDATE invites SET revoked_at = ? WHERE id = ? AND (created_by = ? OR ?) AND used_by IS NULL AND revoked_at IS NULL",
    )
    .bind(ts(now))
    .bind(id)
    .bind(me.id)
    .bind(me.is_admin())
    .execute(&app.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// An invite `i` that is due a reminder, with ?1 = now and ?2 = now plus
/// `INVITE_REMINDER`.
macro_rules! remind_due {
    () => {
        "i.used_by IS NULL AND i.revoked_at IS NULL AND i.reminded_at IS NULL
         AND i.expires_at > ?1 AND i.expires_at <= ?2
         AND EXISTS (SELECT 1 FROM members m WHERE m.id = i.created_by AND m.status = 'active')"
    };
}

/// Tells each inviter, once, that invites of theirs expire within
/// `INVITE_REMINDER` unused, so they can nudge the person while the link
/// still works. The link itself can't be included: only its hash is
/// stored. Invites made on the command line have no one to tell, and
/// members who are no longer active aren't written to.
///
/// Each inviter's invites are claimed just before their email, by one
/// conditional update that checks everything again at the clock's current
/// time: an earlier email can take a while, and meanwhile an invite can be
/// used or revoked, or its maker suspended. Claiming before sending means
/// a mail failure is logged once and not retried. Returns the number of
/// emails sent.
pub async fn remind_unused_invites(app: &App, now: DateTime<Utc>) -> Result<usize> {
    let inviters: Vec<i64> = sqlx::query_scalar(concat!(
        "SELECT DISTINCT i.created_by FROM invites i WHERE ",
        remind_due!(),
        " ORDER BY i.created_by"
    ))
    .bind(ts(now))
    .bind(ts(now + INVITE_REMINDER))
    .fetch_all(&app.db)
    .await?;
    if inviters.is_empty() {
        return Ok(0);
    }
    let s = settings::load(app).await?;
    let mut sent = 0;
    for member_id in inviters {
        let Some(_busy) = app.outbox.begin() else {
            break;
        };
        let m = members::get(app, member_id).await?;
        if super::undeliverable::get(app, &m).await?.is_some() {
            continue;
        }
        let at = app.now().max(now);
        let mut claimed: Vec<(String, String)> = sqlx::query_as(concat!(
            "UPDATE invites AS i SET reminded_at = ?1 WHERE i.created_by = ?3 AND ",
            remind_due!(),
            " RETURNING created_at, expires_at"
        ))
        .bind(ts(at))
        .bind(ts(at + INVITE_REMINDER))
        .bind(member_id)
        .fetch_all(&app.db)
        .await?;
        if claimed.is_empty() {
            continue;
        }
        claimed.sort_by(|a, b| a.1.cmp(&b.1));
        let lang = m.lang(s.language);
        let link = app.cfg.url("/invites");
        let when = |t: &str| crate::i18n::when(lang, parse_ts(t), at, app.cfg.tz);
        let text = match claimed.as_slice() {
            [(made, expires)] => trf(
                lang,
                "Hello {},\n\nThe invite you made on {} hasn't been used yet. It stops working on {}.\n\nIf the person you meant it for still wants to join, remind them to open the link before then. The forum doesn't keep the link, so if they've lost it, make a new invite:\n{}\n",
                &[&m.display_name, &when(made), &when(expires), &link],
            ),
            many => trf(
                lang,
                "Hello {},\n\n{} of your invites haven't been used yet. The first of them stops working on {}.\n\nIf the people you meant them for still want to join, remind them to open their links soon. The forum doesn't keep the links, so if one is lost, make a new invite:\n{}\n",
                &[&m.display_name, &many.len(), &when(&many[0].1), &link],
            ),
        };
        let email = Email {
            to: m.email.clone(),
            subject: trf(lang, "Your invite to {} expires soon", &[&s.instance_name]),
            text,
            ..Default::default()
        };
        match app.send_mail(email).await {
            Ok(()) => sent += 1,
            Err(e) => tracing::warn!("couldn't remind member {member_id} about an invite: {e:#}"),
        }
    }
    Ok(sent)
}

/// The invite behind a raw token, if it can still be used.
pub async fn check_invite(app: &App, raw: &str, now: DateTime<Utc>) -> Result<Invite> {
    let inv: Option<Invite> = sqlx::query_as(concat!(
        "SELECT ",
        invite_cols!(),
        " FROM invites WHERE token_hash = ?"
    ))
    .bind(sha256_hex(raw))
    .fetch_optional(&app.db)
    .await?;
    match inv {
        Some(i) if i.is_open(now) => Ok(i),
        Some(_) => forbidden(
            "This invite has expired or was used already. Ask the person who sent it for a new one.",
        ),
        None => forbidden("This invite link isn't valid. Check that you copied all of it."),
    }
}

/// Refuses a new account for an address that has one, unless its owner left
/// on their own: an invite brings them back (`members::may_come_back`).
fn taken<T>(status: &str) -> Result<T> {
    if status == "removed" {
        return invalid("Only an admin can let the account with that address back in. Ask one.");
    }
    invalid("That address already belongs to a member here. Sign in instead.")
}

/// Someone with an invite chose a name and gave their address: email them a
/// link that confirms the address and creates the account.
pub async fn start_join(
    app: &App,
    raw_invite: &str,
    email: &str,
    display_name: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let inv = check_invite(app, raw_invite, now).await?;
    let email = text::email(email).map_err(AppError::Invalid)?;
    let name = text::display_name(display_name).map_err(AppError::Invalid)?;
    // The answer depends on the name alone, never on whose the address is. So
    // the name of someone who has left is let through here, or they would be
    // told apart from everyone else when they come back; `redeem` checks it.
    if members::name_in_use(&mut *app.db.acquire().await?, &name, false).await? {
        return invalid(members::NAME_IN_USE);
    }
    // Not said to the one who asks: one invite could try out any number of
    // addresses. The email says it, to whoever has the address.
    let owner = members::by_email(app, &email).await?;
    let returning = owner.as_ref().is_some_and(members::may_come_back);
    // They get their account back, and its name with it.
    let name = match &owner {
        Some(o) if returning => o.display_name.clone(),
        _ => name,
    };
    let raw = random_token();
    // The address is the visitor's to choose, so an invite must not become a
    // way to mail strangers. Counting and inserting is one statement, so two
    // requests at once can't both take the last place.
    let added = sqlx::query(
        "INSERT INTO login_tokens (token_hash, purpose, invite_id, email, display_name, created_at, expires_at)
         SELECT ?1, 'join', ?2, ?3, ?4, ?5, ?6
         WHERE (SELECT count(*) FROM login_tokens WHERE invite_id = ?2 AND purpose = 'join' AND created_at > ?7) < ?8",
    )
    .bind(sha256_hex(&raw))
    .bind(inv.id)
    .bind(&email)
    .bind(&name)
    .bind(ts(now))
    .bind(ts(now + JOIN_TTL))
    .bind(ts(now - LOGIN_RATE_WINDOW))
    .bind(LOGIN_RATE_MAX)
    .execute(&app.db)
    .await?;
    if added.rows_affected() == 0 {
        return invalid("Too many confirmation emails. Try again in an hour.");
    }
    let s = settings::load(app).await?;
    let mail = match owner {
        Some(owner) if returning => come_back(&s, &owner, &login_url(app, &raw)),
        Some(owner) => already_here(app, &s, &owner),
        None => confirm_and_join(app, &s, email, &name, &login_url(app, &raw)).await?,
    };
    app.send_mail(mail)
        .await
        .map_err(|e| AppError::Other(e.context("sending the confirmation email")))
}

/// For a confirmed address whose chosen name can't be had.
pub const NAME_GONE: &str =
    "That name is already in use here. Open your invite again and choose another.";

/// The link that brings back someone who left on their own.
fn come_back(s: &settings::Settings, owner: &Member, url: &str) -> Email {
    let lang = owner.lang(s.language);
    Email {
        to: owner.email.clone(),
        subject: trf(lang, "Confirm your address to join {}", &[&s.instance_name]),
        text: trf(
            lang,
            "Hello {},\n\nOpen this link to come back to {}:\n\n{}\n\nYou get back the account you left, under the same name. The link works once, within 24 hours. If you weren't expecting this, you can ignore it.\n",
            &[&owner.display_name, &s.instance_name, &url],
        ),
        ..Default::default()
    }
}

/// For someone who uses an invite with an address that has an account.
fn already_here(app: &App, s: &settings::Settings, owner: &Member) -> Email {
    let lang = owner.lang(s.language);
    let text = if owner.status == "removed" {
        trf(
            lang,
            "Hello {},\n\nSomeone used an invite to {} with this address. It's the address of an account that only an admin can let back in.\n\nIf it was you, ask an admin to let you back in. If it wasn't, you can ignore this email.\n",
            &[&owner.display_name, &s.instance_name],
        )
    } else {
        trf(
            lang,
            "Hello {},\n\nSomeone used an invite to {} with this address. You're a member there already, so nothing changed.\n\nIf it was you, sign in here:\n{}\n\nIf it wasn't, you can ignore this email.\n",
            &[
                &owner.display_name,
                &s.instance_name,
                &app.cfg.url("/login"),
            ],
        )
    };
    Email {
        to: owner.email.clone(),
        subject: trf(lang, "Your address on {}", &[&s.instance_name]),
        text,
        ..Default::default()
    }
}

/// The link that confirms an address and creates the account.
async fn confirm_and_join(
    app: &App,
    s: &settings::Settings,
    email: String,
    name: &str,
    url: &str,
) -> Result<Email> {
    let lang = s.language;
    let mut text = trf(
        lang,
        "Hello {},\n\nOpen this link to confirm your address and join {}:\n\n{}\n\nThe link works once, within 24 hours. If you weren't expecting this, you can ignore it.\n",
        &[&name, &s.instance_name, &url],
    );
    if let Some(b) = settings::intro_board(app, s).await? {
        text.push('\n');
        text.push_str(&trf(
            lang,
            "Once you've joined, you're welcome to say hello to the others in {}:\n{}\n",
            &[&b.name, &app.cfg.url(&format!("/b/{}/new", b.slug))],
        ));
    }
    Ok(Email {
        to: email,
        subject: trf(lang, "Confirm your address to join {}", &[&s.instance_name]),
        text,
        ..Default::default()
    })
}

// ---------------------------------------------------------------- sign-in

pub fn login_url(app: &App, raw: &str) -> String {
    app.cfg.url(&format!("/login/{raw}"))
}

/// Emails a sign-in link to an active member. Says nothing about whether the
/// address belongs to anyone: the caller shows the same page either way.
pub async fn request_login(app: &App, email: &str, now: DateTime<Utc>) -> Result<()> {
    text::email(email).map_err(AppError::Invalid)?;
    let Some(m) = members::by_email(app, email)
        .await?
        .filter(Member::is_active)
    else {
        tracing::info!("sign-in requested for an address that isn't an active member");
        return Ok(());
    };
    let raw = random_token();
    // Someone typing a member's address over and over must not flood them,
    // nor use up the hour's links: whoever has none that still works gets one.
    // One statement, which also checks that the address is still theirs: a
    // change of address can land after the lookup above, and it cancels only
    // the links that exist by then.
    let added = sqlx::query(
        "INSERT INTO login_tokens (token_hash, purpose, member_id, created_at, expires_at)
         SELECT ?1, 'login', id, ?2, ?3 FROM members
         WHERE id = ?4 AND email = ?5 AND status = 'active'
           AND ((SELECT count(*) FROM login_tokens WHERE member_id = ?4 AND purpose = 'login' AND created_at > ?6) < ?7
             OR NOT EXISTS (SELECT 1 FROM login_tokens WHERE member_id = ?4 AND purpose = 'login'
                            AND used_at IS NULL AND expires_at > ?2))",
    )
    .bind(sha256_hex(&raw))
    .bind(ts(now))
    .bind(ts(now + LOGIN_TTL))
    .bind(m.id)
    .bind(&m.email)
    .bind(ts(now - LOGIN_RATE_WINDOW))
    .bind(LOGIN_RATE_MAX)
    .execute(&app.db)
    .await?;
    if added.rows_affected() == 0 {
        tracing::warn!(
            "no sign-in email for member {}: too many this hour, or their address just changed",
            m.id
        );
        return Ok(());
    }
    let s = settings::load(app).await?;
    let lang = m.lang(s.language);
    let url = login_url(app, &raw);
    app.send_mail(Email {
            to: m.email.clone(),
            subject: trf(lang, "Sign in to {}", &[&s.instance_name]),
            text: trf(
                lang,
                "Hello {},\n\nOpen this link to sign in to {}:\n\n{}\n\nThe link works once, within 20 minutes. If you didn't ask for it, you can ignore this email.\n",
                &[&m.display_name, &s.instance_name, &url],
            ),
            ..Default::default()
        })
        .await
        .map_err(|e| AppError::Other(e.context("sending the sign-in email")))?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewSession {
    pub raw_id: String,
    pub member_id: i64,
    pub joined: bool,
    /// Back in the account they once left.
    pub returned: bool,
}

/// Whose account a sign-in link opens, without spending it. None if it's no
/// good (any more).
pub async fn link_is_for(app: &App, raw: &str, now: DateTime<Utc>) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(m.display_name, l.display_name) FROM login_tokens l
         LEFT JOIN members m ON m.id = l.member_id
         WHERE l.token_hash = ? AND l.purpose IN ('login', 'join')
           AND l.used_at IS NULL AND l.expires_at > ?",
    )
    .bind(sha256_hex(raw))
    .bind(ts(now))
    .fetch_optional(&app.db)
    .await?)
}

/// Spends a sign-in link: opens a session, creating the member first if the
/// link came from an invite.
pub async fn redeem(app: &App, raw: &str, now: DateTime<Utc>) -> Result<NewSession> {
    type Row = (
        Option<i64>,
        Option<i64>,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
    );
    let mut tx = crate::db::begin(&app.db).await?;
    let row: Option<Row> = sqlx::query_as(
        "SELECT member_id, invite_id, email, display_name, expires_at, used_at FROM login_tokens WHERE token_hash = ? AND purpose IN ('login', 'join')",
    )
    .bind(sha256_hex(raw))
    .fetch_optional(&mut *tx)
    .await?;
    let Some((member_id, invite_id, email, name, expires, used)) = row else {
        return forbidden("That link isn't valid. Ask for a new one below.");
    };
    if used.is_some() || parse_ts(&expires) <= now {
        return forbidden("That link has expired or was used already. Ask for a new one below.");
    }
    sqlx::query("UPDATE login_tokens SET used_at = ? WHERE token_hash = ?")
        .bind(ts(now))
        .bind(sha256_hex(raw))
        .execute(&mut *tx)
        .await?;

    let mut returned = false;
    let (member_id, joined) = match (member_id, invite_id) {
        (Some(id), _) => {
            let status: Option<String> =
                sqlx::query_scalar("SELECT status FROM members WHERE id = ?")
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await?;
            if status.as_deref() != Some("active") {
                return forbidden("This account isn't active.");
            }
            // The link came by email, so email arrives after all.
            sqlx::query(
                "DELETE FROM undeliverable WHERE reason = 'bounce'
                 AND email = (SELECT email FROM members WHERE id = ?)
                 AND at <= (SELECT created_at FROM login_tokens WHERE token_hash = ?)",
            )
            .bind(id)
            .bind(sha256_hex(raw))
            .execute(&mut *tx)
            .await?;
            (id, false)
        }
        (None, Some(invite_id)) => {
            let inv: Invite = sqlx::query_as(concat!(
                "SELECT ",
                invite_cols!(),
                " FROM invites WHERE id = ?"
            ))
            .bind(invite_id)
            .fetch_one(&mut *tx)
            .await?;
            // The confirmation link outlives the check made when it was sent.
            if inv.used_by.is_some() || inv.revoked_at.is_some() {
                return forbidden(
                    "This invite was used or revoked in the meantime. Ask for a new one.",
                );
            }
            let email = email.unwrap_or_default();
            let id = if let Some(m) = members::by_email_in(&mut tx, &email).await? {
                if !members::may_come_back(&m) {
                    return taken(&m.status);
                }
                members::come_back(&mut tx, now, m.id, &inv.role).await?;
                returned = true;
                m.id
            } else {
                let name = name.unwrap_or_default();
                if members::name_in_use(&mut tx, &name, true).await? {
                    // Nothing is saved, so the invite still works.
                    return invalid(NAME_GONE);
                }
                let max_seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM posts")
                    .fetch_one(&mut *tx)
                    .await?;
                sqlx::query_scalar(
                    "INSERT INTO members (email, display_name, role, invited_by, last_digest_seq, joined_seq, created_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
                )
                .bind(&email)
                .bind(&name)
                .bind(&inv.role)
                .bind(inv.created_by)
                .bind(max_seq)
                .bind(max_seq)
                .bind(ts(now))
                .fetch_one(&mut *tx)
                .await?
            };
            sqlx::query("UPDATE invites SET used_by = ? WHERE id = ?")
                .bind(id)
                .bind(invite_id)
                .execute(&mut *tx)
                .await?;
            (id, !returned)
        }
        (None, None) => return Err(AppError::NotFound),
    };

    let raw_id = random_token();
    sqlx::query(
        "INSERT INTO sessions (id_hash, member_id, created_at, last_seen_at, expires_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(sha256_hex(&raw_id))
    .bind(member_id)
    .bind(ts(now))
    .bind(ts(now))
    .bind(ts(now + SESSION_TTL))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(NewSession {
        raw_id,
        member_id,
        joined,
        returned,
    })
}

/// A live session: who it acts as, and who signed in if that's someone else.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionState {
    pub me: Member,
    /// The member behind an admin account in use (see `alter_egos`).
    pub behind: Option<Member>,
    /// Whether it was given another SESSION_TTL just now, so that the browser
    /// has to keep its cookie for longer too.
    pub renewed: bool,
}

impl SessionState {
    /// The member who signed in.
    pub fn person(&self) -> &Member {
        self.behind.as_ref().unwrap_or(&self.me)
    }
}

/// The member a session acts as; see `session_state`.
pub async fn session(app: &App, raw_id: &str, now: DateTime<Utc>) -> Result<Option<Member>> {
    Ok(session_state(app, raw_id, now).await?.map(|s| s.me))
}

/// Who is behind a session cookie, if the session is live and the member
/// active. Using a session keeps it alive for another SESSION_TTL. In admin
/// mode every condition is checked again on each request, so ending the
/// link, or demoting or suspending either account, takes effect at once.
pub async fn session_state(
    app: &App,
    raw_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<SessionState>> {
    type Row = (i64, String, String, Option<i64>, Option<String>, bool);
    let hash = sha256_hex(raw_id);
    let row: Option<Row> = sqlx::query_as(
        "SELECT s.member_id, s.last_seen_at, s.expires_at, s.acting_as, s.acting_until,
                EXISTS (SELECT 1 FROM alter_egos e WHERE e.member_id = s.member_id
                        AND e.admin_id = s.acting_as AND e.ended_at IS NULL)
         FROM sessions s WHERE s.id_hash = ?",
    )
    .bind(&hash)
    .fetch_optional(&app.db)
    .await?;
    let Some((member_id, seen, expires, acting_as, acting_until, linked)) = row else {
        return Ok(None);
    };
    if parse_ts(&expires) <= now {
        logout(app, raw_id).await?;
        return Ok(None);
    }
    let m = members::get(app, member_id).await?;
    if !m.is_active() {
        return Ok(None);
    }
    // At most one write an hour per session.
    let renewed = now - parse_ts(&seen) >= Duration::hours(1);
    if renewed {
        sqlx::query("UPDATE sessions SET last_seen_at = ?, expires_at = ? WHERE id_hash = ?")
            .bind(ts(now))
            .bind(ts(now + SESSION_TTL))
            .bind(&hash)
            .execute(&app.db)
            .await?;
    }
    let Some(admin_id) = acting_as else {
        return Ok(Some(SessionState {
            me: m,
            behind: None,
            renewed,
        }));
    };
    let until = acting_until.as_deref().map(parse_ts).unwrap_or(now);
    let ego = members::get(app, admin_id).await?;
    if !linked || until <= now || !ego.is_active() || !ego.is_admin() {
        alter_egos::step_back(app, raw_id).await?;
        return Ok(Some(SessionState {
            me: m,
            behind: None,
            renewed,
        }));
    }
    // At most one write every five minutes.
    if now + alter_egos::ACTING_TTL - until >= Duration::minutes(5) {
        sqlx::query("UPDATE sessions SET acting_until = ? WHERE id_hash = ? AND acting_as = ?")
            .bind(ts(now + alter_egos::ACTING_TTL))
            .bind(&hash)
            .bind(admin_id)
            .execute(&app.db)
            .await?;
    }
    Ok(Some(SessionState {
        me: ego,
        behind: Some(m),
        renewed,
    }))
}

pub async fn logout(app: &App, raw_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM sessions WHERE id_hash = ?")
        .bind(sha256_hex(raw_id))
        .execute(&app.db)
        .await?;
    Ok(())
}

/// Forgets expired links and sessions. An expired link stays until it no
/// longer counts towards the hourly limits.
pub async fn cleanup(app: &App, now: DateTime<Utc>) -> Result<()> {
    let n = ts(now);
    sqlx::query("DELETE FROM login_tokens WHERE expires_at < ? AND created_at < ?")
        .bind(&n)
        .bind(ts(now - LOGIN_RATE_WINDOW))
        .execute(&app.db)
        .await?;
    for sql in [
        "DELETE FROM sessions WHERE expires_at < ?",
        "DELETE FROM webauthn_challenges WHERE expires_at < ?",
    ] {
        sqlx::query(sql).bind(&n).execute(&app.db).await?;
    }
    Ok(())
}

/// Who invited whom: (member, inviter's id), for the admin tree.
pub async fn invite_tree(app: &App) -> Result<Vec<(Member, Vec<i64>)>> {
    let all = members::list(app).await?;
    let mut out = Vec::new();
    // Depth-first from the roots (members nobody invited, or whose inviter is gone).
    let ids: std::collections::HashSet<i64> = all.iter().map(|m| m.id).collect();
    fn walk(
        all: &[Member],
        parent: Option<i64>,
        path: &mut Vec<i64>,
        out: &mut Vec<(Member, Vec<i64>)>,
        ids: &std::collections::HashSet<i64>,
    ) {
        for m in all.iter().filter(|m| match parent {
            None => m.invited_by.is_none_or(|p| !ids.contains(&p)),
            Some(p) => m.invited_by == Some(p),
        }) {
            if path.contains(&m.id) {
                continue;
            }
            out.push((m.clone(), path.clone()));
            path.push(m.id);
            walk(all, Some(m.id), path, out, ids);
            path.pop();
        }
    }
    walk(&all, None, &mut Vec::new(), &mut out, &ids);
    Ok(out)
}

// ---------------------------------------------------------------- account

/// Sends a confirmation link to a new address; the change happens when the
/// link is opened, so a typo can't lock anyone out.
pub async fn request_email_change(
    app: &App,
    me: &Member,
    new_email: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let email = text::email(new_email).map_err(AppError::Invalid)?;
    if email.eq_ignore_ascii_case(&text::composed(&me.email)) {
        return invalid("That's already your address.");
    }
    // Not said to the one who asks: who has which address is for admins only.
    let taken = members::by_email(app, &email).await?;
    let raw = random_token();
    let added = sqlx::query(
        "INSERT INTO login_tokens (token_hash, purpose, member_id, email, created_at, expires_at)
         SELECT ?1, 'email', ?2, ?3, ?4, ?5
         WHERE (SELECT count(*) FROM login_tokens WHERE member_id = ?2 AND purpose = 'email' AND created_at > ?6) < ?7",
    )
    .bind(sha256_hex(&raw))
    .bind(me.id)
    .bind(&email)
    .bind(ts(now))
    .bind(ts(now + JOIN_TTL))
    .bind(ts(now - LOGIN_RATE_WINDOW))
    .bind(LOGIN_RATE_MAX)
    .execute(&app.db)
    .await?;
    if added.rows_affected() == 0 {
        return invalid("Too many confirmation emails. Try again in an hour.");
    }
    let s = settings::load(app).await?;
    let lang = me.lang(s.language);
    // Tell the current address now, while the change can still be stopped:
    // whoever asked may only have borrowed an open browser.
    let notice = Email {
        to: me.email.clone(),
        subject: trf(
            lang,
            "A new address was asked for on {}",
            &[&s.instance_name],
        ),
        text: trf(
            lang,
            "Hello {},\n\nSomeone signed in to your account on {} asked to change its email address. Nothing changes until the link we sent to the new address is opened.\n\nIf it wasn't you, choose \"Sign out everywhere\" in your profile at once. That cancels the change. Then tell an admin:\n{}\n",
            &[&me.display_name, &s.instance_name, &app.cfg.url("/profile")],
        ),
        ..Default::default()
    };
    if let Err(e) = app.send_mail(notice).await {
        tracing::warn!("couldn't tell a member about an address change: {e:#}");
    }
    let mail = if let Some(owner) = taken {
        // Also one who has left: whoever asked may be the same person.
        let lang = owner.lang(s.language);
        Email {
            to: owner.email.clone(),
            subject: trf(lang, "Your address on {}", &[&s.instance_name]),
            text: trf(
                lang,
                "Hello {},\n\nSomeone with an account on {} asked to use this address for it. It's the address of your account there already, and an address can have only one, so nothing changed.\n\nIf it was you, choose another address. If it wasn't, you don't need to do anything.\n",
                &[&owner.display_name, &s.instance_name],
            ),
            ..Default::default()
        }
    } else {
        let url = app.cfg.url(&format!("/email/{raw}"));
        Email {
            to: email,
            subject: trf(lang, "Confirm your new address for {}", &[&s.instance_name]),
            text: trf(
                lang,
                "Hello {},\n\nOpen this link to use this address on {}:\n\n{}\n\nThe link works once, within 24 hours. If you didn't ask for this, ignore it and nothing changes.\n",
                &[&me.display_name, &s.instance_name, &url],
            ),
            ..Default::default()
        }
    };
    // One way to fail for both: a difference would tell which it was.
    app.send_mail(mail)
        .await
        .map_err(|e| AppError::Other(e.context("sending the confirmation email")))
}

/// The new address an email-change link would set, if the link is good.
pub async fn check_email_change(app: &App, raw: &str, now: DateTime<Utc>) -> Result<(i64, String)> {
    let row: Option<(i64, String, String, Option<String>)> = sqlx::query_as(
        "SELECT member_id, email, expires_at, used_at FROM login_tokens WHERE token_hash = ? AND purpose = 'email'",
    )
    .bind(sha256_hex(raw))
    .fetch_optional(&app.db)
    .await?;
    match row {
        Some((id, email, expires, None)) if parse_ts(&expires) > now => Ok((id, email)),
        _ => forbidden(
            "That link has expired or was used already. Change your address again from your profile.",
        ),
    }
}

pub async fn confirm_email_change(app: &App, raw: &str, now: DateTime<Utc>) -> Result<Member> {
    let (id, email) = check_email_change(app, raw, now).await?;
    let old = members::get(app, id).await?;
    if !old.is_active() {
        return forbidden("This account isn't active.");
    }
    let mut tx = crate::db::begin(&app.db).await?;
    // Claim this link first: another one may have been confirmed since the
    // check above, and it cancelled this one.
    let claimed = sqlx::query(
        "UPDATE login_tokens SET used_at = ?1
         WHERE token_hash = ?2 AND purpose = 'email' AND used_at IS NULL AND expires_at > ?1",
    )
    .bind(ts(now))
    .bind(sha256_hex(raw))
    .execute(&mut *tx)
    .await?;
    if claimed.rows_affected() == 0 {
        return forbidden(
            "That link has expired or was used already. Change your address again from your profile.",
        );
    }
    let taken = members::by_email_in(&mut tx, &email).await?;
    if taken.is_some_and(|m| m.id != id) {
        return invalid("That address belongs to another member now.");
    }
    // Every open link of theirs goes too: whoever can read the old mailbox
    // must not sign in with a link sent there earlier, or change the address
    // again.
    cancel_links(&mut tx, id, now).await?;
    // So do the private addresses for posting by email that were sent there;
    // new ones are made when needed. Unsubscribe links in old emails still work.
    sqlx::query("DELETE FROM email_tokens WHERE member_id = ? AND kind IN ('reply', 'new')")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let changed = sqlx::query("UPDATE members SET email = ? WHERE id = ? AND status = 'active'")
        .bind(&email)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if changed.rows_affected() == 0 {
        return forbidden("This account isn't active.");
    }
    sqlx::query("DELETE FROM undeliverable WHERE email = ?")
        .bind(&old.email)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    // Tell the old address, in case this wasn't them.
    let s = settings::load(app).await?;
    let lang = old.lang(s.language);
    let _ = app.send_mail(Email {
            to: old.email.clone(),
            subject: trf(lang, "Your address on {} was changed", &[&s.instance_name]),
            text: trf(
                lang,
                "Hello {},\n\nYour account on {} now has a new email address, and this one can't sign in to it any more. If you didn't do this, tell an admin.\n",
                &[&old.display_name, &s.instance_name],
            ),
            ..Default::default()
        })
        .await;
    members::get(app, id).await
}

pub async fn session_count(app: &App, me: &Member, now: DateTime<Utc>) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM sessions
             WHERE (member_id = ?1 OR (acting_as = ?1 AND acting_until > ?2)) AND expires_at > ?2",
    )
    .bind(me.id)
    .bind(ts(now))
    .fetch_one(&app.db)
    .await?)
}

/// Signs the member out on every device. For an admin account, that includes
/// everyone acting as it. Open links go too: one of those sessions may have
/// asked for a new address that only waits to be confirmed.
pub async fn logout_everywhere(app: &App, me: &Member) -> Result<()> {
    let now = app.now();
    let mut tx = crate::db::begin(&app.db).await?;
    sqlx::query("DELETE FROM sessions WHERE member_id = ?1 OR acting_as = ?1")
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    cancel_links(&mut tx, me.id, now).await?;
    tx.commit().await?;
    Ok(())
}

/// Ends a member's open sign-in and address-change links.
pub(super) async fn cancel_links(
    conn: &mut sqlx::SqliteConnection,
    member_id: i64,
    now: DateTime<Utc>,
) -> Result<()> {
    sqlx::query("UPDATE login_tokens SET used_at = ? WHERE member_id = ? AND used_at IS NULL")
        .bind(ts(now))
        .bind(member_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Opens a session for a member who proved who they are another way (a passkey).
pub async fn start_session(app: &App, member_id: i64, now: DateTime<Utc>) -> Result<NewSession> {
    let raw_id = random_token();
    sqlx::query(
        "INSERT INTO sessions (id_hash, member_id, created_at, last_seen_at, expires_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(sha256_hex(&raw_id))
    .bind(member_id)
    .bind(ts(now))
    .bind(ts(now))
    .bind(ts(now + SESSION_TTL))
    .execute(&app.db)
    .await?;
    Ok(NewSession {
        raw_id,
        member_id,
        joined: false,
        returned: false,
    })
}
