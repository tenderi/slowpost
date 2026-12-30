//! Reports: a member quietly tells the admins about a post, with a reason.
//! Only admins see reports and who sent them; the post's author isn't told.

use super::members::{self, Member};
use super::{
    App, AppError, Email, Result, alter_egos, forbidden, invalid, posts, settings, undeliverable,
};
use crate::db::ts;
use crate::i18n::trf;
use chrono::{DateTime, Duration, Utc};

/// The longest reason, in characters.
pub const MAX_REASON: usize = 500;
/// Reports one member may send in a day: enough for any real need, too few
/// to flood the admins' mail.
const PER_DAY: i64 = 10;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Open {
    pub id: i64,
    pub post_id: i64,
    pub thread_id: i64,
    pub thread_title: String,
    pub post_status: String,
    pub author_name: String,
    pub reporter_name: String,
    pub reason: String,
    pub created_at: String,
}

/// Sends a report about a delivered post by someone else, and emails the
/// other admins.
pub async fn report(
    app: &App,
    me: &Member,
    post_id: i64,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let post = posts::get_post(app, post_id).await?;
    if post.status != "delivered" {
        return Err(AppError::NotFound);
    }
    if post.author_id == me.id {
        return invalid("You can't report your own post.");
    }
    let reason = reason.trim().replace("\r\n", "\n");
    if reason.is_empty() {
        return invalid("Say briefly what is wrong, so the admins know what to look for.");
    }
    if reason.chars().count() > MAX_REASON {
        return invalid("Keep the reason under 500 characters.");
    }
    let open: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM reports WHERE post_id = ? AND reporter_id = ? AND resolved_at IS NULL",
    )
    .bind(post_id)
    .bind(me.id)
    .fetch_optional(&app.db)
    .await?;
    if open.is_some() {
        return invalid("You have already reported this post. The admins have it.");
    }
    // Counting and inserting is one statement, so two at once can't both
    // take the last place.
    let added = sqlx::query(
        "INSERT INTO reports (post_id, reporter_id, reason, created_at)
         SELECT ?1, ?2, ?3, ?4
         WHERE (SELECT count(*) FROM reports WHERE reporter_id = ?2 AND created_at > ?5) < ?6
         ON CONFLICT DO NOTHING",
    )
    .bind(post_id)
    .bind(me.id)
    .bind(&reason)
    .bind(ts(now))
    .bind(ts(now - Duration::days(1)))
    .bind(PER_DAY)
    .execute(&app.db)
    .await?;
    if added.rows_affected() == 0 {
        return invalid(
            "That's many reports for one day. Try again tomorrow, or write to an admin.",
        );
    }
    tell_admins(app, me, &post, &reason).await
}

async fn tell_admins(app: &App, reporter: &Member, post: &posts::Post, reason: &str) -> Result<()> {
    let s = settings::load(app).await?;
    let thread = posts::get_thread(app, post.thread_id).await?;
    let author = members::get(app, post.author_id).await?;
    let post_url = app.cfg.url(&format!("/t/{}#p-{}", post.thread_id, post.id));
    let all_url = app.cfg.url("/admin/reports");
    let links = alter_egos::links(app).await?;
    let mut told = 0;
    for admin in members::list(app).await? {
        if !admin.is_admin()
            || !admin.is_active()
            || admin.id == reporter.id
            // The author isn't told, even an admin: they can still see the
            // report under Admin → Reports, as the form says.
            || admin.id == author.id
            // Nor at the admin account they can switch to.
            || links.contains(&(author.id, admin.id))
            || undeliverable::get(app, &admin).await?.is_some()
        {
            continue;
        }
        let l = admin.lang(s.language);
        let email = Email {
            to: admin.email.clone(),
            subject: trf(l, "{} reported a post", &[&reporter.display_name]),
            text: trf(
                l,
                "Hello {},\n\n{} reported a post by {} in the thread \"{}\":\n\n{}\n\nThe post: {}\nOpen reports: {}\n\n{} isn't told about the report.\n",
                &[
                    &admin.display_name,
                    &reporter.display_name,
                    &author.display_name,
                    &thread.title,
                    &reason,
                    &post_url,
                    &all_url,
                    &author.display_name,
                ],
            ),
            ..Default::default()
        };
        match app.send_mail(email).await {
            Ok(()) => told += 1,
            Err(e) => tracing::warn!("couldn't tell admin {} about a report: {e:#}", admin.id),
        }
    }
    if told == 0 {
        tracing::warn!("a report was emailed to nobody; it waits under Admin → Reports");
    }
    Ok(())
}

/// Open reports, oldest first.
pub async fn open(app: &App, admin: &Member) -> Result<Vec<Open>> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    Ok(sqlx::query_as(
        "SELECT r.id, r.post_id, p.thread_id, t.title AS thread_title, p.status AS post_status,
                a.display_name AS author_name, m.display_name AS reporter_name,
                r.reason, r.created_at
         FROM reports r
         JOIN posts p ON p.id = r.post_id
         JOIN threads t ON t.id = p.thread_id
         JOIN members a ON a.id = p.author_id
         JOIN members m ON m.id = r.reporter_id
         WHERE r.resolved_at IS NULL
         ORDER BY r.id",
    )
    .fetch_all(&app.db)
    .await?)
}

pub async fn open_count(app: &App) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM reports WHERE resolved_at IS NULL")
            .fetch_one(&app.db)
            .await?,
    )
}

/// Marks a report done. The reporter may then report the post again.
pub async fn resolve(app: &App, admin: &Member, id: i64, now: DateTime<Utc>) -> Result<()> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    let done = sqlx::query(
        "UPDATE reports SET resolved_at = ?, resolved_by = ? WHERE id = ? AND resolved_at IS NULL",
    )
    .bind(ts(now))
    .bind(admin.id)
    .bind(id)
    .execute(&app.db)
    .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}
