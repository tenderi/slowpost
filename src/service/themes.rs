//! Themes: the built-in presets and the ones members write. The format and
//! the CSS it becomes live in `domain::theme`; this module stores themes,
//! decides who may use which, and picks the stylesheet a page links.
//!
//! A member's choice is a key in `members.theme`: "" for the forum's default,
//! a preset name, or "t<id>" for a stored theme. The forum's default uses the
//! same keys (settings key `forum_theme`), limited to presets and shared
//! themes. A choice that stops being available (the theme was deleted or
//! unshared) is skipped when pages are drawn rather than rewritten, so it
//! comes back if the theme is shared again.

use super::members::Member;
use super::{App, AppError, Result, invalid};
use crate::db::ts;
use crate::domain::theme;
use chrono::{DateTime, Utc};

#[derive(Debug, PartialEq)]
pub struct Preset {
    pub slug: &'static str,
    pub source: &'static str,
}

/// Built-in themes, in the order they are listed. Paper is the built-in look
/// itself, so choosing it links no extra stylesheet.
pub const PRESETS: [Preset; 5] = [
    Preset {
        slug: "paper",
        source: include_str!("../../themes/paper.theme"),
    },
    Preset {
        slug: "dark",
        source: include_str!("../../themes/dark.theme"),
    },
    Preset {
        slug: "contrast",
        source: include_str!("../../themes/contrast.theme"),
    },
    Preset {
        slug: "forest",
        source: include_str!("../../themes/forest.theme"),
    },
    Preset {
        slug: "sepia",
        source: include_str!("../../themes/sepia.theme"),
    },
];

/// The look of admin mode (see `alter_egos`). Not a preset: no key names it,
/// so it can't be chosen, copied or made the forum's default, and `check`
/// refuses its colours. The band across the top of the page is in `app.css`.
pub const ADMIN_MODE: &str = include_str!("../../themes/admin-mode.theme");
/// Its name in stylesheet URLs. `parse_key` doesn't know it.
const ADMIN_KEY: &str = "admin";

/// Where a new theme starts when it isn't copied from another one.
pub const STARTER: &str = "\
# Lines starting with # are comments. Leave out anything you don't change.
scheme = both
accent = #8a4b2a
buttons = classic
nav = plain

[dark]
accent = #e0a37a
";

/// Themes per member.
pub const MAX_PER_MEMBER: i64 = 20;
const MAX_NAME: usize = 60;
const FORUM_KEY: &str = "forum_theme";

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct ThemeRow {
    pub id: i64,
    pub owner_id: i64,
    pub owner_name: String,
    pub name: String,
    pub source: String,
    pub shared: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl ThemeRow {
    pub fn key(&self) -> String {
        format!("t{}", self.id)
    }
}

macro_rules! select {
    () => {
        "SELECT t.id, t.owner_id, m.display_name AS owner_name, t.name, t.source, t.shared, t.created_at, t.updated_at
         FROM themes t JOIN members m ON m.id = t.owner_id"
    };
}

/// What a theme key points at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pick {
    /// The forum's default.
    Default,
    Preset(&'static Preset),
    Theme(i64),
}

pub fn preset(slug: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.slug == slug)
}

pub fn parse_key(key: &str) -> Option<Pick> {
    if key.is_empty() {
        return Some(Pick::Default);
    }
    if let Some(p) = preset(key) {
        return Some(Pick::Preset(p));
    }
    key.strip_prefix('t')
        .filter(|n| !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse().ok())
        .map(Pick::Theme)
}

/// A theme the member may use: their own, or a shared one. With no member
/// (a page seen before signing in) only shared themes.
pub async fn visible(app: &App, me: Option<&Member>, id: i64) -> Result<Option<ThemeRow>> {
    Ok(sqlx::query_as(concat!(
        select!(),
        " WHERE t.id = ?1 AND (t.shared = 1 OR t.owner_id = ?2)"
    ))
    .bind(id)
    .bind(me.map(|m| m.id))
    .fetch_optional(&app.db)
    .await?)
}

/// One of the member's own themes.
pub async fn own(app: &App, me: &Member, id: i64) -> Result<ThemeRow> {
    sqlx::query_as(concat!(select!(), " WHERE t.id = ? AND t.owner_id = ?"))
        .bind(id)
        .bind(me.id)
        .fetch_optional(&app.db)
        .await?
        .ok_or(AppError::NotFound)
}

/// The member's own themes and everyone's shared ones, theirs first.
pub async fn list_for(app: &App, me: &Member) -> Result<Vec<ThemeRow>> {
    Ok(sqlx::query_as(concat!(
        select!(),
        " WHERE t.shared = 1 OR t.owner_id = ?1
          ORDER BY t.owner_id = ?1 DESC, t.name COLLATE NOCASE, t.id"
    ))
    .bind(me.id)
    .fetch_all(&app.db)
    .await?)
}

/// A theme's source is usable: it parses and keeps text readable. One saved
/// before a pair of colours was checked stays in use.
pub fn usable(source: &str) -> Option<theme::Theme> {
    let t = theme::parse(source).ok()?;
    theme::contrast_problems(&t)
        .iter()
        .all(|c| !c.blocking || theme::ADDED_PAIRS.contains(&(c.fg, c.bg)))
        .then_some(t)
}

/// Whether `source` leaves a stored theme that may stay in use as it is, so
/// that saving it can only change its name and whether it's shared.
pub fn kept(stored: &str, source: &str) -> bool {
    usable(stored).is_some_and(|t| theme::parse(source).is_ok_and(|new| new == t))
}

fn check(name: &str, source: &str, kept: bool) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return invalid("A theme needs a name of at most 60 characters.");
    }
    let Ok(parsed) = theme::parse(source) else {
        return invalid("The theme has mistakes. Fix them and try again.");
    };
    if theme::parse(ADMIN_MODE).is_ok_and(|a| {
        parsed
            .palettes()
            .iter()
            .any(|(_, colours)| **colours == a.light)
    }) {
        return invalid("Those colours are reserved for admin mode.");
    }
    if !kept && theme::contrast_problems(&parsed).iter().any(|c| c.blocking) {
        return invalid("Some text in this theme would be too hard to read.");
    }
    Ok(name.to_string())
}

pub async fn create(
    app: &App,
    me: &Member,
    name: &str,
    source: &str,
    shared: bool,
    now: DateTime<Utc>,
) -> Result<ThemeRow> {
    let name = check(name, source, false)?;
    // One statement, so two saves at once can't both pass the limit.
    let ids: Vec<i64> = sqlx::query_scalar(
        "INSERT INTO themes (owner_id, name, source, shared, created_at, updated_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?5
         WHERE (SELECT count(*) FROM themes WHERE owner_id = ?1) < ?6
         RETURNING id",
    )
    .bind(me.id)
    .bind(&name)
    .bind(source)
    .bind(shared)
    .bind(ts(now))
    .bind(MAX_PER_MEMBER)
    .fetch_all(&app.db)
    .await?;
    let [id] = ids[..] else {
        return invalid("You can have at most 20 themes. Delete one first.");
    };
    own(app, me, id).await
}

pub async fn update(
    app: &App,
    me: &Member,
    id: i64,
    name: &str,
    source: &str,
    shared: bool,
    now: DateTime<Utc>,
) -> Result<()> {
    let stored = own(app, me, id).await?;
    let name = check(name, source, kept(&stored.source, source))?;
    sqlx::query(
        "UPDATE themes SET name = ?, source = ?, shared = ?, updated_at = ? WHERE id = ? AND owner_id = ?",
    )
    .bind(&name)
    .bind(source)
    .bind(shared)
    .bind(ts(now))
    .bind(id)
    .bind(me.id)
    .execute(&app.db)
    .await?;
    Ok(())
}

/// Anyone using it, the forum's default included, falls back on their next
/// page.
pub async fn delete(app: &App, me: &Member, id: i64) -> Result<()> {
    own(app, me, id).await?;
    sqlx::query("DELETE FROM themes WHERE id = ? AND owner_id = ?")
        .bind(id)
        .bind(me.id)
        .execute(&app.db)
        .await?;
    Ok(())
}

/// The member's own choice.
pub async fn choose(app: &App, me: &Member, key: &str) -> Result<()> {
    match parse_key(key) {
        Some(Pick::Default | Pick::Preset(_)) => {}
        Some(Pick::Theme(id)) => {
            visible(app, Some(me), id)
                .await?
                .ok_or(AppError::NotFound)?;
        }
        None => return Err(AppError::NotFound),
    }
    sqlx::query("UPDATE members SET theme = ? WHERE id = ?")
        .bind(key)
        .bind(me.id)
        .execute(&app.db)
        .await?;
    Ok(())
}

/// The forum's default key: a preset name or a shared theme's key.
pub async fn forum_default(app: &App) -> Result<String> {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(FORUM_KEY)
        .fetch_optional(&app.db)
        .await?;
    Ok(v.unwrap_or_else(|| PRESETS[0].slug.to_string()))
}

/// Admins only (checked by the caller): a preset or a shared theme, since
/// everyone sees the default, signed in or not.
pub async fn set_forum_default(app: &App, key: &str) -> Result<()> {
    match parse_key(key) {
        Some(Pick::Preset(_)) => {}
        Some(Pick::Theme(id)) => {
            if visible(app, None, id).await?.is_none() {
                return invalid("Only a shared theme can be the forum's default.");
            }
        }
        _ => return Err(AppError::NotFound),
    }
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
    )
    .bind(FORUM_KEY)
    .bind(key)
    .execute(&app.db)
    .await?;
    Ok(())
}

/// Part of a theme stylesheet's URL: changes when its CSS would.
pub fn hash(source: &str) -> String {
    super::sha256_hex(&format!("{}\n{source}", theme::GENERATOR))[..12].to_string()
}

/// The theme a page is drawn in: its key and source. None means the built-in
/// look (Paper). The member's choice wins if they may still use it, then the
/// forum's default.
pub async fn resolve(app: &App, me: Option<&Member>) -> Result<Option<(String, String)>> {
    let forum = forum_default(app).await?;
    let mine = me.map(|m| m.theme.as_str()).filter(|k| !k.is_empty());
    // The member may use their own private theme; the forum's default must
    // be shared, for its author too.
    let candidates = mine
        .map(|k| (k, me))
        .into_iter()
        .chain([(forum.as_str(), None)]);
    for (key, viewer) in candidates {
        match parse_key(key) {
            Some(Pick::Preset(p)) if p.slug == PRESETS[0].slug => return Ok(None),
            Some(Pick::Preset(p)) => return Ok(Some((key.to_string(), p.source.to_string()))),
            Some(Pick::Theme(id)) => {
                if let Some(t) = visible(app, viewer, id).await?
                    && usable(&t.source).is_some()
                {
                    return Ok(Some((key.to_string(), t.source)));
                }
            }
            Some(Pick::Default) | None => {}
        }
    }
    Ok(None)
}

/// The stylesheet of admin mode, whatever the account's own theme is.
pub fn admin_mode_href() -> String {
    format!("/theme/{ADMIN_KEY}-{}.css", hash(ADMIN_MODE))
}

/// Admin mode's CSS and hash, if `key` is its key.
pub fn admin_mode_css(key: &str) -> Option<(String, String)> {
    (key == ADMIN_KEY)
        .then(|| usable(ADMIN_MODE))
        .flatten()
        .map(|t| (theme::css(&t), hash(ADMIN_MODE)))
}

/// The URL of the stylesheet a page should link, if any.
pub async fn stylesheet_href(app: &App, me: Option<&Member>) -> Result<Option<String>> {
    Ok(resolve(app, me)
        .await?
        .map(|(key, source)| format!("/theme/{key}-{}.css", hash(&source))))
}

/// A theme's CSS and current hash, if the viewer may use it.
pub async fn stylesheet(
    app: &App,
    me: Option<&Member>,
    key: &str,
) -> Result<Option<(String, String)>> {
    let source = match parse_key(key) {
        Some(Pick::Preset(p)) => p.source.to_string(),
        Some(Pick::Theme(id)) => match visible(app, me, id).await? {
            Some(t) => t.source,
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(usable(&source).map(|t| (theme::css(&t), hash(&source))))
}

/// What a member leaves behind when they leave and erase their posts.
pub(super) async fn delete_all_of(conn: &mut sqlx::SqliteConnection, member_id: i64) -> Result<()> {
    sqlx::query("DELETE FROM themes WHERE owner_id = ?")
        .bind(member_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// The member's own themes, for their export.
pub async fn own_all(app: &App, member_id: i64) -> Result<Vec<ThemeRow>> {
    Ok(
        sqlx::query_as(concat!(select!(), " WHERE t.owner_id = ? ORDER BY t.id"))
            .bind(member_id)
            .fetch_all(&app.db)
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_is_a_valid_readable_theme() {
        for p in &PRESETS {
            let t = theme::parse(p.source).unwrap_or_else(|e| panic!("{}: {e:?}", p.slug));
            let low = theme::contrast_problems(&t);
            assert!(low.is_empty(), "{}: {low:?}", p.slug);
        }
        assert!(usable(STARTER).is_some());
        let admin = theme::parse(ADMIN_MODE).unwrap();
        assert_eq!(theme::contrast_problems(&admin), []);
        assert_eq!(parse_key(ADMIN_KEY), None);
        // Paper is the built-in look.
        assert_eq!(
            theme::css(&theme::parse(PRESETS[0].source).unwrap()),
            theme::css(&theme::Theme::default())
        );
    }

    /// The theme module's built-in palettes are app.css's colours, so a theme
    /// that sets nothing looks exactly like no theme.
    #[test]
    fn built_in_palettes_match_the_stylesheet() {
        let css = std::str::from_utf8(crate::web::APP_CSS).unwrap();
        let light = &css[css.find(":root {").unwrap()..];
        let light = &light[..light.find('}').unwrap()];
        let dark = &css[css.find("@media (prefers-color-scheme: dark)").unwrap()..];
        let dark = &dark[..dark.find('}').unwrap()];
        for (block, palette) in [(light, &theme::LIGHT), (dark, &theme::DARK)] {
            let mut checked = 0;
            for (key, colour) in theme::COLORS.iter().zip(palette) {
                if let Some(i) = block.find(&format!("--{key}: ")) {
                    let value = &block[i + key.len() + 4..i + key.len() + 11];
                    assert_eq!(value, colour.hex(), "--{key}");
                    checked += 1;
                }
            }
            assert!(checked >= 12, "{checked}");
        }
    }

    #[test]
    fn keys() {
        assert_eq!(parse_key(""), Some(Pick::Default));
        assert!(matches!(parse_key("forest"), Some(Pick::Preset(p)) if p.slug == "forest"));
        assert_eq!(parse_key("t12"), Some(Pick::Theme(12)));
        for bad in ["t", "t01", "t-1", "t1x", "nope", "T1"] {
            assert_eq!(parse_key(bad), None, "{bad}");
        }
    }
}
