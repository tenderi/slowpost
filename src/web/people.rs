//! Members, your profile, invites and the About page.

use super::layout;
use super::{Ctx, Flash, MultiForm, Viewer, WebResult, go, go_error};
use crate::db::parse_ts;
use crate::service::uploads::{self, Kind};
use crate::service::{App, AppError, auth, digest, export, members};
use axum::Router;
use axum::extract::{Form, Multipart, Path, Query, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use maud::html;
use serde::Deserialize;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/members", get(members_page))
        .route("/profile", get(profile_page).post(profile_save))
        .route("/profile/avatar", post(avatar_upload))
        .route("/profile/avatar/remove", post(avatar_remove))
        .route("/profile/email", post(email_change))
        .route("/profile/sessions", post(sign_out_everywhere))
        .route("/profile/export", get(export_mine))
        .route("/profile/leave", post(leave))
        .route(
            "/email/{token}",
            get(email_confirm_page).post(email_confirm),
        )
        .route(
            "/unsubscribe/{token}",
            get(unsubscribe_page).post(unsubscribe),
        )
        .route("/admin/export", get(export_all))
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
    let sessions = auth::session_count(&app, &cx.me, cx.now).await?;
    let keys = crate::service::passkeys::list(&app, &cx.me).await?;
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
                p.small.muted { "The digest brings the posts you haven't read yet, in full, at "
                    (cx.settings.digest_time.format("%H:%M")) ". Threads you follow are emailed after each delivery instead; muted threads are left out." }
                (digest_opt("daily", "Daily"))
                (digest_opt("weekly", "Weekly, on Mondays"))
                (digest_opt("off", "No email"))
            }
            div { button.primary type="submit" { "Save" } }
        }
        h2 { "Email address" }
        p { (m.email) span.small.muted { " · only admins see it" } }
        form.row method="post" action="/profile/email" {
            input.grow type="email" name="email" placeholder="new@example.org" required aria-label="New address";
            button type="submit" { "Change address" }
        }
        p.small.muted { "We send a link to the new address; it takes over once you open it." }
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
        @if app.cfg.passkeys_possible() || !keys.is_empty() {
        h2 { "Passkeys" }
        p.small.muted { "Sign in with your device's fingerprint, face or PIN instead of waiting for an email. Email links keep working too." }
        @if !keys.is_empty() {
            ul.passkeys {
                @for k in &keys {
                    li.row {
                        form.row.grow method="post" action={"/passkeys/" (k.id) "/rename"} {
                            input type="text" name="name" value=(k.name) maxlength="60" aria-label="Passkey name";
                            button.link type="submit" { "Rename" }
                        }
                        span.small.muted {
                            "added " (layout::when(parse_ts(&k.created_at), cx.now, cx.tz()))
                            @if let Some(u) = &k.last_used_at { " · last used " (layout::when(parse_ts(u), cx.now, cx.tz())) }
                        }
                        form.inline method="post" action={"/passkeys/" (k.id) "/remove"} { button.link type="submit" { "Remove" } }
                    }
                }
            }
        }
        @if app.cfg.passkeys_possible() { div.passkey-add hidden data-passkey-register="" {
            div.row {
                input type="text" name="passkey_name" placeholder="Name it, e.g. “Laptop”" maxlength="60" aria-label="Name for the new passkey";
                button type="button" { "Add a passkey" }
            }
            p.errors.passkey-error hidden role="alert" {}
        } }
        noscript { p.small.muted { "Adding a passkey needs JavaScript." } }
        }
        h2 { "Sign-ins" }
        p { "You're signed in on " (sessions) " device" @if sessions != 1 { "s" } "." }
        form method="post" action="/profile/sessions" {
            button type="submit" { "Sign out everywhere" }
            " " span.small.muted { "including here" }
        }
        h2 { "Your data" }
        p { a.button href="/profile/export" download { "Download everything you wrote" } }
        p.small.muted { "A zip of Markdown files, one per thread you posted in, with your pictures and profile." }
        h2 { "Leave the forum" }
        details.confirm {
            summary { "Leave " (cx.settings.instance_name) "…" }
            form.stack method="post" action="/profile/leave" {
                p { "You'll be signed out and won't be able to sign in again. To come back you'd need a new invite." }
                label.check { input type="checkbox" name="erase"; " Also delete all my posts, my picture and my bio" }
                label.check { input type="checkbox" name="sure" required; " Yes, I want to leave" }
                div { button.danger type="submit" { "Leave the forum" } }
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

// ---------------------------------------------------------------- account

#[derive(Deserialize)]
struct EmailForm {
    email: String,
}

async fn email_change(
    State(app): State<App>,
    Viewer(me): Viewer,
    Form(f): Form<EmailForm>,
) -> WebResult {
    match auth::request_email_change(&app, &me, &f.email, app.now()).await {
        Ok(()) => Ok(go(
            "/profile",
            Some(
                "Check the new address: we sent it a link. Your address changes when you open it.",
            ),
        )),
        Err(AppError::Invalid(m)) => Ok(go_error("/profile", &m)),
        Err(e) => Err(e.into()),
    }
}

async fn email_confirm_page(State(app): State<App>, Path(token): Path<String>) -> WebResult {
    let s = crate::service::settings::load(&app).await?;
    let body = match auth::check_email_change(&app, &token, app.now()).await {
        Ok((_, email)) => html! {
            main.narrow {
                h1 { "Use this address?" }
                p { "Your address on " (s.instance_name) " will become " b { (email) } "." }
                form method="post" { button.primary.big type="submit" { "Use this address" } }
            }
        },
        Err(AppError::Forbidden(m)) => {
            html! { main.narrow { h1 { "Link not valid" } p { (m) } p { a href="/" { "Go to the forum" } } } }
        }
        Err(e) => return Err(e.into()),
    };
    Ok(layout::bare_site("Confirm address", &s.instance_name, body).into_response())
}

async fn email_confirm(State(app): State<App>, Path(token): Path<String>) -> WebResult {
    match auth::confirm_email_change(&app, &token, app.now()).await {
        Ok(m) => Ok(go(
            "/profile",
            Some(&format!("Your address is now {}.", m.email)),
        )),
        Err(AppError::Forbidden(m)) | Err(AppError::Invalid(m)) => {
            let s = crate::service::settings::load(&app).await?;
            Ok(layout::bare_site(
                "Link not valid",
                &s.instance_name,
                html! { main.narrow { h1 { "Link not valid" } p { (m) } p { a href="/" { "Go to the forum" } } } },
            )
            .into_response())
        }
        Err(e) => Err(e.into()),
    }
}

async fn sign_out_everywhere(State(app): State<App>, Viewer(me): Viewer) -> WebResult {
    auth::logout_everywhere(&app, &me).await?;
    let cookie = format!(
        "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
        super::COOKIE
    );
    Ok((
        [(header::SET_COOKIE, cookie)],
        axum::response::Redirect::to("/login"),
    )
        .into_response())
}

#[derive(Deserialize)]
struct LeaveForm {
    erase: Option<String>,
    sure: Option<String>,
}

async fn leave(State(app): State<App>, Viewer(me): Viewer, Form(f): Form<LeaveForm>) -> WebResult {
    if f.sure.is_none() {
        return Ok(go_error(
            "/profile",
            "Tick the box to confirm you want to leave.",
        ));
    }
    match members::leave(&app, &me, f.erase.is_some()).await {
        Ok(()) => {
            let s = crate::service::settings::load(&app).await?;
            let cookie = format!(
                "{}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
                super::COOKIE
            );
            let page = layout::bare_site(
                "Goodbye",
                &s.instance_name,
                html! { main.narrow { h1 { "Goodbye" } p { "You've left " (s.instance_name) ". Thank you for the conversations." } } },
            );
            Ok(([(header::SET_COOKIE, cookie)], page).into_response())
        }
        Err(AppError::Invalid(m)) => Ok(go_error("/profile", &m)),
        Err(e) => Err(e.into()),
    }
}

async fn send_zip(path: std::path::PathBuf, name: String) -> WebResult {
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|e| AppError::Other(e.into()))?;
    let len = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    // Unlinked now; the open handle keeps the bytes until the download ends.
    let _ = tokio::fs::remove_file(&path).await;
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(file));
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response())
}

fn zip_name(site: &str, what: &str, app: &App) -> String {
    let slug = crate::domain::text::slugify(site);
    let date = app.now().with_timezone(&app.cfg.tz).format("%Y-%m-%d");
    format!(
        "{}-{what}-{date}.zip",
        if slug.is_empty() {
            "forum".into()
        } else {
            slug
        }
    )
}

async fn export_mine(State(app): State<App>, Viewer(me): Viewer) -> WebResult {
    let path = export::build(&app, &me, export::Scope::Member(&me)).await?;
    let s = crate::service::settings::load(&app).await?;
    send_zip(path, zip_name(&s.instance_name, "my-posts", &app)).await
}

async fn export_all(State(app): State<App>, super::Admin(me): super::Admin) -> WebResult {
    let path = export::build(&app, &me, export::Scope::Everything).await?;
    let s = crate::service::settings::load(&app).await?;
    send_zip(path, zip_name(&s.instance_name, "export", &app)).await
}

// ---------------------------------------------------------------- unsubscribe

async fn unsubscribe_page(State(app): State<App>, Path(token): Path<String>) -> WebResult {
    let s = crate::service::settings::load(&app).await?;
    let valid = crate::service::email_tokens::find(&app, &token)
        .await?
        .is_some_and(|t| t.kind == "unsub");
    let body = if valid {
        html! {
            main.narrow {
                h1 { "Stop emails?" }
                p { "This turns off your digest and stops emails from threads you follow on " (s.instance_name) ". You can turn them back on in your profile." }
                form method="post" { button.primary.big type="submit" { "Stop emails" } }
            }
        }
    } else {
        html! { main.narrow { h1 { "Link not valid" } p { "Change your email settings in your profile instead." } } }
    };
    Ok(layout::bare_site("Unsubscribe", &s.instance_name, body).into_response())
}

async fn unsubscribe(State(app): State<App>, Path(token): Path<String>) -> WebResult {
    let s = crate::service::settings::load(&app).await?;
    let body = match digest::unsubscribe(&app, &token).await? {
        Some(_) => html! {
            main.narrow {
                h1 { "Done" }
                p { "No more emails from " (s.instance_name) ". Change your mind any time in " a href="/profile" { "your profile" } "." }
            }
        },
        None => {
            html! { main.narrow { h1 { "Link not valid" } p { "Change your email settings in your profile instead." } } }
        }
    };
    Ok(layout::bare_site("Unsubscribe", &s.instance_name, body).into_response())
}
