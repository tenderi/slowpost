//! Email out: the periodic digest (the posts a member hasn't read yet, in
//! full) and, for threads a member follows, an email after each delivery.
//! Followed and muted threads stay out of the digest.

use super::members::Member;
use super::settings::{self, Settings};
use super::{App, Email, Result, email_tokens, undeliverable};
use crate::db::{parse_ts, ts};
use crate::domain::markdown::{self, Hidden, Target};
use crate::domain::schedule;
use crate::i18n::{Lang, tr, trf};
use chrono::{DateTime, Utc};
use std::collections::HashMap;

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

fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// What goes around the posts in an email.
struct Frame {
    lang: Lang,
    intro: String,
    footer_reason: &'static str,
    more: usize,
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
    for (id, ..) in &threads {
        if let Some(a) = email_tokens::reply_address(app, m, *id).await? {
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
        let link = format!("{base}/t/{thread_id}");
        text.push_str(&format!("== {title} ({board})\n{link}\n\n"));
        html.push_str(&format!(
            "<h2 style=\"font-size:21px;margin:30px 0 2px\"><a href=\"{}\" style=\"color:#222\">{}</a></h2><p style=\"margin:0 0 12px;color:#666;font-size:14px\">{}</p>",
            esc(&link),
            esc(title),
            esc(board)
        ));
        for r in posts {
            let when = format_time(l, parse_ts(&r.delivered_at), tz);
            let url = format!("{link}#p-{}", r.id);
            let spoiler = Hidden {
                label: tr(l, "Spoiler"),
                read: tr(l, "Read it on the forum"),
                url: &url,
            };
            text.push_str(&format!(
                "{} · {}\n\n{}\n\n----\n\n",
                r.author,
                when,
                markdown::mail_text(&r.body_md, spoiler)
            ));
            html.push_str(&format!(
                "<div style=\"border-top:1px solid #ddd;padding:10px 0\"><p style=\"margin:0 0 6px;font-size:14px\"><b>{}</b> <span style=\"color:#666\">· {}</span></p>{}</div>",
                esc(&r.author),
                esc(&when),
                markdown::render(&r.body_md, Target::Email { base_url: base, spoiler })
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
                    esc(tr(l, "Reply on the forum"))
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

/// The digest for one member, if they have anything unread, and the seq it
/// covers up to. Leaves out posts delivered while they were away
/// (`away_spans`), however long ago they came back.
pub async fn build(app: &App, m: &Member, s: &Settings) -> Result<(Option<Email>, i64)> {
    let max_seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM posts")
        .fetch_one(&app.db)
        .await?;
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
    .bind(m.last_digest_seq)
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
    // Away members get no digest meanwhile, and the next one leaves out
    // what was delivered while they were away (see `build`).
    let mut sent = 0;
    for m in members.into_iter().filter(|m| !m.is_away(at)) {
        // They keep their place, as with a failed email.
        if undeliverable::get(app, &m).await?.is_some() {
            continue;
        }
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
        // A time away both cursors have passed can't match any later email.
        sqlx::query(concat!(
            "DELETE FROM away_spans WHERE member_id = ?1",
            " AND until <= COALESCE((SELECT p.delivered_at FROM posts p, members m",
            "   WHERE m.id = ?1 AND p.seq = m.last_digest_seq), '')",
            " AND until <= COALESCE((SELECT p.delivered_at FROM posts p, settings s",
            "   WHERE s.key = 'state.last_follow_seq' AND p.seq = CAST(s.value AS INTEGER)), '')"
        ))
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

/// Emails followers the posts delivered in their followed threads since the
/// last run. Called after every delivery check; does nothing when nothing
/// new was delivered. Returns how many emails went out.
pub async fn send_followed(app: &App, now: DateTime<Utc>) -> Result<usize> {
    let max_seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM posts")
        .fetch_one(&app.db)
        .await?;
    let since: i64 = match settings::get_state(app, "last_follow_seq").await? {
        Some(v) => v.parse().unwrap_or(max_seq),
        None => 0,
    };
    if max_seq <= since {
        return Ok(0);
    }
    settings::set_state(app, "last_follow_seq", &max_seq.to_string()).await?;
    let s = settings::load(app).await?;
    let followers: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT tp.member_id FROM thread_prefs tp
         JOIN posts p ON p.thread_id = tp.thread_id
         WHERE tp.mode = 'followed' AND p.status = 'delivered' AND p.seq > ? AND p.seq <= ?
           AND p.seq > tp.since_seq AND p.author_id != tp.member_id",
    )
    .bind(since)
    .bind(max_seq)
    .fetch_all(&app.db)
    .await?;
    let mut sent = 0;
    for id in followers {
        let m = super::members::get(app, id).await?;
        // Away members miss these for good; Home sums them up later.
        if !m.is_active() || m.is_away(now) || undeliverable::get(app, &m).await?.is_some() {
            continue;
        }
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
        .bind(m.id)
        .bind(since)
        .bind(max_seq)
        .bind(m.id)
        .bind(m.id)
        .bind(MAX_POSTS as i64)
        .fetch_all(&app.db)
        .await?;
        if rows.is_empty() {
            continue;
        }
        let (text, html, threads) = render(
            app,
            &m,
            &rows,
            Frame {
                lang: m.lang(s.language),
                intro: tr(m.lang(s.language), "New in threads you follow.").into(),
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
        let l = m.lang(s.language);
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
            email_tokens::reply_address(app, &m, threads[0]).await?
        } else {
            None
        };
        let email = Email {
            to: m.email.clone(),
            subject,
            text,
            html: Some(html),
            reply_to,
            unsubscribe: Some(email_tokens::unsubscribe_url(app, &m).await?),
        };
        match app.mailer.send(email).await {
            Ok(()) => sent += 1,
            Err(e) => tracing::error!("follow email to member {} failed: {e:#}", m.id),
        }
    }
    Ok(sent)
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
