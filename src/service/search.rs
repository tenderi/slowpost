//! Full-text search over delivered posts (SQLite FTS5), and thread titles.

use super::members::Member;
use super::{App, Result};

pub const PAGE: i64 = 20;

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Hit {
    pub post_id: i64,
    pub thread_id: i64,
    pub thread_title: String,
    pub board_name: String,
    pub author_name: String,
    pub delivered_at: String,
    /// Plain text with \x02 … \x03 around the matched words.
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct TitleHit {
    pub thread_id: i64,
    pub title: String,
    pub board_name: String,
}

/// Turns what someone typed into a safe FTS5 query: every word must appear,
/// and each matches as a prefix ("kahv" finds "kahvi"). Returns None when
/// nothing searchable is left.
pub fn fts_query(q: &str) -> Option<String> {
    let terms: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .take(12)
        .map(|t| format!("\"{}\"*", t.to_lowercase()))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

fn like_pattern(q: &str) -> String {
    let escaped = q
        .trim()
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

/// Posts matching `q`, best first; and whether there are more pages.
pub async fn posts(app: &App, _me: &Member, q: &str, page: i64) -> Result<(Vec<Hit>, bool)> {
    let Some(query) = fts_query(q) else {
        return Ok((Vec::new(), false));
    };
    let mut hits: Vec<Hit> = sqlx::query_as(
        "SELECT p.id AS post_id, p.thread_id, t.title AS thread_title, b.name AS board_name,
                m.display_name AS author_name, p.delivered_at,
                snippet(posts_fts, 0, char(2), char(3), '…', 24) AS snippet
         FROM posts_fts
         JOIN posts p ON p.id = posts_fts.rowid
         JOIN threads t ON t.id = p.thread_id
         JOIN boards b ON b.id = t.board_id
         JOIN members m ON m.id = p.author_id
         WHERE posts_fts MATCH ? AND p.status = 'delivered'
         ORDER BY bm25(posts_fts), p.seq DESC
         LIMIT ? OFFSET ?",
    )
    .bind(query)
    .bind(PAGE + 1)
    .bind(page.max(0) * PAGE)
    .fetch_all(&app.db)
    .await?;
    let more = hits.len() as i64 > PAGE;
    hits.truncate(PAGE as usize);
    Ok((hits, more))
}

/// Delivered threads whose title contains `q`.
pub async fn titles(app: &App, q: &str) -> Result<Vec<TitleHit>> {
    if q.trim().is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as(
        "SELECT t.id AS thread_id, t.title, b.name AS board_name
         FROM threads t JOIN boards b ON b.id = t.board_id
         WHERE t.last_delivered_at IS NOT NULL AND t.title LIKE ? ESCAPE '\\'
         ORDER BY t.last_delivered_at DESC LIMIT 10",
    )
    .bind(like_pattern(q))
    .fetch_all(&app.db)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_are_quoted() {
        assert_eq!(
            fts_query("Kahvi  tee").as_deref(),
            Some("\"kahvi\"* \"tee\"*")
        );
        assert_eq!(
            fts_query("\"x\" OR y*").as_deref(),
            Some("\"x\"* \"or\"* \"y\"*")
        );
        assert_eq!(fts_query("  -- ' "), None);
        assert_eq!(like_pattern("50%_\\"), "%50\\%\\_\\\\%");
    }
}
