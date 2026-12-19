//! Boards: the few topic areas an admin sets up.

use super::members::Member;
use super::{App, AppError, Result, forbidden, invalid};
use crate::domain::text;

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Board {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub position: i64,
}

macro_rules! cols {
    () => {
        "id, slug, name, description, position"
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
    .fetch_one(&app.db)
    .await?;
    get(app, id).await
}

/// Renames a board. Its address keeps the old slug, so links stay good.
pub async fn update(
    app: &App,
    admin: &Member,
    id: i64,
    name: &str,
    description: &str,
) -> Result<()> {
    check_admin(admin)?;
    let (name, description) = clean(name, description)?;
    get(app, id).await?;
    sqlx::query("UPDATE boards SET name = ?, description = ? WHERE id = ?")
        .bind(name)
        .bind(description)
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
    let mut tx = app.db.begin().await?;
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
    let threads: i64 = sqlx::query_scalar("SELECT count(*) FROM threads WHERE board_id = ?")
        .bind(id)
        .fetch_one(&app.db)
        .await?;
    if threads > 0 {
        return invalid("Only an empty board can be deleted. This one has threads.");
    }
    sqlx::query("DELETE FROM boards WHERE id = ?")
        .bind(id)
        .execute(&app.db)
        .await?;
    Ok(())
}

/// Boards with the newest thread each, for the boards list.
#[derive(Debug, Clone)]
pub struct BoardSummary {
    pub board: Board,
    pub threads: i64,
    pub latest_title: Option<String>,
    pub latest_thread_id: Option<i64>,
}

pub async fn summaries(app: &App) -> Result<Vec<BoardSummary>> {
    let mut out = Vec::new();
    for board in list(app).await? {
        let threads: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM threads WHERE board_id = ? AND last_delivered_at IS NOT NULL",
        )
        .bind(board.id)
        .fetch_one(&app.db)
        .await?;
        let latest: Option<(i64, String)> = sqlx::query_as(
            "SELECT id, title FROM threads WHERE board_id = ? AND last_delivered_at IS NOT NULL
             ORDER BY last_delivered_at DESC, id DESC LIMIT 1",
        )
        .bind(board.id)
        .fetch_optional(&app.db)
        .await?;
        out.push(BoardSummary {
            board,
            threads,
            latest_thread_id: latest.as_ref().map(|l| l.0),
            latest_title: latest.map(|l| l.1),
        });
    }
    Ok(out)
}
