//! Thread notes: a short "where we are" text at the top of a thread.
//!
//! A thread has no note until its starter writes one. The starter decides
//! whether others see it; until then only they do, admins included. Admins
//! may edit or hide a visible note, for moderation, but never see, reveal
//! or start one the starter keeps to themselves.

use super::members::Member;
use super::posts::{Thread, get_thread};
use super::{App, AppError, Result, forbidden};
use crate::db::ts;
use crate::domain::text;
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Note {
    pub body_md: String,
    pub visible: bool,
    pub edited_at: Option<String>,
    pub edited_by_name: Option<String>,
}

/// What a member may do with a thread's note.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rights {
    pub see: bool,
    pub edit: bool,
    /// Make it visible to others: the starter only.
    pub reveal: bool,
}

pub fn rights(thread: &Thread, note: &Note, me: &Member) -> Rights {
    let starter = thread.created_by == me.id;
    let shown = !note.body_md.is_empty() && note.visible;
    Rights {
        see: shown || (starter && !note.body_md.is_empty()),
        edit: starter || (me.is_admin() && shown),
        reveal: starter,
    }
}

pub async fn get(app: &App, thread_id: i64) -> Result<Note> {
    sqlx::query_as(
        "SELECT t.note_md AS body_md, t.note_visible AS visible, t.note_edited_at AS edited_at,
                m.display_name AS edited_by_name
         FROM threads t LEFT JOIN members m ON m.id = t.note_edited_by
         WHERE t.id = ?",
    )
    .bind(thread_id)
    .fetch_optional(&app.db)
    .await?
    .ok_or(AppError::NotFound)
}

/// Writes, changes or (with an empty body) removes the note.
pub async fn save(
    app: &App,
    me: &Member,
    thread_id: i64,
    body: &str,
    visible: bool,
    now: DateTime<Utc>,
) -> Result<()> {
    let thread = get_thread(app, thread_id).await?;
    if !thread.visible_to(me) {
        return Err(AppError::NotFound);
    }
    let old = get(app, thread_id).await?;
    let may = rights(&thread, &old, me);
    if !may.edit {
        return forbidden("Only the thread's starter can write its note.");
    }
    let body = text::note(body).map_err(AppError::Invalid)?;
    // Others may hide a note, never reveal it.
    let visible = !body.is_empty() && visible && (may.reveal || old.visible);
    // An admin's change applies only while the note is still visible, so
    // the starter hiding it meanwhile wins.
    let done = sqlx::query(
        "UPDATE threads SET note_md = ?, note_visible = ?, note_edited_at = ?, note_edited_by = ?
         WHERE id = ? AND (created_by = ? OR note_visible = 1)",
    )
    .bind(&body)
    .bind(visible)
    .bind(ts(now))
    .bind(me.id)
    .bind(thread_id)
    .bind(me.id)
    .execute(&app.db)
    .await?;
    if done.rows_affected() == 0 {
        return forbidden("Only the thread's starter can write its note.");
    }
    Ok(())
}

/// A member who leaves and takes their posts takes their notes too.
pub(crate) async fn erase_of(conn: &mut sqlx::SqliteConnection, member_id: i64) -> Result<()> {
    sqlx::query("UPDATE threads SET note_md = '', note_visible = 0 WHERE created_by = ?")
        .bind(member_id)
        .execute(conn)
        .await?;
    Ok(())
}
