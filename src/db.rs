//! SQLite pool, migrations and timestamp helpers.

use chrono::{DateTime, SecondsFormat, Utc};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// One connection: every write is serialized, which is all a forum of a
/// hundred people needs. Nothing holds the connection across a network call.
/// Other processes write too (a command, Litestream): see `begin`.
pub async fn open(path: &Path) -> anyhow::Result<SqlitePool> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10));
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?;
    MIGRATOR.run(&pool).await?;
    Ok(pool)
}

/// A transaction that reads and then writes. It takes the write lock first
/// and waits for it if another process has it. A plain `BEGIN` takes it at
/// the first write, and SQLite refuses that at once, without waiting, if
/// somebody else has written since the first read.
pub async fn begin(pool: &SqlitePool) -> sqlx::Result<sqlx::Transaction<'static, sqlx::Sqlite>> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

/// The row a statement with `RETURNING` gives, out of `fetch_all`. SQLite
/// hands the row over before it commits, and `fetch_one` stops there: on a
/// full disk it reports a row that was never stored. (In a transaction the
/// commit tells.)
pub fn returned<T>(rows: Vec<T>) -> sqlx::Result<T> {
    rows.into_iter().next().ok_or(sqlx::Error::RowNotFound)
}

/// A fresh, migrated in-memory database (tests).
pub async fn memory() -> anyhow::Result<SqlitePool> {
    let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(opts)
        .await?;
    MIGRATOR.run(&pool).await?;
    Ok(pool)
}

/// Fixed-width RFC 3339 in UTC, so text order is time order.
pub fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Micros, true)
}

pub fn parse_ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or_else(|e| panic!("bad timestamp in database '{s}': {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn timestamps_sort_as_text() {
        let a = Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap();
        let b = a + chrono::Duration::milliseconds(1);
        assert_eq!(ts(a), "2026-01-02T03:04:05.000000Z");
        assert!(ts(a) < ts(b));
        assert_eq!(parse_ts(&ts(b)), b);
    }

    #[tokio::test]
    async fn migrations_apply_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let pool = open(&dir.path().join("forum.db")).await.unwrap();
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(mode, "wal");
    }

    #[tokio::test]
    async fn a_write_by_another_process_never_breaks_a_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let (forum, command) = (open(&path).await.unwrap(), open(&path).await.unwrap());
        let write = "INSERT INTO settings (key, value) VALUES ('a', '1')
                     ON CONFLICT (key) DO UPDATE SET value = value || '1'";
        let mut tx = begin(&forum).await.unwrap();
        sqlx::query("SELECT count(*) FROM settings")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let theirs = tokio::spawn(async move { sqlx::query(write).execute(&command).await });
        tokio::time::sleep(Duration::from_millis(200)).await;
        sqlx::query(write).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        theirs.await.unwrap().unwrap();
        let value: String = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'a'")
            .fetch_one(&forum)
            .await
            .unwrap();
        assert_eq!(value, "11", "both were kept");
    }

    #[tokio::test]
    async fn a_row_that_wasnt_stored_isnt_returned() {
        let db = memory().await.unwrap();
        // Checked at the commit, after the row was handed over.
        sqlx::query(
            "CREATE TABLE late (id INTEGER PRIMARY KEY,
             parent INTEGER REFERENCES late (id) DEFERRABLE INITIALLY DEFERRED)",
        )
        .execute(&db)
        .await
        .unwrap();
        let insert = "INSERT INTO late (parent) VALUES (99) RETURNING id";
        let one: sqlx::Result<i64> = sqlx::query_scalar(insert).fetch_one(&db).await;
        let all = sqlx::query_scalar::<_, i64>(insert).fetch_all(&db).await;
        println!("fetch_one: {one:?}");
        assert!(all.and_then(returned).is_err());
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM late")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(n, 0);
    }
}
