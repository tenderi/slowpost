//! Passkey endpoints. The browser side is in `static/app.js`; these speak
//! JSON with base64url fields, as WebAuthn's own JSON forms do.

use super::{Owner, Path, Viewer, WebResult, go, go_error};
use crate::domain::webauthn::unb64;
use crate::service::passkeys::{self, Assertion};
use crate::service::{App, AppError};
use axum::extract::{Form, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/passkeys/register/options", post(register_options))
        .route("/passkeys/register", post(register))
        .route("/passkeys/login/options", post(login_options))
        .route("/passkeys/login", post(login))
        .route("/passkeys/{id}/remove", post(remove))
        .route("/passkeys/{id}/rename", post(rename))
}

fn json_error(e: AppError) -> Response {
    let (code, msg) = match e {
        AppError::Invalid(m) => (StatusCode::BAD_REQUEST, crate::i18n::msg(&m)),
        AppError::Forbidden(m) => (StatusCode::FORBIDDEN, crate::i18n::msg(&m)),
        AppError::NotFound => (StatusCode::NOT_FOUND, crate::i18n::t("Not found.").into()),
        e => {
            tracing::error!("passkey request failed: {e:#}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong on the server.".into(),
            )
        }
    };
    (code, Json(json!({ "error": msg }))).into_response()
}

fn field(s: &str) -> Result<Vec<u8>, Response> {
    unb64(s).map_err(|_| json_error(AppError::Invalid("The browser sent something odd.".into())))
}

async fn register_options(State(app): State<App>, Owner(me): Owner) -> Response {
    match passkeys::register_options(&app, &me, app.now()).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_error(e),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterBody {
    client_data_json: String,
    attestation_object: String,
    #[serde(default)]
    name: String,
}

async fn register(
    State(app): State<App>,
    Owner(me): Owner,
    Json(b): Json<RegisterBody>,
) -> Response {
    let (cd, ao) = match (field(&b.client_data_json), field(&b.attestation_object)) {
        (Ok(c), Ok(a)) => (c, a),
        (Err(r), _) | (_, Err(r)) => return r,
    };
    match passkeys::register(&app, &me, &cd, &ao, &b.name, app.now()).await {
        Ok(p) => Json(json!({ "ok": true, "name": p.name })).into_response(),
        Err(e) => json_error(e),
    }
}

async fn login_options(State(app): State<App>) -> Response {
    match passkeys::login_options(&app, app.now()).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => json_error(e),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginBody {
    id: String,
    client_data_json: String,
    authenticator_data: String,
    signature: String,
}

async fn login(State(app): State<App>, Json(b): Json<LoginBody>) -> Response {
    let parts = (
        field(&b.client_data_json),
        field(&b.authenticator_data),
        field(&b.signature),
    );
    let (cd, ad, sig) = match parts {
        (Ok(c), Ok(a), Ok(s)) => (c, a, s),
        (Err(r), _, _) | (_, Err(r), _) | (_, _, Err(r)) => return r,
    };
    let a = Assertion {
        credential_id: &b.id,
        client_data_json: &cd,
        authenticator_data: &ad,
        signature: &sig,
    };
    match passkeys::login(&app, &a, app.now()).await {
        Ok(s) => (
            [(
                header::SET_COOKIE,
                super::auth::session_cookie(&app, &s.raw_id),
            )],
            Json(json!({ "ok": true, "redirect": "/" })),
        )
            .into_response(),
        Err(e) => json_error(e),
    }
}

async fn remove(State(app): State<App>, Viewer(me): Viewer, Path(id): Path<i64>) -> WebResult {
    passkeys::remove(&app, &me, id).await?;
    Ok(go(
        "/profile",
        Some("Passkey removed. Remove it from your device's password manager too."),
    ))
}

#[derive(Deserialize)]
struct RenameForm {
    name: String,
}

async fn rename(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Form(f): Form<RenameForm>,
) -> WebResult {
    match passkeys::rename(&app, &me, id, &f.name).await {
        Ok(()) => Ok(go("/profile", Some("Renamed."))),
        Err(AppError::Invalid(m)) => Ok(go_error("/profile", &m)),
        Err(e) => Err(e.into()),
    }
}
