//! The web app: server-rendered HTML (maud), a small stylesheet and a few
//! lines of optional JavaScript, all embedded in the binary. Every page
//! except sign-in needs a session: nothing is visible to the outside world.

mod admin;
mod alter_egos;
mod auth;
mod forum;
mod layout;
mod passkeys;
mod people;
mod themes;

use crate::i18n::t;
use crate::service::members::Member;
use crate::service::{App, AppError, auth as auth_svc};
use axum::Router;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Multipart, Request};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use futures::FutureExt;
use maud::html;
use std::collections::HashMap;

pub const COOKIE: &str = "slowpost_session";
/// Its name over HTTPS. Browsers take a cookie with this prefix only from
/// the host itself, so another site under the same domain can't put its own
/// in its place.
pub const HOST_COOKIE: &str = "__Host-slowpost_session";
/// Until when a session under the plain name is still taken over HTTPS, and
/// moved to the other. Every such cookie has run out by then.
const PLAIN_COOKIE_ENDS: &str = "2027-04-01T00:00:00Z";
/// A visitor's language choice, for pages seen before signing in.
pub const LANG_COOKIE: &str = "slowpost_lang";

/// Ordinary forms. Some are open to visitors, and a body is held in memory
/// while it arrives, so a stranger must not be able to send large ones.
const FORM_LIMIT: usize = 64 * 1024;
/// Signed-in forms with long texts: a post's preview, the settings.
const TEXT_LIMIT: usize = 2 * 1024 * 1024;
/// Signed-in forms that take an image: a full-quality photo plus the form
/// around it.
const UPLOAD_LIMIT: usize = 100 * 1024 * 1024;

/// For routes whose handlers read the body only after `Viewer` or `Admin`
/// has checked the session.
fn allow_body(limit: usize) -> DefaultBodyLimit {
    DefaultBodyLimit::max(limit)
}

pub fn router(app: App) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/robots.txt", get(robots))
        .route("/language", axum::routing::post(switch_language))
        .route("/hooks/ses/{secret}", axum::routing::post(ses_report))
        .route("/static/app.css", get(app_css))
        .route("/static/app.js", get(app_js))
        .route("/signed-out.css", get(forget_pages))
        .merge(auth::routes())
        .merge(forum::routes())
        .merge(people::routes())
        .merge(admin::routes())
        .merge(alter_egos::routes())
        .merge(passkeys::routes())
        .merge(themes::routes())
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(FORM_LIMIT))
        .layer(middleware::from_fn_with_state(app.clone(), language))
        .layer(middleware::from_fn(arrive_in_time))
        .layer(middleware::from_fn(own_messages))
        .layer(middleware::from_fn_with_state(app.clone(), to_the_end))
        .layer(middleware::from_fn(cross_origin))
        .layer(middleware::from_fn_with_state(
            app.clone(),
            security_headers,
        ))
        .with_state(app)
}

/// How long a request's body may take to arrive: this, and a second more for
/// every `SLOWEST_LINE` bytes that have. Nor may it pause for longer.
const BODY_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// Bytes a second. A large photo gets through on a poor connection.
const SLOWEST_LINE: u64 = 20_000;

/// Ends requests whose body stops arriving, so that none holds its connection
/// for good.
async fn arrive_in_time(req: Request, next: Next) -> Response {
    use futures::StreamExt;
    use tokio::time::{Duration, Instant, timeout_at};
    if axum::body::HttpBody::is_end_stream(req.body()) {
        return next.run(req).await;
    }
    let begun = Instant::now();
    let (parts, body) = req.into_parts();
    let state = Some((body.into_data_stream(), 0u64));
    let body = futures::stream::unfold(state, move |state| async move {
        let (mut body, got) = state?;
        let whole = begun + BODY_WAIT + Duration::from_secs(got / SLOWEST_LINE);
        let until = whole.min(Instant::now() + BODY_WAIT);
        match timeout_at(until, body.next()).await {
            Ok(Some(Ok(chunk))) => {
                let got = got + chunk.len() as u64;
                Some((Ok(chunk), Some((body, got))))
            }
            Ok(Some(Err(e))) => Some((Err(e), None)),
            Ok(None) => None,
            Err(_) => Some((Err(axum::Error::new("it took too long to arrive")), None)),
        }
    });
    let body = axum::body::Body::from_stream(body);
    next.run(Request::from_parts(parts, body)).await
}

// ---------------------------------------------------------------- auth

/// The signed-in member. A handler that takes a `Viewer` needs a session;
/// without one the browser is sent to the sign-in page.
#[derive(Clone)]
pub struct Viewer(pub Member);

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

/// The name this forum gives its session cookie.
pub fn session_cookie_name(app: &App) -> &'static str {
    if app.cfg.https() { HOST_COOKIE } else { COOKIE }
}

/// The session id the browser sent.
pub fn session_id(app: &App, headers: &HeaderMap) -> Option<String> {
    cookie_value(headers, session_cookie_name(app)).or_else(|| plain_session_id(app, headers))
}

/// A session id from before the cookie got its prefix.
fn plain_session_id(app: &App, headers: &HeaderMap) -> Option<String> {
    let moves = app.cfg.https()
        && cookie_value(headers, HOST_COOKIE).is_none()
        && app.now() < crate::db::parse_ts(PLAIN_COOKIE_ENDS);
    if moves {
        cookie_value(headers, COOKIE)
    } else {
        None
    }
}

/// The headers that take the session cookie away.
pub fn signed_out(app: &App) -> impl axum::response::IntoResponseParts + use<> {
    let secure = if app.cfg.https() { "; Secure" } else { "" };
    let gone = |name: &str| format!("{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}");
    axum::response::AppendHeaders([
        (header::SET_COOKIE, gone(COOKIE)),
        (header::SET_COOKIE, gone(HOST_COOKIE)),
    ])
}

/// Where signing out leads. Someone whose session ran out goes to the plain
/// page: Back is their way to what they wrote.
pub const SIGNED_OUT: &str = "/login?signed-out=1";

/// An empty stylesheet that makes the browser forget the pages it kept,
/// which its Back button would show the next person. The pages that signing
/// out leads to link it (`layout::forget_pages`), because a header on the
/// page itself comes too early: Chromium keeps the page that was left only
/// once the next one has arrived.
async fn forget_pages() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE.as_str(), "text/css; charset=utf-8"),
            (header::CACHE_CONTROL.as_str(), "no-store"),
            ("clear-site-data", "\"cache\""),
        ],
        "",
    )
}

impl FromRequestParts<App> for Viewer {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Self::Rejection> {
        Ok(Viewer(signed_in(parts, app).await?.me))
    }
}

/// The request's session, or the answer that sends it away.
async fn signed_in(parts: &Parts, app: &App) -> Result<auth_svc::SessionState, Response> {
    let session = match session_id(app, &parts.headers) {
        Some(raw) => auth_svc::session_state(app, &raw, app.now())
            .await
            .map_err(|e| WebError(e).into_response())?,
        None => None,
    };
    match session {
        // The form was drawn for the other account; see `layout::as_me`.
        Some(s) if parts.method == Method::POST && drawn_for_another(&parts.uri, &s.me) => {
            Err(WebError(AppError::Forbidden(SWITCHED.into())).into_response())
        }
        Some(s) => Ok(s),
        None => Err(Redirect::to("/login").into_response()),
    }
}

/// A member signed in to the account itself, not using it in admin mode.
/// Whatever decides who can get into an account asks for this: admin mode is
/// lent, and what's done in it mustn't open the account after it ends.
pub struct Owner(pub Member);

impl FromRequestParts<App> for Owner {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Self::Rejection> {
        let s = signed_in(parts, app).await?;
        if s.behind.is_some() {
            return Err(WebError(AppError::Forbidden(OWNER_ONLY.into())).into_response());
        }
        Ok(Owner(s.me))
    }
}

/// Shown when admin mode is used for something only the account's owner does.
pub const OWNER_ONLY: &str =
    "You can't do that in admin mode. Sign in to the admin account itself first.";

/// Shown when a form was opened under one account and sent under another.
pub const SWITCHED: &str = "You've switched accounts since you opened that page, so nothing was saved. Go back, reload the page and try again.";

/// Whether the URL names (`?as=<id>`) a member other than `me`.
fn drawn_for_another(uri: &axum::http::Uri, me: &Member) -> bool {
    url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .any(|(k, v)| k == "as" && v != me.id.to_string())
}

/// A signed-in admin.
pub struct Admin(pub Member);

impl FromRequestParts<App> for Admin {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Self::Rejection> {
        let Viewer(m) = Viewer::from_request_parts(parts, app).await?;
        if m.is_admin() {
            Ok(Admin(m))
        } else {
            Err(WebError(AppError::Forbidden("That page is for admins.".into())).into_response())
        }
    }
}

/// The language of everything the request renders (the member's choice,
/// else the forum's) and the theme its pages link.
async fn language(
    axum::extract::State(app): axum::extract::State<App>,
    req: Request,
    next: Next,
) -> Response {
    let forum = crate::service::settings::load(&app)
        .await
        .map(|s| s.language)
        .unwrap_or_default();
    let session = match session_id(&app, req.headers()) {
        Some(raw) => auth_svc::session_state(&app, &raw, app.now())
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let renewed = session.as_ref().is_some_and(|s| s.renewed);
    let (member, behind) = match session {
        Some(s) => (Some(s.me), s.behind),
        None => (None, None),
    };
    let mine = member
        .as_ref()
        .and_then(|m| crate::i18n::Lang::parse(&m.language));
    // Stylesheets and scripts don't link a theme; pages do.
    let path = req.uri().path();
    let part = path.starts_with("/static/") || path.starts_with("/theme/");
    // The cookie lasts as long as the session, so it is sent again when that
    // was made longer, and when it still has its old name.
    let cookie = plain_session_id(&app, req.headers())
        .or_else(|| session_id(&app, req.headers()).filter(|_| renewed))
        .filter(|_| member.is_some() && !part)
        .map(|id| auth::session_cookie(&app, &id));
    let theme = if part {
        None
    } else if behind.is_some() {
        Some(crate::service::themes::admin_mode_href())
    } else {
        crate::service::themes::stylesheet_href(&app, member.as_ref())
            .await
            .unwrap_or_else(|e| {
                tracing::error!("resolving the theme failed: {e:#}");
                None
            })
    };
    let chosen =
        cookie_value(req.headers(), LANG_COOKIE).and_then(|v| crate::i18n::Lang::parse(&v));
    let lang = mine.or(chosen).unwrap_or(forum);
    // A panic is caught here, where its page gets the language and the theme.
    let work = std::panic::AssertUnwindSafe(next.run(req)).catch_unwind();
    let page = async { work.await.unwrap_or_else(|_| crashed()) };
    let page = crate::i18n::scope(lang, forum, page);
    let mut res = layout::page_scope(theme, behind.map(|m| m.display_name), page).await;
    // Unless the page itself signs somebody in or out.
    if let Some(cookie) = cookie.and_then(|c| HeaderValue::from_str(&c).ok())
        && !sets_session(res.headers())
    {
        res.headers_mut().append(header::SET_COOKIE, cookie);
    }
    res
}

/// Whether an answer gives or takes away a session cookie, by either name.
fn sets_session(headers: &HeaderMap) -> bool {
    headers.get_all(header::SET_COOKIE).iter().any(|v| {
        let name = v.as_bytes().split(|b| *b == b'=').next();
        name == Some(COOKIE.as_bytes()) || name == Some(HOST_COOKIE.as_bytes())
    })
}

/// The longest message Amazon SNS sends.
const SNS_LIMIT: usize = 256 * 1024;

/// Bounces and complaints from Amazon SES, by way of SNS. The secret in the
/// path is the whole authorisation, so it is checked before the body is read.
async fn ses_report(
    axum::extract::State(app): axum::extract::State<App>,
    axum::extract::Path(secret): axum::extract::Path<String>,
    req: Request,
) -> Result<Response, WebError> {
    use crate::service::undeliverable;
    if !undeliverable::is_secret(&app, &secret) {
        return Err(AppError::NotFound.into());
    }
    let body = axum::body::to_bytes(req.into_body(), SNS_LIMIT).await.ok();
    let notice = body
        .as_deref()
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(crate::domain::ses::parse);
    let Some(notice) = notice else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    // An error here makes SNS try again later.
    undeliverable::receive(&app, notice, app.now()).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(serde::Deserialize)]
struct LanguageForm {
    lang: String,
}

/// The header's language button. A member's choice is saved (emails follow
/// it); a visitor's is kept in a cookie. Back to the page it was pressed on.
async fn switch_language(
    axum::extract::State(app): axum::extract::State<App>,
    headers: HeaderMap,
    axum::extract::Form(f): axum::extract::Form<LanguageForm>,
) -> Result<Response, WebError> {
    let lang = crate::i18n::Lang::parse(&f.lang)
        .ok_or_else(|| AppError::Invalid("Unknown language.".into()))?;
    if let Some(raw) = session_id(&app, &headers)
        && let Some(m) = auth_svc::session(&app, &raw, app.now()).await?
    {
        crate::service::members::set_language(&app, &m, lang.code()).await?;
    }
    let secure = if app.cfg.https() { "; Secure" } else { "" };
    let cookie = format!(
        "{LANG_COOKIE}={}; Path=/; Max-Age=31536000; SameSite=Lax{secure}",
        lang.code()
    );
    Ok((
        [(header::SET_COOKIE, cookie)],
        Redirect::to(&back_path(&headers)),
    )
        .into_response())
}

/// The path of the same-origin page a form was sent from, or "/".
fn back_path(headers: &HeaderMap) -> String {
    let referer = headers
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // Only a path on this site: "https://host/x?y" -> "/x?y".
    let path = referer
        .split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..]))
        .unwrap_or("/");
    if path.starts_with("//") || path.starts_with("/\\") || !path.starts_with('/') {
        "/".into()
    } else {
        without_messages(path).unwrap_or_else(|| path.into())
    }
}

/// `path` without `?notice=` and `?error=`, if it has them.
fn without_messages(path: &str) -> Option<String> {
    let (base, query) = path.split_once('?')?;
    let is_message = |pair: &&str| {
        url::form_urlencoded::parse(pair.as_bytes()).any(|(k, _)| k == "notice" || k == "error")
    };
    let rest: Vec<&str> = query.split('&').filter(|p| !is_message(p)).collect();
    if rest.len() == query.split('&').count() {
        None
    } else if rest.is_empty() {
        Some(base.into())
    } else {
        Some(format!("{base}?{}", rest.join("&")))
    }
}

/// Whether the address in a header (`Origin`, `Referer`) is on the host that
/// the request is for. None without one of the two.
fn on_this_host(h: &HeaderMap, name: header::HeaderName) -> Option<bool> {
    let (address, host) = (h.get(name)?, h.get(header::HOST)?);
    let address = address.to_str().unwrap_or("").split_once("://");
    Some(address.is_some_and(|(_, rest)| {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        rest.as_bytes()[..end] == *host.as_bytes()
    }))
}

/// Shows a message in the address only when the forum itself sent the
/// browser there. Otherwise any link in an email could speak as the forum.
/// Old browsers, and most without HTTPS, don't say who did. They still name
/// the page before, if it was one of the forum's.
async fn own_messages(mut req: Request, next: Next) -> Response {
    let h = req.headers();
    let own = match h.get("sec-fetch-site") {
        Some(site) => site == "same-origin",
        None => on_this_host(h, header::REFERER) == Some(true),
    };
    if !own
        && let Some(rest) = without_messages(&req.uri().to_string())
        && let Ok(uri) = rest.parse()
    {
        *req.uri_mut() = uri;
    }
    next.run(req).await
}

/// Runs a request that may change something on a task of its own, so that it
/// is finished even if its sender goes away. The server drops a page's work
/// with its connection, which would leave a post without its images, or
/// images without a post. A stop waits for it (see `main.rs`).
async fn to_the_end(
    axum::extract::State(app): axum::extract::State<App>,
    req: Request,
    next: Next,
) -> Response {
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(req).await;
    }
    let busy = app.changes.enter();
    let work = async move {
        let _busy = busy;
        next.run(req).await
    };
    tokio::spawn(work).await.unwrap_or_else(|_| crashed())
}

/// The page after a panic, whose message is in the log already.
fn crashed() -> Response {
    WebError(AppError::Other(anyhow::anyhow!("a request crashed"))).into_response()
}

/// Refuses state-changing requests that a browser marks as coming from
/// another site. Session cookies are also SameSite=Lax; this is the second
/// lock, and it needs no token in every form.
async fn cross_origin(req: Request, next: Next) -> Response {
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        // One-click unsubscribe (RFC 8058) is POSTed by mail providers; the
        // token in the path is the whole authorisation.
        || req.uri().path().starts_with("/unsubscribe/")
    {
        return next.run(req).await;
    }
    let h = req.headers();
    let allowed = match h.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        Some(site) => matches!(site, "same-origin" | "none"),
        // Neither header: not a modern browser's cross-site request.
        None => on_this_host(h, header::ORIGIN).unwrap_or(true),
    };
    if allowed {
        next.run(req).await
    } else {
        WebError(AppError::Forbidden(
            "That request came from another site, so it was refused.".into(),
        ))
        .into_response()
    }
}

async fn security_headers(
    axum::extract::State(app): axum::extract::State<App>,
    req: Request,
    next: Next,
) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    // Over HTTPS, browsers that have visited once refuse plain HTTP for a
    // year, so a network can't strip TLS from a sign-in link or a session.
    if app.cfg.https() {
        h.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self'; style-src 'self'; script-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow, noarchive, noai, noimageai"),
    );
    h.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=(), interest-cohort=()"),
    );
    res
}

async fn robots() -> &'static str {
    "User-agent: *\nDisallow: /\n"
}

pub const APP_CSS: &[u8] = include_bytes!("../../static/app.css");
pub const APP_JS: &[u8] = include_bytes!("../../static/app.js");

/// A short hash of the stylesheet and script, put in their URLs so a new
/// build is never hidden behind a browser's cached copy.
pub static ASSET_VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(APP_CSS);
    h.update(APP_JS);
    hex::encode(h.finalize())[..12].to_string()
});

async fn app_css() -> Response {
    static_file(
        "text/css; charset=utf-8",
        include_bytes!("../../static/app.css"),
    )
}

async fn app_js() -> Response {
    static_file(
        "text/javascript; charset=utf-8",
        include_bytes!("../../static/app.js"),
    )
}

fn static_file(ctype: &'static str, body: &'static [u8]) -> Response {
    (
        [
            (header::CONTENT_TYPE, ctype),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        body,
    )
        .into_response()
}

async fn not_found() -> Response {
    WebError(AppError::NotFound).into_response()
}

// ---------------------------------------------------------------- errors

pub struct WebError(pub AppError);

impl From<AppError> for WebError {
    fn from(e: AppError) -> Self {
        WebError(e)
    }
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        let (status, msg) = match &self.0 {
            AppError::NotFound => (
                StatusCode::NOT_FOUND,
                t("There's nothing here.").to_string(),
            ),
            AppError::Forbidden(m) => (StatusCode::FORBIDDEN, crate::i18n::msg(m)),
            AppError::Invalid(m) => (StatusCode::BAD_REQUEST, crate::i18n::msg(m)),
            AppError::Db(_) | AppError::Other(_) => {
                tracing::error!("request failed: {:#}", self.0);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    t("Something went wrong on our side. Try again in a moment.").to_string(),
                )
            }
        };
        let page = layout::bare(
            t("Can't do that"),
            html! {
                main.narrow {
                    h1 { (t("Can't do that")) }
                    p.error { (msg) }
                    p { a href="/" { (t("← Back to the forum")) } }
                }
            },
        );
        (status, page).into_response()
    }
}

pub type WebResult<T = Response> = Result<T, WebError>;

/// axum's `Path`, with the forum's own page for an address that can't be
/// read, such as `/t/abc`.
pub struct Path<T>(pub T);
/// And its `Query`, for one like `?page=x`.
pub struct Query<T>(pub T);

impl<T, S> FromRequestParts<S> for Path<T>
where
    T: serde::de::DeserializeOwned + Send,
    S: Send + Sync,
{
    type Rejection = WebError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> WebResult<Self> {
        match axum::extract::Path::from_request_parts(parts, state).await {
            Ok(axum::extract::Path(v)) => Ok(Path(v)),
            Err(_) => Err(WebError(AppError::NotFound)),
        }
    }
}

impl<T, S> FromRequestParts<S> for Query<T>
where
    T: serde::de::DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = WebError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> WebResult<Self> {
        match axum::extract::Query::from_request_parts(parts, state).await {
            Ok(axum::extract::Query(v)) => Ok(Query(v)),
            Err(_) => Err(WebError(AppError::NotFound)),
        }
    }
}

/// Redirect after a POST, with an optional notice for the next page.
pub fn go(to: &str, notice: Option<&str>) -> Response {
    match notice {
        Some(n) => Redirect::to(&with_query(to, "notice", n)).into_response(),
        None => Redirect::to(to).into_response(),
    }
}

/// Redirect after a POST that failed in a way the next page can show.
pub fn go_error(to: &str, error: &str) -> Response {
    Redirect::to(&with_query(to, "error", error)).into_response()
}

pub fn with_query(path: &str, key: &str, value: &str) -> String {
    let (base, frag) = path
        .split_once('#')
        .map(|(b, f)| (b, format!("#{f}")))
        .unwrap_or((path, String::new()));
    let sep = if base.contains('?') { '&' } else { '?' };
    format!(
        "{base}{sep}{key}={}{frag}",
        url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
    )
}

/// A reading round's finish line (docs/FORUM-UX.md, "Finish a reading
/// session"): `?v=<seq>`, the newest delivery when Home was drawn. It only
/// chooses the next thread to read; it never grants access, filters a
/// thread or moves read marks.
#[derive(Debug, Default, serde::Deserialize)]
pub struct Round {
    pub v: Option<String>,
}

impl Round {
    /// The cutoff as given, if it is a sequence at all. The thread page
    /// also refuses one from the future.
    pub fn get(&self) -> Option<i64> {
        self.v
            .as_deref()
            .and_then(|v| v.parse().ok())
            .filter(|&v| v > 0)
    }
}

/// `url` carrying the round's cutoff, before any fragment.
pub fn with_v(url: &str, v: Option<i64>) -> String {
    match v {
        Some(v) => with_query(url, "v", &v.to_string()),
        None => url.to_string(),
    }
}

/// `?notice=` and `?error=` from the query string.
#[derive(Debug, Default, serde::Deserialize)]
pub struct Flash {
    pub notice: Option<String>,
    pub error: Option<String>,
}

/// A multipart form: text fields, and at most one file worth keeping.
#[derive(Debug, Default)]
pub struct MultiForm {
    pub fields: HashMap<String, String>,
    pub file: Option<axum::body::Bytes>,
}

impl MultiForm {
    pub async fn read(mut mp: Multipart) -> WebResult<MultiForm> {
        let mut f = MultiForm::default();
        let bad = |e: axum::extract::multipart::MultipartError| {
            WebError(AppError::Invalid(format!(
                "The form didn't arrive whole: {}",
                e.body_text()
            )))
        };
        while let Some(field) = mp.next_field().await.map_err(bad)? {
            let name = field.name().unwrap_or("").to_string();
            if let Some(file_name) = field.file_name().map(str::to_string) {
                let bytes = field.bytes().await.map_err(bad)?;
                // An unselected file input arrives with no name and no bytes.
                // A named but empty file is a broken upload: keep it, so it
                // fails validation instead of vanishing.
                if !bytes.is_empty() || !file_name.is_empty() {
                    f.file = Some(bytes);
                }
            } else {
                let text = field.text().await.map_err(bad)?;
                f.fields.insert(name, text);
            }
        }
        Ok(f)
    }

    pub fn get(&self, k: &str) -> &str {
        self.fields.get(k).map(String::as_str).unwrap_or("")
    }

    pub fn checked(&self, k: &str) -> bool {
        matches!(self.get(k), "on" | "1" | "true")
    }
}

/// Everything a signed-in page needs for its frame.
pub struct Ctx {
    pub app: App,
    pub me: Member,
    pub settings: crate::service::settings::Settings,
    pub queue: (i64, i64),
    pub now: chrono::DateTime<chrono::Utc>,
    pub boards: Vec<crate::service::boards::Board>,
    pub overview: crate::service::posts::Overview,
    /// Why their digests and other emails have stopped, if they have.
    pub mail_stopped: Option<crate::service::undeliverable::Stopped>,
    /// Set by board and thread pages to highlight the board in the sidebar.
    pub board_id: Option<i64>,
    /// The page itself says when the next delivery is, so the frame doesn't.
    pub shows_delivery: bool,
    pub search: String,
    /// The reading round the page belongs to, carried through its links.
    pub round: Option<i64>,
    /// The theme stylesheet the page links; a theme preview replaces it.
    pub theme: Option<String>,
}

impl Ctx {
    pub async fn new(app: &App, me: Member) -> WebResult<Ctx> {
        Ok(Ctx {
            settings: crate::service::settings::load(app).await?,
            queue: crate::service::posts::queue_counts(app, &me).await?,
            boards: crate::service::boards::list(app).await?,
            overview: crate::service::posts::overview(app, &me).await?,
            mail_stopped: crate::service::undeliverable::get(app, &me).await?,
            board_id: None,
            shows_delivery: false,
            search: String::new(),
            round: None,
            theme: layout::current_theme(),
            now: app.now(),
            app: app.clone(),
            me,
        })
    }

    pub fn tz(&self) -> chrono_tz::Tz {
        self.app.cfg.tz
    }

    pub fn page(&self, title: &str, active: &str, flash: &Flash, body: maud::Html) -> Response {
        let body = match &self.mail_stopped {
            Some(s) => html! { (layout::mail_stopped(s, &self.me)) (body) },
            None => body,
        };
        layout::page(
            title,
            layout::Frame {
                me: &self.me,
                site: &self.settings.instance_name,
                active,
                notice: flash.notice.as_deref(),
                error: flash.error.as_deref(),
                queue: self.queue,
                boards: &self.boards,
                overview: &self.overview,
                next_delivery: self.next_delivery_label().filter(|_| !self.shows_delivery),
                board_id: self.board_id,
                search: &self.search,
                theme: self.theme.as_deref(),
            },
            body,
        )
        .into_response()
    }

    pub fn post_ctx<'a>(
        &'a self,
        authors: &'a crate::service::posts::ThreadAuthors,
    ) -> layout::PostCtx<'a> {
        layout::PostCtx {
            authors,
            me: &self.me,
            now: self.now,
            tz: self.tz(),
            batched: self.settings.batched,
            round: self.round,
            bookmark: None,
            may_reply: false,
        }
    }

    /// "18:00 today": when a post the viewer sends now reaches everyone. None
    /// when it appears at once.
    pub fn eta_label(&self) -> Option<String> {
        if !self.settings.batched {
            let hold = self.me.hold_minutes;
            return (hold > 0).then(|| {
                layout::slot_label(
                    self.now + chrono::Duration::minutes(hold),
                    self.now,
                    self.tz(),
                )
            });
        }
        let at = crate::domain::schedule::delivery_time(
            self.now,
            self.settings.hold(),
            &self.settings.slots,
            self.tz(),
        );
        Some(layout::slot_label(at, self.now, self.tz()))
    }

    /// The forum's next batch, if it delivers in batches: nothing anyone
    /// sends appears before then.
    pub fn next_delivery_label(&self) -> Option<String> {
        if !self.settings.batched {
            return None;
        }
        let at = crate::domain::schedule::next_slot(self.now, &self.settings.slots, self.tz());
        Some(layout::slot_label(at, self.now, self.tz()))
    }

    /// The notice after sending: when it will be delivered, or that it's up.
    pub fn sent_notice(&self, eta: chrono::DateTime<chrono::Utc>) -> String {
        if !self.settings.batched && eta > self.now {
            crate::i18n::tf(
                "Sent. Others will see it at {}; until then you can edit or withdraw it.",
                &[&layout::slot_label(eta, self.now, self.tz())],
            )
        } else if self.settings.batched {
            crate::i18n::tf(
                "Sent. It will be delivered at {}.",
                &[&layout::slot_label(eta, self.now, self.tz())],
            )
        } else {
            t("Posted.").to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends `chunks` of a body, each after the given pause, through the time
    /// limit; the clock jumps ahead by itself. How much arrived, and whether
    /// it was all.
    async fn arrive(chunks: u64, bytes: usize, pause: u64) -> (usize, bool) {
        use tower::ServiceExt;
        let body = futures::stream::unfold(0, move |n| async move {
            if n == chunks {
                return None;
            }
            tokio::time::sleep(std::time::Duration::from_secs(pause)).await;
            Some((Ok::<_, std::io::Error>(vec![b'x'; bytes]), n + 1))
        });
        let count = |body: axum::body::Body| async move {
            use futures::StreamExt;
            let mut body = body.into_data_stream();
            let mut got = 0;
            while let Some(chunk) = body.next().await {
                match chunk {
                    Ok(c) => got += c.len(),
                    Err(_) => return format!("{got} cut"),
                }
            }
            format!("{got} whole")
        };
        let app = Router::new()
            .route("/", axum::routing::post(count))
            .layer(DefaultBodyLimit::disable())
            .layer(middleware::from_fn(arrive_in_time));
        let req = Request::post("/")
            .body(axum::body::Body::from_stream(body))
            .unwrap();
        let answer = app.oneshot(req).await.unwrap().into_body();
        let answer = axum::body::to_bytes(answer, 100).await.unwrap();
        let answer = String::from_utf8(answer.to_vec()).unwrap();
        let (got, how) = answer.split_once(' ').unwrap();
        (got.parse().unwrap(), how == "whole")
    }

    #[tokio::test(start_paused = true)]
    async fn a_body_that_stops_arriving_is_given_up_on() {
        // Never a byte, then a few at a time for as long as it's let.
        let begun = tokio::time::Instant::now();
        assert_eq!(arrive(1, 10, 100_000).await, (0, false));
        assert_eq!(begun.elapsed().as_secs(), 30);
        let (got, whole) = arrive(100_000, 10, 5).await;
        assert!(!whole && got < 100, "{got}");
        // An ordinary form, and a large photo on a slow line: 20 MB at
        // 25 KB a second takes over 13 minutes.
        assert_eq!(arrive(2, 100, 1).await, (200, true));
        assert_eq!(arrive(200, 100_000, 4).await, (20_000_000, true));
        // Much has arrived, but then it pauses.
        assert_eq!(arrive(2, 5_000_000, 29).await, (10_000_000, true));
        assert_eq!(arrive(2, 5_000_000, 31).await, (0, false));
    }

    #[test]
    fn cookies_and_queries() {
        let mut h = HeaderMap::new();
        h.append(
            header::COOKIE,
            HeaderValue::from_static("a=1; slowpost_session=abc"),
        );
        assert_eq!(cookie_value(&h, COOKIE).as_deref(), Some("abc"));
        assert_eq!(cookie_value(&h, "x"), None);
        assert_eq!(with_query("/t/1", "notice", "Sent!"), "/t/1?notice=Sent%21");
        assert_eq!(
            with_query("/t/1?x=1#reply", "error", "no"),
            "/t/1?x=1&error=no#reply"
        );
    }
}
