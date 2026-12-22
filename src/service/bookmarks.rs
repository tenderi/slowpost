//! One private bookmark per member: "I stopped here, come back later".
//! It is separate from read marks: saving or clearing it never changes what
//! counts as unread or what goes into an email.

use super::members::Member;
use super::{App, Result, invalid};
use crate::db::ts;
use chrono::{DateTime, Utc};

/// Where the bookmark points, looked up fresh each time.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Bookmark {
    pub post_id: i64,
    pub thread_id: i64,
    pub thread_title: String,
}

/// The member's bookmark, if it still points somewhere they can read. One
/// that no longer does is cleared.
pub async fn get(app: &App, me: &Member) -> Result<Option<Bookmark>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        post_id: i64,
        thread_id: i64,
        title: String,
        seq: Option<i64>,
        last_delivered_at: Option<String>,
        created_by: i64,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT b.post_id, p.thread_id, t.title, p.seq, t.last_delivered_at, t.created_by
         FROM bookmarks b
         JOIN posts p ON p.id = b.post_id
         JOIN threads t ON t.id = p.thread_id
         WHERE b.member_id = ?",
    )
    .bind(me.id)
    .fetch_optional(&app.db)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let readable = r.seq.is_some() && (r.last_delivered_at.is_some() || r.created_by == me.id);
    if !readable {
        clear(app, me).await?;
        return Ok(None);
    }
    let (post_id, thread_id, thread_title) = (r.post_id, r.thread_id, r.title);
    Ok(Some(Bookmark {
        post_id,
        thread_id,
        thread_title,
    }))
}

/// Puts the bookmark on a delivered post, replacing any earlier one.
/// Returns the post's thread.
pub async fn set(app: &App, me: &Member, post_id: i64, now: DateTime<Utc>) -> Result<i64> {
    let post: Option<(i64, String, Option<i64>)> =
        sqlx::query_as("SELECT thread_id, status, seq FROM posts WHERE id = ?")
            .bind(post_id)
            .fetch_optional(&app.db)
            .await?;
    let Some((thread_id, status, seq)) = post else {
        return invalid("That post can't be bookmarked.");
    };
    let thread = super::posts::get_thread(app, thread_id).await?;
    if status != "delivered" || seq.is_none() || !thread.visible_to(me) {
        return invalid("That post can't be bookmarked.");
    }
    sqlx::query(
        "INSERT INTO bookmarks (member_id, post_id, created_at) VALUES (?, ?, ?)
         ON CONFLICT (member_id) DO UPDATE SET post_id = excluded.post_id, created_at = excluded.created_at",
    )
    .bind(me.id)
    .bind(post_id)
    .bind(ts(now))
    .execute(&app.db)
    .await?;
    Ok(thread_id)
}

pub async fn clear(app: &App, me: &Member) -> Result<()> {
    sqlx::query("DELETE FROM bookmarks WHERE member_id = ?")
        .bind(me.id)
        .execute(&app.db)
        .await?;
    Ok(())
}
