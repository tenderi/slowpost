//! Email out: the periodic digest (the posts a member hasn't read yet, in
//! full) and, for threads a member follows, an email after each delivery.
//! Followed and muted threads stay out of the digest.

use super::members::Member;
use super::posts::Thread;
use super::settings::{self, Settings};
use super::{App, Email, Result, email_tokens, undeliverable};
use crate::db::{parse_ts, ts};
use crate::domain::markdown::{self, Hidden, Target};
use crate::domain::schedule;
use crate::i18n::{Lang, tr, trf};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

/// Most posts in one email; the rest wait on the forum.
pub const MAX_POSTS: usize = 200;

#[derive(Debug, sqlx::FromRow)]
pub struct Row {
    pub id: i64,
    pub seq: i64,
    pub thread_id: i64,
    pub title: String,
    pub board: String,
    pub author: String,
    pub body_md: String,
    pub delivered_at: String,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn format_time(lang: Lang, t: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    crate::i18n::when(lang, t, t, tz)
}

/// For a mailto link, where a plus sign isn't a space.
fn url_encode(s: &str) -> String {
    let form: String = url::form_urlencoded::byte_serialize(s.as_bytes()).collect();
    form.replace('+', "%20")
}

/// What goes around the posts in an email.
struct Frame {
    lang: Lang,
    intro: String,
    footer_reason: &'static str,
    more: usize,
}

/// Where `m` can send a reply to the thread by email, if they can.
async fn reply_address(app: &App, m: &Member, thread: &Thread) -> Result<Option<String>> {
    if !thread.is_open_to(m) {
        return Ok(None);
    }
    email_tokens::reply_address(app, m, thread.id).await
}

/// Renders posts grouped by thread as (text, html, thread ids), with each
/// thread's reply-by-email address when there is one.
async fn render(
    app: &App,
    m: &Member,
    rows: &[Row],
    frame: Frame,
) -> Result<(String, String, Vec<i64>)> {
    let mut threads: Vec<(i64, &str, &str, Vec<&Row>)> = Vec::new();
    for r in rows {
        match threads.iter_mut().find(|t| t.0 == r.thread_id) {
            Some(t) => t.3.push(r),
            None => threads.push((r.thread_id, &r.title, &r.board, vec![r])),
        }
    }
    let mut reply: HashMap<i64, String> = HashMap::new();
    let mut closed = HashSet::new();
    for (id, ..) in &threads {
        let thread = super::posts::get_thread(app, *id).await?;
        if !thread.is_open_to(m) {
            closed.insert(*id);
        }
        if let Some(a) = reply_address(app, m, &thread).await? {
            reply.insert(*id, a);
        }
    }
    let unsub = email_tokens::unsubscribe_url(app, m).await?;
    let l = frame.lang;
    let tz = app.cfg.tz;
    let base = &app.cfg.base_url;
    let mut text = format!("{}\n\n", frame.intro);
    let mut html = String::from(
        "<!DOCTYPE html><html><body style=\"font-family:Georgia,serif;max-width:680px;margin:0 auto;padding:16px;color:#222;line-height:1.55\">",
    );
    html.push_str(&format!(
        "<p style=\"color:#666\">{}</p>",
        esc(&frame.intro)
    ));
    for (thread_id, title, board, posts) in &threads {
        // At the first of these posts: opening a thread marks it all read,
        // so at the top the reader would lose their place.
        let top = format!("{base}/t/{thread_id}");
        let link = format!("{top}#p-{}", posts[0].id);
        text.push_str(&format!("== {title} ({board})\n{link}\n\n"));
        html.push_str(&format!(
            "<h2 style=\"font-size:21px;margin:30px 0 2px\"><a href=\"{}\" style=\"color:#222\">{}</a></h2><p style=\"margin:0 0 12px;color:#666;font-size:14px\">{}</p>",
            esc(&link),
            esc(title),
            esc(board)
        ));
        for r in posts {
            let when = format_time(l, parse_ts(&r.delivered_at), tz);
            let url = format!("{top}#p-{}", r.id);
            let image = tr(l, "image");
            let spoiler = Hidden {
                label: tr(l, "Spoiler"),
                read: tr(l, "Read it on the forum"),
                url: &url,
            };
            // Set in, so that no line of a post can pass for the beginning
            // of the next one.
            let body = markdown::mail_text(&r.body_md, base, spoiler);
            let body: String = body
                .lines()
                .map(|l| {
                    if l.is_empty() {
                        "\n".into()
                    } else {
                        format!("  {l}\n")
                    }
                })
                .collect();
            text.push_str(&format!("{} · {}\n\n{body}\n----\n\n", r.author, when));
            html.push_str(&format!(
                "<div style=\"border-top:1px solid #ddd;padding:10px 0\"><p style=\"margin:0 0 6px;font-size:14px\"><b>{}</b> <span style=\"color:#666\">· {}</span></p>{}</div>",
                esc(&r.author),
                esc(&when),
                markdown::render(&r.body_md, Target::Email { base_url: base, spoiler, image })
            ));
        }
        match reply.get(thread_id) {
            Some(addr) => {
                text.push_str(&trf(
                    l,
                    "Reply by email: {}\nor on the forum: {}\n\n",
                    &[addr, &link],
                ));
                let mailto = format!(
                    "mailto:{addr}?subject={}",
                    url_encode(&trf(l, "Re: {}", &[title]))
                );
                html.push_str(&format!(
                    "<p style=\"font-size:14px\"><a href=\"{}\">{}</a> · <a href=\"{}\">{}</a></p>",
                    esc(&mailto),
                    esc(tr(l, "Reply by email")),
                    esc(&link),
                    esc(tr(l, "Open on the forum"))
                ));
            }
            None => {
                html.push_str(&format!(
                    "<p style=\"font-size:14px\"><a href=\"{}\">{}</a></p>",
                    esc(&link),
                    esc(if closed.contains(thread_id) {
                        tr(l, "Open on the forum")
                    } else {
                        tr(l, "Reply on the forum")
                    })
                ));
            }
        }
    }
    if frame.more > 0 {
        let more = trf(l, "…and {} more posts on the forum", &[&frame.more]);
        text.push_str(&format!("{more}: {base}/\n\n"));
        html.push_str(&format!(
            "<p><a href=\"{}/\">{}</a></p>",
            esc(base),
            esc(&more)
        ));
    }
    let reason = tr(l, frame.footer_reason);
    text.push_str(&trf(
        l,
        "You get this email {}. Change it at {}/profile, or stop these emails: {}\n",
        &[&reason, base, &unsub],
    ));
    html.push_str(&format!(
        "<p style=\"color:#666;font-size:13px;border-top:1px solid #ddd;padding-top:10px\">{} <a href=\"{}/profile\">{}</a> · <a href=\"{}\">{}</a></p></body></html>",
        esc(&trf(l, "You get this email {}.", &[&reason])),
        esc(base),
        esc(tr(l, "Change it")),
        esc(&unsub),
        esc(tr(l, "Stop these emails"))
    ));
    Ok((text, html, threads.iter().map(|t| t.0).collect()))
}

async fn newest_seq(app: &App) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM posts")
            .fetch_one(&app.db)
            .await?,
    )
}

/// The digest of the posts up to `max_seq` for one member, if they have
/// anything unread, and the seq it covers up to. Leaves out posts delivered while they were away
/// (`away_spans`), however long ago they came back.
pub async fn build(
    app: &App,
    m: &Member,
    s: &Settings,
    max_seq: i64,
) -> Result<(Option<Email>, i64)> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT p.id, p.seq, p.thread_id, t.title, b.name AS board, a.display_name AS author, p.body_md, p.delivered_at
         FROM posts p
         JOIN threads t ON t.id = p.thread_id
         JOIN boards b ON b.id = t.board_id
         JOIN members a ON a.id = p.author_id
         LEFT JOIN read_marks rm ON rm.thread_id = p.thread_id AND rm.member_id = ?
         WHERE p.status = 'delivered' AND p.seq > ? AND p.seq <= ? AND p.author_id != ?
           AND p.seq > COALESCE(rm.last_read_seq, ?)
           AND NOT EXISTS (SELECT 1 FROM thread_prefs tp
                           WHERE tp.thread_id = p.thread_id AND tp.member_id = ?)
           AND NOT EXISTS (SELECT 1 FROM away_spans a WHERE a.member_id = ?
                           AND p.delivered_at >= a.started_at AND p.delivered_at < a.until)
         ORDER BY p.seq",
    )
    .bind(m.id)
    .bind(app.digests.since(m.id, m.last_digest_seq))
    .bind(max_seq)
    .bind(m.id)
    .bind(m.joined_seq)
    .bind(m.id)
    .bind(m.id)
    .fetch_all(&app.db)
    .await?;
    if rows.is_empty() {
        return Ok((None, max_seq));
    }
    let total = rows.len();
    let shown = &rows[..total.min(MAX_POSTS)];
    let (text, html, threads) = render(
        app,
        m,
        shown,
        Frame {
            lang: m.lang(s.language),
            intro: trf(
                m.lang(s.language),
                "New on {} since your last digest.",
                &[&s.instance_name],
            ),
            footer_reason: "because of your digest setting",
            more: total - shown.len(),
        },
    )
    .await?;
    let l = m.lang(s.language);
    let posts_part = if total == 1 {
        tr(l, "1 new post").to_string()
    } else {
        trf(l, "{} new posts", &[&total])
    };
    let threads_part = if threads.len() == 1 {
        tr(l, "in 1 thread").to_string()
    } else {
        trf(l, "in {} threads", &[&threads.len()])
    };
    let subject = format!("{}: {posts_part} {threads_part}", s.instance_name);
    // Seqs past the shown ones stay for the next digest.
    let upto = if total > shown.len() {
        shown.last().map_or(max_seq, |r| r.seq)
    } else {
        max_seq
    };
    let unsubscribe = Some(email_tokens::unsubscribe_url(app, m).await?);
    Ok((
        Some(Email {
            to: m.email.clone(),
            subject,
            text,
            html: Some(html),
            reply_to: None,
            unsubscribe,
        }),
        upto,
    ))
}

/// One digest run. It is saved as it goes on, so that after a restart it
/// can go on where it was.
struct Run {
    at: DateTime<Utc>,
    weekly: bool,
    /// The run covers the posts up to this one, also after a restart: with
    /// newer ones, some would get a second digest.
    max_seq: i64,
    /// Members up to this id have had their turn.
    done: i64,
}

impl Run {
    async fn new(app: &App, at: DateTime<Utc>, weekly: bool) -> Result<Run> {
        let saved = settings::get_state(app, "digest_run").await?;
        let saved: Vec<&str> = saved.as_deref().unwrap_or_default().split(' ').collect();
        if let [begun, max_seq, done] = saved[..]
            && begun == ts(at)
            && let (Ok(max_seq), Ok(done)) = (max_seq.parse(), done.parse())
        {
            return Ok(Run {
                at,
                weekly,
                max_seq,
                done,
            });
        }
        let run = Run {
            at,
            weekly,
            max_seq: newest_seq(app).await?,
            done: 0,
        };
        run.save(app).await?;
        Ok(run)
    }

    async fn save(&self, app: &App) -> Result<()> {
        let value = format!("{} {} {}", ts(self.at), self.max_seq, self.done);
        settings::set_state(app, "digest_run", &value).await
    }
}

/// Sends the digest for the time `at`: daily members always, weekly members
/// on Mondays. Returns how many emails went out.
pub async fn send_all(app: &App, at: DateTime<Utc>) -> Result<usize> {
    let weekly = schedule::is_weekly_day(at, app.cfg.tz);
    send_run(app, Run::new(app, at, weekly).await?).await
}

/// A member whose email fails keeps their place and gets the posts next time.
async fn send_run(app: &App, mut run: Run) -> Result<usize> {
    let s = settings::load(app).await?;
    let mut members: Vec<Member> = super::members::list(app)
        .await?
        .into_iter()
        .filter(|m| m.id > run.done && m.is_active())
        .filter(|m| m.digest == "daily" || (m.digest == "weekly" && run.weekly))
        .collect();
    members.sort_by_key(|m| m.id);
    // Away members get no digest meanwhile, and the next one leaves out
    // what was delivered while they were away (see `build`).
    let mut sent = 0;
    for m in members.into_iter().filter(|m| !m.is_away(run.at)) {
        let Some(_busy) = app.outbox.begin() else {
            break;
        };
        match send_digest(app, &m, &s, run.max_seq).await {
            Ok(true) => sent += 1,
            Ok(false) => {}
            Err(e) => tracing::error!("digest to member {} failed: {e:#}", m.id),
        }
        run.done = m.id;
        run.save(app).await?;
    }
    Ok(sent)
}

/// One member's digest, and their place after it. Returns whether there was
/// anything to send.
async fn send_digest(app: &App, m: &Member, s: &Settings, max_seq: i64) -> anyhow::Result<bool> {
    // They keep their place, as with a failed email.
    if undeliverable::get(app, m).await?.is_some() {
        return Ok(false);
    }
    let (email, upto) = build(app, m, s, max_seq).await?;
    let any = email.is_some();
    if let Some(email) = email {
        app.send_mail(email).await?;
        app.digests.sent(m.id, upto);
    }
    sqlx::query("UPDATE members SET last_digest_seq = MAX(last_digest_seq, ?) WHERE id = ?")
        .bind(upto)
        .bind(m.id)
        .execute(&app.db)
        .await?;
    // A time away both cursors have passed can't match any later email.
    sqlx::query(concat!(
        "DELETE FROM away_spans WHERE member_id = ?1",
        " AND until <= COALESCE((SELECT p.delivered_at FROM posts p, members m",
        "   WHERE m.id = ?1 AND p.seq = m.last_digest_seq), '')",
        " AND until <= COALESCE((SELECT p.delivered_at FROM posts p, members m",
        "   WHERE m.id = ?1 AND p.seq = m.last_follow_seq), '')"
    ))
    .bind(m.id)
    .execute(&app.db)
    .await?;
    Ok(any)
}

/// Runs the digest if its time has come since the last run.
pub async fn run_if_due(app: &App, now: DateTime<Utc>) -> Result<Option<usize>> {
    let s = settings::load(app).await?;
    let due_at = schedule::last_slot(now, &[s.digest_time], app.cfg.tz);
    let due = ts(due_at);
    let last = settings::get_state(app, "last_digest_run").await?;
    if last.as_deref().is_some_and(|l| l >= due.as_str()) {
        return Ok(None);
    }
    let weekly = schedule::is_weekly_due(last.as_deref().map(parse_ts), due_at, app.cfg.tz);
    let sent = send_run(app, Run::new(app, due_at, weekly).await?).await?;
    if !app.outbox.stopping() {
        settings::set_state(app, "last_digest_run", &due).await?;
    }
    Ok(Some(sent))
}

/// Whether member `m` follows a thread with a post by someone else after
/// their place, up to seq ?1.
macro_rules! follow_due {
    () => {
        "m.status = 'active' AND EXISTS (SELECT 1 FROM thread_prefs tp
           JOIN posts p ON p.thread_id = tp.thread_id
           WHERE tp.member_id = m.id AND tp.mode = 'followed' AND p.status = 'delivered'
             AND p.seq > m.last_follow_seq AND p.seq <= ?1
             AND p.seq > tp.since_seq AND p.author_id != m.id)"
    };
}

/// Emails followers the posts delivered in their followed threads since their
/// last such email. Called after every delivery check. Each member's place
/// moves once their email has gone out, so a restart or a mail server that is
/// down only delays it. Returns how many emails went out.
pub async fn send_followed(app: &App, now: DateTime<Utc>) -> Result<usize> {
    let max_seq = newest_seq(app).await?;
    // Nothing for anyone else, nor for those who are suspended or have left.
    sqlx::query(concat!(
        "UPDATE members AS m SET last_follow_seq = ?1 WHERE m.last_follow_seq < ?1 AND NOT (",
        follow_due!(),
        ")"
    ))
    .bind(max_seq)
    .execute(&app.db)
    .await?;
    let due: Vec<i64> = sqlx::query_scalar(concat!(
        "SELECT m.id FROM members m WHERE m.last_follow_seq < ?1 AND ",
        follow_due!(),
        " ORDER BY m.id"
    ))
    .bind(max_seq)
    .fetch_all(&app.db)
    .await?;
    if due.is_empty() {
        return Ok(0);
    }
    let s = settings::load(app).await?;
    let mut sent = 0;
    for id in due {
        if app.follows.waits(id, now) {
            continue;
        }
        let Some(_busy) = app.outbox.begin() else {
            break;
        };
        match send_follow(app, &s, id, max_seq, now).await {
            Ok(true) => sent += 1,
            Ok(false) => {}
            Err(e) => {
                app.follows.failed(id, now);
                tracing::error!("follow email to member {id} failed: {e:#}");
            }
        }
    }
    Ok(sent)
}

/// One member's follow email, and their place after it. Returns whether there
/// was anything to send.
async fn send_follow(
    app: &App,
    s: &Settings,
    id: i64,
    max_seq: i64,
    now: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let m = super::members::get(app, id).await?;
    // They keep their place. What is delivered while someone is away is left
    // out later too, and Home sums it up.
    if !m.is_active() || m.is_away(now) || undeliverable::get(app, &m).await?.is_some() {
        return Ok(false);
    }
    let since = app.follows.since(id, m.last_follow_seq);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT p.id, p.seq, p.thread_id, t.title, b.name AS board, a.display_name AS author, p.body_md, p.delivered_at
         FROM posts p
         JOIN thread_prefs tp ON tp.thread_id = p.thread_id AND tp.member_id = ? AND tp.mode = 'followed'
         JOIN threads t ON t.id = p.thread_id
         JOIN boards b ON b.id = t.board_id
         JOIN members a ON a.id = p.author_id
         WHERE p.status = 'delivered' AND p.seq > ? AND p.seq <= ? AND p.author_id != ?
           AND p.seq > tp.since_seq
           AND NOT EXISTS (SELECT 1 FROM away_spans a WHERE a.member_id = ?
                           AND p.delivered_at >= a.started_at AND p.delivered_at < a.until)
         ORDER BY p.seq LIMIT ?",
    )
    .bind(id)
    .bind(since)
    .bind(max_seq)
    .bind(id)
    .bind(id)
    .bind(MAX_POSTS as i64)
    .fetch_all(&app.db)
    .await?;
    // The posts past the most for one email go in the next one.
    let upto = match rows.last() {
        Some(last) if rows.len() == MAX_POSTS => last.seq,
        _ => max_seq,
    };
    if !rows.is_empty() {
        app.send_mail(follow_email(app, s, &m, &rows).await?)
            .await?;
        app.follows.sent(id, upto);
    }
    sqlx::query("UPDATE members SET last_follow_seq = MAX(last_follow_seq, ?) WHERE id = ?")
        .bind(upto)
        .bind(id)
        .execute(&app.db)
        .await?;
    Ok(!rows.is_empty())
}

async fn follow_email(app: &App, s: &Settings, m: &Member, rows: &[Row]) -> Result<Email> {
    let l = m.lang(s.language);
    let (text, html, threads) = render(
        app,
        m,
        rows,
        Frame {
            lang: l,
            intro: tr(l, "New in threads you follow.").into(),
            footer_reason: "because you follow these threads",
            more: 0,
        },
    )
    .await?;
    let authors: Vec<String> = rows.iter().fold(Vec::new(), |mut v, r| {
        if !v.contains(&r.author) {
            v.push(r.author.clone());
        }
        v
    });
    let subject = if threads.len() == 1 {
        format!(
            "{} ({})",
            trf(l, "Re: {}", &[&rows[0].title]),
            crate::domain::text::name_list_in(l, &authors)
        )
    } else {
        trf(
            l,
            "{}: new in {} threads you follow",
            &[&s.instance_name, &threads.len()],
        )
    };
    let reply_to = if threads.len() == 1 {
        let thread = super::posts::get_thread(app, threads[0]).await?;
        reply_address(app, m, &thread).await?
    } else {
        None
    };
    Ok(Email {
        to: m.email.clone(),
        subject,
        text,
        html: Some(html),
        reply_to,
        unsubscribe: Some(email_tokens::unsubscribe_url(app, m).await?),
    })
}

/// One-click unsubscribe: digest off, and no more follow emails, including
/// from threads that automatic following would have picked up later.
pub async fn unsubscribe(app: &App, token: &str) -> Result<Option<Member>> {
    let Some(t) = email_tokens::find(app, token).await? else {
        return Ok(None);
    };
    if t.kind != "unsub" {
        return Ok(None);
    }
    sqlx::query("UPDATE members SET digest = 'off', auto_follow = 'off' WHERE id = ?")
        .bind(t.member_id)
        .execute(&app.db)
        .await?;
    sqlx::query("DELETE FROM thread_prefs WHERE member_id = ? AND mode = 'followed'")
        .bind(t.member_id)
        .execute(&app.db)
        .await?;
    Ok(Some(super::members::get(app, t.member_id).await?))
}
