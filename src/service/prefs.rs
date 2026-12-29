//! Per-thread preferences: mute or follow.

use super::members::Member;
use super::{App, Result, invalid};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Muted,
    Followed,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "normal" => Some(Mode::Normal),
            "muted" => Some(Mode::Muted),
            "followed" => Some(Mode::Followed),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Normal => "normal",
            Mode::Muted => "muted",
            Mode::Followed => "followed",
        }
    }
}

pub async fn get(app: &App, me: &Member, thread_id: i64) -> Result<Mode> {
    let m: Option<String> =
        sqlx::query_scalar("SELECT mode FROM thread_prefs WHERE member_id = ? AND thread_id = ?")
            .bind(me.id)
            .bind(thread_id)
            .fetch_optional(&app.db)
            .await?;
    Ok(m.as_deref().and_then(Mode::parse).unwrap_or(Mode::Normal))
}

pub async fn set(app: &App, me: &Member, thread_id: i64, mode: Mode) -> Result<()> {
    let t = super::posts::get_thread(app, thread_id).await?;
    if !t.visible_to(me) {
        return invalid("That thread isn't there.");
    }
    let mut tx = crate::db::begin(&app.db).await?;
    // An explicit choice for this thread: automatic following leaves it be.
    sqlx::query(
        "INSERT INTO auto_follow_done (member_id, thread_id) VALUES (?, ?) ON CONFLICT DO NOTHING",
    )
    .bind(me.id)
    .bind(thread_id)
    .execute(&mut *tx)
    .await?;
    match mode {
        Mode::Normal => {
            sqlx::query("DELETE FROM thread_prefs WHERE member_id = ? AND thread_id = ?")
                .bind(me.id)
                .bind(thread_id)
                .execute(&mut *tx)
                .await?;
        }
        m => {
            sqlx::query(
                "INSERT INTO thread_prefs (member_id, thread_id, mode, since_seq)
                 VALUES (?, ?, ?, (SELECT COALESCE(MAX(seq), 0) FROM posts))
                 ON CONFLICT (member_id, thread_id) DO UPDATE SET mode = excluded.mode, since_seq = excluded.since_seq",
            )
            .bind(me.id)
            .bind(thread_id)
            .bind(m.as_str())
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Follows a thread the member just posted in, if their auto-follow setting
/// covers it. The rule applies once per thread: after that, whatever they
/// chose for the thread (including unfollowing it, or muting it) stays.
pub async fn auto_follow(app: &App, me: &Member, thread_id: i64) -> Result<()> {
    let applies = match me.auto_follow.as_str() {
        "joined" => true,
        "started" => super::posts::get_thread(app, thread_id).await?.created_by == me.id,
        _ => false,
    };
    if !applies {
        return Ok(());
    }
    let first = sqlx::query(
        "INSERT INTO auto_follow_done (member_id, thread_id) VALUES (?, ?) ON CONFLICT DO NOTHING",
    )
    .bind(me.id)
    .bind(thread_id)
    .execute(&app.db)
    .await?
    .rows_affected()
        == 1;
    if first {
        // A mute or an earlier follow wins.
        sqlx::query(
            "INSERT INTO thread_prefs (member_id, thread_id, mode, since_seq)
             VALUES (?, ?, 'followed', (SELECT COALESCE(MAX(seq), 0) FROM posts))
             ON CONFLICT (member_id, thread_id) DO NOTHING",
        )
        .bind(me.id)
        .bind(thread_id)
        .execute(&app.db)
        .await?;
    }
    Ok(())
}
