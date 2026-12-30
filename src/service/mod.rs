//! The service layer: every state change goes through here. Functions take
//! `now` as a parameter; only the edges (web, scheduler) read the clock.

pub mod alter_egos;
pub mod auth;
pub mod away;
pub mod boards;
pub mod bookmarks;
pub mod digest;
pub mod email_tokens;
pub mod export;
pub mod health;
pub mod inbound;
pub mod mail;
pub mod members;
pub mod moderation;
pub mod notes;
pub mod outbox;
pub mod passkeys;
pub mod posts;
pub mod prefs;
pub mod reports;
pub mod search;
pub mod settings;
pub mod themes;
pub mod undeliverable;
pub mod uploads;
pub mod writing;

use crate::config::Config;
use chrono::{DateTime, Utc};
use sqlx::SqlitePool;
use std::sync::Arc;
use tokio::sync::Semaphore;

pub use mail::{Email, Mailer};

pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[derive(Clone)]
pub struct App {
    pub db: SqlitePool,
    pub cfg: Arc<Config>,
    pub mailer: Arc<dyn Mailer>,
    /// Image decoding is the one memory-hungry thing the app does; one at a
    /// time keeps a 1 GB server safe.
    pub image_permits: Arc<Semaphore>,
    /// Which open page wrote which draft (see `writing`).
    pub pages: Arc<tokio::sync::Mutex<writing::Pages>>,
    /// Wall time for the edges. Tests pass a fixed clock instead.
    clock: Clock,
    /// When this run of the program began, and how its jobs are doing.
    started: DateTime<Utc>,
    pub jobs: Arc<health::Jobs>,
    /// Emails on their way, and how far the follow emails and digests are.
    pub outbox: outbox::Outbox,
    /// Requests on their way that may change something.
    pub changes: outbox::Outbox,
    pub follows: Arc<outbox::Run>,
    pub digests: Arc<outbox::Run>,
}

impl App {
    pub fn new(db: SqlitePool, cfg: Config, mailer: Arc<dyn Mailer>) -> App {
        App::with_clock(db, cfg, mailer, Arc::new(Utc::now))
    }

    pub fn with_clock(db: SqlitePool, cfg: Config, mailer: Arc<dyn Mailer>, clock: Clock) -> App {
        App {
            db,
            cfg: Arc::new(cfg),
            mailer,
            image_permits: Arc::new(Semaphore::new(1)),
            pages: Arc::default(),
            started: clock(),
            clock,
            jobs: Arc::default(),
            outbox: Default::default(),
            changes: Default::default(),
            follows: Arc::default(),
            digests: Arc::default(),
        }
    }

    pub fn now(&self) -> DateTime<Utc> {
        (self.clock)()
    }

    pub fn started(&self) -> DateTime<Utc> {
        self.started
    }

    /// Sends an email, and remembers whether that worked for the health page.
    pub async fn send_mail(&self, email: Email) -> anyhow::Result<()> {
        let _busy = self.outbox.enter();
        let result = self.mailer.send(email).await;
        if let Err(e) = health::sent(self, &result).await {
            tracing::error!("couldn't record how an email went: {e:#}");
        }
        result
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("not found")]
    NotFound,
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::Other(e.into())
    }
}

pub type Result<T, E = AppError> = std::result::Result<T, E>;

pub fn invalid<T>(msg: impl Into<String>) -> Result<T> {
    Err(AppError::Invalid(msg.into()))
}

pub fn forbidden<T>(msg: impl Into<String>) -> Result<T> {
    Err(AppError::Forbidden(msg.into()))
}

/// 256 random bits, hex. Tokens are stored only as their SHA-256.
pub fn random_token() -> String {
    let bytes: [u8; 32] = rand::random();
    hex::encode(bytes)
}

pub fn sha256_hex(s: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(s.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        let a = random_token();
        assert_eq!(a.len(), 64);
        assert_ne!(a, random_token());
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(AppError::Invalid("bad".into()).to_string(), "bad");
    }
}
