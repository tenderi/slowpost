//! Live forums hold real posts, so a migration on `main` is final.

use slowpost::db::MIGRATOR;
use std::collections::BTreeMap;

/// sqlx refuses to start on a database whose applied migrations have
/// changed. `tests/released-migrations.sha384` pins each one, in
/// `sha384sum` format: add a line for a new migration, never edit an old one.
#[test]
fn released_migrations_never_change() {
    let mut pinned: BTreeMap<i64, &str> = BTreeMap::new();
    for line in include_str!("released-migrations.sha384").lines() {
        let (sum, file) = line.split_once("  ").expect("checksum, two spaces, file");
        let version = file.split('_').next().unwrap().parse().unwrap();
        assert!(pinned.insert(version, sum).is_none(), "{file} listed twice");
    }
    for m in MIGRATOR.iter() {
        let sum: String = m.checksum.iter().map(|b| format!("{b:02x}")).collect();
        match pinned.remove(&m.version) {
            Some(p) => assert_eq!(
                p, sum,
                "migration {} changed. If it is on main, live databases have run it: \
                 restore it and put the change in a new migration.",
                m.version
            ),
            None => panic!(
                "migration {} is not pinned. Once it is final, run in migrations/: \
                 sha384sum {:04}_*.sql >> ../tests/released-migrations.sha384",
                m.version, m.version
            ),
        }
    }
    assert!(
        pinned.is_empty(),
        "released migrations are missing: {:?}",
        pinned.keys()
    );
}

/// Image numbers go on past any that may have been deleted before 0016, and
/// the members' pictures stay.
#[tokio::test]
async fn image_numbers_go_on_after_the_ones_in_use() {
    use sqlx::Connection;
    for (images, next) in [("", 1), ("(7), (57)", 1058)] {
        let mut db = sqlx::SqliteConnection::connect(":memory:").await.unwrap();
        for m in MIGRATOR.iter().filter(|m| m.version < 16) {
            sqlx::raw_sql(m.sql.clone()).execute(&mut db).await.unwrap();
        }
        let add = |id: &str| {
            format!(
                "INSERT INTO uploads (id, owner_id, path, thumb_path, mime, thumb_mime, width, height, bytes, created_at)
                 SELECT {id}, 1, '', '', '', '', 1, 1, 1, ''"
            )
        };
        sqlx::raw_sql("INSERT INTO members (id, email, display_name, created_at) VALUES (1, 'a@example.org', 'Anna', '')")
            .execute(&mut db)
            .await
            .unwrap();
        if !images.is_empty() {
            let old = add("column1") + &format!(" FROM (VALUES {images})");
            let old = old + "; UPDATE members SET avatar_upload_id = 57";
            sqlx::raw_sql(sqlx::AssertSqlSafe(old))
                .execute(&mut db)
                .await
                .unwrap();
        }
        let new = MIGRATOR.iter().find(|m| m.version == 16).unwrap();
        sqlx::raw_sql(new.sql.clone())
            .execute(&mut db)
            .await
            .unwrap();
        for n in [next, next + 1] {
            let given = add("(SELECT value + 1 FROM counters WHERE name = 'uploads')");
            sqlx::raw_sql(sqlx::AssertSqlSafe(given))
                .execute(&mut db)
                .await
                .unwrap();
            let id: i64 = sqlx::query_scalar("SELECT MAX(id) FROM uploads")
                .fetch_one(&mut db)
                .await
                .unwrap();
            assert_eq!(id, n);
            // Deleted at once: the next one is still another number.
            sqlx::raw_sql("DELETE FROM uploads WHERE id = (SELECT MAX(id) FROM uploads)")
                .execute(&mut db)
                .await
                .unwrap();
        }
        let picture: Option<i64> = sqlx::query_scalar("SELECT avatar_upload_id FROM members")
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(picture, (!images.is_empty()).then_some(57));
    }
}
