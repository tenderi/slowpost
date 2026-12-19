//! Admin pages: community settings, boards, members.

use super::layout;
use super::{Admin, Ctx, Flash, WebResult, go, go_error};
use crate::db::parse_ts;
use crate::domain::schedule;
use crate::service::settings::{self, Settings};
use crate::service::{App, AppError, auth, boards, members, posts, uploads};
use axum::Router;
use axum::extract::{Form, Path, Query, State};
use axum::routing::{get, post};
use maud::{Markup, html};
use serde::Deserialize;
use std::collections::HashMap;

pub fn routes() -> Router<App> {
    Router::new()
        .route(
            "/admin",
            get(|| async { axum::response::Redirect::to("/admin/settings") }),
        )
        .route("/admin/settings", get(settings_page).post(settings_save))
        .route("/admin/boards", get(boards_page).post(board_create))
        .route("/admin/boards/{id}", post(board_update))
        .route("/admin/boards/{id}/up", post(board_up))
        .route("/admin/boards/{id}/down", post(board_down))
        .route("/admin/boards/{id}/delete", post(board_delete))
        .route("/admin/members", get(members_page))
        .route("/admin/data", get(data_page))
        .route("/admin/data/prune", post(data_prune))
        .route("/admin/members/{id}/status", post(member_status))
        .route("/admin/members/{id}/role", post(member_role))
        .route(
            "/admin/members/{id}/delete-posts",
            post(member_delete_posts),
        )
}

fn tabs(active: &str) -> Markup {
    let t = |href: &str, label: &str, key: &str| {
        html! {
            a href=(href) class=[(active == key).then_some("on")] { (label) }
        }
    };
    html! {
        nav.tabs {
            (t("/admin/settings", "Settings", "settings"))
            (t("/admin/boards", "Boards", "boards"))
            (t("/admin/members", "Members", "members"))
            (t("/admin/data", "Data", "data"))
        }
    }
}

fn mb(bytes: i64) -> String {
    format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
}

fn settings_form(s: &Settings, used: i64) -> Markup {
    let num = |name: &str, label: &str, hint: &str, v: i64| {
        html! {
            label { (label) " " span.hint { (hint) } input type="number" name=(name) value=(v) min="0"; }
        }
    };
    html! {
        form.stack method="post" action="/admin/settings" {
            label { "Forum name" input type="text" name="instance_name" value=(s.instance_name) maxlength="60"; }
            label { "About page " span.hint { "Markdown; the community's norms, shown to every member" }
                textarea name="about_md" rows="10" { (s.about_md) } }
            h2 { "Pace" }
            label { "Delivery times " span.hint { "1–4 a day, like 07:00, 18:00" }
                input type="text" name="delivery_slots" value=(schedule::format_slots(&s.slots)); }
            (num("hold_minutes", "Minimum hold, minutes", "a post sent closer than this to a delivery time waits for the next one", s.hold_minutes))
            label { "Digest time " span.hint { "when the daily (and Monday's weekly) digest goes out" }
                input type="text" name="digest_time" value=(s.digest_time.format("%H:%M")); }
            (num("posts_per_thread_per_day", "Posts per thread per day", "per member; 0 means no limit", s.posts_per_thread_per_day))
            h2 { "Images" }
            (num("max_upload_mb", "Upload limit, MB", "per image", s.max_upload_mb))
            (num("max_full_quality_mb", "Full-quality upload limit, MB", "per image kept at full quality", s.max_full_quality_mb))
            (num("storage_quota_mb", "Storage quota per member, MB", "0 means no quota", s.storage_quota_mb))
            p.small.muted { "Images take " (mb(used)) " in all." }
            h2 { "Invites" }
            (num("invite_quota", "Open invites per member", "0 means no limit; admins are never limited", s.invite_quota))
            div { button.primary type="submit" { "Save settings" } }
        }
    }
}

async fn settings_page(
    State(app): State<App>,
    Admin(me): Admin,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let used = uploads::storage_used(&app, None).await?;
    let body = html! { h1 { "Admin" } (tabs("settings")) (settings_form(&cx.settings, used)) };
    Ok(cx.page("Settings", "admin", &flash, body))
}

async fn settings_save(
    State(app): State<App>,
    Admin(me): Admin,
    Form(form): Form<HashMap<String, String>>,
) -> WebResult {
    match Settings::from_map(&form) {
        Ok(s) => {
            settings::save(&app, &s).await?;
            Ok(go("/admin/settings", Some("Settings saved.")))
        }
        Err(msg) => {
            let cx = Ctx::new(&app, me).await?;
            let used = uploads::storage_used(&app, None).await?;
            // Show the form as submitted, so nothing typed is lost.
            let mut shown = cx.settings.clone();
            if let Some(a) = form.get("about_md") {
                shown.about_md = a.clone();
            }
            let flash = Flash {
                notice: None,
                error: Some(msg),
            };
            let mut r = cx.page(
                "Settings",
                "admin",
                &flash,
                html! { h1 { "Admin" } (tabs("settings")) (settings_form(&shown, used)) },
            );
            *r.status_mut() = axum::http::StatusCode::BAD_REQUEST;
            Ok(r)
        }
    }
}

async fn boards_page(
    State(app): State<App>,
    Admin(me): Admin,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let all = boards::list(&app).await?;
    let body = html! {
        h1 { "Admin" }
        (tabs("boards"))
        p.muted { "Keep boards few. A board's address stays the same when it's renamed; only an empty board can be deleted." }
        @for (i, b) in all.iter().enumerate() {
            div.card {
                form.stack method="post" action={"/admin/boards/" (b.id)} {
                    div.row {
                        label.grow { "Name" input type="text" name="name" value=(b.name) maxlength="60" required; }
                        span.small.muted { "/b/" (b.slug) }
                    }
                    label { "Description" input type="text" name="description" value=(b.description) maxlength="200"; }
                    div.row {
                        button type="submit" { "Save" }
                        @if i > 0 { button type="submit" formaction={"/admin/boards/" (b.id) "/up"} { "↑ Up" } }
                        @if i + 1 < all.len() { button type="submit" formaction={"/admin/boards/" (b.id) "/down"} { "↓ Down" } }
                        button.danger type="submit" formaction={"/admin/boards/" (b.id) "/delete"} { "Delete" }
                    }
                }
            }
        }
        h2 { "New board" }
        form.stack method="post" action="/admin/boards" {
            label { "Name" input type="text" name="name" maxlength="60" required placeholder="General"; }
            label { "Description" input type="text" name="description" maxlength="200"; }
            div { button.primary type="submit" { "Create board" } }
        }
    };
    Ok(cx.page("Boards", "admin", &flash, body))
}

#[derive(Deserialize)]
struct BoardForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
}

fn back(r: Result<(), AppError>, ok: &str) -> WebResult {
    match r {
        Ok(()) => Ok(go("/admin/boards", Some(ok))),
        Err(AppError::Invalid(m)) => Ok(go_error("/admin/boards", &m)),
        Err(e) => Err(e.into()),
    }
}

async fn board_create(
    State(app): State<App>,
    Admin(me): Admin,
    Form(f): Form<BoardForm>,
) -> WebResult {
    back(
        boards::create(&app, &me, &f.name, &f.description)
            .await
            .map(|_| ()),
        "Board created.",
    )
}

async fn board_update(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
    Form(f): Form<BoardForm>,
) -> WebResult {
    back(
        boards::update(&app, &me, id, &f.name, &f.description).await,
        "Board saved.",
    )
}

async fn board_up(State(app): State<App>, Admin(me): Admin, Path(id): Path<i64>) -> WebResult {
    back(boards::shift(&app, &me, id, true).await, "Moved.")
}

async fn board_down(State(app): State<App>, Admin(me): Admin, Path(id): Path<i64>) -> WebResult {
    back(boards::shift(&app, &me, id, false).await, "Moved.")
}

async fn board_delete(State(app): State<App>, Admin(me): Admin, Path(id): Path<i64>) -> WebResult {
    back(boards::delete(&app, &me, id).await, "Board deleted.")
}

async fn members_page(
    State(app): State<App>,
    Admin(me): Admin,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let tree = auth::invite_tree(&app).await?;
    let body = html! {
        h1 { "Admin" }
        (tabs("members"))
        p.muted { "Members listed under the person who invited them. Suspending or removing someone signs them out at once and cancels their open invites; their posts stay unless you delete them (for example, when they ask)." }
        ul.tree {
            @for (m, path) in &tree {
                li class={"depth" (path.len().min(6))} {
                    div.row {
                        (layout::avatar(&m.display_name, m.avatar_upload_id, "small"))
                        div.grow {
                            b { (m.display_name) }
                            @if m.is_admin() { " " span.badge { "admin" } }
                            @if !m.is_active() { " " span.badge { (m.status) } }
                            br;
                            span.small.muted { (m.email) " · joined " (layout::when(parse_ts(&m.created_at), cx.now, cx.tz())) }
                        }
                        @if m.id != cx.me.id {
                            details.menu {
                                summary { "Manage" }
                                div.stack {
                                    @for (st, label) in [("active", "Reactivate"), ("suspended", "Suspend"), ("removed", "Remove")] {
                                        @if m.status != st {
                                            form method="post" action={"/admin/members/" (m.id) "/status"} {
                                                input type="hidden" name="value" value=(st);
                                                button type="submit" { (label) }
                                            }
                                        }
                                    }
                                    form method="post" action={"/admin/members/" (m.id) "/role"} {
                                        @if m.is_admin() {
                                            input type="hidden" name="value" value="member";
                                            button type="submit" { "Make a regular member" }
                                        } @else {
                                            input type="hidden" name="value" value="admin";
                                            button type="submit" { "Make an admin" }
                                        }
                                    }
                                    details.confirm {
                                        summary { "Delete all their posts…" }
                                        form method="post" action={"/admin/members/" (m.id) "/delete-posts"} {
                                            button.danger type="submit" { "Delete every post by " (m.display_name) }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    Ok(cx.page("Members", "admin", &flash, body))
}

#[derive(Deserialize)]
struct ValueForm {
    value: String,
}

fn back_members(r: Result<String, AppError>) -> WebResult {
    match r {
        Ok(msg) => Ok(go("/admin/members", Some(&msg))),
        Err(AppError::Invalid(m)) => Ok(go_error("/admin/members", &m)),
        Err(e) => Err(e.into()),
    }
}

async fn member_status(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
    Form(f): Form<ValueForm>,
) -> WebResult {
    back_members(
        members::set_status(&app, &me, id, &f.value)
            .await
            .map(|_| "Status changed.".into()),
    )
}

async fn member_role(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
    Form(f): Form<ValueForm>,
) -> WebResult {
    back_members(
        members::set_role(&app, &me, id, &f.value)
            .await
            .map(|_| "Role changed.".into()),
    )
}

async fn member_delete_posts(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
) -> WebResult {
    back_members(
        posts::delete_all_by(&app, &me, id)
            .await
            .map(|n| format!("Deleted {n} post(s).")),
    )
}

async fn data_page(
    State(app): State<App>,
    Admin(me): Admin,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let used = crate::service::uploads::storage_used(&app, None).await?;
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM threads WHERE last_delivered_at IS NOT NULL),
                (SELECT count(*) FROM posts WHERE status = 'delivered'),
                (SELECT count(*) FROM uploads)",
    )
    .fetch_one(&app.db)
    .await
    .map_err(crate::service::AppError::from)?;
    let body = html! {
        h1 { "Admin" }
        (tabs("data"))
        h2 { "This forum in numbers" }
        p { (counts.0) " threads, " (counts.1) " delivered posts, " (counts.2) " images using " (mb(used)) "." }
        h2 { "Export" }
        p { "Every delivered post as Markdown, one file per thread, with the pictures, the member list and the About text." }
        p { a.button href="/admin/export" download { "Download the whole forum" } }
        p.small.muted { "Drafts and waiting posts are private to their authors and are not included. For a full backup, use the backups described in the deployment guide." }
        h2 { "Tidy up images" }
        p { "Images taken out of a post's text are deleted when the post is sent or saved. This also checks every older post." }
        form method="post" action="/admin/data/prune" { button type="submit" { "Delete unused images" } }
    };
    Ok(cx.page("Admin: data", "admin", &flash, body))
}

async fn data_prune(State(app): State<App>, Admin(_me): Admin) -> WebResult {
    let n = crate::service::uploads::prune(&app, None).await?;
    let msg = match n {
        0 => "No unused images.".to_string(),
        1 => "Deleted 1 unused image.".to_string(),
        n => format!("Deleted {n} unused images."),
    };
    Ok(go("/admin/data", Some(&msg)))
}
