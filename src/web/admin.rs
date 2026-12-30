//! Admin pages: community settings, boards, members.

use super::layout;
use super::{
    Admin, Ctx, Flash, Owner, Path, Query, TEXT_LIMIT, WebResult, allow_body, go, go_error,
};
use crate::db::parse_ts;
use crate::domain::health::State as Health;
use crate::i18n::{Lang, t, tf};
use crate::service::settings::{self, Settings};
use crate::service::{
    App, AppError, alter_egos, auth, boards, health, members, moderation, posts, reports,
    undeliverable, uploads,
};
use axum::Router;
use axum::extract::{Form, State};
use axum::routing::{get, post};
use maud::{Html, html};
use serde::Deserialize;
use std::collections::HashMap;

pub fn routes() -> Router<App> {
    Router::new()
        .route(
            "/admin",
            get(|| async { axum::response::Redirect::to("/admin/settings") }),
        )
        .route(
            "/admin/settings",
            get(settings_page)
                .post(settings_save)
                .layer(allow_body(TEXT_LIMIT)),
        )
        .route("/admin/boards", get(boards_page).post(board_create))
        .route("/admin/boards/{id}", post(board_update))
        .route("/admin/boards/{id}/up", post(board_up))
        .route("/admin/boards/{id}/down", post(board_down))
        .route("/admin/boards/{id}/delete", post(board_delete))
        .route("/admin/members", get(members_page))
        .route("/admin/data", get(data_page))
        .route("/admin/data/prune", post(data_prune))
        .route("/admin/health", get(health_page))
        .route("/admin/log", get(log_page))
        .route("/admin/reports", get(reports_page))
        .route("/admin/reports/{id}/done", post(report_done))
        .route("/admin/members/{id}/status", post(member_status))
        .route("/admin/members/{id}/role", post(member_role))
        .route("/admin/members/{id}/mail", post(member_mail))
        .route("/admin/members/{id}/alter-ego", post(ego_grant))
        .route("/admin/members/{id}/alter-ego/end", post(ego_revoke))
        .route(
            "/admin/members/{id}/delete-posts",
            post(member_delete_posts),
        )
}

fn tabs(active: &str) -> Html {
    let tab = |href: &str, label: &str, key: &str| {
        html! {
            a href=(href) class=[(active == key).then_some("on")] { (label) }
        }
    };
    html! {
        nav.tabs {
            (tab("/admin/settings", t("Settings"), "settings"))
            (tab("/admin/boards", t("Boards"), "boards"))
            (tab("/admin/members", t("Members"), "members"))
            (tab("/admin/reports", t("Reports"), "reports"))
            (tab("/admin/data", t("Data"), "data"))
            (tab("/admin/health", t("Health"), "health"))
            (tab("/admin/log", t("Log"), "log"))
        }
    }
}

fn status_label(s: &str) -> &'static str {
    match s {
        "suspended" => t("suspended"),
        "removed" => t("removed"),
        _ => t("active"),
    }
}

fn mb(bytes: i64) -> String {
    format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
}

/// The settings form, with what was typed in it if it's being given back.
fn settings_form(
    s: &Settings,
    sent: Option<&HashMap<String, String>>,
    boards: &[boards::Board],
    used: i64,
) -> Html {
    let mut values: HashMap<&str, String> = s.to_pairs().into_iter().collect();
    for (k, v) in sent.into_iter().flatten() {
        values.insert(k, v.clone());
    }
    let v = |name: &str| values.get(name).map(String::as_str).unwrap_or_default();
    let num = |name: &str, label: &str, hint: &str| {
        html! {
            label { (label) " " span.hint { (hint) } input type="number" name=(name) value=(v(name)) min="0"; }
        }
    };
    html! {
        form.stack data-guard data-unsaved[sent.is_some()] method="post" action="/admin/settings" {
            label { (t("Forum name")) input type="text" name="instance_name" value=(v("instance_name")) maxlength="60"; }
            label { (t("Language")) " " span.hint { (t("members can choose their own on their profile")) }
                select name="language" {
                    @for l in Lang::ALL { option value=(l.code()) selected[v("language") == l.code()] { (l.name()) } }
                }
            }
            p.small.muted { (t("The About page: Markdown; the community's norms, shown to every member. If one language is left empty, its readers see the other.")) }
            div.row.top {
                label.grow { "Suomeksi" textarea name="about_fi" rows="10" lang="fi" { (v("about_fi")) } }
                label.grow { "In English" textarea name="about_en" rows="10" lang="en" { (v("about_en")) } }
            }
            h2 { (t("Pace")) }
            fieldset {
                legend { (t("Delivery")) }
                label.check { input type="radio" name="delivery" value="instant" checked[v("delivery") == "instant"];
                    " " (t("Instantly: a post appears as soon as it's sent")) }
                label.check { input type="radio" name="delivery" value="batches" checked[v("delivery") == "batches"];
                    " " (t("In batches at set times: calmer when there is a lot to read")) }
                div.batch-settings {
                    label { (t("Delivery times")) " " span.hint { (t("1–4 a day, like 07:00, 18:00; used only in batches")) }
                        input type="text" name="delivery_slots" value=(v("delivery_slots")); }
                    (num("hold_minutes", t("Minimum hold, minutes"), t("a post sent closer than this to a delivery time waits for the next one")))
                }
                p.small.muted { (t("Switching to instant delivers every waiting post within a minute.")) }
            }
            label { (t("Digest time")) " " span.hint { (t("when the daily (and Monday's weekly) digest goes out")) }
                input type="text" name="digest_time" value=(v("digest_time")); }
            (num("posts_per_thread_per_day", t("Posts per thread per day"), t("per member; 0 means no limit")))
            h2 { (t("Images")) }
            (num("max_upload_mb", t("Upload limit, MB"), t("per image")))
            (num("max_full_quality_mb", t("Full-quality upload limit, MB"), t("per image kept at full quality")))
            (num("storage_quota_mb", t("Storage quota per member, MB"), t("0 means no quota")))
            p.small.muted { (tf("Images take {} in all.", &[&mb(used)])) }
            h2 { (t("Invites")) }
            label { (t("Introductions board")) " " span.hint { (t("new members are invited to say hello there, on their first page and in their first email")) }
                select name="intro_board" {
                    option value="" selected[v("intro_board").is_empty()] { (t("None")) }
                    @for b in boards { option value=(b.id) selected[v("intro_board") == b.id.to_string()] { (b.name) } }
                }
            }
            (num("invite_quota", t("Open invites per member"), t("0 means no limit; admins are never limited")))
            div { button.primary type="submit" { (t("Save settings")) } }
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
    let body = html! { h1 { (t("Admin")) } (tabs("settings")) (settings_form(&cx.settings, None, &cx.boards, used)) };
    Ok(cx.page(t("Settings"), "admin", &flash, body))
}

async fn settings_save(
    State(app): State<App>,
    Admin(me): Admin,
    Form(form): Form<HashMap<String, String>>,
) -> WebResult {
    match Settings::from_map(&form) {
        Ok(mut s) => {
            // The page may be older than the board's deletion, and SQLite may
            // give the number to the next new board.
            s.intro_board = settings::intro_board(&app, &s).await?.map(|b| b.id);
            settings::save(&app, &s).await?;
            Ok(go("/admin/settings", Some("Settings saved.")))
        }
        Err(msg) => {
            let cx = Ctx::new(&app, me).await?;
            let used = uploads::storage_used(&app, None).await?;
            let flash = Flash {
                notice: None,
                error: Some(msg),
            };
            let mut r = cx.page(
                t("Settings"),
                "admin",
                &flash,
                html! { h1 { (t("Admin")) } (tabs("settings")) (settings_form(&cx.settings, Some(&form), &cx.boards, used)) },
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
    render_boards(&app, me, flash, None).await
}

/// The boards page; `sent` is a form that is given back, and its board (None
/// for a new one).
async fn render_boards(
    app: &App,
    me: members::Member,
    flash: Flash,
    sent: Option<(Option<i64>, &BoardForm)>,
) -> WebResult {
    let cx = Ctx::new(app, me).await?;
    let mut all = boards::list(app).await?;
    for b in &mut all {
        if let Some((Some(id), f)) = sent
            && id == b.id
        {
            b.name = f.name.clone();
            b.description = f.description.clone();
            b.template = f.template.clone();
        }
    }
    let new = sent.filter(|(id, _)| id.is_none()).map(|(_, f)| f);
    let body = html! {
        h1 { (t("Admin")) }
        (tabs("boards"))
        p.muted { (t("Keep boards few. A board's address stays the same when it's renamed; only an empty board can be deleted.")) }
        @for (i, b) in all.iter().enumerate() {
            div.card {
                form.stack data-guard data-unsaved[sent.is_some_and(|(id, _)| id == Some(b.id))] method="post" action={"/admin/boards/" (b.id)} {
                    div.row {
                        label.grow { (t("Name")) input type="text" name="name" value=(b.name) maxlength="60" required; }
                        span.small.muted { "/b/" (b.slug) }
                    }
                    label { (t("Description")) input type="text" name="description" value=(b.description) maxlength="200"; }
                    label { (t("Starting text for new threads")) " " span.hint { (t("optional Markdown, like “Book: / Author: / Thoughts:”; the writer can change or delete it")) }
                        textarea name="template" rows="3" lang=(crate::i18n::content().code()) maxlength=(boards::MAX_TEMPLATE) { (b.template) } }
                    div.row {
                        button type="submit" { (t("Save")) }
                        @if i > 0 { button type="submit" formaction={"/admin/boards/" (b.id) "/up"} { (t("↑ Up")) } }
                        @if i + 1 < all.len() { button type="submit" formaction={"/admin/boards/" (b.id) "/down"} { (t("↓ Down")) } }
                        button.danger type="submit" formaction={"/admin/boards/" (b.id) "/delete"} { (t("Delete")) }
                    }
                }
            }
        }
        h2 { (t("New board")) }
        form.stack data-guard data-unsaved[new.is_some()] method="post" action="/admin/boards" {
            label { (t("Name")) input type="text" name="name" value=[new.map(|f| &f.name)] maxlength="60" required placeholder=(t("General")); }
            label { (t("Description")) input type="text" name="description" value=[new.map(|f| &f.description)] maxlength="200"; }
            div { button.primary type="submit" { (t("Create board")) } }
        }
    };
    Ok(cx.page(t("Boards"), "admin", &flash, body))
}

#[derive(Deserialize)]
struct BoardForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    template: String,
}

/// Back to the boards page. A refused form comes back as it was sent, `id`
/// being its board.
async fn answer(
    app: &App,
    me: members::Member,
    (id, f): (Option<i64>, &BoardForm),
    result: Result<(), AppError>,
    ok: &str,
) -> WebResult {
    match result {
        Ok(()) => Ok(go("/admin/boards", Some(ok))),
        Err(AppError::Invalid(m)) => {
            let flash = Flash {
                notice: None,
                error: Some(m),
            };
            let mut r = render_boards(app, me, flash, Some((id, f))).await?;
            *r.status_mut() = axum::http::StatusCode::BAD_REQUEST;
            Ok(r)
        }
        Err(e) => Err(e.into()),
    }
}

async fn board_create(
    State(app): State<App>,
    Admin(me): Admin,
    Form(f): Form<BoardForm>,
) -> WebResult {
    let r = boards::create(&app, &me, &f.name, &f.description).await;
    let ok = t("Board created.");
    answer(&app, me, (None, &f), r.map(|_| ()), ok).await
}

async fn board_update(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
    Form(f): Form<BoardForm>,
) -> WebResult {
    let r = boards::update(&app, &me, id, &f.name, &f.description, &f.template).await;
    answer(&app, me, (Some(id), &f), r, t("Board saved.")).await
}

/// The buttons are in the board's form, so what was typed there is saved too.
async fn move_board(app: App, me: members::Member, id: i64, f: BoardForm, up: bool) -> WebResult {
    let mut r = boards::update(&app, &me, id, &f.name, &f.description, &f.template).await;
    if r.is_ok() {
        r = boards::shift(&app, &me, id, up).await;
    }
    answer(&app, me, (Some(id), &f), r, t("Moved.")).await
}

async fn board_up(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
    Form(f): Form<BoardForm>,
) -> WebResult {
    move_board(app, me, id, f, true).await
}

async fn board_down(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
    Form(f): Form<BoardForm>,
) -> WebResult {
    move_board(app, me, id, f, false).await
}

async fn board_delete(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
    Form(f): Form<BoardForm>,
) -> WebResult {
    let r = boards::delete(&app, &me, id).await;
    answer(&app, me, (Some(id), &f), r, t("Board deleted.")).await
}

async fn members_page(
    State(app): State<App>,
    Admin(me): Admin,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let tree = auth::invite_tree(&app).await?;
    let links = alter_egos::links(&app).await?;
    let stopped = undeliverable::all(&app).await?;
    let stopped = |m: &members::Member| {
        stopped
            .iter()
            .find(|s| s.email.eq_ignore_ascii_case(&m.email))
    };
    let confirm = undeliverable::confirm_url(&app).await?;
    let egos_of = |id: i64| {
        tree.iter()
            .map(|(m, _)| m)
            .filter(|m| links.contains(&(id, m.id)))
            .collect::<Vec<_>>()
    };
    let body = html! {
        h1 { (t("Admin")) }
        (tabs("members"))
        @if let Some(url) = &confirm {
            p.notice {
                (t("Amazon wants to know if the forum may be told about emails that don't arrive.")) " "
                a href=(url) target="_blank" rel="noopener noreferrer" { (t("Allow it")) }
            }
        }
        p.muted { (t("Members listed under the person who invited them. Suspending or removing someone signs them out at once, cancels their open invites and turns posts still waiting for delivery back into drafts; delivered posts stay unless you delete them (for example, when they ask).")) }
        ul.tree {
            @for (m, path) in &tree {
                li class={"depth" (path.len().min(6))} {
                    div.row {
                        (layout::avatar(&m.display_name, m.avatar_upload_id, "small"))
                        div.grow {
                            b { (m.display_name) }
                            @if m.is_admin() { " " span.badge { (t("admin")) } }
                            @if members::may_come_back(m) { " " span.badge { (t("left")) } }
                            @else if !m.is_active() { " " span.badge { (status_label(&m.status)) } }
                            br;
                            span.small.muted { (m.email) " · " (tf("joined {}", &[&layout::when(parse_ts(&m.created_at), cx.now, cx.tz())])) }
                            @if let Some(s) = stopped(m) {
                                br;
                                span.small.error {
                                    @if s.complaint() { (tf("An email was marked as spam {}. Digests and other emails have stopped.", &[&layout::when(parse_ts(&s.at), cx.now, cx.tz())])) }
                                    @else { (tf("Email comes back since {}. Digests and other emails have stopped.", &[&layout::when(parse_ts(&s.at), cx.now, cx.tz())])) }
                                    @if !s.detail.is_empty() { " (" (s.detail) ")" }
                                }
                            }
                            @for ego in egos_of(m.id) { br; span.small.muted { (tf("Can act as {}. Only admins and they see this.", &[&ego.display_name])) } }
                        }
                        @if m.id != cx.me.id {
                            details.menu {
                                summary { (t("Manage")) }
                                div.stack {
                                    @for ego in egos_of(m.id) {
                                        form method="post" action={"/admin/members/" (m.id) "/alter-ego/end"} {
                                            input type="hidden" name="value" value=(ego.id);
                                            button type="submit" { (tf("Stop them acting as {}", &[&ego.display_name])) }
                                        }
                                    }
                                    @if m.is_active() && !links.contains(&(m.id, cx.me.id)) && layout::behind().is_none() {
                                        form method="post" action=(layout::as_me(&format!("/admin/members/{}/alter-ego", m.id), &cx.me)) {
                                            button type="submit" { (tf("Let them act as {} (this account)", &[&cx.me.display_name])) }
                                        }
                                    }
                                    @if stopped(m).is_some() {
                                        form method="post" action={"/admin/members/" (m.id) "/mail"} {
                                            button type="submit" { (t("Start their emails again")) }
                                        }
                                    }
                                    @for (st, label) in [("active", t("Reactivate")), ("suspended", t("Suspend")), ("removed", t("Remove"))] {
                                        // Remove also for those who left, whom an invite would bring back.
                                        @if m.status != st || members::may_come_back(m) {
                                            form method="post" action={"/admin/members/" (m.id) "/status"} {
                                                input type="hidden" name="value" value=(st);
                                                button type="submit" { (label) }
                                            }
                                        }
                                    }
                                    form method="post" action={"/admin/members/" (m.id) "/role"} {
                                        @if m.is_admin() {
                                            input type="hidden" name="value" value="member";
                                            button type="submit" { (t("Make a regular member")) }
                                        } @else {
                                            input type="hidden" name="value" value="admin";
                                            button type="submit" { (t("Make an admin")) }
                                        }
                                    }
                                    details.confirm {
                                        summary { (t("Delete all their posts…")) }
                                        form method="post" action={"/admin/members/" (m.id) "/delete-posts"} {
                                            button.danger type="submit" { (tf("Delete every post by {}", &[&m.display_name])) }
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
    Ok(cx.page(t("Members"), "admin", &flash, body))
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
            .map(|_| t("Status changed.").into()),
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
            .map(|_| t("Role changed.").into()),
    )
}

async fn member_mail(State(app): State<App>, Admin(_me): Admin, Path(id): Path<i64>) -> WebResult {
    let m = members::get(&app, id).await?;
    back_members(
        undeliverable::resume(&app, &m)
            .await
            .map(|_| t("Their emails have started again.").into()),
    )
}

/// Lets the member act as the account the admin is using.
async fn ego_grant(State(app): State<App>, Owner(me): Owner, Path(id): Path<i64>) -> WebResult {
    back_members(
        alter_egos::grant(&app, &me, id)
            .await
            .map(|_| t("Linked. They can switch to this account from their profile.").into()),
    )
}

async fn ego_revoke(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
    Form(f): Form<ValueForm>,
) -> WebResult {
    let ego = f.value.parse().map_err(|_| AppError::NotFound)?;
    // Ending one's own admin mode this way leaves no right to the admin pages.
    let r = alter_egos::revoke(&app, &me, id, ego).await;
    if r.is_ok() && ego == me.id && layout::behind().is_some() {
        return Ok(go("/", Some("The link was ended.")));
    }
    back_members(r.map(|_| t("The link was ended.").into()))
}

async fn member_delete_posts(
    State(app): State<App>,
    Admin(me): Admin,
    Path(id): Path<i64>,
) -> WebResult {
    back_members(
        posts::delete_all_by(&app, &me, id)
            .await
            .map(|n| tf("Deleted {} post(s).", &[&n])),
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
        h1 { (t("Admin")) }
        (tabs("data"))
        h2 { (t("This forum in numbers")) }
        p { (tf("{} threads, {} delivered posts, {} images using {}.", &[&counts.0, &counts.1, &counts.2, &mb(used)])) }
        h2 { (t("Export")) }
        p { (t("Every delivered post as Markdown, one file per thread, with the pictures, the member list and the About text.")) }
        p { a.button href="/admin/export" download { (t("Download the whole forum")) } }
        p.small.muted { (t("Drafts and waiting posts are private to their authors and are not included. For a full backup, use the backups described in the deployment guide.")) }
        h2 { (t("Tidy up images")) }
        p { (t("Images that their post doesn't show are deleted once a day. This does it now. Those added in the last 24 hours are left alone, since someone may still be writing the text around them.")) }
        form method="post" action="/admin/data/prune" { button type="submit" { (t("Delete unused images")) } }
    };
    Ok(cx.page(t("Admin: data"), "admin", &flash, body))
}

async fn data_prune(State(app): State<App>, Admin(_me): Admin) -> WebResult {
    let n = crate::service::uploads::prune(&app).await?;
    let msg = match n {
        0 => t("No unused images.").to_string(),
        1 => t("Deleted 1 unused image.").to_string(),
        n => tf("Deleted {} unused images.", &[&n]),
    };
    Ok(go("/admin/data", Some(&msg)))
}

fn gb(bytes: u64) -> String {
    let gb = bytes as f64 / 1024.0 / 1024.0 / 1024.0;
    if gb < 1.0 {
        mb(bytes as i64)
    } else {
        format!("{gb:.1} GB")
    }
}

/// How the machine is doing: nothing here is about what members do.
async fn health_page(
    State(app): State<App>,
    Admin(me): Admin,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let r = health::report(&app, cx.now).await?;
    let failures = health::mail_failures(&app, 5).await?;
    let when = |at| layout::when(at, cx.now, cx.tz());
    let state = |s: Health| {
        let (class, label) = match s {
            Health::Fine => ("ok", t("Fine")),
            Health::Check => ("bad", t("Check this")),
            Health::Unknown => ("unknown", t("Unknown")),
        };
        html! { span class={"state " (class)} { (label) } }
    };
    let last = |c: &health::Check| {
        html! {
            @match c.at {
                Some(at) => { (tf("Last worked {}.", &[&when(at)])) }
                None => { (t("Hasn't worked yet since the forum started.")) }
            }
            @if let Some(e) = &c.error { br; span.small.muted { (e) } }
        }
    };
    let backup = |c: &health::Check| {
        html! {
            @match (c.at, c.state) {
                (Some(at), Health::Unknown) => { (tf("The newest one seen is from {}, but nobody has checked lately.", &[&when(at)])) }
                (Some(at), _) => { (tf("The newest one is from {}.", &[&when(at)])) }
                (None, _) => { (t("The forum can't see this backup. The deployment guide tells how to show its age here.")) }
            }
        }
    };
    let row = |name: &str, s: Health, detail: Html| {
        html! { tr { th scope="row" { (name) } td { (state(s)) } td { (detail) } } }
    };
    let states = r.states();
    let bad = states.iter().filter(|s| **s == Health::Check).count();
    let body = html! {
        h1 { (t("Admin")) }
        (tabs("health"))
        p {
            @if bad > 0 { b { (t("Something needs a look.")) } }
            @else if states.contains(&Health::Unknown) { (t("Nothing is known to be wrong, but not everything could be checked.")) }
            @else { (t("Everything looks fine.")) }
        }
        table.mod-log.health {
            thead { tr { th { (t("What")) } th { (t("State")) } th { (t("Details")) } } }
            tbody {
                (row(t("Background work"), r.background.state, html! { (last(&r.background)) " " span.small.muted { (t("It delivers posts and sends the emails.")) } }))
                @match &r.mail {
                    Some(c) => {
                        (row(t("Outgoing email"), c.state, html! {
                            @match c.at {
                                Some(at) => { (tf("The newest email went out {}.", &[&when(at)])) }
                                None => { (t("No email has gone out since this page was added.")) }
                            }
                            @if let Some(e) = &c.error { br; span.small.muted { (e) } }
                        }))
                    }
                    None => { (row(t("Outgoing email"), Health::Check, html! { (t("Not set up: emails, sign-in links included, only go to the server's log.")) })) }
                }
                @if let Some(c) = &r.inbox { (row(t("Posts by email"), c.state, last(c))) }
                (row(t("Disk"), r.disk.state, html! {
                    @if r.disk.total > 0 { (tf("{} free of {}.", &[&gb(r.disk.free), &gb(r.disk.total)])) " " }
                    span.small.muted { (tf("The database takes {}.", &[&gb(r.disk.database)])) }
                }))
                (row(t("Database backup"), r.database_backup.state, backup(&r.database_backup)))
                (row(t("Backup of images and settings"), r.files_backup.state, backup(&r.files_backup)))
            }
        }
        @if !failures.is_empty() {
            h2 { (t("Newest emails that failed")) }
            p.small.muted { (t("The mail relay refused these. Emails that come back later are shown under Members.")) }
            ul { @for (at, e) in &failures { li { (when(parse_ts(at))) ": " (e) } } }
        }
        p.small.muted { (tf("Slowpost {}, running since {}.", &[&env!("CARGO_PKG_VERSION"), &when(app.started())])) }
    };
    Ok(cx.page(t("Admin: health"), "admin", &flash, body))
}

#[derive(Deserialize)]
struct LogQuery {
    #[serde(default)]
    page: i64,
}

/// What admins did to others' posts, threads and members, newest first.
async fn reports_page(
    State(app): State<App>,
    Admin(me): Admin,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let open = reports::open(&app, &cx.me).await?;
    let body = html! {
        h1 { (t("Admin")) }
        (tabs("reports"))
        p.small.muted { (t("Posts members have reported, with their reasons. Only admins see this; a post's author isn't told. Mark a report done once it's dealt with, whether or not anything needed doing.")) }
        @if open.is_empty() {
            p { (t("No open reports.")) }
        }
        @for r in &open {
            div.card.report id={"report-" (r.id)} {
                p {
                    b { (r.reporter_name) } " · "
                    (layout::when(parse_ts(&r.created_at), cx.now, cx.tz()))
                }
                p { (tf("About a post by {} in “{}”.", &[&r.author_name, &r.thread_title])) " "
                    @if r.post_status == "deleted" {
                        span.muted { (t("The post has been deleted.")) }
                    } @else {
                        a href={"/t/" (r.thread_id) "#p-" (r.post_id)} { (t("Show the post")) }
                    }
                }
                blockquote.reason { (r.reason) }
                form.inline method="post" action={"/admin/reports/" (r.id) "/done"} {
                    button type="submit" { (t("Done")) }
                }
            }
        }
    };
    Ok(cx.page(t("Reports"), "admin", &flash, body))
}

async fn report_done(State(app): State<App>, Admin(me): Admin, Path(id): Path<i64>) -> WebResult {
    reports::resolve(&app, &me, id, app.now()).await?;
    Ok(go("/admin/reports", Some("Marked done.")))
}

async fn log_page(
    State(app): State<App>,
    Admin(me): Admin,
    Query(q): Query<LogQuery>,
    Query(flash): Query<Flash>,
) -> WebResult {
    use moderation::action as a;
    let cx = Ctx::new(&app, me).await?;
    let page = q.page.max(0);
    let (rows, more) = moderation::entries(&app, &cx.me, page).await?;
    let label = |what: &str| match what {
        a::DELETE_POST => t("Deleted a post"),
        a::DELETE_ALL_POSTS => t("Deleted all posts"),
        a::RENAME => t("Renamed a thread"),
        a::MOVE => t("Moved a thread"),
        a::LOCK => t("Closed a thread"),
        a::UNLOCK => t("Reopened a thread"),
        a::STATUS => t("Changed a member's status"),
        a::ROLE => t("Changed a member's role"),
        a::EGO_GRANT => t("Let a member act as an admin account"),
        a::EGO_REVOKE => t("Ended a member's use of an admin account"),
        a::EGO_USE => t("Admin mode started by"),
        a::INVITE_ADMIN => t("Made an invite for a new admin"),
        _ => t("Other"),
    };
    let detail = |e: &moderation::Entry| -> String {
        match e.action.as_str() {
            a::RENAME => tf("was “{}”", &[&e.detail]),
            a::MOVE => tf("from {}", &[&e.detail]),
            a::STATUS => status_label(&e.detail).to_string(),
            a::ROLE if e.detail == "admin" => t("admin").to_string(),
            a::ROLE => t("member").to_string(),
            a::EGO_GRANT | a::EGO_REVOKE => e.detail.clone(),
            a::DELETE_ALL_POSTS => tf("{} posts", &[&e.detail]),
            _ => String::new(),
        }
    };
    let body = html! {
        h1 { (t("Admin")) }
        (tabs("log"))
        p.small.muted { (t("What admins have done to others' posts, threads and members. Only admins see this. The text of deleted posts isn't kept.")) }
        @if rows.is_empty() { p.muted { (t("Nothing yet.")) } }
        @else {
            table.mod-log {
                thead { tr { th { (t("When")) } th { (t("Admin")) } th { (t("Action")) } th { (t("About")) } } }
                tbody {
                    @for e in &rows {
                        tr {
                            td.small { (layout::when(parse_ts(&e.at), cx.now, cx.tz())) }
                            td { (e.admin_name.as_deref().unwrap_or("?")) }
                            td { (label(&e.action)) }
                            td {
                                @if let Some(n) = &e.member_name { (n) }
                                @if let (Some(id), Some(title)) = (e.thread_id, &e.thread_title) {
                                    @if e.member_name.is_some() { " · " }
                                    @match e.post_id {
                                        Some(p) => { a href={"/t/" (id) "#p-" (p)} { (title) } }
                                        None => { a href={"/t/" (id)} { (title) } }
                                    }
                                }
                                @let d = detail(e);
                                @if !d.is_empty() { " " span.small.muted { "(" (d) ")" } }
                            }
                        }
                    }
                }
            }
        }
        nav.pager {
            @if page > 0 { a href={"/admin/log?page=" (page - 1)} { (t("← Newer")) } }
            @if more { a href={"/admin/log?page=" (page + 1)} { (t("Older →")) } }
        }
    };
    Ok(cx.page(t("Admin: log"), "admin", &flash, body))
}
