//! Switching a session to an admin account and back (`service::alter_egos`).

use super::{COOKIE, WebResult, back_path, cookie_value, go};
use crate::i18n::tf;
use crate::service::{App, alter_egos};
use axum::Router;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect};
use axum::routing::post;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/admin-mode/{id}", post(start))
        .route("/admin-mode/end", post(end))
}

async fn start(State(app): State<App>, headers: HeaderMap, Path(id): Path<i64>) -> WebResult {
    let Some(raw) = cookie_value(&headers, COOKIE) else {
        return Ok(Redirect::to("/login").into_response());
    };
    let ego = alter_egos::act_as(&app, &raw, id, app.now()).await?;
    Ok(go("/", Some(&tf("You're now {}.", &[&ego.display_name]))))
}

/// Back to the page it was pressed on, unless that page was the admin
/// account's alone.
async fn end(State(app): State<App>, headers: HeaderMap) -> WebResult {
    let Some(raw) = cookie_value(&headers, COOKIE) else {
        return Ok(Redirect::to("/login").into_response());
    };
    alter_egos::step_back(&app, &raw).await?;
    let from = back_path(&headers);
    let path = from.split(['?', '#']).next().unwrap_or("/");
    let shared = ["/t/", "/b/", "/boards", "/members"]
        .iter()
        .any(|p| path.starts_with(p));
    let to = if shared && !path.ends_with("/reply") && !path.ends_with("/note") {
        path
    } else {
        "/"
    };
    Ok(go(to, Some("You've left admin mode.")))
}
