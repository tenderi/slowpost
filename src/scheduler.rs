//! The background loop inside the binary: delivers waiting posts when their
//! slot comes, sends digests, reminds inviters of unused invites, and tidies
//! expired links and unused images. No cron, no queue.

use crate::service::{App, auth, digest, health, posts, uploads};
use std::time::Duration;

pub const TICK: Duration = Duration::from_secs(20);

/// One tick, remembered for the health page.
pub async fn tick(app: &App) -> anyhow::Result<()> {
    let result = work(app).await;
    app.jobs.background.record(&result, app.now());
    result
}

/// One tick's work. Delivery runs before the digest, so posts delivered at
/// the digest's own time are in it.
async fn work(app: &App) -> anyhow::Result<()> {
    let now = app.now();
    let delivered = posts::deliver_due(app, now).await?;
    if delivered > 0 {
        tracing::info!("delivered {delivered} post(s)");
    }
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

pub async fn run(app: App) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        if let Err(e) = tick(&app).await {
            tracing::error!("scheduler tick failed: {e:#}");
        }
    }
}
