//! Sign-in by emailed link, joining by invite, signing out.
//!
//! Opening a link from an email shows a page with a button; only pressing it
//! (a POST) spends the link. Mail scanners that fetch every link in a message
//! would otherwise use up sign-in links before their owner could.

use super::{Path, Query, SIGNED_OUT, WebError, WebResult, go, layout, session_id, signed_out};
use crate::i18n::{self, t, tf};
use crate::service::{App, AppError, auth, members, settings};
use axum::Router;
use axum::extract::{Form, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use maud::html;
use serde::Deserialize;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/login", get(login_page).post(login_request))
        .route("/login/{token}", get(confirm_page).post(confirm))
        .route("/logout", post(logout))
        .route("/invite/{token}", get(invite_page).post(invite_join))
}

async fn site(app: &App) -> String {
    settings::load(app)
        .await
        .map(|s| s.instance_name)
        .unwrap_or_else(|_| "Slowpost".into())
}

pub fn session_cookie(app: &App, raw_id: &str) -> String {
    let secure = if app.cfg.https() { "; Secure" } else { "" };
    format!(
        "{}={raw_id}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
        super::session_cookie_name(app),
        auth::SESSION_TTL.num_seconds()
    )
}

fn login_form(email: &str, error: Option<&str>, passkeys: bool) -> maud::Html {
    html! {
        @if let Some(e) = error { p.errors role="alert" { (i18n::msg(e)) } }
        form.stack method="post" action="/login" {
            label { (t("Your email address")) input type="email" name="email" value=(email) required autocomplete="username webauthn" autofocus; }
            button.primary type="submit" { (t("Email me a sign-in link")) }
        }
        @if passkeys { div.passkey-login hidden data-passkey-login="" {
            p.or { span { (t("or")) } }
            button.big type="button" { (t("Sign in with a passkey")) }
            p.errors.passkey-error hidden role="alert" {}
        } }
    }
}

#[derive(Deserialize)]
struct LoginQuery {
    #[serde(rename = "signed-out")]
    signed_out: Option<String>,
}

async fn login_page(
    State(app): State<App>,
    headers: HeaderMap,
    Query(q): Query<LoginQuery>,
) -> WebResult {
    if let Some(raw) = session_id(&app, &headers)
        && auth::session(&app, &raw, app.now()).await?.is_some()
    {
        return Ok(Redirect::to("/").into_response());
    }
    let site = site(&app).await;
    Ok(layout::bare_site(
        t("Sign in"),
        &site,
        html! {
            main.narrow {
                h1 { (site) }
                p { (t("A private forum. Members sign in with a link sent to their email, or with a passkey; there are no passwords.")) }
                @if q.signed_out.is_some() { (layout::forget_pages()) }
                (login_form("", None, app.cfg.passkeys_possible()))
                p.muted.small { (t("New here? You need an invite link from a member.")) }
            }
        },
    )
    .into_response())
}

#[derive(Deserialize)]
struct EmailForm {
    email: String,
}

async fn login_request(State(app): State<App>, Form(f): Form<EmailForm>) -> WebResult {
    let site = site(&app).await;
    match crate::domain::text::email(&f.email) {
        Ok(_) => {
            // In the background: sending takes a while and can fail, and
            // either would tell a stranger that the address is a member's.
            let email = f.email.clone();
            let busy = app.outbox.enter();
            tokio::spawn(async move {
                let _busy = busy;
                if let Err(e) = auth::request_login(&app, &email, app.now()).await {
                    tracing::error!("sending a sign-in link failed: {e:#}");
                }
            });
            Ok(layout::bare_site(
            t("Check your email"),
            &site,
            html! {
                main.narrow {
                    h1 { (t("Check your email")) }
                    p { (tf("If {} belongs to a member here, a sign-in link is on its way. It works once, within 20 minutes.", &[&f.email.trim()])) }
                    p.muted.small { (t("Nothing arriving? Check the spam folder, or try again.")) " " a href="/login" { (t("Try again")) } }
                }
            },
        )
        .into_response())
        }
        Err(msg) => Ok((
            axum::http::StatusCode::BAD_REQUEST,
            layout::bare_site(
                t("Sign in"),
                &site,
                html! { main.narrow { h1 { (site) } (login_form(&f.email, Some(&msg), app.cfg.passkeys_possible())) } },
            ),
        )
            .into_response()),
    }
}

async fn confirm_page(State(app): State<App>, Path(token): Path<String>) -> WebResult {
    let site = site(&app).await;
    // The link may have come from someone else, for an account of theirs.
    let label = match auth::link_is_for(&app, &token, app.now()).await? {
        Some(name) => tf("Sign in as {}", &[&name]),
        None => t("Sign in").to_string(),
    };
    Ok(layout::bare_site(
        t("Sign in"),
        &site,
        html! {
            main.narrow {
                h1 { (site) }
                // No `action`: the form goes back to this page's own address,
                // so nothing in the link can choose another one.
                form method="post" {
                    button.primary.big type="submit" autofocus { (label) }
                }
            }
        },
    )
    .into_response())
}

async fn confirm(State(app): State<App>, Path(token): Path<String>) -> WebResult {
    let s = auth::redeem(&app, &token, app.now())
        .await
        .map_err(|e| match e {
            // Not a member yet, so there's nothing to sign in to.
            AppError::Invalid(m) if m == auth::NAME_GONE => WebError(AppError::Invalid(m)),
            AppError::Forbidden(m) | AppError::Invalid(m) => WebError(AppError::Forbidden(
                format!("{} {}", i18n::msg(&m), t("(Sign in at /login.)")),
            )),
            e => WebError(e),
        })?;
    let cookie = session_cookie(&app, &s.raw_id);
    let to = if s.returned {
        go(
            "/profile",
            Some("Welcome back. Digests are off until you turn them on here."),
        )
    } else if s.joined {
        Redirect::to("/profile?welcome=1").into_response()
    } else {
        Redirect::to("/").into_response()
    };
    Ok(([(header::SET_COOKIE, cookie)], to).into_response())
}

async fn logout(State(app): State<App>, headers: HeaderMap) -> Response {
    if let Some(raw) = session_id(&app, &headers) {
        let _ = auth::logout(&app, &raw).await;
    }
    (signed_out(&app), Redirect::to(SIGNED_OUT)).into_response()
}

fn join_form(token: &str, name: &str, email: &str, error: Option<&str>) -> maud::Html {
    html! {
        @if let Some(e) = error { p.errors role="alert" { (i18n::msg(e)) } }
        form.stack method="post" action={"/invite/" (token)} {
            label { (t("Your name, as others will see it")) input type="text" name="display_name" value=(name) maxlength="40" required autofocus; }
            label { (t("Your email address")) " " span.hint { (t("for sign-in links and the digest; never shown to others")) }
                input type="email" name="email" value=(email) required autocomplete="email"; }
            button.primary type="submit" { (t("Join")) }
        }
    }
}

async fn invite_page(State(app): State<App>, Path(token): Path<String>) -> WebResult {
    let inv = auth::check_invite(&app, &token, app.now()).await?;
    let site = site(&app).await;
    let batched = crate::service::settings::load(&app).await?.batched;
    let inviter = match inv.created_by {
        Some(id) => Some(members::get(&app, id).await?.display_name),
        None => None,
    };
    Ok(layout::bare_site(
        t("You're invited"),
        &site,
        html! {
            main.narrow {
                h1 { (tf("You're invited to {}", &[&site])) }
                p {
                    @if let Some(n) = &inviter { (tf("{} invited you.", &[n])) " " }
                    @if batched { (t("This is a small, private forum for slow conversation: posts are delivered a few times a day, and there are no likes or feeds.")) }
                    @else { (t("This is a small, private forum for slow conversation. There are no likes or feeds.")) }
                }
                (join_form(&token, "", "", None))
            }
        },
    )
    .into_response())
}

#[derive(Deserialize)]
struct JoinForm {
    display_name: String,
    email: String,
}

async fn invite_join(
    State(app): State<App>,
    Path(token): Path<String>,
    Form(f): Form<JoinForm>,
) -> WebResult {
    let site = site(&app).await;
    match auth::start_join(&app, &token, &f.email, &f.display_name, app.now()).await {
        Ok(()) => Ok(layout::bare_site(
            t("Check your email"),
            &site,
            html! {
                main.narrow {
                    h1 { (t("One more step")) }
                    p { (tf("We sent a link to {}. Open it to confirm the address and you're in.", &[&f.email.trim()])) }
                }
            },
        )
        .into_response()),
        Err(AppError::Invalid(msg)) => Ok((
            axum::http::StatusCode::BAD_REQUEST,
            layout::bare_site(
                t("You're invited"),
                &site,
                html! { main.narrow { h1 { (tf("Join {}", &[&site])) } (join_form(&token, &f.display_name, &f.email, Some(&msg))) } },
            ),
        )
            .into_response()),
        Err(e) => Err(e.into()),
    }
}
