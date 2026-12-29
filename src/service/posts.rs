//! Threads and posts, and the rule at the heart of the forum: a post reaches
//! other members only when the delivery job sets its `delivered_at`.
//!
//! A post's life: `draft` (only its author sees it) → `waiting` (sent, still
//! editable or withdrawable, shown to its author with its delivery time) →
//! `delivered` (everyone sees it; edits are marked). A delivered post can
//! later be `deleted`, which leaves a placeholder so the thread still reads.
//! Delivered posts get a `seq`, a counter in delivery order; read positions
//! and digests track seqs, because post ids follow drafting order instead.

use super::boards::{self, Board};
use super::members::Member;
use super::{App, AppError, Result, forbidden, invalid, moderation, settings, uploads};
use crate::db::{parse_ts, returned, ts};
use crate::domain::{schedule, text};
use chrono::{DateTime, Duration, NaiveDate, Utc};

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Post {
    pub id: i64,
    pub thread_id: i64,
    pub author_id: i64,
    pub body_md: String,
    pub status: String,
    pub created_at: String,
    pub sent_at: Option<String>,
    pub delivered_at: Option<String>,
    pub seq: Option<i64>,
    pub edited_at: Option<String>,
    /// A sent post isn't delivered before this, in either delivery mode.
    pub not_before: Option<String>,
}

impl Post {
    pub fn not_before(&self) -> Option<DateTime<Utc>> {
        self.not_before.as_deref().map(parse_ts)
    }
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Thread {
    pub id: i64,
    pub board_id: i64,
    pub title: String,
    pub created_by: i64,
    pub created_at: String,
    pub last_delivered_at: Option<String>,
    pub last_seq: i64,
    /// Set while an admin has closed the thread to new replies.
    pub locked_at: Option<String>,
}

impl Thread {
    pub fn is_locked(&self) -> bool {
        self.locked_at.is_some()
    }

    /// Whether the thread takes replies from `m`: admins can always write.
    pub fn is_open_to(&self, m: &Member) -> bool {
        !self.is_locked() || m.is_admin()
    }

    fn check_open_to(&self, m: &Member) -> Result<()> {
        if !self.is_open_to(m) {
            return invalid("This thread is closed to new replies.");
        }
        Ok(())
    }

    pub fn is_delivered(&self) -> bool {
        self.last_delivered_at.is_some()
    }

    pub fn visible_to(&self, m: &Member) -> bool {
        self.is_delivered() || self.created_by == m.id
    }
}

macro_rules! post_cols {
    () => {
        "id, thread_id, author_id, body_md, status, created_at, sent_at, delivered_at, seq, edited_at, not_before"
    };
}
macro_rules! thread_cols {
    () => {
        "id, board_id, title, created_by, created_at, last_delivered_at, last_seq, locked_at"
    };
}

pub async fn get_post(app: &App, id: i64) -> Result<Post> {
    sqlx::query_as(concat!("SELECT ", post_cols!(), " FROM posts WHERE id = ?"))
        .bind(id)
        .fetch_optional(&app.db)
        .await?
        .ok_or(AppError::NotFound)
}

pub async fn get_thread(app: &App, id: i64) -> Result<Thread> {
    sqlx::query_as(concat!(
        "SELECT ",
        thread_cols!(),
        " FROM threads WHERE id = ?"
    ))
    .bind(id)
    .fetch_optional(&app.db)
    .await?
    .ok_or(AppError::NotFound)
}

/// The thread's first post (the one that opened it).
pub async fn first_post_id(app: &App, thread_id: i64) -> Result<Option<i64>> {
    Ok(
        sqlx::query_scalar("SELECT MIN(id) FROM posts WHERE thread_id = ?")
            .bind(thread_id)
            .fetch_one(&app.db)
            .await?,
    )
}

/// When a post sent now would be delivered: at once, unless the forum
/// delivers in batches.
/// When a post `author` sent at `sent_at` reaches everyone.
pub async fn delivery_eta(
    app: &App,
    author: &Member,
    sent_at: DateTime<Utc>,
) -> Result<DateTime<Utc>> {
    let s = settings::load(app).await?;
    Ok(eta(app, &s, author.hold_minutes, sent_at))
}

/// In batches, the next slot after the hold; otherwise the author's own
/// hold, if they keep one.
pub fn eta(
    app: &App,
    s: &settings::Settings,
    author_hold: i64,
    sent_at: DateTime<Utc>,
) -> DateTime<Utc> {
    if s.batched {
        schedule::delivery_time(sent_at, s.hold(), &s.slots, app.cfg.tz)
    } else {
        sent_at + Duration::minutes(author_hold)
    }
}

/// When a sent post is delivered, with its chosen earliest time if it has
/// one: as if sent so late that the hold ends at that time. In batches that
/// is the first slot at or after it.
pub fn eta_at(
    app: &App,
    s: &settings::Settings,
    author_hold: i64,
    sent_at: DateTime<Utc>,
    not_before: Option<DateTime<Utc>>,
) -> DateTime<Utc> {
    let hold = if s.batched {
        s.hold()
    } else {
        Duration::minutes(author_hold)
    };
    let sent = match not_before {
        Some(nb) => sent_at.max(nb - hold),
        None => sent_at,
    };
    eta(app, s, author_hold, sent)
}

/// How far ahead a post can be scheduled.
pub const MAX_SCHEDULE: Duration = Duration::days(90);

/// Refuses a chosen delivery time that has passed or is too far ahead.
pub fn check_schedule(not_before: DateTime<Utc>, now: DateTime<Utc>) -> Result<()> {
    if not_before <= now {
        return invalid("Choose a time in the future, or leave it empty to send now.");
    }
    if not_before > now + MAX_SCHEDULE {
        return invalid("A post can be scheduled at most 90 days ahead.");
    }
    Ok(())
}

/// Keeps the time a draft is meant to be sent for, so saving it or adding
/// an image doesn't forget it. Only a draft: a sent post's time is set by
/// `send_at`. The time is checked when the draft is sent.
pub async fn plan(
    app: &App,
    me: &Member,
    post_id: i64,
    not_before: Option<DateTime<Utc>>,
) -> Result<()> {
    sqlx::query(
        "UPDATE posts SET not_before = ? WHERE id = ? AND author_id = ? AND status = 'draft'",
    )
    .bind(not_before.map(ts))
    .bind(post_id)
    .bind(me.id)
    .execute(&app.db)
    .await?;
    Ok(())
}

/// When a waiting post will be delivered, as things stand.
pub async fn waiting_eta(app: &App, author: &Member, p: &Post) -> Result<Option<DateTime<Utc>>> {
    if p.status != "waiting" {
        return Ok(None);
    }
    let Some(sent) = p.sent_at.as_deref().map(parse_ts) else {
        return Ok(None);
    };
    let s = settings::load(app).await?;
    Ok(Some(eta_at(
        app,
        &s,
        author.hold_minutes,
        sent,
        p.not_before(),
    )))
}

/// Without batches, a sent post is delivered on the spot, unless its author
/// holds their posts for a while (the scheduler delivers it then).
async fn deliver_if_instant(
    app: &App,
    s: &settings::Settings,
    author: &Member,
    post_id: i64,
    thread_id: i64,
    now: DateTime<Utc>,
) -> Result<()> {
    // Every send passes through here: the web, and email replies and threads.
    super::prefs::auto_follow(app, author, thread_id).await?;
    if !s.batched && author.hold_minutes == 0 {
        deliver_ids(app, &[(post_id, thread_id)], now).await?;
    }
    Ok(())
}

/// Edits this soon after delivery fix typos; they aren't marked as edits.
pub const EDIT_GRACE: Duration = Duration::minutes(5);

/// Someone else's post nobody has seen yet is no post at all to `me`: even
/// that it exists tells that somebody is writing.
fn own_post(p: &Post, me: &Member) -> Result<()> {
    if p.author_id == me.id {
        Ok(())
    } else if matches!(p.status.as_str(), "delivered" | "deleted") {
        forbidden("That's someone else's post.")
    } else {
        Err(AppError::NotFound)
    }
}

// ---------------------------------------------------------------- writing

/// Opens a thread with its first post, as a draft or sent at once.
pub async fn new_thread(
    app: &App,
    me: &Member,
    board_id: i64,
    title: &str,
    body: &str,
    send_now: bool,
    now: DateTime<Utc>,
) -> Result<(Thread, Post)> {
    boards::get(app, board_id).await?;
    let title = text::title(title).map_err(AppError::Invalid)?;
    let body = text::body(body, send_now).map_err(AppError::Invalid)?;
    let mut tx = crate::db::begin(&app.db).await?;
    let thread_id: i64 = sqlx::query_scalar(
        "INSERT INTO threads (board_id, title, created_by, created_at) VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(board_id)
    .bind(&title)
    .bind(me.id)
    .bind(ts(now))
    .fetch_one(&mut *tx)
    .await?;
    let post_id: i64 = sqlx::query_scalar(
        "INSERT INTO posts (thread_id, author_id, body_md, status, created_at, sent_at) VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(thread_id)
    .bind(me.id)
    .bind(&body)
    .bind(if send_now { "waiting" } else { "draft" })
    .bind(ts(now))
    .bind(send_now.then(|| ts(now)))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if send_now {
        let s = settings::load(app).await?;
        deliver_if_instant(app, &s, me, post_id, thread_id, now).await?;
    }
    Ok((
        get_thread(app, thread_id).await?,
        get_post(app, post_id).await?,
    ))
}

/// The member's reply draft in a thread, if any.
pub async fn reply_draft(app: &App, me: &Member, thread_id: i64) -> Result<Option<Post>> {
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        post_cols!(),
        " FROM posts WHERE thread_id = ? AND author_id = ? AND status = 'draft'"
    ))
    .bind(thread_id)
    .bind(me.id)
    .fetch_optional(&app.db)
    .await?)
}

/// Saves the member's reply draft in a thread, creating it if needed.
pub async fn save_reply(
    app: &App,
    me: &Member,
    thread_id: i64,
    body: &str,
    now: DateTime<Utc>,
) -> Result<Post> {
    let thread = get_thread(app, thread_id).await?;
    if !thread.is_delivered() {
        return invalid("This thread hasn't been delivered yet, so it can't have replies.");
    }
    thread.check_open_to(me)?;
    let body = text::body(body, false).map_err(AppError::Invalid)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO posts (thread_id, author_id, body_md, status, created_at) VALUES (?, ?, ?, 'draft', ?)
         ON CONFLICT (thread_id, author_id) WHERE status = 'draft' DO UPDATE SET body_md = excluded.body_md
         RETURNING id",
    )
    .bind(thread_id)
    .bind(me.id)
    .bind(body)
    .bind(ts(now))
    .fetch_all(&app.db)
    .await
    .and_then(returned)?;
    get_post(app, id).await
}

/// Draft → waiting. Returns when it will be delivered.
pub async fn send(
    app: &App,
    me: &Member,
    post_id: i64,
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>> {
    send_at(app, me, post_id, None, now).await
}

/// Draft → waiting, to be delivered no earlier than `not_before` if given.
/// Returns when it will be delivered.
pub async fn send_at(
    app: &App,
    me: &Member,
    post_id: i64,
    not_before: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>> {
    if let Some(nb) = not_before {
        check_schedule(nb, now)?;
    }
    let p = get_post(app, post_id).await?;
    own_post(&p, me)?;
    if p.status != "draft" {
        return invalid("That post was sent already.");
    }
    get_thread(app, p.thread_id).await?.check_open_to(me)?;
    text::body(&p.body_md, true).map_err(AppError::Invalid)?;
    let s = settings::load(app).await?;
    let mut tx = crate::db::begin(&app.db).await?;
    check_daily_cap(&mut tx, app, me, p.thread_id, &s, not_before, now).await?;
    // It may have been sent, discarded or changed elsewhere since it was
    // read. Only the text that was checked goes out.
    let sent = sqlx::query(
        "UPDATE posts SET status = 'waiting', sent_at = ?, not_before = ?
         WHERE id = ? AND status = 'draft' AND body_md = ?",
    )
    .bind(ts(now))
    .bind(not_before.map(ts))
    .bind(post_id)
    .bind(&p.body_md)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if sent.rows_affected() == 0 {
        if get_post(app, post_id).await?.status == "draft" {
            return invalid(
                "This draft was changed on another page just as you sent it. Check the text and send it again.",
            );
        }
        return invalid("That post was sent already.");
    }
    if not_before.is_some() {
        super::prefs::auto_follow(app, me, p.thread_id).await?;
    } else {
        deliver_if_instant(app, &s, me, post_id, p.thread_id, now).await?;
    }
    Ok(eta_at(app, &s, me.hold_minutes, now, not_before))
}

/// Refuses a send that would break the posts-per-thread-per-day setting. A
/// post counts on the day it's meant for: the day it was sent, or the one
/// chosen with "send later". Ask in the transaction that sends it: of two
/// posts at once, the second must count the first.
async fn check_daily_cap(
    conn: &mut sqlx::SqliteConnection,
    app: &App,
    me: &Member,
    thread_id: i64,
    s: &settings::Settings,
    not_before: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<()> {
    let day = local_day(app, not_before.unwrap_or(now));
    if !cap_is_full(conn, app, me, thread_id, s, day).await? {
        return Ok(());
    }
    if day != local_day(app, now) {
        return invalid(format!(
            "This forum takes it slow: {} post(s) per thread per day. Your draft is saved; choose another day for it.",
            s.posts_per_thread_per_day
        ));
    }
    invalid(format!(
        "This forum takes it slow: {} post(s) per thread per day. Your draft is saved; send it tomorrow.",
        s.posts_per_thread_per_day
    ))
}

fn local_day(app: &App, t: DateTime<Utc>) -> NaiveDate {
    t.with_timezone(&app.cfg.tz).date_naive()
}

/// Whether the member's posts in a thread for one day are as many as the
/// forum allows.
async fn cap_is_full(
    conn: &mut sqlx::SqliteConnection,
    app: &App,
    me: &Member,
    thread_id: i64,
    s: &settings::Settings,
    day: NaiveDate,
) -> Result<bool> {
    if s.posts_per_thread_per_day <= 0 {
        return Ok(false);
    }
    let next = day.succ_opt().unwrap_or(day);
    let that_day: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM posts WHERE thread_id = ? AND author_id = ? AND status IN ('waiting', 'delivered')
         AND COALESCE(not_before, sent_at) >= ? AND COALESCE(not_before, sent_at) < ?",
    )
    .bind(thread_id)
    .bind(me.id)
    .bind(ts(schedule::start_of_day(app.cfg.tz, day)))
    .bind(ts(schedule::start_of_day(app.cfg.tz, next)))
    .fetch_one(conn)
    .await?;
    Ok(that_day >= s.posts_per_thread_per_day)
}

/// A reply sent straight away, without a draft (reply by email). Returns the
/// post and when it will be delivered.
pub async fn reply_now(
    app: &App,
    me: &Member,
    thread_id: i64,
    body: &str,
    now: DateTime<Utc>,
) -> Result<(Post, DateTime<Utc>)> {
    let thread = get_thread(app, thread_id).await?;
    if !thread.is_delivered() {
        return invalid("That thread can't take replies yet.");
    }
    thread.check_open_to(me)?;
    let body = text::body(body, true).map_err(AppError::Invalid)?;
    let s = settings::load(app).await?;
    let mut tx = crate::db::begin(&app.db).await?;
    check_daily_cap(&mut tx, app, me, thread_id, &s, None, now).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO posts (thread_id, author_id, body_md, status, created_at, sent_at) VALUES (?, ?, ?, 'waiting', ?, ?) RETURNING id",
    )
    .bind(thread_id)
    .bind(me.id)
    .bind(body)
    .bind(ts(now))
    .bind(ts(now))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    deliver_if_instant(app, &s, me, id, thread_id, now).await?;
    Ok((get_post(app, id).await?, eta(app, &s, me.hold_minutes, now)))
}

/// Edits a post's text (and the thread title, when it's the opening post of
/// the member's own thread). Edits to a delivered post are marked as edited.
pub async fn edit(
    app: &App,
    me: &Member,
    post_id: i64,
    title: Option<&str>,
    body: &str,
    now: DateTime<Utc>,
) -> Result<Post> {
    let p = get_post(app, post_id).await?;
    own_post(&p, me)?;
    if p.status == "deleted" {
        return invalid("That post was deleted.");
    }
    let body = text::body(body, p.status != "draft").map_err(AppError::Invalid)?;
    let thread = get_thread(app, p.thread_id).await?;
    // Ask before the transaction: it holds the only connection.
    let opens_thread = first_post_id(app, thread.id).await? == Some(p.id);
    let mut tx = crate::db::begin(&app.db).await?;
    // Deleted or sent elsewhere since it was read? A deleted post's text must
    // not come back, nor a draft's older text replace what was sent.
    let status: Option<String> = sqlx::query_scalar("SELECT status FROM posts WHERE id = ?")
        .bind(p.id)
        .fetch_optional(&mut *tx)
        .await?;
    match (p.status.as_str(), status.as_deref().unwrap_or("deleted")) {
        // Withdrawn into the draft that its author has in the thread.
        ("waiting", "deleted") => {
            return invalid("That post was withdrawn just now. Its text is in your drafts.");
        }
        (_, "deleted") => return invalid("That post was deleted."),
        ("draft", "waiting" | "delivered") => return invalid("That post was sent already."),
        _ => {}
    }
    if let Some(title) = title
        && thread.created_by == me.id
        && opens_thread
    {
        let title = text::title(title).map_err(AppError::Invalid)?;
        sqlx::query("UPDATE threads SET title = ? WHERE id = ?")
            .bind(title)
            .bind(thread.id)
            .execute(&mut *tx)
            .await?;
    }
    if body != p.body_md {
        let fresh = p
            .delivered_at
            .as_deref()
            .is_some_and(|d| now - crate::db::parse_ts(d) <= EDIT_GRACE);
        // An older post whose letters are only put together reads the same.
        let same = body == text::composed(&p.body_md);
        let edited = (p.status == "delivered" && !fresh && !same).then(|| ts(now));
        sqlx::query(
            "UPDATE posts SET body_md = ?, edited_at = COALESCE(?, edited_at) WHERE id = ?",
        )
        .bind(&body)
        .bind(edited)
        .bind(p.id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    if p.status != "draft" {
        uploads::taken_out(app, post_id, &p.body_md, &body).await?;
    }
    match get_post(app, post_id).await {
        // Withdrawn into another draft since, with the text saved here.
        Err(AppError::NotFound) => Ok(Post { body_md: body, ..p }),
        saved => saved,
    }
}

/// Waiting → draft. If the member already has a reply draft in the thread,
/// the withdrawn text is added to it, so nothing is lost. Returns the draft.
pub async fn withdraw(app: &App, me: &Member, post_id: i64) -> Result<Post> {
    let p = get_post(app, post_id).await?;
    own_post(&p, me)?;
    let mut tx = crate::db::begin(&app.db).await?;
    let Some(draft_id) = to_draft(&mut tx, post_id).await? else {
        return invalid("Only a post that is waiting for delivery can be withdrawn.");
    };
    tx.commit().await?;
    get_post(app, draft_id).await
}

/// Withdraws everything a member has waiting, on the caller's transaction:
/// someone an admin shuts out mustn't go on posting. Nothing is lost, since
/// the posts are drafts again if they're let back in.
pub async fn withdraw_all_of(conn: &mut sqlx::SqliteConnection, member_id: i64) -> Result<()> {
    let waiting: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM posts WHERE author_id = ? AND status = 'waiting' ORDER BY sent_at, id",
    )
    .bind(member_id)
    .fetch_all(&mut *conn)
    .await?;
    for id in waiting {
        to_draft(&mut *conn, id).await?;
    }
    Ok(())
}

/// Turns a waiting post into its author's draft in that thread and returns
/// the draft's id. None if it isn't waiting (any more): the status is read
/// here, on the transaction that changes it, because the scheduler may have
/// delivered the post since the caller looked.
async fn to_draft(tx: &mut sqlx::SqliteConnection, post_id: i64) -> Result<Option<i64>> {
    let post: Option<(i64, i64, String)> = sqlx::query_as(
        "SELECT thread_id, author_id, body_md FROM posts WHERE id = ? AND status = 'waiting'",
    )
    .bind(post_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((thread_id, author_id, body_md)) = post else {
        return Ok(None);
    };
    let existing: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, body_md FROM posts WHERE thread_id = ? AND author_id = ? AND status = 'draft'",
    )
    .bind(thread_id)
    .bind(author_id)
    .fetch_optional(&mut *tx)
    .await?;
    let draft_id = match existing {
        Some((id, body)) => {
            let merged = if body.trim().is_empty() {
                body_md
            } else {
                format!("{}\n\n{body_md}", body.trim_end())
            };
            sqlx::query("UPDATE posts SET body_md = ? WHERE id = ?")
                .bind(merged)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE uploads SET post_id = ? WHERE post_id = ?")
                .bind(id)
                .bind(post_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM posts WHERE id = ?")
                .bind(post_id)
                .execute(&mut *tx)
                .await?;
            id
        }
        None => {
            sqlx::query(
                "UPDATE posts SET status = 'draft', sent_at = NULL, not_before = NULL WHERE id = ?",
            )
            .bind(post_id)
            .execute(&mut *tx)
            .await?;
            post_id
        }
    };
    Ok(Some(draft_id))
}

/// Throws a draft away, with its images. A thread left with no posts goes
/// too. Returns the thread if it still exists.
pub async fn discard_draft(app: &App, me: &Member, post_id: i64) -> Result<Option<i64>> {
    let p = get_post(app, post_id).await?;
    own_post(&p, me)?;
    if p.status != "draft" {
        return invalid("Only a draft can be discarded.");
    }
    let ups = uploads::only_in(app, p.id).await?;
    let mut tx = crate::db::begin(&app.db).await?;
    uploads::delete_rows(&mut tx, &ups).await?;
    // It may have been sent since it was read; then it stays, images and all.
    let gone = sqlx::query("DELETE FROM posts WHERE id = ? AND status = 'draft'")
        .bind(p.id)
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() == 0 {
        return invalid("Only a draft can be discarded.");
    }
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM posts WHERE thread_id = ?")
        .bind(p.thread_id)
        .fetch_one(&mut *tx)
        .await?;
    if left == 0 {
        sqlx::query("DELETE FROM threads WHERE id = ?")
            .bind(p.thread_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    uploads::remove_all_files(app, &ups).await;
    Ok((left > 0).then_some(p.thread_id))
}

/// Deletes a delivered post (its author, or an admin). A placeholder stays
/// in the thread; the text and images are gone.
pub async fn delete(app: &App, me: &Member, post_id: i64) -> Result<()> {
    let p = get_post(app, post_id).await?;
    if !me.is_admin() || matches!(p.status.as_str(), "draft" | "waiting") {
        own_post(&p, me)?;
    }
    match p.status.as_str() {
        "delivered" => {}
        "deleted" => return Ok(()),
        _ => return invalid("Withdraw or discard it instead; it hasn't been delivered."),
    }
    let ups = uploads::only_in(app, p.id).await?;
    let mut tx = crate::db::begin(&app.db).await?;
    uploads::delete_rows(&mut tx, &ups).await?;
    let gone = sqlx::query(
        "UPDATE posts SET status = 'deleted', body_md = '' WHERE id = ? AND status = 'delivered'",
    )
    .bind(p.id)
    .execute(&mut *tx)
    .await?;
    if gone.rows_affected() == 0 {
        // Somebody else was first, and it's in the log if it should be.
        return Ok(());
    }
    if p.author_id != me.id {
        let target = moderation::Target {
            member: Some(p.author_id),
            thread: Some(p.thread_id),
            post: Some(p.id),
        };
        let what = moderation::action::DELETE_POST;
        moderation::record(&mut tx, app.now(), me, what, target, "").await?;
    }
    tx.commit().await?;
    uploads::remove_all_files(app, &ups).await;
    Ok(())
}

/// Every delivered post of a member, deleted at their request (admin only).
/// Returns how many.
pub async fn delete_all_by(app: &App, admin: &Member, member_id: i64) -> Result<usize> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    let (n, ups) = erase_plan(app, member_id).await?;
    let mut tx = crate::db::begin(&app.db).await?;
    erase_rows_of(&mut tx, member_id, &ups).await?;
    let target = moderation::Target {
        member: Some(member_id),
        ..Default::default()
    };
    let what = moderation::action::DELETE_ALL_POSTS;
    moderation::record(&mut tx, app.now(), admin, what, target, &n.to_string()).await?;
    tx.commit().await?;
    uploads::remove_all_files(app, &ups).await;
    Ok(n)
}

/// What erasing a member's posts will remove, read before the transaction:
/// how many posts, and their images.
pub(super) async fn erase_plan(app: &App, member_id: i64) -> Result<(usize, Vec<uploads::Upload>)> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM posts WHERE author_id = ? AND status IN ('delivered', 'waiting', 'draft')",
    )
    .bind(member_id)
    .fetch_all(&app.db)
    .await?;
    Ok((ids.len(), uploads::of_posts(app, &ids).await?))
}

/// Deletes every post a member wrote (delivered ones leave a "deleted" mark),
/// their images (rows only; files after commit) and the notes on threads
/// they started, on the caller's transaction.
pub(super) async fn erase_rows_of(
    conn: &mut sqlx::SqliteConnection,
    member_id: i64,
    ups: &[uploads::Upload],
) -> Result<()> {
    super::notes::erase_of(&mut *conn, member_id).await?;
    uploads::delete_rows(&mut *conn, ups).await?;
    sqlx::query("UPDATE posts SET status = 'deleted', body_md = '' WHERE author_id = ? AND status = 'delivered'")
        .bind(member_id)
        .execute(&mut *conn)
        .await?;
    // Undelivered posts were never seen; they simply go, with any empty thread.
    sqlx::query("DELETE FROM posts WHERE author_id = ? AND status IN ('waiting', 'draft')")
        .bind(member_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM threads WHERE NOT EXISTS (SELECT 1 FROM posts WHERE posts.thread_id = threads.id)")
        .execute(&mut *conn)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------- delivery

/// Delivers the posts that are still waiting, and returns how many were.
async fn deliver_ids(app: &App, ids: &[(i64, i64)], now: DateTime<Utc>) -> Result<usize> {
    let mut tx = crate::db::begin(&app.db).await?;
    let delivered = deliver_in(&mut tx, ids, now).await?;
    tx.commit().await?;
    Ok(delivered)
}

/// The same, as a part of the caller's transaction.
async fn deliver_in(
    conn: &mut sqlx::SqliteConnection,
    ids: &[(i64, i64)],
    now: DateTime<Utc>,
) -> Result<usize> {
    let mut delivered = 0;
    let mut seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM posts")
        .fetch_one(&mut *conn)
        .await?;
    for (id, thread_id) in ids {
        seq += 1;
        let done = sqlx::query("UPDATE posts SET status = 'delivered', delivered_at = ?, seq = ? WHERE id = ? AND status = 'waiting'")
            .bind(ts(now))
            .bind(seq)
            .bind(id)
            .execute(&mut *conn)
            .await?;
        // Delivered already (a second click, or the scheduler first): the
        // thread must not move to a seq no post has.
        if done.rows_affected() == 0 {
            seq -= 1;
            continue;
        }
        delivered += 1;
        sqlx::query("UPDATE threads SET last_delivered_at = ?, last_seq = ? WHERE id = ?")
            .bind(ts(now))
            .bind(seq)
            .bind(thread_id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(delivered)
}

/// Delivers every waiting post whose slot has come. Safe to run at any time
/// and as often as you like. Returns how many posts went out.
pub async fn deliver_due(app: &App, now: DateTime<Utc>) -> Result<usize> {
    let s = settings::load(app).await?;
    let due: Vec<(i64, i64)> = if s.batched {
        let cutoff = schedule::delivery_cutoff(now, s.hold(), &s.slots, app.cfg.tz);
        // A scheduled post goes with the first batch at or after its time.
        let slot = schedule::last_slot(now, &s.slots, app.cfg.tz);
        sqlx::query_as(
            "SELECT id, thread_id FROM posts WHERE status = 'waiting' AND sent_at <= ?
             AND (not_before IS NULL OR not_before <= ?) ORDER BY sent_at, id",
        )
        .bind(ts(cutoff))
        .bind(ts(slot))
        .fetch_all(&app.db)
        .await?
    } else {
        // Without batches a post waits only for its author's own hold
        // (and anything left from when there were batches goes at once).
        // A scheduled post also waits for its time.
        let waiting: Vec<(i64, i64, String, i64, Option<String>)> = sqlx::query_as(
            "SELECT p.id, p.thread_id, p.sent_at, m.hold_minutes, p.not_before FROM posts p JOIN members m ON m.id = p.author_id
             WHERE p.status = 'waiting' AND p.sent_at IS NOT NULL ORDER BY p.sent_at, p.id",
        )
        .fetch_all(&app.db)
        .await?;
        waiting
            .into_iter()
            .filter(|(_, _, sent, hold, nb)| {
                parse_ts(sent) + Duration::minutes(*hold) <= now
                    && nb.as_deref().is_none_or(|nb| parse_ts(nb) <= now)
            })
            .map(|(id, thread, _, _, _)| (id, thread))
            .collect()
    };
    if !due.is_empty() {
        deliver_ids(app, &due, now).await?;
    }
    Ok(due.len())
}

/// An admin's announcement skips the queue ("the server moves tonight").
/// Without batches anyone may skip their own hold.
pub async fn deliver_now(app: &App, me: &Member, post_id: i64, now: DateTime<Utc>) -> Result<()> {
    let s = settings::load(app).await?;
    let p = get_post(app, post_id).await?;
    own_post(&p, me)?;
    if s.batched && !me.is_admin() {
        return forbidden("Only admins can deliver a post at once.");
    }
    if p.status != "waiting" {
        return invalid("Send the post first; only a waiting post can be delivered at once.");
    }
    // One meant for another day now counts on this one, and frees its own.
    // All in one go: two at once mustn't both take the last place, and one
    // that can't be delivered after all keeps its day.
    let today = local_day(app, now);
    let mut tx = crate::db::begin(&app.db).await?;
    let not_before: Option<String> =
        sqlx::query_scalar("SELECT not_before FROM posts WHERE id = ? AND status = 'waiting'")
            .bind(p.id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
    if not_before.is_some_and(|nb| local_day(app, parse_ts(&nb)) != today) {
        if cap_is_full(&mut tx, app, me, p.thread_id, &s, today).await? {
            return invalid(format!(
                "This forum takes it slow: {} post(s) per thread per day. This one goes out on the day you chose.",
                s.posts_per_thread_per_day
            ));
        }
        sqlx::query("UPDATE posts SET not_before = ? WHERE id = ? AND status = 'waiting'")
            .bind(ts(now))
            .bind(p.id)
            .execute(&mut *tx)
            .await?;
    }
    let delivered = deliver_in(&mut tx, &[(p.id, p.thread_id)], now).await?;
    tx.commit().await?;
    if delivered == 0
        && !get_post(app, p.id)
            .await
            .is_ok_and(|p| p.status == "delivered")
    {
        return invalid("That post was withdrawn just now. Its text is in your drafts.");
    }
    Ok(())
}

// ---------------------------------------------------------------- reading

/// A post with what a page needs to show it.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct PostView {
    #[sqlx(flatten)]
    pub post: Post,
    pub author_name: String,
    pub author_avatar: Option<i64>,
}

macro_rules! view_select {
    () => {
        "SELECT p.id, p.thread_id, p.author_id, p.body_md, p.status, p.created_at, p.sent_at, p.delivered_at, p.seq, p.edited_at, p.not_before,
                m.display_name AS author_name, m.avatar_upload_id AS author_avatar
         FROM posts p JOIN members m ON m.id = p.author_id"
    };
}

/// What a thread shows about someone beside their posts.
#[derive(sqlx::FromRow)]
pub struct ThreadAuthor {
    pub id: i64,
    pub signature: String,
    /// Delivered posts on the whole forum. Drafts, waiting and deleted
    /// posts don't count: nobody else may know of them.
    pub post_count: i64,
    /// Still on the members page.
    pub listed: bool,
}

pub type ThreadAuthors = std::collections::HashMap<i64, ThreadAuthor>;

pub struct ThreadPage {
    pub authors: ThreadAuthors,
    pub thread: Thread,
    pub board: Board,
    /// Delivered (and deleted) posts in delivery order.
    pub posts: Vec<PostView>,
    /// The viewer's own posts waiting for delivery, with their delivery times.
    pub waiting: Vec<(PostView, DateTime<Utc>)>,
    pub draft: Option<Post>,
    pub first_post_id: Option<i64>,
    /// Where the viewer stopped reading last time.
    pub first_unread_id: Option<i64>,
}

/// Loads a thread for a member and moves their read position to its end.
/// A delivered thread's posts for the print view. Unlike the thread page it
/// marks nothing read: a printout is not a visit, and the posts stay in the
/// reader's next digest.
pub async fn thread_for_print(
    app: &App,
    me: &Member,
    thread_id: i64,
) -> Result<(Thread, Board, Vec<PostView>)> {
    let thread = get_thread(app, thread_id).await?;
    if !thread.visible_to(me) || !thread.is_delivered() {
        return Err(AppError::NotFound);
    }
    let board = boards::get(app, thread.board_id).await?;
    let posts: Vec<PostView> = sqlx::query_as(concat!(
        view_select!(),
        " WHERE p.thread_id = ? AND p.seq IS NOT NULL ORDER BY p.seq"
    ))
    .bind(thread_id)
    .fetch_all(&app.db)
    .await?;
    Ok((thread, board, posts))
}

/// A post to quote: delivered, in a thread `me` may read. Marks nothing read.
pub async fn quotable(app: &App, me: &Member, post_id: i64) -> Result<PostView> {
    let v: PostView = sqlx::query_as(concat!(
        view_select!(),
        " WHERE p.id = ? AND p.status = 'delivered'"
    ))
    .bind(post_id)
    .fetch_optional(&app.db)
    .await?
    .ok_or(AppError::NotFound)?;
    if !get_thread(app, v.post.thread_id).await?.visible_to(me) {
        return Err(AppError::NotFound);
    }
    Ok(v)
}

pub async fn thread_page(app: &App, me: &Member, thread_id: i64) -> Result<ThreadPage> {
    let thread = get_thread(app, thread_id).await?;
    if !thread.visible_to(me) {
        return Err(AppError::NotFound);
    }
    let board = boards::get(app, thread.board_id).await?;
    let posts: Vec<PostView> = sqlx::query_as(concat!(
        view_select!(),
        " WHERE p.thread_id = ? AND p.seq IS NOT NULL ORDER BY p.seq"
    ))
    .bind(thread_id)
    .fetch_all(&app.db)
    .await?;
    let s = settings::load(app).await?;
    let waiting: Vec<PostView> = sqlx::query_as(concat!(
        view_select!(),
        " WHERE p.thread_id = ? AND p.author_id = ? AND p.status = 'waiting' ORDER BY p.sent_at, p.id"
    ))
    .bind(thread_id)
    .bind(me.id)
    .fetch_all(&app.db)
    .await?;
    let waiting = waiting
        .into_iter()
        .map(|v| {
            let sent = parse_ts(v.post.sent_at.as_deref().unwrap_or(&v.post.created_at));
            let nb = v.post.not_before();
            (v, eta_at(app, &s, me.hold_minutes, sent, nb))
        })
        .collect();
    // Counted once per author, however often they write in the thread.
    let authors = sqlx::query_as::<_, ThreadAuthor>(
        "SELECT m.id, m.signature, m.status != 'removed' AS listed,
                (SELECT count(*) FROM posts WHERE author_id = m.id AND status = 'delivered') AS post_count
         FROM members m WHERE m.id IN (
             SELECT author_id FROM posts WHERE thread_id = ?
             AND (status = 'delivered' OR (author_id = ? AND status = 'waiting')))",
    )
    .bind(thread_id)
    .bind(me.id)
    .fetch_all(&app.db)
    .await?
    .into_iter()
    .map(|a| (a.id, a))
    .collect();
    let read = read_position(app, me, thread_id).await?;
    let first_unread_id = posts
        .iter()
        .find(|v| {
            v.post.status == "delivered"
                && v.post.seq.unwrap_or(0) > read
                && v.post.author_id != me.id
        })
        .map(|v| v.post.id);
    mark_read(app, me, thread_id, thread.last_seq).await?;
    Ok(ThreadPage {
        authors,
        draft: reply_draft(app, me, thread_id).await?,
        first_post_id: first_post_id(app, thread_id).await?,
        thread,
        board,
        posts,
        waiting,
        first_unread_id,
    })
}

/// The first post by someone else that `me` hasn't read in a thread.
pub async fn first_unread(app: &App, me: &Member, thread_id: i64) -> Result<Option<i64>> {
    let read = read_position(app, me, thread_id).await?;
    Ok(sqlx::query_scalar(
        "SELECT id FROM posts
         WHERE thread_id = ? AND status = 'delivered' AND seq > ? AND author_id != ?
         ORDER BY seq LIMIT 1",
    )
    .bind(thread_id)
    .bind(read)
    .bind(me.id)
    .fetch_optional(&app.db)
    .await?)
}

async fn read_position(app: &App, me: &Member, thread_id: i64) -> Result<i64> {
    let mark: Option<i64> = sqlx::query_scalar(
        "SELECT last_read_seq FROM read_marks WHERE member_id = ? AND thread_id = ?",
    )
    .bind(me.id)
    .bind(thread_id)
    .fetch_optional(&app.db)
    .await?;
    Ok(mark.unwrap_or(me.joined_seq))
}

pub async fn mark_read(app: &App, me: &Member, thread_id: i64, seq: i64) -> Result<()> {
    sqlx::query(
        "INSERT INTO read_marks (member_id, thread_id, last_read_seq) VALUES (?, ?, ?)
         ON CONFLICT (member_id, thread_id) DO UPDATE SET last_read_seq = MAX(last_read_seq, excluded.last_read_seq)",
    )
    .bind(me.id)
    .bind(thread_id)
    .bind(seq)
    .execute(&app.db)
    .await?;
    Ok(())
}

/// The unread count can shrink in another tab. Size the form against
/// delivered threads, which remain even when a delivered post is erased.
pub async fn delivered_thread_count(app: &App) -> Result<usize> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM threads WHERE last_seq > 0")
        .fetch_one(&app.db)
        .await?;
    Ok(count as usize)
}

/// Each delivery sequence identifies both a thread and the last post the
/// reader chose to mark. Never substitute the thread's current last_seq.
/// False means the form was stale or malformed and no marks were written.
pub async fn mark_listed_read(app: &App, me: &Member, listed: &[i64]) -> Result<bool> {
    let maximum: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM posts")
        .fetch_one(&app.db)
        .await?;
    if listed.is_empty()
        || listed
            .iter()
            .any(|&seq| seq <= me.joined_seq || seq > maximum)
    {
        return Ok(false);
    }

    // One atomic statement, including the mute check. Grouping also makes
    // repeated entries harmless. Deleted placeholders keep their delivery sequence.
    sqlx::query(
        "INSERT INTO read_marks (member_id, thread_id, last_read_seq)
         SELECT ?1, p.thread_id, MAX(p.seq) FROM posts p
         WHERE p.seq IN (SELECT value FROM json_each(?2))
           AND p.seq IS NOT NULL AND p.author_id != ?1
           AND NOT EXISTS (SELECT 1 FROM thread_prefs tp WHERE tp.member_id = ?1
                           AND tp.thread_id = p.thread_id AND tp.mode = 'muted')
         GROUP BY p.thread_id
         ON CONFLICT (member_id, thread_id) DO UPDATE SET last_read_seq = MAX(last_read_seq, excluded.last_read_seq)",
    )
    .bind(me.id)
    .bind(serde_json::json!(listed).to_string())
    .execute(&app.db)
    .await?;
    Ok(true)
}

/// One thread on the "new since your last visit" page.
#[derive(Debug, Clone, PartialEq)]
pub struct Unread {
    pub thread: Thread,
    pub board: Board,
    pub new_posts: i64,
    pub last_unread_seq: i64,
    pub authors: Vec<String>,
    pub first_unread: PostView,
    /// The newest unread post, which may be by someone else.
    pub latest: PostView,
    /// True when the whole thread is new to the viewer.
    pub is_new_thread: bool,
    /// Words in the unread posts, for the reading-time estimate.
    pub words: usize,
}

/// Threads with posts the member hasn't read, oldest news first, so the page
/// reads in the order things happened. Their own posts don't count.
pub async fn unread(app: &App, me: &Member) -> Result<Vec<Unread>> {
    unread_through(app, me, i64::MAX).await
}

/// `unread` as it stood at delivery `cutoff`: only posts up to it count,
/// so Home's list, counts and read marks match the round its links carry,
/// even if something is delivered while the list is being built.
pub async fn unread_through(app: &App, me: &Member, cutoff: i64) -> Result<Vec<Unread>> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT t.id, COALESCE(rm.last_read_seq, ?) AS read
         FROM threads t LEFT JOIN read_marks rm ON rm.thread_id = t.id AND rm.member_id = ?
         WHERE t.last_delivered_at IS NOT NULL AND t.last_seq > COALESCE(rm.last_read_seq, ?)
           AND NOT EXISTS (SELECT 1 FROM thread_prefs tp
                           WHERE tp.thread_id = t.id AND tp.member_id = ? AND tp.mode = 'muted')",
    )
    .bind(me.joined_seq)
    .bind(me.id)
    .bind(me.joined_seq)
    .bind(me.id)
    .fetch_all(&app.db)
    .await?;
    let mut out = Vec::new();
    for (thread_id, read) in rows {
        let new: Vec<PostView> = sqlx::query_as(concat!(
            view_select!(),
            " WHERE p.thread_id = ? AND p.status = 'delivered' AND p.seq > ? AND p.seq <= ?",
            " AND p.author_id != ? ORDER BY p.seq"
        ))
        .bind(thread_id)
        .bind(read)
        .bind(cutoff)
        .bind(me.id)
        .fetch_all(&app.db)
        .await?;
        let Some(last_unread_seq) = new.last().and_then(|v| v.post.seq) else {
            continue;
        };
        let (Some(first), Some(latest)) = (new.first().cloned(), new.last().cloned()) else {
            continue;
        };
        let thread = get_thread(app, thread_id).await?;
        let mut authors: Vec<String> = Vec::new();
        for v in &new {
            if !authors.contains(&v.author_name) {
                authors.push(v.author_name.clone());
            }
        }
        let first_seq: Option<i64> = sqlx::query_scalar(
            "SELECT MIN(seq) FROM posts WHERE thread_id = ? AND seq IS NOT NULL",
        )
        .bind(thread_id)
        .fetch_one(&app.db)
        .await?;
        out.push(Unread {
            board: boards::get(app, thread.board_id).await?,
            // New to them only if the first post they haven't read opens it
            // (their own opening post doesn't make a reply a new thread).
            is_new_thread: first_seq.is_some_and(|s| s > read) && first.post.seq == first_seq,
            thread,
            new_posts: new.len() as i64,
            words: new
                .iter()
                .map(|v| crate::domain::markdown::word_count(&v.post.body_md))
                .sum(),
            last_unread_seq,
            authors,
            first_unread: first,
            latest,
        });
    }
    out.sort_by_key(|u| u.first_unread.post.seq);
    Ok(out)
}

/// The newest delivery's sequence: where a reading round started on Home
/// ends.
pub async fn newest_seq(app: &App) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM posts")
            .fetch_one(&app.db)
            .await?,
    )
}

/// Where a reading round goes after the open thread.
#[derive(Debug, Clone, PartialEq)]
pub enum RoundNext {
    /// The thread whose first unread post is the oldest up to the cutoff.
    Next(Box<Unread>),
    /// Nothing left up to the cutoff; `more` if something newer arrived.
    Done { more: bool },
}

/// The next stop in a reading round that ends at `cutoff`, leaving out the
/// open thread. Uses Home's rules for what counts as unread.
pub async fn round_next(
    app: &App,
    me: &Member,
    cutoff: i64,
    open_thread: i64,
) -> Result<RoundNext> {
    let rest: Vec<Unread> = unread(app, me)
        .await?
        .into_iter()
        .filter(|u| u.thread.id != open_thread)
        .collect();
    // `unread` lists oldest news first.
    match rest
        .iter()
        .position(|u| u.first_unread.post.seq.is_some_and(|s| s <= cutoff))
    {
        Some(i) => Ok(RoundNext::Next(Box::new(
            rest.into_iter().nth(i).expect("found"),
        ))),
        None => Ok(RoundNext::Done {
            more: !rest.is_empty(),
        }),
    }
}

/// One row on a board's thread list.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadRow {
    pub thread: Thread,
    pub started_by: String,
    /// When the opening post was delivered; None until it is. Not the
    /// thread's created_at, which is when its first draft was saved.
    pub started_at: Option<String>,
    /// Who wrote the last post that's still there, and when it came.
    pub last_post: Option<(String, String)>,
    /// The first post the viewer hasn't read, if any: where their reading
    /// goes on. Their own posts don't count, and a muted thread has none.
    pub first_unread_id: Option<i64>,
    /// How many posts they haven't read, by the same rules.
    pub new_posts: i64,
    /// "muted", "followed" or "normal".
    pub pref: super::prefs::Mode,
}

impl ThreadRow {
    pub fn unread(&self) -> bool {
        self.first_unread_id.is_some()
    }
}

pub const BOARD_PAGE: i64 = 50;

/// A board's threads, the one with the newest post first; the viewer's own
/// undelivered threads on top. By seq and not by time, which all posts of a
/// batch share.
pub async fn board_threads(
    app: &App,
    me: &Member,
    board_id: i64,
    page: i64,
) -> Result<(Vec<ThreadRow>, bool)> {
    let threads: Vec<Thread> = sqlx::query_as(concat!(
        "SELECT ",
        thread_cols!(),
        " FROM threads
         WHERE board_id = ? AND (last_delivered_at IS NOT NULL OR created_by = ?)
         ORDER BY last_delivered_at IS NOT NULL, last_seq DESC, id DESC
         LIMIT ? OFFSET ?"
    ))
    .bind(board_id)
    .bind(me.id)
    .bind(BOARD_PAGE + 1)
    .bind(page.max(0) * BOARD_PAGE)
    .fetch_all(&app.db)
    .await?;
    let more = threads.len() as i64 > BOARD_PAGE;
    let mut out = Vec::new();
    for t in threads.into_iter().take(BOARD_PAGE as usize) {
        let started_by: String =
            sqlx::query_scalar("SELECT display_name FROM members WHERE id = ?")
                .bind(t.created_by)
                .fetch_one(&app.db)
                .await?;
        let started_at: Option<String> = sqlx::query_scalar(
            "SELECT delivered_at FROM posts
             WHERE thread_id = ? AND seq IS NOT NULL ORDER BY seq LIMIT 1",
        )
        .bind(t.id)
        .fetch_optional(&app.db)
        .await?
        .flatten();
        let last_post: Option<(String, String)> = sqlx::query_as(
            "SELECT m.display_name, p.delivered_at FROM posts p JOIN members m ON m.id = p.author_id
             WHERE p.thread_id = ? AND p.status = 'delivered' ORDER BY p.seq DESC LIMIT 1",
        )
        .bind(t.id)
        .fetch_optional(&app.db)
        .await?;
        let read = read_position(app, me, t.id).await?;
        let pref = super::prefs::get(app, me, t.id).await?;
        let (first_unread_id, new_posts): (Option<i64>, i64) = if t.is_delivered()
            && pref != super::prefs::Mode::Muted
        {
            sqlx::query_as(
                    "SELECT (SELECT id FROM posts WHERE thread_id = ?1 AND status = 'delivered'
                               AND seq > ?2 AND author_id != ?3 ORDER BY seq LIMIT 1),
                            (SELECT count(*) FROM posts WHERE thread_id = ?1 AND status = 'delivered'
                               AND seq > ?2 AND author_id != ?3)",
                )
                .bind(t.id)
                .bind(read)
                .bind(me.id)
                .fetch_one(&app.db)
                .await?
        } else {
            (None, 0)
        };
        out.push(ThreadRow {
            thread: t,
            started_by,
            started_at,
            last_post,
            first_unread_id,
            new_posts,
            pref,
        });
    }
    Ok((out, more))
}

/// The member's drafts and waiting posts, with their threads.
pub struct Queued {
    pub post: Post,
    pub thread: Thread,
    pub board: Board,
    pub eta: Option<DateTime<Utc>>,
}

pub async fn my_queue(app: &App, me: &Member) -> Result<Vec<Queued>> {
    let posts: Vec<Post> = sqlx::query_as(concat!(
        "SELECT ",
        post_cols!(),
        " FROM posts WHERE author_id = ? AND status IN ('draft', 'waiting') ORDER BY status = 'draft', COALESCE(sent_at, created_at)"
    ))
    .bind(me.id)
    .fetch_all(&app.db)
    .await?;
    let s = settings::load(app).await?;
    let mut out = Vec::new();
    for post in posts {
        let thread = get_thread(app, post.thread_id).await?;
        let board = boards::get(app, thread.board_id).await?;
        let eta = post
            .sent_at
            .as_deref()
            .map(|t| eta_at(app, &s, me.hold_minutes, parse_ts(t), post.not_before()));
        out.push(Queued {
            post,
            thread,
            board,
            eta,
        });
    }
    Ok(out)
}

pub async fn queue_counts(app: &App, me: &Member) -> Result<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT COALESCE(SUM(status = 'draft'), 0), COALESCE(SUM(status = 'waiting'), 0)
         FROM posts WHERE author_id = ? AND status IN ('draft', 'waiting')",
    )
    .bind(me.id)
    .fetch_one(&app.db)
    .await?)
}

/// What the sidebar shows: unread threads per board, and how many posts go
/// out with the next batch (none without batches).
#[derive(Debug, Clone, Default)]
pub struct Overview {
    pub unread_by_board: std::collections::HashMap<i64, i64>,
    pub waiting_total: i64,
}

pub async fn overview(app: &App, me: &Member) -> Result<Overview> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        // The thread's newest seq rules most threads out without a look at
        // their posts, of which there may be very many.
        "SELECT t.board_id, count(*)
         FROM threads t
         LEFT JOIN read_marks rm ON rm.thread_id = t.id AND rm.member_id = ?
         WHERE t.last_seq > COALESCE(rm.last_read_seq, ?)
           AND EXISTS (SELECT 1 FROM posts p
                       WHERE p.thread_id = t.id AND p.status = 'delivered'
                         AND p.seq > COALESCE(rm.last_read_seq, ?) AND p.author_id != ?)
           AND NOT EXISTS (SELECT 1 FROM thread_prefs tp
                           WHERE tp.thread_id = t.id AND tp.member_id = ? AND tp.mode = 'muted')
         GROUP BY t.board_id",
    )
    .bind(me.id)
    .bind(me.joined_seq)
    .bind(me.joined_seq)
    .bind(me.id)
    .bind(me.id)
    .fetch_all(&app.db)
    .await?;
    let s = settings::load(app).await?;
    let waiting_total = if s.batched {
        // As `deliver_due` will choose them.
        let slot = schedule::next_slot(app.now(), &s.slots, app.cfg.tz);
        sqlx::query_scalar(
            "SELECT count(*) FROM posts WHERE status = 'waiting' AND sent_at <= ?
             AND (not_before IS NULL OR not_before <= ?)",
        )
        .bind(ts(slot - s.hold()))
        .bind(ts(slot))
        .fetch_one(&app.db)
        .await?
    } else {
        0
    };
    Ok(Overview {
        unread_by_board: rows.into_iter().collect(),
        waiting_total,
    })
}

/// Admin: rename a thread and/or move it to another board.
pub async fn admin_update_thread(
    app: &App,
    me: &Member,
    thread_id: i64,
    title: &str,
    board_id: i64,
) -> Result<()> {
    if !me.is_admin() {
        return Err(AppError::Forbidden("Only admins can do that.".into()));
    }
    let title = text::title(title).map_err(AppError::Invalid)?;
    let old = get_thread(app, thread_id).await?;
    // An unpublished thread is its author's alone: its title mustn't reach
    // the log, and admins can't see it to rename it anyway.
    if !old.is_delivered() {
        return Err(AppError::NotFound);
    }
    let old_board = super::boards::get(app, old.board_id).await?;
    super::boards::get(app, board_id).await?;
    let now = app.now();
    let mut tx = crate::db::begin(&app.db).await?;
    sqlx::query("UPDATE threads SET title = ?, board_id = ? WHERE id = ?")
        .bind(&title)
        .bind(board_id)
        .bind(thread_id)
        .execute(&mut *tx)
        .await?;
    let target = moderation::Target {
        member: Some(old.created_by),
        thread: Some(thread_id),
        post: None,
    };
    // The form sends the title along; an old one may have letters in two
    // pieces.
    if text::composed(&old.title) != title {
        let what = moderation::action::RENAME;
        moderation::record(&mut tx, now, me, what, target, &old.title).await?;
    }
    if old.board_id != board_id {
        let what = moderation::action::MOVE;
        moderation::record(&mut tx, now, me, what, target, &old_board.name).await?;
    }
    tx.commit().await?;
    Ok(())
}
