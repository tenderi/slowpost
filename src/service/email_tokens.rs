//! Per-member tokens that travel in email: reply addresses, board posting
//! addresses and unsubscribe links. See `inbound` for how replies arrive.

use super::members::Member;
use super::{App, Result};
use crate::db::ts;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Reply(i64),
    New(i64),
    Unsub,
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Token {
    pub token: String,
    pub member_id: i64,
    pub kind: String,
    pub thread_id: Option<i64>,
    pub board_id: Option<i64>,
}

/// The member's token for `kind`, created on first use.
pub async fn get_or_create(app: &App, m: &Member, kind: Kind) -> Result<String> {
    let (k, thread, board) = match kind {
        Kind::Reply(t) => ("reply", Some(t), None),
        Kind::New(b) => ("new", None, Some(b)),
        Kind::Unsub => ("unsub", None, None),
    };
    let existing = async || -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT token FROM email_tokens WHERE member_id = ? AND kind = ?
             AND COALESCE(thread_id, 0) = COALESCE(?, 0) AND COALESCE(board_id, 0) = COALESCE(?, 0)",
        )
        .bind(m.id)
        .bind(k)
        .bind(thread)
        .bind(board)
        .fetch_optional(&app.db)
        .await?)
    };
    if let Some(t) = existing().await? {
        return Ok(t);
    }
    // 20 hex chars (80 bits): short enough for an address, long enough to guess never.
    let token = super::random_token()[..20].to_string();
    // A page and a digest may both make the first one. Everyone gets the one
    // that was stored.
    sqlx::query(
        "INSERT INTO email_tokens (token, member_id, kind, thread_id, board_id, created_at)
         VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING",
    )
    .bind(&token)
    .bind(m.id)
    .bind(k)
    .bind(thread)
    .bind(board)
    .bind(ts(app.now()))
    .execute(&app.db)
    .await?;
    existing().await?.ok_or(super::AppError::NotFound)
}

pub async fn find(app: &App, token: &str) -> Result<Option<Token>> {
    Ok(sqlx::query_as(
        "SELECT token, member_id, kind, thread_id, board_id FROM email_tokens WHERE token = ?",
    )
    .bind(token.to_ascii_lowercase())
    .fetch_optional(&app.db)
    .await?)
}

/// `forum+TOKEN@example.org`, when incoming mail is set up.
pub fn address(app: &App, token: &str) -> Option<String> {
    let base = &app.cfg.mail.as_ref()?.incoming.as_ref()?.address;
    let (local, domain) = base.split_once('@')?;
    Some(format!("{local}+{token}@{domain}"))
}

pub async fn reply_address(app: &App, m: &Member, thread_id: i64) -> Result<Option<String>> {
    if address(app, "x").is_none() {
        return Ok(None);
    }
    let t = get_or_create(app, m, Kind::Reply(thread_id)).await?;
    Ok(address(app, &t))
}

pub async fn board_address(app: &App, m: &Member, board_id: i64) -> Result<Option<String>> {
    if address(app, "x").is_none() {
        return Ok(None);
    }
    let t = get_or_create(app, m, Kind::New(board_id)).await?;
    Ok(address(app, &t))
}

pub async fn unsubscribe_url(app: &App, m: &Member) -> Result<String> {
    let t = get_or_create(app, m, Kind::Unsub).await?;
    Ok(app.cfg.url(&format!("/unsubscribe/{t}")))
}
