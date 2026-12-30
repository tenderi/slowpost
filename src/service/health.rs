//! What the admin health page shows: whether the background loop runs,
//! whether email goes out, how full the disk is and how old the backups are.
//! It's about the machine, not about what members do.

use super::{App, Result, settings};
use crate::db::{parse_ts, returned, ts};
use crate::domain::health::{self, Backups, State};
use chrono::{DateTime, Duration, Utc};
use std::path::Path;
use std::sync::Mutex;

const MAIL_OK: &str = "mail_ok_at";
const BACKUP_MARK: &str = "backup_mark";
/// How often the database is written to when nothing else happens.
const MARK: Duration = Duration::hours(1);
/// Failures kept, the newest.
const KEEP: i64 = 50;

/// A repeating job, remembered in memory: after a restart it starts again
/// within a minute.
#[derive(Debug, Default)]
pub struct Job(Mutex<(Option<DateTime<Utc>>, Option<String>)>);

impl Job {
    pub fn record<T>(&self, result: &anyhow::Result<T>, at: DateTime<Utc>) {
        let mut s = self.0.lock().unwrap();
        match result {
            Ok(_) => *s = (Some(at), None),
            Err(e) => s.1 = Some(health::without_addresses(&format!("{e:#}"))),
        }
    }

    fn check(&self, started: DateTime<Utc>, now: DateTime<Utc>) -> Check {
        let (last_ok, error) = self.0.lock().unwrap().clone();
        Check {
            state: health::job(last_ok, error.is_some(), started, now),
            at: last_ok,
            error,
        }
    }
}

/// How the jobs of this run of the program are doing.
#[derive(Debug, Default)]
pub struct Jobs {
    pub background: Job,
    /// Delivering posts, which also goes on while the emails take long.
    pub deliveries: Job,
    /// Reading the mailbox for emailed posts.
    pub inbox: Job,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub state: State,
    /// When it last worked, or the newest backup.
    pub at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    pub state: State,
    pub free: u64,
    pub total: u64,
    pub database: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub background: Check,
    /// None without a `[mail]` section, which itself needs a look.
    pub mail: Option<Check>,
    /// None when the forum doesn't read a mailbox.
    pub inbox: Option<Check>,
    pub disk: Disk,
    pub database_backup: Check,
    pub files_backup: Check,
}

impl Report {
    pub fn states(&self) -> Vec<State> {
        let mut all = vec![
            self.background.state,
            self.disk.state,
            self.database_backup.state,
            self.files_backup.state,
        ];
        all.push(self.mail.as_ref().map_or(State::Check, |c| c.state));
        all.extend(self.inbox.iter().map(|c| c.state));
        all
    }
}

/// Remembers how sending an email went. Without a `[mail]` section it was
/// only written to the log, which says nothing about email.
pub async fn sent(app: &App, result: &anyhow::Result<()>) -> Result<()> {
    if app.cfg.mail.is_none() {
        return Ok(());
    }
    let now = ts(app.now());
    let Err(e) = result else {
        return settings::set_state(app, MAIL_OK, &now).await;
    };
    let id: i64 =
        sqlx::query_scalar("INSERT INTO mail_failures (at, error) VALUES (?, ?) RETURNING id")
            .bind(now)
            .bind(health::without_addresses(&format!("{e:#}")))
            .fetch_all(&app.db)
            .await
            .and_then(returned)?;
    sqlx::query("DELETE FROM mail_failures WHERE id <= ?")
        .bind(id - KEEP)
        .execute(&app.db)
        .await?;
    Ok(())
}

/// Litestream copies changes, so on a quiet forum a working replica and a
/// broken one both look old. While backups are being reported, one small
/// write an hour tells them apart.
pub async fn mark(app: &App, now: DateTime<Utc>) -> Result<()> {
    if !app.cfg.backup_status.exists() {
        return Ok(());
    }
    let last = settings::get_state(app, BACKUP_MARK).await?;
    if last.is_none_or(|l| parse_ts(&l) + MARK <= now) {
        settings::set_state(app, BACKUP_MARK, &ts(now)).await?;
    }
    Ok(())
}

fn size(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

fn disk(app: &App) -> Disk {
    let db = app.cfg.db_path();
    let database = size(&db) + size(&db.with_extension("db-wal"));
    let (free, total) = match rustix::fs::statvfs(&app.cfg.data_dir) {
        Ok(s) => (s.f_bavail * s.f_frsize, s.f_blocks * s.f_frsize),
        Err(_) => (0, 0),
    };
    Disk {
        state: health::disk(free, total),
        free,
        total,
        database,
    }
}

pub async fn report(app: &App, now: DateTime<Utc>) -> Result<Report> {
    let mail = match &app.cfg.mail {
        None => None,
        Some(_) => {
            let ok = settings::get_state(app, MAIL_OK).await?;
            let ok = ok.as_deref().map(parse_ts);
            let bad: Option<(String, String)> =
                sqlx::query_as("SELECT at, error FROM mail_failures ORDER BY id DESC LIMIT 1")
                    .fetch_optional(&app.db)
                    .await?;
            let state = health::mail(ok, bad.as_ref().map(|b| parse_ts(&b.0)), now);
            Some(Check {
                state,
                at: ok,
                error: bad.map(|b| b.1).filter(|_| state == State::Check),
            })
        }
    };
    let reads_mail = app.cfg.mail.as_ref().is_some_and(|m| m.incoming.is_some());
    let backups = std::fs::read_to_string(&app.cfg.backup_status)
        .map(|t| Backups::parse(&t))
        .unwrap_or_default();
    let backup = |state, at| Check {
        state,
        at,
        error: None,
    };
    let deliveries = app.jobs.deliveries.check(app.started, now);
    let background = if deliveries.state == State::Check {
        deliveries
    } else {
        app.jobs.background.check(app.started, now)
    };
    Ok(Report {
        background,
        mail,
        inbox: reads_mail.then(|| app.jobs.inbox.check(app.started, now)),
        disk: disk(app),
        database_backup: backup(backups.database_state(now), backups.database),
        files_backup: backup(backups.files_state(now), backups.files),
    })
}

/// The newest failures, newest first.
pub async fn mail_failures(app: &App, limit: i64) -> Result<Vec<(String, String)>> {
    Ok(
        sqlx::query_as("SELECT at, error FROM mail_failures ORDER BY id DESC LIMIT ?")
            .bind(limit)
            .fetch_all(&app.db)
            .await?,
    )
}
