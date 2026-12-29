//! Delivery slots: the times of day when waiting posts go out. Pure functions
//! of their arguments; the caller supplies the clock.
//!
//! A post sent at `t` is delivered at the first slot at or after
//! `t + hold`. The delivery job, running at any time `now`, delivers every
//! waiting post whose slot has come: those with `sent_at <= last_slot(now) -
//! hold`. The two rules agree, and a job that missed a slot (server down)
//! catches up on its next run.

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;

pub const MAX_SLOTS: usize = 4;

/// Parses `"07:00, 18:00"`: one to four distinct times, returned sorted.
pub fn parse_slots(s: &str) -> Result<Vec<NaiveTime>, String> {
    let mut out = Vec::new();
    for part in s.split([',', ' ']).map(str::trim).filter(|p| !p.is_empty()) {
        let t = parse_time(part)?;
        if !out.contains(&t) {
            out.push(t);
        }
    }
    if out.is_empty() {
        return Err("Give at least one delivery time, like 07:00.".into());
    }
    if out.len() > MAX_SLOTS {
        return Err(format!("At most {MAX_SLOTS} delivery times a day."));
    }
    out.sort();
    Ok(out)
}

/// `"7:00"`, `"07:00"` or, as in Finnish, `"7.00"`: whole minutes.
pub fn parse_time(s: &str) -> Result<NaiveTime, String> {
    NaiveTime::parse_from_str(&s.trim().replace('.', ":"), "%H:%M")
        .map_err(|_| format!("'{}' is not a time like 07:00.", s.trim()))
}

pub fn format_slots(slots: &[NaiveTime]) -> String {
    slots
        .iter()
        .map(|t| t.format("%H:%M").to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The instant a local wall-clock time happens. In the autumn DST overlap the
/// first occurrence wins; a time skipped by the spring change happens an hour
/// later, when the clocks have caught up.
fn instant(tz: Tz, date: NaiveDate, t: NaiveTime) -> DateTime<Utc> {
    let local = date.and_time(t);
    match tz.from_local_datetime(&local) {
        LocalResult::Single(x) | LocalResult::Ambiguous(x, _) => x.with_timezone(&Utc),
        LocalResult::None => match tz.from_local_datetime(&(local + Duration::hours(1))) {
            LocalResult::Single(x) | LocalResult::Ambiguous(x, _) => x.with_timezone(&Utc),
            LocalResult::None => Utc.from_utc_datetime(&local),
        },
    }
}

/// When `day` begins in `tz`: at midnight, or later where the clocks skip it.
pub fn start_of_day(tz: Tz, day: NaiveDate) -> DateTime<Utc> {
    instant(tz, day, NaiveTime::MIN)
}

/// A local date and time as a browser's `datetime-local` field sends it
/// (`2027-01-08T09:00`, seconds optional), as an instant in `tz`.
pub fn parse_local(s: &str, tz: Tz) -> Result<DateTime<Utc>, String> {
    let s = s.trim();
    let local = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S"))
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M"))
        .ok()
        // Timestamps are stored with four digits for the year.
        .filter(|l| (2000..=9998).contains(&l.year()))
        .ok_or("That isn't a date and time.")?;
    Ok(instant(tz, local.date(), local.time()))
}

/// Slot instants on the local days around `at`, sorted.
fn candidates(at: DateTime<Utc>, slots: &[NaiveTime], tz: Tz) -> Vec<DateTime<Utc>> {
    let today = at.with_timezone(&tz).date_naive();
    let mut v: Vec<DateTime<Utc>> = (-1..=1)
        .filter_map(|d| today.checked_add_signed(Duration::days(d)))
        .flat_map(|day| slots.iter().map(move |t| instant(tz, day, *t)))
        .collect();
    v.sort();
    v
}

/// The first slot at or after `at`.
pub fn next_slot(at: DateTime<Utc>, slots: &[NaiveTime], tz: Tz) -> DateTime<Utc> {
    assert!(!slots.is_empty(), "no delivery slots");
    candidates(at, slots, tz)
        .into_iter()
        .find(|s| *s >= at)
        // At least one slot tomorrow is always after `at`.
        .expect("a slot within two days")
}

/// The latest slot at or before `at`.
pub fn last_slot(at: DateTime<Utc>, slots: &[NaiveTime], tz: Tz) -> DateTime<Utc> {
    assert!(!slots.is_empty(), "no delivery slots");
    candidates(at, slots, tz)
        .into_iter()
        .rev()
        .find(|s| *s <= at)
        .expect("a slot within two days")
}

/// When a post sent at `sent_at` will be delivered.
pub fn delivery_time(
    sent_at: DateTime<Utc>,
    hold: Duration,
    slots: &[NaiveTime],
    tz: Tz,
) -> DateTime<Utc> {
    next_slot(sent_at + hold, slots, tz)
}

/// The latest `sent_at` that is due for delivery at `now`.
pub fn delivery_cutoff(
    now: DateTime<Utc>,
    hold: Duration,
    slots: &[NaiveTime],
    tz: Tz,
) -> DateTime<Utc> {
    last_slot(now, slots, tz) - hold
}

/// Weekly digests go out on the Monday run.
pub fn is_weekly_day(at: DateTime<Utc>, tz: Tz) -> bool {
    at.with_timezone(&tz).weekday() == chrono::Weekday::Mon
}

/// Whether the digest at `at` is the weekly one too: on Mondays, and when no
/// digest has gone out since before a Monday, as after an outage.
pub fn is_weekly_due(last: Option<DateTime<Utc>>, at: DateTime<Utc>, tz: Tz) -> bool {
    let day = |t: DateTime<Utc>| t.with_timezone(&tz).date_naive();
    match last {
        None => is_weekly_day(at, tz),
        Some(last) => {
            let since_monday = i64::from(day(at).weekday().num_days_from_monday());
            day(last) < day(at) - Duration::days(since_monday)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Europe::Helsinki;

    fn hel(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Helsinki
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .single()
            .unwrap()
            .with_timezone(&Utc)
    }

    fn slots() -> Vec<NaiveTime> {
        parse_slots("07:00, 18:00").unwrap()
    }

    #[test]
    fn local_times_from_the_browser() {
        assert_eq!(
            parse_local("2026-12-25T09:00", Helsinki),
            Ok(hel(2026, 12, 25, 9, 0))
        );
        assert_eq!(
            parse_local("2026-12-25T09:00:00", Helsinki),
            Ok(hel(2026, 12, 25, 9, 0))
        );
        assert_eq!(
            parse_local("2026-12-25 09:00", Helsinki),
            Ok(hel(2026, 12, 25, 9, 0))
        );
        assert!(parse_local("tomorrow", Helsinki).is_err());
        assert!(parse_local("2026-02-30T09:00", Helsinki).is_err());
        // Skipped by the spring change: an hour later.
        assert_eq!(
            parse_local("2027-03-28T03:30", Helsinki),
            Ok(hel(2027, 3, 28, 4, 30))
        );
    }

    #[test]
    fn parses_and_formats() {
        assert_eq!(
            format_slots(&parse_slots("18:00 7:00,07:00").unwrap()),
            "07:00, 18:00"
        );
        assert!(parse_slots("").is_err());
        assert!(parse_slots("25:00").is_err());
        assert!(parse_slots("1:00,2:00,3:00,4:00,5:00").is_err());
        assert!(parse_time("noon").unwrap_err().contains("noon"));
    }

    #[test]
    fn the_design_doc_example() {
        // Sent at 17:50 with a 30 min hold: misses 18:00, goes next morning.
        let hold = Duration::minutes(30);
        let d = delivery_time(hel(2026, 12, 19, 17, 50), hold, &slots(), Helsinki);
        assert_eq!(d, hel(2026, 12, 20, 7, 0));
        // Sent at 17:30 exactly: just makes it.
        let d = delivery_time(hel(2026, 12, 19, 17, 30), hold, &slots(), Helsinki);
        assert_eq!(d, hel(2026, 12, 19, 18, 0));
        // After the evening slot: next morning.
        let d = delivery_time(hel(2026, 12, 19, 23, 0), hold, &slots(), Helsinki);
        assert_eq!(d, hel(2026, 12, 20, 7, 0));
    }

    #[test]
    fn cutoff_matches_delivery_time() {
        let hold = Duration::minutes(30);
        let s = slots();
        // For many send times, the post is due exactly from its delivery time on.
        let start = hel(2026, 12, 19, 0, 0);
        for m in (0..48 * 60).step_by(7) {
            let sent = start + Duration::minutes(m);
            let at = delivery_time(sent, hold, &s, Helsinki);
            assert!(
                sent <= delivery_cutoff(at, hold, &s, Helsinki),
                "due at {at}"
            );
            let before = at - Duration::seconds(1);
            assert!(
                sent > delivery_cutoff(before, hold, &s, Helsinki),
                "early at {before}"
            );
        }
    }

    #[test]
    fn last_and_next_slot() {
        let s = slots();
        assert_eq!(
            last_slot(hel(2026, 12, 19, 7, 0), &s, Helsinki),
            hel(2026, 12, 19, 7, 0)
        );
        assert_eq!(
            last_slot(hel(2026, 12, 19, 6, 59), &s, Helsinki),
            hel(2026, 12, 18, 18, 0)
        );
        assert_eq!(
            next_slot(hel(2026, 12, 19, 18, 1), &s, Helsinki),
            hel(2026, 12, 20, 7, 0)
        );
    }

    #[test]
    fn daylight_saving_changes() {
        // 2027-03-28 03:00 local does not exist in Helsinki (clocks jump 03->04).
        let s = parse_slots("03:30").unwrap();
        let d = next_slot(hel(2027, 3, 28, 0, 0), &s, Helsinki);
        assert_eq!(d, hel(2027, 3, 28, 4, 30));
        // 2026-10-25 03:30 happens twice; the first one counts.
        let first = Helsinki
            .with_ymd_and_hms(2026, 10, 25, 3, 30, 0)
            .earliest()
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(next_slot(hel(2026, 10, 25, 0, 0), &s, Helsinki), first);
    }

    #[test]
    fn weekly_day_is_local_monday() {
        // Monday 00:30 in Helsinki is still Sunday in UTC.
        assert!(is_weekly_day(hel(2026, 12, 21, 0, 30), Helsinki));
        assert!(!is_weekly_day(hel(2026, 12, 20, 23, 30), Helsinki));
        // 21 December is a Monday.
        let at = |d| hel(2026, 12, d, 7, 0);
        for (last, now, weekly) in [
            (Some(20), 21, true),
            (Some(21), 22, false),
            (Some(20), 22, true),
            (Some(19), 20, false),
            (Some(13), 20, true),
            (Some(21), 28, true),
            (None, 21, true),
            (None, 22, false),
        ] {
            assert_eq!(
                is_weekly_due(last.map(at), at(now), Helsinki),
                weekly,
                "{last:?} {now}"
            );
        }
    }

    #[test]
    fn times_and_dates_as_they_are_typed() {
        for t in ["7:00", "07:00", "7.00", " 07.00 "] {
            assert_eq!(
                parse_time(t).unwrap(),
                NaiveTime::from_hms_opt(7, 0, 0).unwrap()
            );
        }
        for t in ["", "7", "24:00", "7:60", "7,00", "seven"] {
            assert!(parse_time(t).is_err(), "{t}");
        }
        assert_eq!(parse_slots("7.00, 18.30").unwrap().len(), 2);
        let day = |year: &str| parse_local(&format!("{year}-01-08T09:00"), Helsinki);
        assert!(day("2027").is_ok() && day("9998").is_ok());
        // These can't be stored as timestamps that sort and parse.
        for year in ["0000", "-001", "+12026", "12026", "1999", "9999"] {
            assert!(day(year).is_err(), "{year}");
        }
    }

    #[test]
    fn a_day_without_a_midnight_begins_when_the_clocks_have_moved() {
        let tz = chrono_tz::America::Santiago;
        for (day, hour) in [(4, 0), (5, 1), (6, 0)] {
            let day = NaiveDate::from_ymd_opt(2027, 9, day).unwrap();
            let start = start_of_day(tz, day).with_timezone(&tz);
            assert_eq!(start.date_naive(), day);
            assert_eq!(start.time(), NaiveTime::from_hms_opt(hour, 0, 0).unwrap());
        }
    }
}
