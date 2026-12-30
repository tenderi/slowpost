//! Emails sent in the background: letting the ones on their way finish when
//! the program stops, and what a run has to remember while the program lives.

use chrono::{DateTime, Duration, Utc};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// Emails on their way, or requests. When the program is told to stop it
/// begins no more emails, and waits a moment for these.
#[derive(Clone, Default)]
pub struct Outbox {
    busy: Arc<watch::Sender<usize>>,
    stopping: Arc<AtomicBool>,
}

/// Counts as an email on its way until it's dropped.
pub struct Busy(Arc<watch::Sender<usize>>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

impl Outbox {
    /// For an email someone is waiting for: it goes out even now.
    pub fn enter(&self) -> Busy {
        self.busy.send_modify(|n| *n += 1);
        Busy(self.busy.clone())
    }

    /// For the next email of many. None once the program is stopping: the
    /// rest go out after the next start.
    pub fn begin(&self) -> Option<Busy> {
        let busy = self.enter();
        (!self.stopping()).then_some(busy)
    }

    pub fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Returns when no email is on its way.
    pub async fn empty(&self) {
        let _ = self.busy.subscribe().wait_for(|n| *n == 0).await;
    }
}

/// The wait after a member's first failed email. It doubles each time.
const RETRY: Duration = Duration::minutes(5);
const RETRY_MOST: Duration = Duration::hours(6);

#[derive(Default)]
struct Place {
    sent: i64,
    failures: u32,
    retry_at: Option<DateTime<Utc>>,
}

/// Where one kind of email is with each member. The place that counts is in
/// the database. This is for when it can't be written to, as on a full disk:
/// nobody may get the same email again every 20 seconds.
#[derive(Default)]
pub struct Run(Mutex<HashMap<i64, Place>>);

impl Run {
    /// The seq up to which the member has been told in this run of the
    /// program, or `known`, their place in the database, if that's further.
    pub fn since(&self, member: i64, known: i64) -> i64 {
        let places = self.0.lock().unwrap();
        places.get(&member).map_or(known, |p| p.sent.max(known))
    }

    pub fn sent(&self, member: i64, seq: i64) {
        let place = Place {
            sent: seq,
            ..Default::default()
        };
        self.0.lock().unwrap().insert(member, place);
    }

    pub fn failed(&self, member: i64, now: DateTime<Utc>) {
        let mut places = self.0.lock().unwrap();
        let p = places.entry(member).or_default();
        let wait = (RETRY * 2_i32.pow(p.failures.min(10))).min(RETRY_MOST);
        p.failures += 1;
        p.retry_at = Some(now + wait);
    }

    /// Whether it's too early to try again.
    pub fn waits(&self, member: i64, now: DateTime<Utc>) -> bool {
        let places = self.0.lock().unwrap();
        (places.get(&member).and_then(|p| p.retry_at)).is_some_and(|t| now < t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stopping_waits_for_emails_on_their_way() {
        let outbox = Outbox::default();
        outbox.empty().await;
        let first = outbox.begin().expect("not stopping yet");
        outbox.stop();
        assert!(outbox.begin().is_none(), "no more of many");
        let asked_for = outbox.enter();
        drop(first);
        let wait = std::time::Duration::from_millis(20);
        assert!(tokio::time::timeout(wait, outbox.empty()).await.is_err());
        drop(asked_for);
        outbox.empty().await;
    }

    #[test]
    fn a_failure_is_tried_again_later_and_later() {
        let run = Run::default();
        let t0 = DateTime::UNIX_EPOCH;
        assert!(!run.waits(1, t0));
        for minutes in [5, 10, 20, 40, 80, 160, 320, 360, 360] {
            run.failed(1, t0);
            assert!(run.waits(1, t0 + Duration::minutes(minutes - 1)));
            assert!(!run.waits(1, t0 + Duration::minutes(minutes)));
        }
        assert!(!run.waits(2, t0), "each member has their own wait");
        run.sent(1, 7);
        assert!(!run.waits(1, t0));
        assert_eq!((run.since(1, 3), run.since(1, 9)), (7, 9));
    }
}
