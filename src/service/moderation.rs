//! Closing threads, and the log of what admins did to others' posts,
//! threads and members.

use super::members::Member;
use super::{App, Result, forbidden};
use crate::db::ts;
use chrono::{DateTime, Utc};
use sqlx::SqliteConnection;

pub const PAGE: i64 = 50;

/// What was done. Stored as these strings.
pub mod action {
    pub const DELETE_POST: &str = "delete_post";
    pub const DELETE_ALL_POSTS: &str = "delete_all_posts";
    pub const RENAME: &str = "rename";
    pub const MOVE: &str = "move";
    pub const LOCK: &str = "lock";
    pub const UNLOCK: &str = "unlock";
    /// Also what tells a removal from leaving: `members::may_come_back`.
    pub const STATUS: &str = "status";
    pub const ROLE: &str = "role";
    /// Linking a member to an admin account, ending that, and each switch.
    pub const EGO_GRANT: &str = "ego_grant";
    pub const EGO_REVOKE: &str = "ego_revoke";
    pub const EGO_USE: &str = "ego_use";
    /// Making an invite whose user becomes an admin.
    pub const INVITE_ADMIN: &str = "invite_admin";
}

/// Who and what an entry is about. Leave out what doesn't apply.
#[derive(Debug, Default, Clone, Copy)]
pub struct Target {
    pub member: Option<i64>,
    pub thread: Option<i64>,
    pub post: Option<i64>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Entry {
    pub at: String,
    pub admin_name: Option<String>,
    pub action: String,
    pub member_id: Option<i64>,
    pub member_name: Option<String>,
    pub thread_id: Option<i64>,
    pub thread_title: Option<String>,
    pub post_id: Option<i64>,
    /// The old title, the board moved from, the new status or role, the admin
    /// account of a link, or a count. Never post text.
    pub detail: String,
}

/// Writes an entry. Pass the transaction that makes the change, so the
/// change and its entry are saved together or not at all.
pub async fn record(
    conn: &mut SqliteConnection,
    at: DateTime<Utc>,
    admin: &Member,
    what: &str,
    target: Target,
    detail: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO mod_log (at, admin_id, action, member_id, thread_id, post_id, detail)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(ts(at))
    .bind(admin.id)
    .bind(what)
    .bind(target.member)
    .bind(target.thread)
    .bind(target.post)
    .bind(detail)
    .execute(conn)
    .await?;
    Ok(())
}

/// The newest entries first; and whether there are more.
pub async fn entries(app: &App, admin: &Member, page: i64) -> Result<(Vec<Entry>, bool)> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    let mut rows: Vec<Entry> = sqlx::query_as(
        "SELECT l.at, a.display_name AS admin_name, l.action, l.member_id,
                m.display_name AS member_name, l.thread_id, t.title AS thread_title,
                l.post_id, l.detail
         FROM mod_log l
         LEFT JOIN members a ON a.id = l.admin_id
         LEFT JOIN members m ON m.id = l.member_id
         LEFT JOIN threads t ON t.id = l.thread_id
         ORDER BY l.id DESC LIMIT ? OFFSET ?",
    )
    .bind(PAGE + 1)
    .bind(page.max(0) * PAGE)
    .fetch_all(&app.db)
    .await?;
    let more = rows.len() as i64 > PAGE;
    rows.truncate(PAGE as usize);
    Ok((rows, more))
}

/// Closes a delivered thread to new replies, or opens it again. Posts sent
/// before it closed are still delivered. Admins can still reply.
pub async fn set_locked(app: &App, admin: &Member, thread_id: i64, locked: bool) -> Result<()> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    let t = super::posts::get_thread(app, thread_id).await?;
    if !t.is_delivered() {
        return Err(super::AppError::NotFound);
    }
    if t.is_locked() == locked {
        return Ok(());
    }
    let now = app.now();
    let mut tx = crate::db::begin(&app.db).await?;
    sqlx::query("UPDATE threads SET locked_at = ? WHERE id = ?")
        .bind(locked.then(|| ts(now)))
        .bind(thread_id)
        .execute(&mut *tx)
        .await?;
    let what = if locked { action::LOCK } else { action::UNLOCK };
    let target = Target {
        member: Some(t.created_by),
        thread: Some(thread_id),
        post: None,
    };
    record(&mut tx, now, admin, what, target, "").await?;
    tx.commit().await?;
    Ok(())
}
