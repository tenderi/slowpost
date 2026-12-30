//! Admin alter egos: an ordinary member who may act as an admin account.
//!
//! The member signs in as themselves and switches to the admin account only
//! when they need it. The switch belongs to one session and ends by itself
//! after `ACTING_TTL` without use. While it lasts, the session *is* the admin
//! account (see `auth::session_state`): posts, drafts, settings and the log
//! are that account's.
//!
//! Only admins and the member may learn about a link. Nothing an ordinary
//! member can open may mention one, or differ because of one in a way that
//! tells who is who.

use super::members::{self, Member};
use super::moderation::{self, Target, action};
use super::{App, AppError, Result, auth, forbidden, invalid, sha256_hex};
use crate::db::ts;
use chrono::{DateTime, Duration, Utc};

/// Admin mode ends after this long without a request.
pub const ACTING_TTL: Duration = Duration::hours(1);

/// Lets a member act as `admin`'s own account. An admin can give away only
/// the account they are using, never another admin's name.
pub async fn grant(app: &App, admin: &Member, member_id: i64) -> Result<()> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    let m = members::get(app, member_id).await?;
    if m.id == admin.id {
        return invalid("That's the account you're using.");
    }
    if !m.is_active() {
        return invalid("That member isn't active.");
    }
    let now = app.now();
    let mut tx = crate::db::begin(&app.db).await?;
    let added = sqlx::query(
        "INSERT INTO alter_egos (member_id, admin_id, created_at)
         SELECT m.id, a.id, ?3 FROM members m, members a
         WHERE m.id = ?1 AND m.status = 'active'
           AND a.id = ?2 AND a.status = 'active' AND a.role = 'admin'
         ON CONFLICT (member_id, admin_id) DO UPDATE SET created_at = ?3, ended_at = NULL
         WHERE ended_at IS NOT NULL",
    )
    .bind(m.id)
    .bind(admin.id)
    .bind(ts(now))
    .execute(&mut *tx)
    .await?;
    if added.rows_affected() > 0 {
        let who = Target {
            member: Some(m.id),
            ..Default::default()
        };
        let name = &admin.display_name;
        moderation::record(&mut tx, now, admin, action::EGO_GRANT, who, name).await?;
    } else {
        // Already linked, which is fine, or one of the two just lost the right.
        let (admin_ok, member_ok): (bool, bool) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM members
                            WHERE id = ?1 AND status = 'active' AND role = 'admin'),
                    EXISTS (SELECT 1 FROM members WHERE id = ?2 AND status = 'active')",
        )
        .bind(admin.id)
        .bind(m.id)
        .fetch_one(&mut *tx)
        .await?;
        if !admin_ok {
            return forbidden("Only admins can do that.");
        }
        if !member_ok {
            return invalid("That member isn't active.");
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Ends a link, at once. Any admin may.
pub async fn revoke(app: &App, admin: &Member, member_id: i64, admin_id: i64) -> Result<()> {
    if !admin.is_admin() {
        return forbidden("Only admins can do that.");
    }
    let ego = members::get(app, admin_id).await?;
    let now = app.now();
    let mut tx = crate::db::begin(&app.db).await?;
    let ended = sqlx::query(
        "UPDATE alter_egos SET ended_at = ? WHERE member_id = ? AND admin_id = ? AND ended_at IS NULL",
    )
    .bind(ts(now))
    .bind(member_id)
    .bind(admin_id)
    .execute(&mut *tx)
    .await?;
    if ended.rows_affected() > 0 {
        stop_acting(&mut tx, admin_id, Some(member_id)).await?;
        let who = Target {
            member: Some(member_id),
            ..Default::default()
        };
        let name = &ego.display_name;
        moderation::record(&mut tx, now, admin, action::EGO_REVOKE, who, name).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Ends admin mode in every session acting as `admin_id`, or only in one
/// member's. Whatever takes the right away must call this: a session that sends
/// no request meanwhile would otherwise be back in admin mode, unlogged, if the
/// right is given back within `ACTING_TTL`.
pub(super) async fn stop_acting(
    conn: &mut sqlx::SqliteConnection,
    admin_id: i64,
    member_id: Option<i64>,
) -> Result<()> {
    sqlx::query(
        "UPDATE sessions SET acting_as = NULL, acting_until = NULL
         WHERE acting_as = ?1 AND (?2 IS NULL OR member_id = ?2)",
    )
    .bind(admin_id)
    .bind(member_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Live links as (member, admin account), for the admin pages.
pub async fn links(app: &App) -> Result<Vec<(i64, i64)>> {
    Ok(
        sqlx::query_as("SELECT member_id, admin_id FROM alter_egos WHERE ended_at IS NULL")
            .fetch_all(&app.db)
            .await?,
    )
}

/// Every pair ever linked, for pages that must not hint at one.
pub async fn secret_pairs(app: &App) -> Result<Vec<(i64, i64)>> {
    Ok(sqlx::query_as("SELECT member_id, admin_id FROM alter_egos")
        .fetch_all(&app.db)
        .await?)
}

/// The admin accounts a member can switch to now.
pub async fn available(app: &App, me: &Member) -> Result<Vec<Member>> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT admin_id FROM alter_egos WHERE member_id = ? AND ended_at IS NULL ORDER BY admin_id",
    )
    .bind(me.id)
    .fetch_all(&app.db)
    .await?;
    let mut out = Vec::new();
    for id in ids {
        let m = members::get(app, id).await?;
        if m.is_active() && m.is_admin() {
            out.push(m);
        }
    }
    Ok(out)
}

/// Switches a session to an admin account its member is linked to. Logged,
/// since several members can share one account.
pub async fn act_as(
    app: &App,
    raw_session: &str,
    admin_id: i64,
    now: DateTime<Utc>,
) -> Result<Member> {
    let Some(s) = auth::session_state(app, raw_session, now).await? else {
        return forbidden("You're not signed in.");
    };
    let person = s.person();
    let ego = match members::get(app, admin_id).await {
        Err(AppError::NotFound) => return forbidden("You can't use that account."),
        r => r?,
    };
    // The write is the check. The right could end between a check made before
    // the transaction and the write, and what ended it would have found no
    // admin mode to clear.
    let mut tx = crate::db::begin(&app.db).await?;
    let switched = sqlx::query(
        "UPDATE sessions SET acting_as = ?1, acting_until = ?2
         WHERE id_hash = ?3 AND expires_at > ?4
           AND EXISTS (SELECT 1 FROM alter_egos e
                       JOIN members m ON m.id = e.member_id
                       JOIN members a ON a.id = e.admin_id
                       WHERE e.member_id = sessions.member_id AND e.admin_id = ?1
                         AND e.ended_at IS NULL AND m.status = 'active'
                         AND a.status = 'active' AND a.role = 'admin')",
    )
    .bind(ego.id)
    .bind(ts(now + ACTING_TTL))
    .bind(sha256_hex(raw_session))
    .bind(ts(now))
    .execute(&mut *tx)
    .await?;
    if switched.rows_affected() != 1 {
        return forbidden("You can't use that account.");
    }
    let who = Target {
        member: Some(person.id),
        ..Default::default()
    };
    moderation::record(&mut tx, now, &ego, action::EGO_USE, who, "").await?;
    tx.commit().await?;
    Ok(ego)
}

/// Back to the member's own account.
pub async fn step_back(app: &App, raw_session: &str) -> Result<()> {
    sqlx::query("UPDATE sessions SET acting_as = NULL, acting_until = NULL WHERE id_hash = ?")
        .bind(sha256_hex(raw_session))
        .execute(&app.db)
        .await?;
    Ok(())
}
