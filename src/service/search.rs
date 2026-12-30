//! Full-text search over delivered posts (SQLite FTS5), and thread titles.

use super::members::Member;
use super::{App, Result};
use crate::domain::{markdown, text};
use crate::i18n::t;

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
    /// The whole text of a post that may have a spoiler in it, which the
    /// snippet would show. Taken out again by `posts`.
    pub may_hide: Option<String>,
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct TitleHit {
    pub thread_id: i64,
    pub title: String,
    pub board_name: String,
}

/// The words to look for, each once.
fn terms(q: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let q = text::composed(q);
    for t in q.split(|c: char| !c.is_alphanumeric()) {
        let t = t.to_lowercase();
        if !t.is_empty() && !terms.contains(&t) {
            terms.push(t);
        }
        if terms.len() == 12 {
            break;
        }
    }
    terms
}

/// Whether a term finds words that only begin with it. A single letter
/// begins so many that looking them all up takes seconds in a big forum.
fn is_prefix(term: &str) -> bool {
    term.chars().nth(1).is_some()
}

/// Turns what someone typed into a safe FTS5 query: every word must appear,
/// and each matches as a prefix ("kahv" finds "kahvi"), except a single
/// letter. Returns None when nothing searchable is left.
pub fn fts_query(q: &str) -> Option<String> {
    let terms: Vec<String> = terms(q)
        .iter()
        .map(|t| format!("\"{t}\"{}", if is_prefix(t) { "*" } else { "" }))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// A snippet of a post with spoilers, from the text outside them: around the
/// first matching word, or the beginning when the match is in a spoiler.
fn visible_snippet(text: &str, q: &str) -> String {
    let terms = terms(q);
    let words: Vec<&str> = text.split_whitespace().collect();
    let matches = |w: &str| {
        let w = w.to_lowercase();
        w.split(|c: char| !c.is_alphanumeric()).any(|part| {
            terms
                .iter()
                .any(|t| part == t || is_prefix(t) && part.starts_with(t.as_str()))
        })
    };
    let first = words.iter().position(|w| matches(w)).unwrap_or(0);
    let from = first.saturating_sub(10);
    let mut out = String::new();
    if from > 0 {
        out.push('…');
    }
    for (i, w) in words[from..].iter().take(24).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if matches(w) {
            out.push_str(&format!("\u{2}{w}\u{3}"));
        } else {
            out.push_str(w);
        }
    }
    if words.len() > from + 24 {
        out.push('…');
    }
    out
}

/// Whether every word of `q`, which is `plain`, is somewhere in the title,
/// whatever the case and the order. Also inside a word: "lämmitys" finds
/// "Öljylämmitys".
fn in_title(title: &str, q: &str) -> bool {
    let title = plain(title);
    q.split_whitespace().all(|word| title.contains(word))
}

/// Text as titles are searched: small letters, each written in one way.
fn plain(s: &str) -> String {
    text::composed(s).to_lowercase()
}

/// What to narrow a search to. 0 means any board or any author.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Filters {
    pub board_id: i64,
    pub author_id: i64,
    /// Newest first instead of best match.
    pub newest: bool,
}

impl Filters {
    pub fn any(&self) -> bool {
        self.board_id != 0 || self.author_id != 0
    }
}

macro_rules! hit_cols {
    () => {
        "SELECT p.id AS post_id, p.thread_id, t.title AS thread_title, b.name AS board_name,
                m.display_name AS author_name, p.delivered_at,
                CASE WHEN instr(p.body_md, ':::') THEN p.body_md END AS may_hide, "
    };
}
macro_rules! hit_from {
    () => {
        " JOIN threads t ON t.id = p.thread_id
         JOIN boards b ON b.id = t.board_id
         JOIN members m ON m.id = p.author_id
         WHERE p.status = 'delivered'
           AND (? = 0 OR t.board_id = ?) AND (? = 0 OR p.author_id = ?) "
    };
}

/// Posts matching `q` within `f`, best (or newest) first; and whether there
/// are more pages. With a blank `q` but a board or author chosen, every
/// delivered post there, newest first, so "everything Anna wrote" works.
/// A `q` with nothing searchable in it (only punctuation, say) finds
/// nothing, filters or not: it was a search, not a request to browse.
pub async fn posts(
    app: &App,
    _me: &Member,
    q: &str,
    f: Filters,
    page: i64,
) -> Result<(Vec<Hit>, bool)> {
    let offset = page.max(0) * PAGE;
    let mut hits: Vec<Hit> = match fts_query(q) {
        Some(query) => {
            let sql = if f.newest {
                concat!(
                    hit_cols!(),
                    "snippet(posts_fts, 0, char(2), char(3), '…', 24) AS snippet
                     FROM posts_fts JOIN posts p ON p.id = posts_fts.rowid",
                    hit_from!(),
                    " AND posts_fts MATCH ? ORDER BY p.seq DESC LIMIT ? OFFSET ?"
                )
            } else {
                concat!(
                    hit_cols!(),
                    "snippet(posts_fts, 0, char(2), char(3), '…', 24) AS snippet
                     FROM posts_fts JOIN posts p ON p.id = posts_fts.rowid",
                    hit_from!(),
                    " AND posts_fts MATCH ? ORDER BY bm25(posts_fts), p.seq DESC LIMIT ? OFFSET ?"
                )
            };
            sqlx::query_as(sql)
                .bind(f.board_id)
                .bind(f.board_id)
                .bind(f.author_id)
                .bind(f.author_id)
                .bind(query)
                .bind(PAGE + 1)
                .bind(offset)
                .fetch_all(&app.db)
                .await?
        }
        None if q.trim().is_empty() && f.any() => {
            sqlx::query_as(concat!(
                hit_cols!(),
                "substr(p.body_md, 1, 240) AS snippet FROM posts p",
                hit_from!(),
                " ORDER BY p.seq DESC LIMIT ? OFFSET ?"
            ))
            .bind(f.board_id)
            .bind(f.board_id)
            .bind(f.author_id)
            .bind(f.author_id)
            .bind(PAGE + 1)
            .bind(offset)
            .fetch_all(&app.db)
            .await?
        }
        None => return Ok((Vec::new(), false)),
    };
    let more = hits.len() as i64 > PAGE;
    hits.truncate(PAGE as usize);
    for h in &mut hits {
        if let Some(visible) = h
            .may_hide
            .take()
            .and_then(|md| markdown::without_spoilers(&md, t("Spoiler")))
        {
            h.snippet = visible_snippet(&visible, q);
        }
    }
    Ok((hits, more))
}

/// The latest delivered threads with every word of `q` in the title, on the
/// chosen board. An author filter leaves titles out: a title isn't anyone's
/// post. Matched here and not in SQL, where LIKE knows only A to Z in both
/// cases, and "öljy" wouldn't find "Öljy".
pub async fn titles(app: &App, q: &str, f: Filters) -> Result<Vec<TitleHit>> {
    if q.trim().is_empty() || f.author_id != 0 {
        return Ok(Vec::new());
    }
    let mut hits: Vec<TitleHit> = sqlx::query_as(
        "SELECT t.id AS thread_id, t.title, b.name AS board_name
         FROM threads t JOIN boards b ON b.id = t.board_id
         WHERE t.last_delivered_at IS NOT NULL AND (? = 0 OR t.board_id = ?)
         ORDER BY t.last_delivered_at DESC",
    )
    .bind(f.board_id)
    .bind(f.board_id)
    .fetch_all(&app.db)
    .await?;
    let q = plain(q);
    hits.retain(|h| in_title(&h.title, &q));
    hits.truncate(10);
    Ok(hits)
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
            Some("\"x\" \"or\"* \"y\"")
        );
        assert_eq!(
            fts_query("tee Tee, k k ö TEE").as_deref(),
            Some("\"tee\"* \"k\" \"ö\"")
        );
        let many = ('a'..='z').map(String::from).collect::<Vec<_>>().join(" ");
        assert_eq!(terms(&many).len(), 12);
        assert_eq!(fts_query("  -- ' "), None);
    }

    #[test]
    fn titles_match_by_their_words() {
        let title = "Öljylämmitys: tee vai kahvi, 50% C++";
        for q in [
            "öljy",
            "ÖLJY",
            "lämmitys",
            "Kahvi tee",
            " vai  tee ",
            "50%",
            "c++",
        ] {
            assert!(in_title(title, &plain(q)), "{q}");
        }
        for q in ["olja", "kahvi maito", "50_", "tee, vai"] {
            assert!(!in_title(title, &plain(q)), "{q}");
        }
    }
}
