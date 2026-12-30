//! Members, your profile, invites and the About page.

use super::layout;
use super::{
    Ctx, Flash, MultiForm, Owner, Path, Query, UPLOAD_LIMIT, Viewer, WebResult, allow_body, go,
    go_error,
};
use crate::db::parse_ts;
use crate::i18n::{self, Lang, t, tf};
use crate::service::uploads::{self, Kind};
use crate::service::{
    App, AppError, alter_egos, auth, away, digest, export, members, settings, undeliverable,
};
use axum::Router;
use axum::extract::{Form, Multipart, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use maud::html;
use serde::Deserialize;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/members", get(members_page))
        .route("/profile", get(profile_page).post(profile_save))
        .route("/away", post(away_set))
        .route("/away/back", post(away_back))
        .route("/away/dismiss", post(away_dismiss))
        .route(
            "/profile/avatar",
            post(avatar_upload).layer(allow_body(UPLOAD_LIMIT)),
        )
        .route("/profile/avatar/remove", post(avatar_remove))
        .route("/profile/email", post(email_change))
        .route("/profile/email/resume", post(email_resume))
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

async fn email_resume(State(app): State<App>, Viewer(me): Viewer) -> WebResult {
    undeliverable::resume(&app, &me).await?;
    Ok(go(
        "/profile#email",
        Some("Emails to you have started again. If they don't arrive, change your address here."),
    ))
}

async fn members_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let all = members::list(&app).await?;
    // Who invited whom would give an alter ego away. Leaving it out only
    // between linked accounts would single them out, so once there is a link
    // nobody has it. Admins have the invite tree.
    let shown = alter_egos::secret_pairs(&app).await?.is_empty();
    let inviter = |m: &members::Member| {
        let by = m.invited_by.filter(|_| shown)?;
        all.iter()
            .find(|x| x.id == by)
            .map(|x| x.display_name.clone())
    };
    let body = html! {
        h1 { (t("Members")) }
        ul.members {
            @for m in all.iter().filter(|m| m.status != "removed") {
                li id={"member-" (m.id)} {
                    (layout::avatar(&m.display_name, m.avatar_upload_id, "big"))
                    div {
                        b { (m.display_name) }
                        @if m.is_admin() { " " span.badge { (t("admin")) } }
                        @if m.status == "suspended" { " " span.badge { (t("suspended")) } }
                        br;
                        span.small.muted {
                            (tf("Joined {}", &[&i18n::month_year(i18n::current(), parse_ts(&m.created_at), cx.tz())]))
                            @if let Some(n) = inviter(m) { (tf(", invited by {}", &[&n])) }
                        }
                        @if !m.bio.is_empty() { p.bio { (m.bio) } }
                    }
                }
            }
        }
    };
    Ok(cx.page(t("Members"), "members", &flash, body))
}

#[derive(Deserialize, Default)]
struct Welcome {
    #[serde(default)]
    welcome: Option<String>,
}

async fn profile_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(flash): Query<Flash>,
    Query(welcome): Query<Welcome>,
) -> WebResult {
    render_profile(&app, me, flash, welcome.welcome.is_some(), None).await
}

/// The profile page. `sent` is a refused form, given back as it was sent.
async fn render_profile(
    app: &App,
    me: members::Member,
    flash: Flash,
    welcome: bool,
    sent: Option<ProfileForm>,
) -> WebResult {
    let cx = Ctx::new(app, me).await?;
    // Only the page a new member lands on after joining says hello.
    let intro = if welcome {
        Some(settings::intro_board(app, &cx.settings).await?)
    } else {
        None
    };
    let sessions = auth::session_count(app, &cx.me, cx.now).await?;
    let keys = crate::service::passkeys::list(app, &cx.me).await?;
    let egos = alter_egos::available(app, &cx.me).await?;
    let m = &cx.me;
    let unsaved = sent.is_some();
    // What the form shows.
    let mut shown = cx.me.clone();
    if let Some(f) = sent {
        shown.display_name = f.display_name;
        shown.bio = f.bio;
        shown.signature = f.signature;
        shown.digest = f.digest;
        shown.language = f.language;
        shown.hold_minutes = f.hold_minutes;
        shown.auto_follow = f.auto_follow;
        shown.layout = f.layout;
        shown.text_size = f.text_size;
    }
    let owner = layout::behind().is_none();
    let today = cx.now.with_timezone(&cx.tz()).date_naive();
    let digest_opt = |v: &str, label: &str| {
        html! {
            label.check { input type="radio" name="digest" value=(v) checked[shown.digest == v]; " " (label) }
        }
    };
    let body = html! {
        h1 { (t("Your profile")) }
        @if let Some(board) = &intro {
            section.card #welcome {
                h2 { (t("Welcome!")) }
                p { (t("Add a few words about yourself below, if you like.")) }
                @if let Some(b) = board {
                    p {
                        (tf("When you're ready, you could say hello to the others in {}.", &[&b.name])) " "
                        a href={"/b/" (b.slug) "/new"} { (t("Write an introduction")) }
                    }
                }
            }
        }
        @if !egos.is_empty() && layout::behind().is_none() {
            section.card #admin-mode {
                h2 { (t("Admin mode")) }
                p { (t("Use an admin account only while you need it. What you write then is posted under its name. Admin mode ends when you leave it, or after an hour without use.")) }
                p.small.muted { (t("Other members can't see that the accounts are linked. Admins can, and each switch is written to the admin log.")) }
                div.row {
                    @for e in &egos {
                        form.inline method="post" action={"/admin-mode/" (e.id)} {
                            button type="submit" { (layout::avatar(&e.display_name, e.avatar_upload_id, "tiny")) " " (tf("Act as {}", &[&e.display_name])) }
                        }
                    }
                }
            }
        }
        form.stack data-guard data-unsaved[unsaved] method="post" action=(layout::as_me("/profile", m)) {
            label { (t("Display name")) input type="text" name="display_name" value=(shown.display_name) maxlength="40" required; }
            label { (t("A few words about you")) " " span.hint { (t("optional, shown on the members page")) }
                textarea name="bio" rows="3" maxlength="500" { (shown.bio) } }
            label { (t("Signature")) " " span.hint { (t("Optional plain text below all your posts, including earlier ones. Up to 200 characters on 3 lines.")) }
                textarea name="signature" lang=(i18n::content().code()) rows="3" maxlength=(crate::domain::text::MAX_SIGNATURE) { (shown.signature) } }
            fieldset {
                legend { (t("Digest email")) }
                p.small.muted { (tf("The digest brings the posts you haven't read yet, in full, at {}. Threads you follow are emailed after each delivery instead; muted threads are left out.", &[&i18n::clock(i18n::current(), cx.settings.digest_time)])) }
                (digest_opt("daily", t("Daily")))
                (digest_opt("weekly", t("Weekly, on Mondays")))
                (digest_opt("off", t("No email")))
            }
            fieldset {
                legend { (t("Follow automatically")) }
                p.small.muted { (t("Followed threads are emailed to you after each delivery. You can stop following any thread from its page, and it stays that way.")) }
                @for (v, label) in [("off", t("Only the threads I choose")), ("started", t("Threads I start")), ("joined", t("Threads I start or reply in"))] {
                    label.check { input type="radio" name="auto_follow" value=(v) checked[shown.auto_follow == v]; " " (label) }
                }
            }
            fieldset {
                legend { (t("Hold my posts")) }
                p.small.muted {
                    (t("Your posts wait this long before others see them, so you can still fix or withdraw them."))
                    @if cx.settings.batched { " " (t("This forum delivers in batches, which already gives you that time, so this applies only if it switches to instant delivery.")) }
                }
                select name="hold_minutes" aria-label=(t("Hold my posts")) {
                    @for h in members::HOLDS {
                        option value=(h) selected[shown.hold_minutes == h] {
                            @if h == 0 { (t("No, post at once")) } @else { (tf("{} minutes", &[&h])) }
                        }
                    }
                }
            }
            fieldset {
                legend { (t("Layout")) }
                label.check { input type="radio" name="layout" value="cards" checked[!shown.classic()]; " " (t("Cards, with the boards in a sidebar")) }
                label.check { input type="radio" name="layout" value="classic" checked[shown.classic()]; " " (t("Classic: rows and tables, the boards on the front page")) }
            }
            fieldset {
                legend { (t("Text size")) }
                p.small.muted { (t("For posts and the writing box. The columns keep their width, unlike the browser's zoom.")) }
                @for (value, label) in [("normal", t("Normal")), ("large", t("Large")), ("larger", t("Larger"))] {
                    label.check { input type="radio" name="text_size" value=(value) checked[shown.text_size == value]; " " (label) }
                }
            }
            label { (t("Language"))
                select name="language" {
                    option value="" selected[shown.language.is_empty()] { (tf("The forum's ({})", &[&cx.settings.language.name()])) }
                    @for l in Lang::ALL {
                        option value=(l.code()) selected[shown.language == l.code()] { (l.name()) }
                    }
                }
            }
            div { button.primary type="submit" { (t("Save")) } }
        }
        h2 #email { (t("Email address")) }
        p { (m.email) span.small.muted { " · " (t("only admins see it")) } }
        @if owner {
            form.row method="post" action=(layout::as_me("/profile/email", m)) {
                input.grow type="email" name="email" placeholder="new@example.org" required aria-label=(t("New address"));
                button type="submit" { (t("Change address")) }
            }
            p.small.muted { (t("We send a link to the new address; it takes over once you open it.")) }
        } @else {
            p.small.muted { (t("To change this account's address, add a passkey to it or leave the forum with it, sign in to the account itself. Admin mode can't do that.")) }
        }
        h2 { (t("Picture")) }
        div.row {
            (layout::avatar(&m.display_name, m.avatar_upload_id, "big"))
            form.inline method="post" action=(layout::as_me("/profile/avatar", m)) enctype="multipart/form-data" {
                input type="file" name="image" accept="image/jpeg,image/png,image/webp" required;
                " " button type="submit" { (t("Upload")) }
            }
            @if m.avatar_upload_id.is_some() {
                form.inline method="post" action=(layout::as_me("/profile/avatar/remove", m)) { button.link type="submit" { (t("Remove")) } }
            }
        }
        @if (owner && app.cfg.passkeys_possible()) || !keys.is_empty() {
        h2 { (t("Passkeys")) }
        p.small.muted { (t("Sign in with your device's fingerprint, face or PIN instead of waiting for an email. Email links keep working too.")) }
        @if !keys.is_empty() {
            ul.passkeys {
                @for k in &keys {
                    li.row {
                        form.row.grow method="post" action={"/passkeys/" (k.id) "/rename"} {
                            input type="text" name="name" value=(k.name) maxlength="60" aria-label=(t("Passkey name"));
                            button.link type="submit" { (t("Rename")) }
                        }
                        span.small.muted {
                            (tf("added {}", &[&layout::when(parse_ts(&k.created_at), cx.now, cx.tz())]))
                            @if let Some(u) = &k.last_used_at { " · " (tf("last used {}", &[&layout::when(parse_ts(u), cx.now, cx.tz())])) }
                        }
                        form.inline method="post" action={"/passkeys/" (k.id) "/remove"} { button.link type="submit" { (t("Remove")) } }
                    }
                }
            }
        }
        @if owner && app.cfg.passkeys_possible() { div.passkey-add hidden data-passkey-register="" data-exists-text=(t("This device already has a passkey for this forum.")) {
            div.row {
                input type="text" name="passkey_name" placeholder=(t("Name it, e.g. “Laptop”")) maxlength="60" aria-label=(t("Name for the new passkey"));
                button type="button" { (t("Add a passkey")) }
            }
            p.errors.passkey-error hidden role="alert" {}
        } }
        @if owner { noscript { p.small.muted { (t("Adding a passkey needs JavaScript.")) } } }
        }
        h2 { (t("Theme")) }
        p { (t("Choose how the forum looks to you, or write a theme of your own.")) " " a href="/themes" { (t("Themes")) } }
        h2 #away { (t("Away")) }
        @if m.is_away(cx.now) {
            @let until = m.away_until.as_deref().map(|u| crate::db::parse_ts(u).with_timezone(&cx.tz()).date_naive());
            div.row {
                span { (tf("You're away until {}. No digests or follow emails are sent to you meanwhile.", &[&until.map(|d| i18n::day(i18n::current(), d, today)).unwrap_or_default()])) }
                form.inline method="post" action="/away/back" {
                    input type="hidden" name="since" value=(m.away_since.as_deref().unwrap_or_default());
                    button type="submit" { (t("I'm back")) }
                }
            }
        } @else {
            p.small.muted { (t("Going away for a while? Pause your digest and follow emails. When you're back, the front page sums up what happened instead of an email backlog.")) }
        }
        form.row method="post" action="/away" {
            // Which time away the date belongs to; empty starts a new one.
            input type="hidden" name="since" value=(if m.is_away(cx.now) { m.away_since.as_deref().unwrap_or_default() } else { "" });
            label { (t("Back on")) " " input type="date" name="back_on" required min=(today.succ_opt().unwrap_or(today)) value=[m.is_away(cx.now).then(|| m.away_until.as_deref().map(|u| crate::db::parse_ts(u).with_timezone(&cx.tz()).date_naive().to_string())).flatten()]; }
            button type="submit" { @if m.is_away(cx.now) { (t("Change the date")) } @else { (t("Go away")) } }
        }
        h2 { (t("Sign-ins")) }
        p { @if sessions == 1 { (t("You're signed in on 1 device.")) } @else { (tf("You're signed in on {} devices.", &[&sessions])) } }
        form method="post" action="/profile/sessions" {
            button type="submit" { (t("Sign out everywhere")) }
            " " span.small.muted { (t("including here")) }
        }
        h2 { (t("Your data")) }
        p { a.button href="/profile/export" download { (t("Download everything you wrote")) } }
        p.small.muted { (t("A zip of Markdown files, one per thread you posted in, with your pictures and profile.")) }
        @if owner {
            h2 { (t("Leave the forum")) }
            details.confirm {
                summary { (tf("Leave {}…", &[&cx.settings.instance_name])) }
                form.stack method="post" action=(layout::as_me("/profile/leave", m)) {
                    p { (t("You'll be signed out and won't be able to sign in again. To come back, ask a member for an invite and use it with this same address.")) }
                    label.check { input type="checkbox" name="erase"; " " (t("Also delete all my posts, my picture, my bio and my signature")) }
                    label.check { input type="checkbox" name="sure" required; " " (t("Yes, I want to leave")) }
                    div { button.danger type="submit" { (t("Leave the forum")) } }
                }
            }
        }
    };
    Ok(cx.page(t("Profile"), "profile", &flash, body))
}

#[derive(Deserialize)]
struct ProfileForm {
    display_name: String,
    #[serde(default)]
    bio: String,
    #[serde(default)]
    signature: String,
    digest: String,
    #[serde(default)]
    language: String,
    #[serde(default)]
    hold_minutes: i64,
    #[serde(default)]
    auto_follow: String,
    #[serde(default)]
    layout: String,
    #[serde(default)]
    text_size: String,
}

#[derive(Deserialize)]
struct AwayForm {
    #[serde(default)]
    back_on: String,
    #[serde(default)]
    since: String,
}

async fn away_set(
    State(app): State<App>,
    Viewer(me): Viewer,
    Form(f): Form<AwayForm>,
) -> WebResult {
    let Ok(day) = chrono::NaiveDate::parse_from_str(&f.back_on, "%Y-%m-%d") else {
        return Ok(go_error("/profile#away", "Choose a day after today."));
    };
    let editing = Some(f.since.as_str()).filter(|s| !s.is_empty());
    match away::set(&app, &me, editing, day, app.now()).await {
        Ok(()) => Ok(go("/profile#away", Some("You're away. Enjoy!"))),
        Err(AppError::Invalid(m)) => Ok(go_error("/profile#away", &m)),
        Err(e) => Err(e.into()),
    }
}

/// Which time away a return or dismiss form was shown for.
#[derive(Deserialize)]
struct AwaySince {
    #[serde(default)]
    since: String,
}

async fn away_back(
    State(app): State<App>,
    Viewer(me): Viewer,
    Form(f): Form<AwaySince>,
) -> WebResult {
    Ok(if away::back(&app, &me, &f.since, app.now()).await? {
        go("/", Some("Welcome back."))
    } else {
        go("/", Some("That time away had already ended."))
    })
}

async fn away_dismiss(
    State(app): State<App>,
    Viewer(me): Viewer,
    Form(f): Form<AwaySince>,
) -> WebResult {
    away::dismiss(&app, &me, &f.since).await?;
    Ok(go("/", None))
}

async fn profile_save(
    State(app): State<App>,
    Viewer(me): Viewer,
    Form(f): Form<ProfileForm>,
) -> WebResult {
    let form = members::ProfileForm {
        display_name: &f.display_name,
        bio: &f.bio,
        signature: &f.signature,
        digest: &f.digest,
        language: &f.language,
        hold_minutes: f.hold_minutes,
        auto_follow: &f.auto_follow,
        layout: &f.layout,
        text_size: &f.text_size,
    };
    match members::save_profile(&app, &me, &form).await {
        Ok(_) => Ok(go("/profile", Some("Saved."))),
        Err(AppError::Invalid(m)) => {
            let flash = Flash {
                notice: None,
                error: Some(m),
            };
            let mut r = render_profile(&app, me, flash, false, Some(f)).await?;
            *r.status_mut() = StatusCode::BAD_REQUEST;
            Ok(r)
        }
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
    let others = if cx.me.is_admin() {
        auth::others_admin_invites(app, &cx.me, cx.now).await?
    } else {
        Vec::new()
    };
    let quota = cx.settings.invite_quota;
    let dates = |i: &auth::Invite| {
        let when = |at: &str| layout::when(parse_ts(at), cx.now, cx.tz());
        tf(
            "Created {}, expires {}",
            &[&when(&i.created_at), &when(&i.expires_at)],
        )
    };
    let revoke = |i: &auth::Invite| {
        html! { form.inline method="post" action={"/invites/" (i.id) "/revoke"} { button.link type="submit" { (t("Revoke")) } } }
    };
    let body = html! {
        h1 { (t("Invite someone")) }
        p { (t("Everyone here was invited by someone who knows them, and the forum remembers who invited whom. Invite people you know.")) }
        p.muted.small { (t("An invite link works once and expires after 7 days. Send it to the person yourself, by any channel you like."))
            @if quota > 0 && !cx.me.is_admin() { " " (tf("You can have {} open invite(s) at a time.", &[&quota])) } }
        @if let Some(raw) = &new {
            div.card.highlight {
                p { b { (t("Your new invite link")) } " " (t("(shown only now; copy it before leaving this page):")) }
                input.copy type="text" readonly value=(auth::invite_url(app, raw)) data-select-on-focus="";
            }
        }
        form method="post" action=(layout::as_me("/invites", &cx.me)) {
            @if cx.me.is_admin() && layout::behind().is_none() {
                label.check { input type="checkbox" name="admin"; " " (t("Make the new member an admin")) }
            }
            button.primary type="submit" { (t("Create an invite link")) }
        }
        h2 { (t("Your open invites")) }
        @if open.is_empty() { p.muted { (t("None.")) } }
        ul {
            @for i in &open {
                li {
                    (dates(i))
                    @if i.role == "admin" { " " span.badge { (t("admin")) } }
                    " " (revoke(i))
                }
            }
        }
        @if !others.is_empty() {
            h2 { (t("Other open invites that make admins")) }
            ul {
                @for (i, by) in &others {
                    li {
                        b { @match by { Some(name) => { (name) } None => { (t("Made on the server")) } } }
                        " · " (dates(i)) " " (revoke(i))
                    }
                }
            }
        }
    };
    Ok(cx.page(t("Invite"), "invites", &flash, body))
}

#[derive(Deserialize)]
struct InviteForm {
    admin: Option<String>,
}

async fn invite_create(
    State(app): State<App>,
    Viewer(me): Viewer,
    owner: Result<Owner, axum::response::Response>,
    Form(f): Form<InviteForm>,
) -> WebResult {
    let (me, role) = match (f.admin.is_some(), owner) {
        (false, _) => (me, "member"),
        (true, Ok(Owner(me))) => (me, "admin"),
        (true, Err(refused)) => return Ok(refused),
    };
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
        h1 { (tf("About {}", &[&cx.settings.instance_name])) }
        @let (about_lang, about) = cx.settings.about(i18n::current());
        div.body.about lang=(about_lang.code()) { (layout::render_body(about)) }
        h2 { (t("How this forum works")) }
        ul {
            @if cx.settings.batched {
                li { (tf("Posts are delivered at {} ({}). A post sent less than {} minutes before a delivery time waits for the next one.", &[&slots, &cx.tz().name(), &cx.settings.hold_minutes])) }
                li { (t("Until it's delivered, you can edit or withdraw what you sent.")) }
            } @else {
                li { (t("Posts appear as soon as they're sent. If you'd like a few minutes to fix them first, choose a hold on your profile.")) }
                li { (t("You can edit your own posts afterwards. Changes after the first five minutes are marked as edited.")) }
            }
            li { (tf("The digest email goes out at {}; choose daily, weekly or none on your profile.", &[&i18n::clock(i18n::current(), cx.settings.digest_time)])) }
            li { (t("Location data is removed from every photo you upload.")) }
            li { (t("Nothing here is visible without signing in, and search engines are asked to stay out.")) }
        }
        p.muted.small { (t("Runs on Slowpost, free software under the AGPL-3.0.")) }
    };
    Ok(cx.page(t("About"), "about", &flash, body))
}

// ---------------------------------------------------------------- account

#[derive(Deserialize)]
struct EmailForm {
    email: String,
}

async fn email_change(
    State(app): State<App>,
    Owner(me): Owner,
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
                h1 { (t("Use this address?")) }
                p { (tf("Your address on {} will become {}.", &[&s.instance_name, &email])) }
                form method="post" { button.primary.big type="submit" { (t("Use this address")) } }
            }
        },
        Err(AppError::Forbidden(m)) => {
            html! { main.narrow { h1 { (t("Link not valid")) } p { (i18n::msg(&m)) } p { a href="/" { (t("Go to the forum")) } } } }
        }
        Err(e) => return Err(e.into()),
    };
    Ok(layout::bare_site(t("Confirm address"), &s.instance_name, body).into_response())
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
                t("Link not valid"),
                &s.instance_name,
                html! { main.narrow { h1 { (t("Link not valid")) } p { (i18n::msg(&m)) } p { a href="/" { (t("Go to the forum")) } } } },
            )
            .into_response())
        }
        Err(e) => Err(e.into()),
    }
}

async fn sign_out_everywhere(State(app): State<App>, Viewer(me): Viewer) -> WebResult {
    auth::logout_everywhere(&app, &me).await?;
    Ok((
        super::signed_out(&app),
        axum::response::Redirect::to(super::SIGNED_OUT),
    )
        .into_response())
}

#[derive(Deserialize)]
struct LeaveForm {
    erase: Option<String>,
    sure: Option<String>,
}

async fn leave(State(app): State<App>, Owner(me): Owner, Form(f): Form<LeaveForm>) -> WebResult {
    if f.sure.is_none() {
        return Ok(go_error(
            "/profile",
            "Tick the box to confirm you want to leave.",
        ));
    }
    match members::leave(&app, &me, f.erase.is_some()).await {
        Ok(()) => {
            let s = crate::service::settings::load(&app).await?;
            let page = layout::bare_site(
                t("Goodbye"),
                &s.instance_name,
                html! { (layout::forget_pages()) main.narrow { h1 { (t("Goodbye")) } p { (tf("You've left {}. Thank you for the conversations.", &[&s.instance_name])) } } },
            );
            Ok((super::signed_out(&app), page).into_response())
        }
        Err(AppError::Invalid(m)) => Ok(go_error("/profile", &m)),
        Err(e) => Err(e.into()),
    }
}

async fn send_zip(zip: export::Zip, name: String) -> WebResult {
    let file = tokio::fs::File::open(&zip)
        .await
        .map_err(|e| AppError::Other(e.into()))?;
    let len = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    // Unlinked now; the open handle keeps the bytes until the download ends.
    drop(zip);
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
                h1 { (t("Stop emails?")) }
                p { (tf("This turns off your digest and stops emails from threads you follow on {}. You can turn them back on in your profile.", &[&s.instance_name])) }
                form method="post" { button.primary.big type="submit" { (t("Stop emails")) } }
            }
        }
    } else {
        html! { main.narrow { h1 { (t("Link not valid")) } p { (t("Change your email settings in your profile instead.")) } } }
    };
    Ok(layout::bare_site(t("Unsubscribe"), &s.instance_name, body).into_response())
}

async fn unsubscribe(State(app): State<App>, Path(token): Path<String>) -> WebResult {
    let s = crate::service::settings::load(&app).await?;
    let body = match digest::unsubscribe(&app, &token).await? {
        Some(_) => html! {
            main.narrow {
                h1 { (t("Done")) }
                p { (tf("No more digests or follow emails from {}. Change your mind any time in your profile.", &[&s.instance_name])) " " a href="/profile" { (t("Open your profile")) } }
            }
        },
        None => {
            html! { main.narrow { h1 { (t("Link not valid")) } p { (t("Change your email settings in your profile instead.")) } } }
        }
    };
    Ok(layout::bare_site(t("Unsubscribe"), &s.instance_name, body).into_response())
}
