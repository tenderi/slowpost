//! Shared test harness: an in-memory database, a fake mailer, and a clock
//! that only moves when told to.
#![allow(dead_code)]

use chrono::{DateTime, Duration, TimeZone, Utc};
use chrono_tz::Europe::Helsinki;
use slowpost::config::Config;
use slowpost::service::App;
use slowpost::service::auth;
use slowpost::service::boards::{self, Board};
use slowpost::service::mail::FakeMailer;
use slowpost::service::members::{self, Member};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

pub const BOUNCE_SECRET: &str = "0123456789abcdef0123456789abcdef";

pub struct H {
    pub app: App,
    pub mail: Arc<FakeMailer>,
    pub clock: Arc<Mutex<DateTime<Utc>>>,
    pub dir: TempDir,
}

/// Helsinki wall-clock time as UTC.
pub fn hel(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Helsinki
        .with_ymd_and_hms(y, mo, d, h, mi, 0)
        .single()
        .unwrap()
        .with_timezone(&Utc)
}

pub async fn h() -> H {
    h_with(|_| {}).await
}

/// A forum whose posts appear as soon as they're sent (the default).
pub async fn h_instant() -> H {
    let h = h().await;
    let mut s = slowpost::service::settings::load(&h.app).await.unwrap();
    s.batched = false;
    slowpost::service::settings::save(&h.app, &s).await.unwrap();
    h
}

/// A harness whose config has replies by email turned on.
pub async fn h_mail() -> H {
    h_with(|c| {
        c.mail = Some(slowpost::config::MailConfig {
            from: "Forum <forum@example.org>".into(),
            smtp_host: "smtp.example.org".into(),
            smtp_port: 465,
            smtp_username: String::new(),
            smtp_password: String::new(),
            security: slowpost::config::Security::Tls,
            bounce_secret: Some(BOUNCE_SECRET.into()),
            incoming: Some(slowpost::config::IncomingConfig {
                address: "forum@example.org".into(),
                imap_host: "imap.example.org".into(),
                imap_port: 993,
                username: "forum".into(),
                password: String::new(),
                mailbox: "INBOX".into(),
            }),
        })
    })
    .await
}

pub async fn h_with(tweak: impl FnOnce(&mut Config)) -> H {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(dir.path().to_path_buf());
    tweak(&mut cfg);
    let mail = Arc::new(FakeMailer::default());
    let db = slowpost::db::memory().await.unwrap();
    let mut app = App::new(db, cfg, mail.clone());
    // Saturday 19 Dec 2026, noon in Helsinki.
    let clock = Arc::new(Mutex::new(hel(2026, 12, 19, 12, 0)));
    let c = clock.clone();
    app.clock = Arc::new(move || *c.lock().unwrap());
    app.started = app.now();
    // Most tests are about batched delivery, and read English pages.
    let s = slowpost::service::settings::Settings {
        batched: true,
        language: slowpost::i18n::Lang::En,
        ..Default::default()
    };
    slowpost::service::settings::save(&app, &s).await.unwrap();
    H {
        app,
        mail,
        clock,
        dir,
    }
}

impl H {
    pub fn now(&self) -> DateTime<Utc> {
        *self.clock.lock().unwrap()
    }

    pub fn set(&self, t: DateTime<Utc>) {
        *self.clock.lock().unwrap() = t;
    }

    pub fn advance(&self, d: Duration) {
        let mut c = self.clock.lock().unwrap();
        *c += d;
    }

    /// The token at the end of the first link in the newest email.
    pub fn last_link_token(&self) -> String {
        let sent = self.mail.sent.lock().unwrap();
        let e = sent.last().expect("an email was sent");
        let line = e
            .text
            .lines()
            .find(|l| l.contains("/login/"))
            .expect("a link");
        line.trim().rsplit('/').next().unwrap().to_string()
    }

    /// A member who joined through an invite from `by` (or the command line).
    pub async fn join(&self, by: Option<&Member>, name: &str, role: &str) -> Member {
        let (_, raw) = auth::create_invite(&self.app, by, role, self.now())
            .await
            .unwrap();
        let email = format!("{}@example.org", name.to_lowercase().replace(' ', "."));
        auth::start_join(&self.app, &raw, &email, name, self.now())
            .await
            .unwrap();
        let token = self.last_link_token();
        let s = auth::redeem(&self.app, &token, self.now()).await.unwrap();
        assert!(s.joined);
        members::get(&self.app, s.member_id).await.unwrap()
    }

    pub async fn admin(&self) -> Member {
        self.join(None, "Admin", "admin").await
    }

    /// Reloads a member (joined_seq and friends change).
    pub async fn reload(&self, m: &Member) -> Member {
        members::get(&self.app, m.id).await.unwrap()
    }

    pub async fn board(&self, admin: &Member, name: &str) -> Board {
        boards::create(&self.app, admin, name, "").await.unwrap()
    }

    pub async fn deliver(&self) -> usize {
        slowpost::service::posts::deliver_due(&self.app, self.now())
            .await
            .unwrap()
    }
}
