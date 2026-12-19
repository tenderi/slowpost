//! The digest: a periodic email with the posts a member hasn't read yet, in
//! full. It is the forum's only notification.

use super::members::Member;
use super::settings::{self, Settings};
use super::{App, Email, Result};
use crate::db::{parse_ts, ts};
use crate::domain::markdown::{self, Target};
use crate::domain::schedule;
use chrono::{DateTime, Utc};

/// Most posts in one email; the rest wait on the forum.
pub const MAX_POSTS: usize = 200;

#[derive(Debug, sqlx::FromRow)]
struct Row {
    seq: i64,
    thread_id: i64,
    title: String,
    board: String,
    author: String,
    body_md: String,
    delivered_at: String,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn format_time(t: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    t.with_timezone(&tz).format("%a %-d %b, %H:%M").to_string()
}

/// The digest for one member, if they have anything unread, and the seq it
/// covers up to.
pub async fn build(app: &App, m: &Member, s: &Settings) -> Result<(Option<Email>, i64)> {
    let max_seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM posts")
        .fetch_one(&app.db)
        .await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT p.seq, p.thread_id, t.title, b.name AS board, a.display_name AS author, p.body_md, p.delivered_at
         FROM posts p
         JOIN threads t ON t.id = p.thread_id
         JOIN boards b ON b.id = t.board_id
         JOIN members a ON a.id = p.author_id
         LEFT JOIN read_marks rm ON rm.thread_id = p.thread_id AND rm.member_id = ?
         WHERE p.status = 'delivered' AND p.seq > ? AND p.seq <= ? AND p.author_id != ?
           AND p.seq > COALESCE(rm.last_read_seq, ?)
         ORDER BY p.seq",
    )
    .bind(m.id)
    .bind(m.last_digest_seq)
    .bind(max_seq)
    .bind(m.id)
    .bind(m.joined_seq)
    .fetch_all(&app.db)
    .await?;
    if rows.is_empty() {
        return Ok((None, max_seq));
    }
    let total = rows.len();
    let shown = &rows[..total.min(MAX_POSTS)];

    // Group by thread, threads in order of their first new post.
    let mut threads: Vec<(i64, &str, &str, Vec<&Row>)> = Vec::new();
    for r in shown {
        match threads.iter_mut().find(|t| t.0 == r.thread_id) {
            Some(t) => t.3.push(r),
            None => threads.push((r.thread_id, &r.title, &r.board, vec![r])),
        }
    }

    let tz = app.cfg.tz;
    let base = &app.cfg.base_url;
    let mut text = String::new();
    let mut html = String::from(
        "<!DOCTYPE html><html><body style=\"font-family:Georgia,serif;max-width:640px;margin:0 auto;padding:16px;color:#222;line-height:1.5\">",
    );
    html.push_str(&format!(
        "<p style=\"color:#666\">New on {} since your last digest.</p>",
        esc(&s.instance_name)
    ));
    for (thread_id, title, board, posts) in &threads {
        let link = format!("{base}/t/{thread_id}");
        text.push_str(&format!("{title} ({board})\n{link}\n\n"));
        html.push_str(&format!(
            "<h2 style=\"font-size:20px;margin:28px 0 4px\"><a href=\"{}\" style=\"color:#222\">{}</a></h2><p style=\"margin:0 0 12px;color:#666;font-size:14px\">{}</p>",
            esc(&link),
            esc(title),
            esc(board)
        ));
        for r in posts {
            let when = format_time(parse_ts(&r.delivered_at), tz);
            text.push_str(&format!(
                "{} · {}\n\n{}\n\n----\n\n",
                r.author,
                when,
                r.body_md.trim()
            ));
            html.push_str(&format!(
                "<div style=\"border-top:1px solid #ddd;padding:10px 0\"><p style=\"margin:0 0 6px;font-size:14px\"><b>{}</b> <span style=\"color:#666\">· {}</span></p>{}</div>",
                esc(&r.author),
                esc(&when),
                markdown::render(&r.body_md, Target::Email { base_url: base })
            ));
        }
    }
    if total > shown.len() {
        let more = total - shown.len();
        text.push_str(&format!("…and {more} more posts on the forum: {base}/\n\n"));
        html.push_str(&format!(
            "<p>…and {more} more posts <a href=\"{}/\">on the forum</a>.</p>",
            esc(base)
        ));
    }
    let footer = format!(
        "To reply, open the thread on the forum. You get this email because of your digest setting; change it at {base}/profile"
    );
    text.push_str(&footer);
    text.push('\n');
    html.push_str(&format!(
        "<p style=\"color:#666;font-size:13px;border-top:1px solid #ddd;padding-top:10px\">To reply, open the thread on the forum. You get this email because of your digest setting; <a href=\"{}/profile\">change it</a>.</p></body></html>",
        esc(base)
    ));
    let subject = format!(
        "{}: {} new post{} in {} thread{}",
        s.instance_name,
        total,
        if total == 1 { "" } else { "s" },
        threads.len(),
        if threads.len() == 1 { "" } else { "s" }
    );
    // Seqs past the shown ones stay for the next digest.
    let upto = if total > shown.len() {
        shown.last().map_or(max_seq, |r| r.seq)
    } else {
        max_seq
    };
    Ok((
        Some(Email {
            to: m.email.clone(),
            subject,
            text,
            html: Some(html),
        }),
        upto,
    ))
}

/// Sends the digest run for the time `at`: daily members always, weekly
/// members on Mondays. Returns how many emails went out. A member whose
/// email fails keeps their place and gets the posts next time.
pub async fn send_all(app: &App, at: DateTime<Utc>) -> Result<usize> {
    let s = settings::load(app).await?;
    let weekly = schedule::is_weekly_day(at, app.cfg.tz);
    let members: Vec<Member> = super::members::list(app)
        .await?
        .into_iter()
        .filter(|m| m.is_active() && (m.digest == "daily" || (m.digest == "weekly" && weekly)))
        .collect();
    let mut sent = 0;
    for m in members {
        let (email, upto) = build(app, &m, &s).await?;
        if let Some(email) = email {
            if let Err(e) = app.mailer.send(email).await {
                tracing::error!("digest to member {} failed: {e:#}", m.id);
                continue;
            }
            sent += 1;
        }
        sqlx::query("UPDATE members SET last_digest_seq = MAX(last_digest_seq, ?) WHERE id = ?")
            .bind(upto)
            .bind(m.id)
            .execute(&app.db)
            .await?;
    }
    Ok(sent)
}

/// Runs the digest if its time has come since the last run.
pub async fn run_if_due(app: &App, now: DateTime<Utc>) -> Result<Option<usize>> {
    let s = settings::load(app).await?;
    let due_at = schedule::last_slot(now, &[s.digest_time], app.cfg.tz);
    let last = settings::get_state(app, "last_digest_run").await?;
    if last.as_deref().is_some_and(|l| l >= ts(due_at).as_str()) {
        return Ok(None);
    }
    // Mark first: a crash mid-run must not send everyone a second copy.
    settings::set_state(app, "last_digest_run", &ts(due_at)).await?;
    Ok(Some(send_all(app, due_at).await?))
}
