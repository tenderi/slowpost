//! The background loop inside the binary: delivers waiting posts when their
//! slot comes, sends digests, reminds inviters of unused invites, and tidies
//! expired links and unused images. No cron, no queue.

use crate::service::health::{Job, Jobs};
use crate::service::{App, auth, digest, health, posts, uploads};
use std::time::Duration;

pub const TICK: Duration = Duration::from_secs(20);

/// Delivers the posts whose time has come.
pub async fn deliver(app: &App) -> anyhow::Result<()> {
    let result = posts::deliver_due(app, app.now()).await;
    if let Ok(n @ 1..) = result {
        tracing::info!("delivered {n} post(s)");
    }
    let result = result.map(|_| ()).map_err(Into::into);
    app.jobs.deliveries.record(&result, app.now());
    result
}

/// One tick, remembered for the health page.
pub async fn tick(app: &App) -> anyhow::Result<()> {
    let result = work(app).await;
    app.jobs.background.record(&result, app.now());
    result
}

/// One tick's work. Delivery runs before the digest, so posts delivered at
/// the digest's own time are in it.
async fn work(app: &App) -> anyhow::Result<()> {
    deliver(app).await?;
    let now = app.now();
    let followed = digest::send_followed(app, now).await?;
    if followed > 0 {
        tracing::info!("sent {followed} follow email(s)");
    }
    if let Some(n) = digest::run_if_due(app, now).await? {
        tracing::info!("digest run: {n} email(s) sent");
    }
    let reminded = auth::remind_unused_invites(app, now).await?;
    if reminded > 0 {
        tracing::info!("sent {reminded} invite reminder(s)");
    }
    auth::cleanup(app, now).await?;
    uploads::clean_stored_once(app).await?;
    let pruned = uploads::prune_if_due(app, now).await?;
    if pruned > 0 {
        tracing::info!("deleted {pruned} unused image(s)");
    }
    health::mark(app, now).await?;
    Ok(())
}

/// Does one round of a job on a task of its own, so that a panic in it ends
/// the round and not the job: the next round comes all the same. The work
/// records how it went; a panic is recorded here.
pub async fn guarded(
    app: &App,
    job: fn(&Jobs) -> &Job,
    what: &str,
    work: impl Future<Output = anyhow::Result<()>> + Send + 'static,
) {
    match tokio::spawn(work).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::error!("{what} failed: {e:#}"),
        Err(e) => {
            tracing::error!("{what} crashed: {e}");
            let crashed: anyhow::Result<()> = Err(anyhow::anyhow!("it crashed"));
            job(&app.jobs).record(&crashed, app.now());
        }
    }
}

/// Runs for as long as the program does. Deliveries also have a loop of their
/// own: a tick can take minutes when the mail server is slow, and posts don't
/// wait for emails.
pub async fn run(app: App, every: Duration) {
    let interval = || {
        let mut i = tokio::time::interval(every);
        i.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        i
    };
    let deliveries = async {
        let mut interval = interval();
        loop {
            interval.tick().await;
            let round = app.clone();
            let work = async move { deliver(&round).await };
            guarded(&app, |j| &j.deliveries, "delivering posts", work).await;
        }
    };
    let ticks = async {
        let mut interval = interval();
        loop {
            interval.tick().await;
            let round = app.clone();
            let work = async move { tick(&round).await };
            guarded(&app, |j| &j.background, "scheduler tick", work).await;
        }
    };
    tokio::join!(deliveries, ticks);
}
