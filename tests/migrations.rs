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
