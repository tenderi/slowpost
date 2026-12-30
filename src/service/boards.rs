//! Boards: the few topic areas an admin sets up.

use super::members::Member;
use super::{App, AppError, Result, forbidden, invalid};
use crate::db::returned;
use crate::domain::text;

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Board {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub position: i64,
    /// Markdown that a new thread's writing box starts with; empty for none.
    pub template: String,
}

/// The longest starting text a board can have, in characters.
pub const MAX_TEMPLATE: usize = 2000;

macro_rules! cols {
    () => {
        "id, slug, name, description, position, template"
    };
}

pub async fn list(app: &App) -> Result<Vec<Board>> {
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        cols!(),
        " FROM boards ORDER BY position, id"
    ))
    .fetch_all(&app.db)
    .await?)
}

pub async fn get(app: &App, id: i64) -> Result<Board> {
    sqlx::query_as(concat!("SELECT ", cols!(), " FROM boards WHERE id = ?"))
        .bind(id)
        .fetch_optional(&app.db)
        .await?
        .ok_or(AppError::NotFound)
}

pub async fn by_slug(app: &App, slug: &str) -> Result<Board> {
    sqlx::query_as(concat!("SELECT ", cols!(), " FROM boards WHERE slug = ?"))
        .bind(slug)
        .fetch_optional(&app.db)
        .await?
        .ok_or(AppError::NotFound)
}

fn check_admin(m: &Member) -> Result<()> {
    if m.is_admin() {
        Ok(())
    } else {
        forbidden("Only admins can change boards.")
    }
}

fn clean(name: &str, description: &str) -> Result<(String, String)> {
    let name = text::one_line(name);
    if name.is_empty() || name.chars().count() > 60 {
        return invalid("A board name is 1–60 characters.");
    }
    let description = text::one_line(description);
    if description.chars().count() > 200 {
        return invalid("Keep the description under 200 characters.");
    }
    Ok((name, description))
}

async fn free_slug(app: &App, name: &str, except: Option<i64>) -> Result<String> {
    let base = match text::slugify(name) {
        s if s.is_empty() => "board".to_string(),
        s => s,
    };
    let mut candidate = base.clone();
    for n in 2.. {
        let taken: Option<i64> = sqlx::query_scalar("SELECT id FROM boards WHERE slug = ?")
            .bind(&candidate)
            .fetch_optional(&app.db)
            .await?;
        match taken {
            Some(id) if Some(id) != except => candidate = format!("{base}-{n}"),
            _ => break,
        }
    }
    Ok(candidate)
}

pub async fn create(app: &App, admin: &Member, name: &str, description: &str) -> Result<Board> {
    check_admin(admin)?;
    let (name, description) = clean(name, description)?;
    let slug = free_slug(app, &name, None).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO boards (slug, name, description, position)
         VALUES (?, ?, ?, (SELECT COALESCE(MAX(position), 0) + 1 FROM boards)) RETURNING id",
    )
    .bind(slug)
    .bind(name)
    .bind(description)
    .fetch_all(&app.db)
    .await
    .and_then(returned)?;
    get(app, id).await
}

/// Renames a board and sets its starting text. Its address keeps the old
/// slug, so links stay good.
pub async fn update(
    app: &App,
    admin: &Member,
    id: i64,
    name: &str,
    description: &str,
    template: &str,
) -> Result<()> {
    check_admin(admin)?;
    let (name, description) = clean(name, description)?;
    let template = template.replace("\r\n", "\n").trim().to_string();
    if template.chars().count() > MAX_TEMPLATE {
        return invalid("Keep the starting text under 2000 characters.");
    }
    get(app, id).await?;
    sqlx::query("UPDATE boards SET name = ?, description = ?, template = ? WHERE id = ?")
        .bind(name)
        .bind(description)
        .bind(template)
        .bind(id)
        .execute(&app.db)
        .await?;
    Ok(())
}

/// Swaps a board with its neighbour above (`up`) or below.
pub async fn shift(app: &App, admin: &Member, id: i64, up: bool) -> Result<()> {
    check_admin(admin)?;
    let all = list(app).await?;
    let Some(i) = all.iter().position(|b| b.id == id) else {
        return Err(AppError::NotFound);
    };
    let j = if up {
        i.checked_sub(1)
    } else {
        Some(i + 1).filter(|j| *j < all.len())
    };
    let Some(j) = j else { return Ok(()) };
    let mut tx = crate::db::begin(&app.db).await?;
    // Renumber so positions are distinct, then swap.
    for (n, b) in all.iter().enumerate() {
        let pos = if n == i {
            j
        } else if n == j {
            i
        } else {
            n
        };
        sqlx::query("UPDATE boards SET position = ? WHERE id = ?")
            .bind(pos as i64)
            .bind(b.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Deletes an empty board. A board with threads can only be renamed.
pub async fn delete(app: &App, admin: &Member, id: i64) -> Result<()> {
    check_admin(admin)?;
    let mut tx = crate::db::begin(&app.db).await?;
    let (threads, seen): (i64, i64) =
        sqlx::query_as("SELECT count(*), count(last_delivered_at) FROM threads WHERE board_id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if seen > 0 {
        return invalid("Only an empty board can be deleted. This one has threads.");
    }
    if threads > 0 {
        return invalid(
            "This board looks empty, but someone has started a thread on it that isn't out yet, so it can't be deleted.",
        );
    }
    sqlx::query("DELETE FROM boards WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // A new board may get this id again: it mustn't become the
    // introductions board without an admin choosing it.
    sqlx::query("UPDATE settings SET value = '' WHERE key = 'intro_board' AND value = ?")
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Latest visible post on each nonempty board. Sequence breaks ties within
/// a batch. All metadata comes from that one post, even after a deletion.
#[derive(Debug, sqlx::FromRow)]
pub struct LatestPost {
    pub board_id: i64,
    pub thread_id: i64,
    pub title: String,
    pub author: String,
    pub delivered_at: String,
    pub first_unread_id: Option<i64>,
}

pub async fn latest_posts(
    app: &App,
    me: &Member,
) -> Result<std::collections::HashMap<i64, LatestPost>> {
    let rows = sqlx::query_as::<_, LatestPost>(
        "WITH latest AS (
             SELECT t.board_id, MAX(p.seq) AS seq
             FROM threads t JOIN posts p ON p.thread_id = t.id
             WHERE p.status = 'delivered' GROUP BY t.board_id
         )
         SELECT l.board_id, t.id AS thread_id, t.title, m.display_name AS author, p.delivered_at,
                (SELECT u.id FROM posts u
                 WHERE u.thread_id = t.id AND u.status = 'delivered'
                   AND u.author_id != ?1 AND u.seq > COALESCE(r.last_read_seq, ?2)
                   AND NOT EXISTS (SELECT 1 FROM thread_prefs tp WHERE tp.thread_id = t.id
                                   AND tp.member_id = ?1 AND tp.mode = 'muted')
                 ORDER BY u.seq LIMIT 1) AS first_unread_id
         FROM latest l JOIN posts p ON p.seq = l.seq
         JOIN threads t ON t.id = p.thread_id
         JOIN members m ON m.id = p.author_id
         LEFT JOIN read_marks r ON r.thread_id = t.id AND r.member_id = ?1",
    )
    .bind(me.id)
    .bind(me.joined_seq)
    .fetch_all(&app.db)
    .await?;
    Ok(rows.into_iter().map(|row| (row.board_id, row)).collect())
}
