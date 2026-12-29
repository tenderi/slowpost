//! Away mode: a member pauses the forum for a while.
//!
//! While away they get no digests and no follow emails, and what arrives
//! meanwhile is never emailed later. When they're back, Home sums up what
//! happened since they left, until they dismiss it. Read marks are left
//! alone, so everything is still there to read.

use super::members::Member;
use super::{App, Result, invalid};
use crate::db::{parse_ts, ts};
use crate::domain::schedule;
use chrono::{DateTime, Duration, NaiveDate, Utc};

/// The furthest ahead one can be away.
pub const MAX_DAYS: i64 = 365;

async fn newest_seq(app: &App) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM posts")
            .fetch_one(&app.db)
            .await?,
    )
}

/// Away until the start of `back_on` (in the forum's time zone).
/// `editing` is None to start a time away, which needs the member not to be
/// away already. Otherwise it is the start of the time away whose date the
/// page showed, which must still be running; its start is kept. A form left
/// open from another trip changes nothing.
pub async fn set(
    app: &App,
    me: &Member,
    editing: Option<&str>,
    back_on: NaiveDate,
    now: DateTime<Utc>,
) -> Result<()> {
    let today = now.with_timezone(&app.cfg.tz).date_naive();
    if back_on <= today {
        return invalid("Choose a day after today.");
    }
    if back_on > today + Duration::days(MAX_DAYS) {
        return invalid("You can be away for a year at most.");
    }
    let until = ts(schedule::start_of_day(app.cfg.tz, back_on));
    let seq = newest_seq(app).await?;
    let mut tx = crate::db::begin(&app.db).await?;
    let (since, changed) = match editing {
        Some(since) => {
            let r = sqlx::query(
                "UPDATE members SET away_until = ?1
                 WHERE id = ?2 AND away_since = ?3 AND away_until > ?4",
            )
            .bind(&until)
            .bind(me.id)
            .bind(since)
            .bind(ts(now))
            .execute(&mut *tx)
            .await?;
            (since.to_string(), r.rows_affected())
        }
        None => {
            let since = ts(now);
            // A summary that hasn't been dismissed goes on from where it began.
            let r = sqlx::query(
                "UPDATE members SET away_until = ?1, away_since = ?2,
                   away_summary_since = CASE WHEN away_since_seq IS NULL THEN ?2
                                        ELSE COALESCE(away_summary_since, away_since) END,
                   away_since_seq = COALESCE(away_since_seq, ?3)
                 WHERE id = ?4 AND (away_until IS NULL OR away_until <= ?2)",
            )
            .bind(&until)
            .bind(&since)
            .bind(seq)
            .bind(me.id)
            .execute(&mut *tx)
            .await?;
            (since, r.rows_affected())
        }
    };
    if changed == 0 {
        return invalid(
            "That page was out of date, so nothing was changed. Check the dates and try again.",
        );
    }
    sqlx::query(
        "INSERT INTO away_spans (member_id, started_at, until) VALUES (?, ?, ?)
         ON CONFLICT (member_id, started_at) DO UPDATE SET until = excluded.until",
    )
    .bind(me.id)
    .bind(&since)
    .bind(&until)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Back early from the time away that began at `since`, as the page that
/// offered the button showed it. A form left open from an earlier trip
/// must not end a later one; then nothing changes and this returns false.
/// The summary waits on Home.
pub async fn back(app: &App, me: &Member, since: &str, now: DateTime<Utc>) -> Result<bool> {
    let mut tx = crate::db::begin(&app.db).await?;
    let ended = sqlx::query(
        "UPDATE members SET away_until = ?1 WHERE id = ?2 AND away_since = ?3 AND away_until > ?1",
    )
    .bind(ts(now))
    .bind(me.id)
    .bind(since)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if ended {
        sqlx::query("UPDATE away_spans SET until = ? WHERE member_id = ? AND started_at = ?")
            .bind(ts(now))
            .bind(me.id)
            .bind(since)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(ended)
}

/// Dismiss the summary of the time away that began at `since` (a stale
/// form can't hide a newer summary).
pub async fn dismiss(app: &App, me: &Member, since: &str) -> Result<()> {
    sqlx::query("UPDATE members SET away_since_seq = NULL WHERE id = ? AND away_since = ?")
        .bind(me.id)
        .bind(since)
        .execute(&app.db)
        .await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ThreadSince {
    pub thread_id: i64,
    pub title: String,
    pub posts: i64,
    /// The first post delivered since the member left.
    pub first_post_id: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub since: DateTime<Utc>,
    pub posts: i64,
    pub threads: i64,
    /// The busiest threads first, at most `SHOWN`.
    pub top: Vec<ThreadSince>,
}

pub const SHOWN: i64 = 10;

/// What others posted since the member went away, once they're back. If they
/// left again before dismissing the summary, since the first time.
/// Muted threads are left out, as on Home.
pub async fn summary(app: &App, me: &Member, now: DateTime<Utc>) -> Result<Option<Summary>> {
    let Some(seq) = me.away_since_seq else {
        return Ok(None);
    };
    if me.is_away(now) {
        return Ok(None);
    }
    const FROM: &str = "FROM posts p JOIN threads t ON t.id = p.thread_id
         WHERE p.status = 'delivered' AND p.seq > ?1 AND p.author_id != ?2
           AND NOT EXISTS (SELECT 1 FROM thread_prefs tp
                           WHERE tp.thread_id = p.thread_id AND tp.member_id = ?2 AND tp.mode = 'muted')";
    let (posts, threads): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT count(*), count(DISTINCT p.thread_id) {FROM}"
    )))
    .bind(seq)
    .bind(me.id)
    .fetch_one(&app.db)
    .await?;
    let top: Vec<ThreadSince> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT p.thread_id, t.title, count(*) AS posts,
                (SELECT p2.id FROM posts p2 WHERE p2.thread_id = p.thread_id AND p2.seq > ?1
                   AND p2.status = 'delivered' AND p2.author_id != ?2
                 ORDER BY p2.seq LIMIT 1) AS first_post_id
         {FROM} GROUP BY p.thread_id ORDER BY posts DESC, MAX(p.seq) DESC LIMIT ?3"
    )))
    .bind(seq)
    .bind(me.id)
    .bind(SHOWN)
    .fetch_all(&app.db)
    .await?;
    let since = me.away_summary_since.as_ref().or(me.away_since.as_ref());
    let since = since.map_or(now, |s| parse_ts(s));
    Ok(Some(Summary {
        since,
        posts,
        threads,
        top,
    }))
}
