//! Passkeys: sign in with the device's own lock (fingerprint, face, PIN)
//! instead of an emailed link. Email links keep working; passkeys are an
//! addition a member sets up from their profile.

use super::auth::NewSession;
use super::members::{self, Member};
use super::{App, AppError, Result, forbidden, invalid, random_token};
use crate::db::{parse_ts, returned, ts};
use crate::domain::webauthn::{self, Expect};
use crate::i18n::trf;
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

const CHALLENGE_TTL: Duration = Duration::minutes(5);

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Passkey {
    pub id: i64,
    pub member_id: i64,
    pub credential_id: String,
    pub public_key: Vec<u8>,
    pub alg: i64,
    pub sign_count: i64,
    pub name: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

pub async fn list(app: &App, me: &Member) -> Result<Vec<Passkey>> {
    Ok(sqlx::query_as(
        "SELECT id, member_id, credential_id, public_key, alg, sign_count, name, created_at, last_used_at
         FROM passkeys WHERE member_id = ? ORDER BY id",
    )
    .bind(me.id)
    .fetch_all(&app.db)
    .await?)
}

async fn new_challenge(app: &App, member: Option<i64>, now: DateTime<Utc>) -> Result<String> {
    sqlx::query("DELETE FROM webauthn_challenges WHERE expires_at < ?")
        .bind(ts(now))
        .execute(&app.db)
        .await?;
    let raw = random_token();
    let challenge = webauthn::b64(&hex::decode(&raw).unwrap_or_default());
    sqlx::query(
        "INSERT INTO webauthn_challenges (challenge, member_id, expires_at) VALUES (?, ?, ?)",
    )
    .bind(&challenge)
    .bind(member)
    .bind(ts(now + CHALLENGE_TTL))
    .execute(&app.db)
    .await?;
    Ok(challenge)
}

/// Takes a challenge out of the table: each one works once.
async fn spend_challenge(app: &App, challenge: &str, now: DateTime<Utc>) -> Result<Option<i64>> {
    let rows: Vec<(Option<i64>, String)> = sqlx::query_as(
        "DELETE FROM webauthn_challenges WHERE challenge = ? RETURNING member_id, expires_at",
    )
    .bind(challenge)
    .fetch_all(&app.db)
    .await?;
    match rows.first() {
        Some((member, expires)) if parse_ts(expires) > now => Ok(*member),
        _ => forbidden("That passkey request expired. Try again."),
    }
}

/// The challenge a ceremony's clientDataJSON carries.
fn challenge_of(client_data_json: &[u8]) -> Result<String> {
    let v: Value = serde_json::from_slice(client_data_json)
        .map_err(|_| AppError::Invalid("The browser sent something odd.".into()))?;
    Ok(v.get("challenge")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string())
}

fn bad(e: String) -> AppError {
    tracing::info!("passkey refused: {e}");
    AppError::Invalid(
        "The passkey couldn't be checked. Try again, or sign in with an email link.".into(),
    )
}

/// Options for `navigator.credentials.create()`.
pub async fn register_options(app: &App, me: &Member, now: DateTime<Utc>) -> Result<Value> {
    let challenge = new_challenge(app, Some(me.id), now).await?;
    let s = super::settings::load(app).await?;
    let exclude: Vec<Value> = list(app, me)
        .await?
        .iter()
        .map(|p| json!({ "type": "public-key", "id": p.credential_id }))
        .collect();
    Ok(json!({
        "challenge": challenge,
        "rp": { "id": app.cfg.rp_id(), "name": s.instance_name },
        "user": {
            "id": webauthn::b64(format!("member-{}", me.id).as_bytes()),
            "name": me.email,
            "displayName": me.display_name,
        },
        "pubKeyCredParams": [
            { "type": "public-key", "alg": webauthn::ES256 },
            { "type": "public-key", "alg": webauthn::EDDSA },
            { "type": "public-key", "alg": webauthn::RS256 },
        ],
        "excludeCredentials": exclude,
        "authenticatorSelection": { "residentKey": "required", "userVerification": "preferred" },
        "attestation": "none",
        "timeout": 120000,
    }))
}

/// Stores a new passkey from the browser's answer.
pub async fn register(
    app: &App,
    me: &Member,
    client_data_json: &[u8],
    attestation_object: &[u8],
    name: &str,
    now: DateTime<Utc>,
) -> Result<Passkey> {
    let challenge = challenge_of(client_data_json)?;
    let owner = spend_challenge(app, &challenge, now).await?;
    if owner != Some(me.id) {
        return forbidden("That passkey request belongs to someone else.");
    }
    webauthn::check_client_data(
        client_data_json,
        &Expect {
            kind: "webauthn.create",
            challenge: &challenge,
            origin: &app.cfg.origin(),
        },
    )
    .map_err(bad)?;
    let ad_bytes = webauthn::attestation_auth_data(attestation_object).map_err(bad)?;
    let ad = webauthn::auth_data(&ad_bytes).map_err(bad)?;
    if ad.rp_id_hash != webauthn::rp_id_hash(&app.cfg.rp_id()) {
        return Err(bad("wrong relying party".into()));
    }
    if !ad.user_present {
        return Err(bad("user not present".into()));
    }
    let (cred_id, key) = ad.credential.ok_or_else(|| bad("no credential".into()))?;
    if cred_id.is_empty() || cred_id.len() > 1023 {
        return Err(bad("odd credential id".into()));
    }
    let alg = webauthn::key_alg(&key).map_err(bad)?;
    let name = crate::domain::text::one_line(name);
    let name = if name.is_empty() {
        format!(
            "Passkey added {}",
            now.with_timezone(&app.cfg.tz).format("%-d %b %Y")
        )
    } else {
        name.chars().take(60).collect()
    };
    let cred = webauthn::b64(&cred_id);
    // The row itself comes back: the member may remove it from another tab
    // while the notice below is being sent.
    let pk: Passkey = sqlx::query_as(
        "INSERT INTO passkeys (member_id, credential_id, public_key, alg, sign_count, name, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         RETURNING id, member_id, credential_id, public_key, alg, sign_count, name, created_at, last_used_at",
    )
    .bind(me.id)
    .bind(&cred)
    .bind(&key)
    .bind(alg)
    .bind(i64::from(ad.sign_count))
    .bind(&name)
    .bind(ts(now))
    .fetch_all(&app.db)
    .await
    .and_then(returned)
    .map_err(|e| match e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            AppError::Invalid("That passkey is already registered.".into())
        }
        e => e.into(),
    })?;
    notify_added(app, me, &pk.name).await;
    Ok(pk)
}

/// Tells the member a passkey was added: someone with a stolen session
/// could otherwise add one and keep signing in after it ends. Best effort:
/// the passkey is already saved.
async fn notify_added(app: &App, me: &Member, name: &str) {
    let s = match super::settings::load(app).await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("couldn't tell member {} about a new passkey: {e:#}", me.id);
            return;
        }
    };
    let lang = me.lang(s.language);
    let email = super::Email {
        to: me.email.clone(),
        subject: trf(
            lang,
            "A passkey was added to your account on {}",
            &[&s.instance_name],
        ),
        text: trf(
            lang,
            "Hello {},\n\nA passkey called \"{}\" was added to your account on {}. From now on it can sign in to your account.\n\nIf you didn't add it, remove it at once in your profile, choose \"Sign out everywhere\", and tell an admin:\n{}\n",
            &[
                &me.display_name,
                &name,
                &s.instance_name,
                &app.cfg.url("/profile"),
            ],
        ),
        ..Default::default()
    };
    if let Err(e) = app.send_mail(email).await {
        tracing::warn!("couldn't tell member {} about a new passkey: {e:#}", me.id);
    }
}

/// Options for `navigator.credentials.get()`: any passkey for this site.
pub async fn login_options(app: &App, now: DateTime<Utc>) -> Result<Value> {
    let challenge = new_challenge(app, None, now).await?;
    Ok(json!({
        "challenge": challenge,
        "rpId": app.cfg.rp_id(),
        "userVerification": "preferred",
        "allowCredentials": [],
        "timeout": 120000,
    }))
}

pub struct Assertion<'a> {
    pub credential_id: &'a str,
    pub client_data_json: &'a [u8],
    pub authenticator_data: &'a [u8],
    pub signature: &'a [u8],
}

/// Checks a sign-in with a passkey and opens a session.
pub async fn login(app: &App, a: &Assertion<'_>, now: DateTime<Utc>) -> Result<NewSession> {
    let challenge = challenge_of(a.client_data_json)?;
    if spend_challenge(app, &challenge, now).await?.is_some() {
        return Err(bad("a registration challenge was used to sign in".into()));
    }
    webauthn::check_client_data(
        a.client_data_json,
        &Expect {
            kind: "webauthn.get",
            challenge: &challenge,
            origin: &app.cfg.origin(),
        },
    )
    .map_err(bad)?;
    let pk: Option<Passkey> = sqlx::query_as(
        "SELECT id, member_id, credential_id, public_key, alg, sign_count, name, created_at, last_used_at
         FROM passkeys WHERE credential_id = ?",
    )
    .bind(a.credential_id)
    .fetch_optional(&app.db)
    .await?;
    let Some(pk) = pk else {
        return invalid(
            "This passkey isn't registered here (it may have been removed). Sign in with an email link.",
        );
    };
    let ad = webauthn::auth_data(a.authenticator_data).map_err(bad)?;
    if ad.rp_id_hash != webauthn::rp_id_hash(&app.cfg.rp_id()) {
        return Err(bad("wrong relying party".into()));
    }
    if !ad.user_present {
        return Err(bad("user not present".into()));
    }
    webauthn::verify(
        &pk.public_key,
        a.authenticator_data,
        a.client_data_json,
        a.signature,
    )
    .map_err(bad)?;
    // A counter that goes backwards means a cloned key; synced passkeys keep it at 0.
    let count = i64::from(ad.sign_count);
    if count != 0 && pk.sign_count != 0 && count <= pk.sign_count {
        return Err(bad("signature counter went backwards".into()));
    }
    let member = members::get(app, pk.member_id).await?;
    if !member.is_active() {
        return forbidden("This account isn't active.");
    }
    sqlx::query("UPDATE passkeys SET sign_count = ?, last_used_at = ? WHERE id = ?")
        .bind(count)
        .bind(ts(now))
        .bind(pk.id)
        .execute(&app.db)
        .await?;
    super::auth::start_session(app, member.id, now).await
}

pub async fn remove(app: &App, me: &Member, id: i64) -> Result<()> {
    let n = sqlx::query("DELETE FROM passkeys WHERE id = ? AND member_id = ?")
        .bind(id)
        .bind(me.id)
        .execute(&app.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

pub async fn rename(app: &App, me: &Member, id: i64, name: &str) -> Result<()> {
    let name: String = crate::domain::text::one_line(name)
        .chars()
        .take(60)
        .collect();
    if name.is_empty() {
        return invalid("Give the passkey a name.");
    }
    sqlx::query("UPDATE passkeys SET name = ? WHERE id = ? AND member_id = ?")
        .bind(name)
        .bind(id)
        .bind(me.id)
        .execute(&app.db)
        .await?;
    Ok(())
}
