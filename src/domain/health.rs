//! How the health page judges what it finds. Its rule: "fine" only for what
//! has been checked, and "unknown", never "fine", for what can't be.

use chrono::{DateTime, Duration, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Fine,
    /// Something for the admin to look at.
    Check,
    Unknown,
}

/// The background loop runs every 20 seconds.
const LOOP_LATE: Duration = Duration::minutes(5);
/// The backups are looked at every hour. A report older than this says
/// nothing about today.
const REPORT_LATE: Duration = Duration::hours(3);
/// While backups are being reported, the forum writes to its database at
/// least once an hour (`service::health::MARK`), so a working replica is
/// never much older than that.
const DATABASE_LATE: Duration = Duration::hours(3);
/// Files are backed up nightly, at a time that varies a little.
const FILES_LATE: Duration = Duration::hours(30);
const FAILURE_RECENT: Duration = Duration::days(1);

/// What `deploy/backup-status.sh` found in the backups themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Backups {
    pub checked: Option<DateTime<Utc>>,
    /// The newest change to the database that has reached the replica.
    pub database: Option<DateTime<Utc>>,
    /// The newest backup of uploads and config.
    pub files: Option<DateTime<Utc>>,
}

impl Backups {
    /// `key=time` lines. A time that can't be read is one we don't have.
    pub fn parse(text: &str) -> Backups {
        let get = |key: &str| {
            text.lines()
                .filter_map(|l| l.split_once('='))
                .find(|(k, _)| k.trim() == key)
                .and_then(|(_, v)| DateTime::parse_from_rfc3339(v.trim()).ok())
                .map(|t| t.with_timezone(&Utc))
        };
        Backups {
            checked: get("checked"),
            database: get("database"),
            files: get("files"),
        }
    }

    /// Whether someone looked recently enough to go by.
    fn known(&self, now: DateTime<Utc>) -> bool {
        self.checked.is_some_and(|t| within(t, now, REPORT_LATE))
    }

    pub fn database_state(&self, now: DateTime<Utc>) -> State {
        self.judge(self.database, now, DATABASE_LATE)
    }

    pub fn files_state(&self, now: DateTime<Utc>) -> State {
        self.judge(self.files, now, FILES_LATE)
    }

    fn judge(&self, newest: Option<DateTime<Utc>>, now: DateTime<Utc>, late: Duration) -> State {
        match newest {
            Some(t) if self.known(now) => fine_if(within(t, now, late)),
            _ => State::Unknown,
        }
    }
}

/// Not older than `limit`, nor from the future (a clock that's wrong).
fn within(t: DateTime<Utc>, now: DateTime<Utc>, limit: Duration) -> bool {
    now - t <= limit && t - now <= Duration::minutes(5)
}

fn fine_if(ok: bool) -> State {
    if ok { State::Fine } else { State::Check }
}

/// A job that should have finished without an error a moment ago. Just after
/// a start it hasn't yet.
pub fn job(
    last_ok: Option<DateTime<Utc>>,
    failing: bool,
    started: DateTime<Utc>,
    now: DateTime<Utc>,
) -> State {
    match last_ok {
        _ if failing => State::Check,
        Some(t) => fine_if(within(t, now, LOOP_LATE)),
        None if within(started, now, LOOP_LATE) => State::Unknown,
        None => State::Check,
    }
}

/// Email that worked after the newest failure is fine again, and so is an
/// old failure. With neither, nothing is known.
pub fn mail(
    last_ok: Option<DateTime<Utc>>,
    last_failure: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> State {
    match (last_ok, last_failure) {
        (None, None) => State::Unknown,
        (Some(_), None) => State::Fine,
        (Some(ok), Some(bad)) if ok > bad => State::Fine,
        (_, Some(bad)) => fine_if(now - bad > FAILURE_RECENT && last_ok.is_some()),
    }
}

/// Low when under a tenth or half a gigabyte is free: a full disk stops the
/// database.
pub fn disk(free: u64, total: u64) -> State {
    if total == 0 {
        return State::Unknown;
    }
    fine_if(free >= total / 10 && free >= 512 * 1024 * 1024)
}

/// An error for the page: one line, without the addresses mail servers like
/// to repeat.
pub fn without_addresses(error: &str) -> String {
    let words: Vec<&str> = error
        .split_whitespace()
        .map(|w| if w.contains('@') { "…" } else { w })
        .collect();
    words.join(" ").chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 23, 12, 0, 0).unwrap()
    }

    fn ago(minutes: i64) -> Option<DateTime<Utc>> {
        Some(now() - Duration::minutes(minutes))
    }

    #[test]
    fn backups_are_fine_only_when_seen() {
        let b = Backups::parse(
            "checked=2026-12-23T11:30:00Z\ndatabase=2026-12-23T11:00:01.5Z\nfiles=2026-12-23T05:48:57+02:00\n",
        );
        assert_eq!(b.database_state(now()), State::Fine);
        assert_eq!(b.files_state(now()), State::Fine);
        // Each has its own limit.
        let b = Backups {
            checked: ago(5),
            database: ago(60 * 20),
            files: ago(60 * 20),
        };
        assert_eq!(b.database_state(now()), State::Check);
        assert_eq!(b.files_state(now()), State::Fine);
        let b = Backups {
            files: ago(60 * 31),
            ..b
        };
        assert_eq!(b.files_state(now()), State::Check);
        // Nobody has looked, or not lately, or it couldn't be seen.
        for text in [
            "",
            "database=2026-12-23T11:59:00Z\nfiles=2026-12-23T11:59:00Z",
            "checked=2026-12-23T07:00:00Z\ndatabase=2026-12-23T11:59:00Z\nfiles=2026-12-23T11:59:00Z",
            "checked=2026-12-23T11:59:00Z\ndatabase=\nfiles=null",
        ] {
            let b = Backups::parse(text);
            assert_eq!(b.database_state(now()), State::Unknown, "{text}");
            assert_eq!(b.files_state(now()), State::Unknown, "{text}");
        }
        // A time from the future is no proof of anything.
        let b = Backups {
            checked: ago(1),
            database: ago(-60),
            files: None,
        };
        assert_eq!(b.database_state(now()), State::Check);
    }

    #[test]
    fn jobs_mail_and_disk() {
        let long_ago = now() - Duration::days(1);
        assert_eq!(job(ago(1), false, long_ago, now()), State::Fine);
        assert_eq!(job(ago(1), true, long_ago, now()), State::Check);
        assert_eq!(job(ago(6), false, long_ago, now()), State::Check);
        assert_eq!(job(None, false, long_ago, now()), State::Check);
        assert_eq!(job(None, false, now(), now()), State::Unknown);

        assert_eq!(mail(None, None, now()), State::Unknown);
        assert_eq!(mail(ago(9), None, now()), State::Fine);
        assert_eq!(mail(ago(1), ago(2), now()), State::Fine);
        assert_eq!(mail(ago(2), ago(1), now()), State::Check);
        assert_eq!(mail(None, ago(60 * 48), now()), State::Check);
        assert_eq!(mail(ago(60 * 72), ago(60 * 48), now()), State::Fine);

        let gb = 1024 * 1024 * 1024;
        assert_eq!(disk(5 * gb, 10 * gb), State::Fine);
        assert_eq!(disk(gb, 20 * gb), State::Check);
        assert_eq!(disk(gb / 4, gb), State::Check);
        assert_eq!(disk(0, 0), State::Unknown);
    }

    #[test]
    fn errors_name_nobody() {
        assert_eq!(
            without_addresses("550 <anna@example.org>:\n no such user"),
            "550 … no such user"
        );
    }
}
