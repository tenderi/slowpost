//! Members, your profile, invites and the About page.

use super::layout;
use super::{Ctx, Flash, MultiForm, Viewer, WebResult, go, go_error};
use crate::db::parse_ts;
use crate::service::uploads::{self, Kind};
use crate::service::{App, AppError, auth, members};
use axum::Router;
use axum::extract::{Form, Multipart, Path, Query, State};
use axum::routing::{get, post};
use maud::html;
use serde::Deserialize;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/members", get(members_page))
        .route("/profile", get(profile_page).post(profile_save))
        .route("/profile/avatar", post(avatar_upload))
        .route("/profile/avatar/remove", post(avatar_remove))
        .route("/invites", get(invites_page).post(invite_create))
        .route("/invites/{id}/revoke", post(invite_revoke))
        .route("/about", get(about))
}

async fn members_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let all = members::list(&app).await?;
    let name_of = |id: Option<i64>| {
        id.and_then(|i| all.iter().find(|m| m.id == i))
            .map(|m| m.display_name.clone())
    };
    let body = html! {
        h1 { "Members" }
        ul.members {
            @for m in all.iter().filter(|m| m.status != "removed") {
                li {
                    (layout::avatar(&m.display_name, m.avatar_upload_id, "big"))
                    div {
                        b { (m.display_name) }
                        @if m.is_admin() { " " span.badge { "admin" } }
                        @if m.status == "suspended" { " " span.badge { "suspended" } }
                        br;
                        span.small.muted {
                            "Joined " (parse_ts(&m.created_at).with_timezone(&cx.tz()).format("%B %Y"))
                            @if let Some(n) = name_of(m.invited_by) { ", invited by " (n) }
                        }
                        @if !m.bio.is_empty() { p.bio { (m.bio) } }
                    }
                }
            }
        }
    };
    Ok(cx.page("Members", "members", &flash, body))
}

async fn profile_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let m = &cx.me;
    let digest_opt = |v: &str, label: &str| {
        html! {
            label.check { input type="radio" name="digest" value=(v) checked[m.digest == v]; " " (label) }
        }
    };
    let body = html! {
        h1 { "Your profile" }
        form.stack method="post" action="/profile" {
            label { "Display name" input type="text" name="display_name" value=(m.display_name) maxlength="40" required; }
            label { "A few words about you " span.hint { "optional, shown on the members page" }
                textarea name="bio" rows="3" maxlength="500" { (m.bio) } }
            fieldset {
                legend { "Digest email" }
                p.small.muted { "The digest is this forum's only notification: the posts you haven't read yet, in full, sent at "
                    (cx.settings.digest_time.format("%H:%M")) "." }
                (digest_opt("daily", "Daily"))
                (digest_opt("weekly", "Weekly, on Mondays"))
                (digest_opt("off", "No email"))
            }
            p.small.muted { "Email: " (m.email) " (only admins see it)" }
            div { button.primary type="submit" { "Save" } }
        }
        h2 { "Picture" }
        div.row {
            (layout::avatar(&m.display_name, m.avatar_upload_id, "big"))
            form.inline method="post" action="/profile/avatar" enctype="multipart/form-data" {
                input type="file" name="image" accept="image/jpeg,image/png,image/webp" required;
                " " button type="submit" { "Upload" }
            }
            @if m.avatar_upload_id.is_some() {
                form.inline method="post" action="/profile/avatar/remove" { button.link type="submit" { "Remove" } }
            }
        }
    };
    Ok(cx.page("Profile", "profile", &flash, body))
}

#[derive(Deserialize)]
struct ProfileForm {
    display_name: String,
    #[serde(default)]
    bio: String,
    digest: String,
}

async fn profile_save(
    State(app): State<App>,
    Viewer(me): Viewer,
    Form(f): Form<ProfileForm>,
) -> WebResult {
    match members::update_profile(&app, &me, &f.display_name, &f.bio, &f.digest).await {
        Ok(_) => Ok(go("/profile", Some("Saved."))),
        Err(AppError::Invalid(m)) => Ok(go_error("/profile", &m)),
        Err(e) => Err(e.into()),
    }
}

async fn avatar_upload(State(app): State<App>, Viewer(me): Viewer, mp: Multipart) -> WebResult {
    let f = MultiForm::read(mp).await?;
    let Some(bytes) = f.file else {
        return Ok(go_error("/profile", "Choose a picture first."));
    };
    match uploads::store(&app, &me, None, bytes, Kind::Avatar, app.now()).await {
        Ok(u) => {
            members::set_avatar(&app, &me, Some(u.id)).await?;
            Ok(go("/profile", Some("Picture updated.")))
        }
        Err(AppError::Invalid(m)) => Ok(go_error("/profile", &m)),
        Err(e) => Err(e.into()),
    }
}

async fn avatar_remove(State(app): State<App>, Viewer(me): Viewer) -> WebResult {
    members::set_avatar(&app, &me, None).await?;
    Ok(go("/profile", Some("Picture removed.")))
}

async fn invites_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(flash): Query<Flash>,
) -> WebResult {
    render_invites(&app, me, None, flash).await
}

/// The invites page; `new` is a just-created raw token, shown this once and
/// never put in a URL.
async fn render_invites(
    app: &App,
    me: members::Member,
    new: Option<String>,
    flash: Flash,
) -> WebResult {
    let cx = Ctx::new(app, me).await?;
    let open = auth::open_invites(app, &cx.me, cx.now).await?;
    let quota = cx.settings.invite_quota;
    let body = html! {
        h1 { "Invite someone" }
        p { "Everyone here was invited by someone who knows them, and the forum remembers who invited whom. Invite people you know." }
        p.muted.small { "An invite link works once and expires after 7 days. Send it to the person yourself, by any channel you like."
            @if quota > 0 && !cx.me.is_admin() { " You can have " (quota) " open invite" @if quota != 1 { "s" } " at a time." } }
        @if let Some(raw) = &new {
            div.card.highlight {
                p { b { "Your new invite link" } " (shown only now; copy it before leaving this page):" }
                input.copy type="text" readonly value=(auth::invite_url(app, raw)) data-select-on-focus="";
            }
        }
        form method="post" action="/invites" {
            @if cx.me.is_admin() {
                label.check { input type="checkbox" name="admin"; " Make the new member an admin" }
            }
            button.primary type="submit" { "Create an invite link" }
        }
        h2 { "Your open invites" }
        @if open.is_empty() { p.muted { "None." } }
        ul {
            @for i in &open {
                li {
                    "Created " (layout::when(parse_ts(&i.created_at), cx.now, cx.tz()))
                    ", expires " (layout::when(parse_ts(&i.expires_at), cx.now, cx.tz()))
                    @if i.role == "admin" { " " span.badge { "admin" } }
                    " "
                    form.inline method="post" action={"/invites/" (i.id) "/revoke"} { button.link type="submit" { "Revoke" } }
                }
            }
        }
    };
    Ok(cx.page("Invite", "invites", &flash, body))
}

#[derive(Deserialize)]
struct InviteForm {
    admin: Option<String>,
}

async fn invite_create(
    State(app): State<App>,
    Viewer(me): Viewer,
    Form(f): Form<InviteForm>,
) -> WebResult {
    let role = if f.admin.is_some() { "admin" } else { "member" };
    match auth::create_invite(&app, Some(&me), role, app.now()).await {
        Ok((_, raw)) => render_invites(&app, me, Some(raw), Flash::default()).await,
        Err(AppError::Invalid(m)) => Ok(go_error("/invites", &m)),
        Err(e) => Err(e.into()),
    }
}

async fn invite_revoke(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
) -> WebResult {
    auth::revoke_invite(&app, &me, id, app.now()).await?;
    Ok(go(
        "/invites",
        Some("Invite revoked; the link no longer works."),
    ))
}

async fn about(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let slots = crate::domain::schedule::format_slots(&cx.settings.slots);
    let body = html! {
        h1 { "About " (cx.settings.instance_name) }
        div.body.about { (layout::render_body(&cx.settings.about_md)) }
        h2 { "How this forum works" }
        ul {
            li { "Posts are delivered at " b { (slots) } " (" (cx.tz().name()) "). A post sent less than "
                (cx.settings.hold_minutes) " minutes before a delivery time waits for the next one." }
            li { "Until it's delivered, you can edit or withdraw what you sent." }
            li { "The digest email goes out at " (cx.settings.digest_time.format("%H:%M")) "; choose daily, weekly or none on your profile." }
            li { "Location data is removed from every photo you upload." }
            li { "Nothing here is visible without signing in, and search engines are asked to stay out." }
        }
        p.muted.small { "Runs on Slowpost, free software under the AGPL-3.0." }
    };
    Ok(cx.page("About", "about", &flash, body))
}
