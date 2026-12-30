//! Members, their profiles, and what admins can do to them.

use super::{App, AppError, Result, forbidden, invalid};
use crate::domain::text;

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Member {
    pub id: i64,
    pub email: String,
    pub display_name: String,
    pub bio: String,
    /// Plain text under the member's posts; "" for none.
    pub signature: String,
    pub avatar_upload_id: Option<i64>,
    pub role: String,
    pub invited_by: Option<i64>,
    pub digest: String,
    /// "en", "fi", or "" for the forum's language.
    pub language: String,
    /// Minutes the member's own posts wait before others see them, in
    /// instant mode. 0 = at once.
    pub hold_minutes: i64,
    /// "" for the forum's theme, a preset name, or "t<id>" (see `themes`).
    pub theme: String,
    /// Follow threads automatically: "off", "started" or "joined"
    /// (started or replied in). See `prefs::auto_follow`.
    pub auto_follow: String,
    pub status: String,
    pub last_digest_seq: i64,
    pub last_follow_seq: i64,
    pub joined_seq: i64,
    pub away_until: Option<String>,
    pub away_since: Option<String>,
    pub away_summary_since: Option<String>,
    /// Set while away and until the "while you were away" summary is
    /// dismissed.
    pub away_since_seq: Option<i64>,
    pub created_at: String,
    /// "cards" (the original, with a sidebar) or "classic" (rows and
    /// tables under a masthead).
    pub layout: String,
    /// "normal", "large" or "larger": the size of the reading text.
    pub text_size: String,
    /// When they left on their own. `None` if they're here, or if an admin
    /// shut them out.
    pub left_at: Option<String>,
}

impl Member {
    /// The language to write to this member in.
    pub fn lang(&self, forum: crate::i18n::Lang) -> crate::i18n::Lang {
        crate::i18n::Lang::parse(&self.language).unwrap_or(forum)
    }

    /// The page class for the member's text size, if it isn't the normal one.
    pub fn text_class(&self) -> Option<&'static str> {
        let class = match self.text_size.as_str() {
            "large" => "text-large",
            "larger" => "text-larger",
            _ => return None,
        };
        Some(class)
    }

    pub fn classic(&self) -> bool {
        self.layout == "classic"
    }

    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }

    pub fn is_active(&self) -> bool {
        self.status == "active"
    }

    /// Away: no digests or follow emails until `away_until` (see `away`).
    pub fn is_away(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        self.away_until
            .as_deref()
            .is_some_and(|u| crate::db::parse_ts(u) > now)
    }
}

macro_rules! cols {
    () => {
        "id, email, display_name, bio, signature, avatar_upload_id, role, invited_by, digest, language, hold_minutes, theme, auto_follow, status, last_digest_seq, last_follow_seq, joined_seq, away_until, away_since, away_summary_since, away_since_seq, created_at, layout, text_size, left_at"
    };
}

pub async fn get(app: &App, id: i64) -> Result<Member> {
    get_in(&mut *app.db.acquire().await?, id).await
}

/// The same, in the caller's transaction.
async fn get_in(conn: &mut sqlx::SqliteConnection, id: i64) -> Result<Member> {
    sqlx::query_as(concat!("SELECT ", cols!(), " FROM members WHERE id = ?"))
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or(AppError::NotFound)
}

/// Whose address this is, as it was typed.
pub async fn by_email(app: &App, email: &str) -> Result<Option<Member>> {
    by_email_in(&mut *app.db.acquire().await?, email).await
}

/// The same, in the caller's transaction. An "ä" saved as two characters, as
/// they were until December 2026, is the same letter. If two members have
/// the address, one in each spelling, it's the one who has it as typed.
pub async fn by_email_in(conn: &mut sqlx::SqliteConnection, email: &str) -> Result<Option<Member>> {
    let typed = email.trim().to_lowercase();
    let whole = text::composed(&typed);
    let found = sqlx::query_as(concat!(
        "SELECT ",
        cols!(),
        " FROM members WHERE email IN (?1, ?2) ORDER BY email = ?1 DESC LIMIT 1"
    ))
    .bind(&typed)
    .bind(&whole)
    .fetch_optional(&mut *conn)
    .await?;
    if found.is_some() {
        return Ok(found);
    }
    // SQLite can't put letters together, so the few that aren't plain ASCII
    // are compared here.
    let others: Vec<Member> = sqlx::query_as(concat!(
        "SELECT ",
        cols!(),
        " FROM members WHERE email GLOB '*[^ -~]*' ORDER BY status = 'active' DESC, id"
    ))
    .fetch_all(conn)
    .await?;
    Ok(others
        .into_iter()
        .find(|m| whole.eq_ignore_ascii_case(&text::composed(&m.email))))
}

/// Everyone, active members first, then by name.
pub async fn list(app: &App) -> Result<Vec<Member>> {
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        cols!(),
        " FROM members ORDER BY status = 'active' DESC, display_name COLLATE NOCASE, id"
    ))
    .fetch_all(&app.db)
    .await?)
}

/// Whether someone has this name. Those who have left keep theirs, since
/// their posts are still shown under it; `left` counts them too.
pub async fn name_in_use(
    conn: &mut sqlx::SqliteConnection,
    name: &str,
    left: bool,
) -> Result<bool> {
    let names: Vec<String> =
        sqlx::query_scalar("SELECT display_name FROM members WHERE ? OR status <> 'removed'")
            .bind(left)
            .fetch_all(conn)
            .await?;
    Ok(names.iter().any(|n| text::same_name(n, name)))
}

/// Refuses a name that somebody else has. One that two members had before
/// this was checked stays with both until they change it.
async fn check_name(conn: &mut sqlx::SqliteConnection, id: i64, name: &str) -> Result<()> {
    let now: String = sqlx::query_scalar("SELECT display_name FROM members WHERE id = ?")
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    if !text::same_name(&now, name) && name_in_use(conn, name, true).await? {
        return invalid(NAME_IN_USE);
    }
    Ok(())
}

pub const NAME_IN_USE: &str = "That name is already in use here. Choose another.";

pub async fn update_profile(
    app: &App,
    me: &Member,
    display_name: &str,
    bio: &str,
    digest: &str,
) -> Result<Member> {
    let name = text::display_name(display_name).map_err(AppError::Invalid)?;
    let bio = text::bio(bio).map_err(AppError::Invalid)?;
    if !matches!(digest, "daily" | "weekly" | "off") {
        return invalid("Choose daily, weekly or no digest.");
    }
    let mut tx = crate::db::begin(&app.db).await?;
    check_name(&mut tx, me.id, &name).await?;
    skip_the_backlog(&mut tx, me.id, true).await?;
    sqlx::query("UPDATE members SET display_name = ?, bio = ?, digest = ? WHERE id = ?")
        .bind(name)
        .bind(bio)
        .bind(digest)
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    get(app, me.id).await
}

/// The choices for holding one's own posts, in minutes.
pub const HOLDS: [i64; 4] = [0, 5, 10, 30];

/// How long the member's own posts wait before others see them (instant
/// mode only; batches already wait). Posts already waiting follow the new
/// setting on the scheduler's next tick.
pub async fn set_hold(app: &App, me: &Member, minutes: i64) -> Result<()> {
    if !HOLDS.contains(&minutes) {
        return invalid("Choose how long to hold your posts.");
    }
    sqlx::query("UPDATE members SET hold_minutes = ? WHERE id = ?")
        .bind(minutes)
        .bind(me.id)
        .execute(&app.db)
        .await?;
    Ok(())
}

/// Everything the profile form sets, checked as a whole and saved at once,
/// so a mistake in one field changes nothing.
pub struct ProfileForm<'a> {
    pub display_name: &'a str,
    pub bio: &'a str,
    pub signature: &'a str,
    pub digest: &'a str,
    pub language: &'a str,
    pub hold_minutes: i64,
    /// "" keeps the current choice.
    pub auto_follow: &'a str,
    /// "cards" or "classic"; "" keeps the current one.
    pub layout: &'a str,
    /// "normal", "large" or "larger"; "" keeps the current one.
    pub text_size: &'a str,
}

pub const AUTO_FOLLOW: [&str; 3] = ["off", "started", "joined"];

/// The layouts a member can choose.
pub const LAYOUTS: [&str; 2] = ["cards", "classic"];

/// The text sizes a member can choose.
pub const TEXT_SIZES: [&str; 3] = ["normal", "large", "larger"];

pub async fn save_profile(app: &App, me: &Member, f: &ProfileForm<'_>) -> Result<Member> {
    let name = text::display_name(f.display_name).map_err(AppError::Invalid)?;
    let bio = text::bio(f.bio).map_err(AppError::Invalid)?;
    let signature = text::signature(f.signature).map_err(AppError::Invalid)?;
    if !matches!(f.digest, "daily" | "weekly" | "off") {
        return invalid("Choose daily, weekly or no digest.");
    }
    if !f.language.is_empty() && crate::i18n::Lang::parse(f.language).is_none() {
        return invalid("Unknown language.");
    }
    if !HOLDS.contains(&f.hold_minutes) {
        return invalid("Choose how long to hold your posts.");
    }
    let auto_follow = match f.auto_follow {
        "" => me.auto_follow.as_str(),
        a if AUTO_FOLLOW.contains(&a) => a,
        _ => return invalid("Choose which threads to follow automatically."),
    };
    let layout = if f.layout.is_empty() {
        me.layout.as_str()
    } else if LAYOUTS.contains(&f.layout) {
        f.layout
    } else {
        return invalid("Choose a layout.");
    };
    let text_size = match f.text_size {
        "" => me.text_size.as_str(),
        s if TEXT_SIZES.contains(&s) => s,
        _ => return invalid("Choose a text size."),
    };
    let mut tx = crate::db::begin(&app.db).await?;
    check_name(&mut tx, me.id, &name).await?;
    skip_the_backlog(&mut tx, me.id, true).await?;
    sqlx::query(
        "UPDATE members SET display_name = ?, bio = ?, signature = ?, digest = ?, language = ?, hold_minutes = ?, auto_follow = ?, layout = ?, text_size = ? WHERE id = ?",
    )
    .bind(name)
    .bind(bio)
    .bind(signature)
    .bind(f.digest)
    .bind(f.language)
    .bind(f.hold_minutes)
    .bind(auto_follow)
    .bind(layout)
    .bind(text_size)
    .bind(me.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    get(app, me.id).await
}

/// "", "en" or "fi"; "" follows the forum's language.
pub async fn set_language(app: &App, me: &Member, language: &str) -> Result<()> {
    if !language.is_empty() && crate::i18n::Lang::parse(language).is_none() {
        return invalid("Unknown language.");
    }
    sqlx::query("UPDATE members SET language = ? WHERE id = ?")
        .bind(language)
        .bind(me.id)
        .execute(&app.db)
        .await?;
    Ok(())
}

pub async fn set_avatar(app: &App, me: &Member, upload_id: Option<i64>) -> Result<()> {
    // The picture it replaces is the one there now, which may have come from
    // another tab since `me` was read.
    let mut tx = crate::db::begin(&app.db).await?;
    let old: Option<i64> = sqlx::query_scalar("SELECT avatar_upload_id FROM members WHERE id = ?")
        .bind(me.id)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("UPDATE members SET avatar_upload_id = ? WHERE id = ?")
        .bind(upload_id)
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if let Some(old) = old.filter(|o| Some(*o) != upload_id) {
        super::uploads::delete(app, old).await?;
    }
    Ok(())
}

async fn active_admins(app: &App) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM members WHERE role = 'admin' AND status = 'active'",
    )
    .fetch_one(&app.db)
    .await?)
}

/// Refuses to leave the forum without an admin. Asked on the transaction that
/// takes one away, since two admins may act at the same moment.
async fn keep_an_admin(conn: &mut sqlx::SqliteConnection) -> Result<()> {
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM members WHERE role = 'admin' AND status = 'active'",
    )
    .fetch_one(conn)
    .await?;
    if left == 0 {
        return invalid("The forum needs at least one active admin.");
    }
    Ok(())
}

/// Suspend, reactivate or remove a member. Suspended and removed members are
/// signed out at once; their posts stay, and what they had waiting to be
/// delivered goes back to their drafts.
pub async fn set_status(app: &App, admin: &Member, target_id: i64, status: &str) -> Result<()> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    if !matches!(status, "active" | "suspended" | "removed") {
        return invalid("Unknown status.");
    }
    if target_id == admin.id {
        return invalid("You can't change your own status.");
    }
    let now = app.now();
    let mut tx = crate::db::begin(&app.db).await?;
    let target = get_in(&mut tx, target_id).await?;
    // Removing someone who left is a change too: an invite no longer brings
    // them back.
    if target.status == status && target.left_at.is_none() {
        return Ok(());
    }
    apply_status(&mut tx, now, target_id, status).await?;
    keep_an_admin(&mut tx).await?;
    if status != "active" {
        super::posts::withdraw_all_of(&mut tx, target_id).await?;
    }
    let who = super::moderation::Target {
        member: Some(target_id),
        ..Default::default()
    };
    let what = super::moderation::action::STATUS;
    super::moderation::record(&mut tx, now, admin, what, who, status).await?;
    tx.commit().await?;
    Ok(())
}

/// A member leaves on their own: signed out for good, optionally taking
/// their posts and picture with them.
pub async fn leave(app: &App, me: &Member, erase: bool) -> Result<()> {
    if me.is_admin() && active_admins(app).await? <= 1 {
        return invalid("You're the only admin. Make someone else an admin before you leave.");
    }
    // Read before the transaction, which holds the only connection.
    let mut ups = Vec::new();
    if erase {
        (_, ups) = super::posts::erase_plan(app, me.id).await?;
        if let Some(avatar) = me.avatar_upload_id {
            ups.push(super::uploads::get(app, avatar).await?);
        }
    }
    // One transaction: whoever may not leave after all keeps everything.
    let now = app.now();
    let mut tx = crate::db::begin(&app.db).await?;
    // An admin may have shut them out since the request came in. Leaving
    // mustn't replace that with something an invite undoes.
    if !get_in(&mut tx, me.id).await?.is_active() {
        return forbidden("This account isn't active.");
    }
    apply_status(&mut tx, now, me.id, "removed").await?;
    sqlx::query("UPDATE members SET left_at = ? WHERE id = ?")
        .bind(crate::db::ts(now))
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    keep_an_admin(&mut tx).await?;
    if erase {
        super::posts::erase_rows_of(&mut tx, me.id, &ups).await?;
        sqlx::query("UPDATE members SET bio = '', signature = '' WHERE id = ?")
            .bind(me.id)
            .execute(&mut *tx)
            .await?;
        super::themes::delete_all_of(&mut tx, me.id).await?;
    }
    sqlx::query("DELETE FROM thread_prefs WHERE member_id = ?")
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE members SET digest = 'off' WHERE id = ?")
        .bind(me.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM undeliverable WHERE email = ?")
        .bind(&me.email)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    super::uploads::remove_all_files(app, &ups).await;
    Ok(())
}

/// Whether an invite can bring them back: they left on their own, and no
/// admin shut them out.
pub fn may_come_back(m: &Member) -> bool {
    m.status == "removed" && m.left_at.is_some()
}

/// Someone who left uses an invite. Their account is as they left it, in its
/// old place in the invite tree, but they have the role the invite gives: an
/// admin who left doesn't become one again through a member's invite.
pub(super) async fn come_back(
    conn: &mut sqlx::SqliteConnection,
    now: chrono::DateTime<chrono::Utc>,
    id: i64,
    role: &str,
) -> Result<()> {
    apply_status(&mut *conn, now, id, "active").await?;
    sqlx::query("UPDATE members SET role = ? WHERE id = ?")
        .bind(role)
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Every change of status goes through here, so `left_at` never outlives the
/// departure it's about.
async fn apply_status(
    conn: &mut sqlx::SqliteConnection,
    now: chrono::DateTime<chrono::Utc>,
    target_id: i64,
    status: &str,
) -> Result<()> {
    sqlx::query("UPDATE members SET status = ?, left_at = NULL WHERE id = ?")
        .bind(status)
        .bind(target_id)
        .execute(&mut *conn)
        .await?;
    if status == "active" {
        skip_the_backlog(&mut *conn, target_id, false).await?;
    } else {
        sqlx::query("DELETE FROM sessions WHERE member_id = ?")
            .bind(target_id)
            .execute(&mut *conn)
            .await?;
        super::alter_egos::stop_acting(&mut *conn, target_id, None).await?;
        super::auth::cancel_links(&mut *conn, target_id, now).await?;
        // So does their private reading position.
        sqlx::query("DELETE FROM bookmarks WHERE member_id = ?")
            .bind(target_id)
            .execute(&mut *conn)
            .await?;
        // As does their use of admin accounts; coming back needs a new link.
        sqlx::query("UPDATE alter_egos SET ended_at = ? WHERE member_id = ? AND ended_at IS NULL")
            .bind(crate::db::ts(now))
            .bind(target_id)
            .execute(&mut *conn)
            .await?;
        // Their open invites die with their access.
        sqlx::query(
            "UPDATE invites SET revoked_at = ? WHERE created_by = ? AND used_by IS NULL AND revoked_at IS NULL",
        )
        .bind(crate::db::ts(now))
        .bind(target_id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Digests start from here: what was posted until now stays unread on Home,
/// but doesn't come by email as if it were new. `if_off` leaves a member
/// alone who gets digests already.
async fn skip_the_backlog(
    conn: &mut sqlx::SqliteConnection,
    member_id: i64,
    if_off: bool,
) -> Result<()> {
    sqlx::query(
        "UPDATE members SET last_digest_seq = MAX(last_digest_seq, COALESCE((SELECT MAX(seq) FROM posts), 0))
         WHERE id = ? AND (digest = 'off' OR NOT ?)",
    )
    .bind(member_id)
    .bind(if_off)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn set_role(app: &App, admin: &Member, target_id: i64, role: &str) -> Result<()> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    if !matches!(role, "member" | "admin") {
        return invalid("Unknown role.");
    }
    let target = get(app, target_id).await?;
    if target.role == role {
        return Ok(());
    }
    let now = app.now();
    let mut tx = crate::db::begin(&app.db).await?;
    sqlx::query("UPDATE members SET role = ? WHERE id = ?")
        .bind(role)
        .bind(target_id)
        .execute(&mut *tx)
        .await?;
    let who = super::moderation::Target {
        member: Some(target_id),
        ..Default::default()
    };
    if role != "admin" {
        keep_an_admin(&mut tx).await?;
        super::alter_egos::stop_acting(&mut tx, target_id, None).await?;
        // Making admins is an admin's power, so links that do it end too.
        sqlx::query(
            "UPDATE invites SET revoked_at = ? WHERE created_by = ? AND role = 'admin' AND used_by IS NULL AND revoked_at IS NULL",
        )
        .bind(crate::db::ts(now))
        .bind(target_id)
        .execute(&mut *tx)
        .await?;
    }
    let what = super::moderation::action::ROLE;
    super::moderation::record(&mut tx, now, admin, what, who, role).await?;
    tx.commit().await?;
    Ok(())
}
