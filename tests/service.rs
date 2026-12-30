//! The forum's rules, end to end through the service layer.

mod common;

use chrono::Duration;
use common::{h, h_instant, hel};
use slowpost::service::settings::{self, Settings};
use slowpost::service::uploads::{self, Kind};
use slowpost::service::{AppError, auth, boards, digest, members, posts};

// ---------------------------------------------------------------- joining and signing in

#[tokio::test]
async fn joining_by_invite_confirms_the_address_first() {
    let h = h().await;
    let admin = h.admin().await;
    assert!(admin.is_admin());
    assert_eq!(admin.invited_by, None);
    h.mail.take();

    let (_, raw) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
        .await
        .unwrap();
    auth::start_join(&h.app, &raw, "Anna@Example.org", "  Anna ", h.now())
        .await
        .unwrap();
    // Nobody has joined yet: the address isn't confirmed.
    assert!(
        members::by_email(&h.app, "anna@example.org")
            .await
            .unwrap()
            .is_none()
    );
    let mail = h.mail.take();
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0].to, "anna@example.org");
    assert!(mail[0].subject.contains("Confirm"));
    let token = mail[0]
        .text
        .lines()
        .find(|l| l.contains("/login/"))
        .unwrap()
        .trim()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();

    let s = auth::redeem(&h.app, &token, h.now()).await.unwrap();
    let anna = members::get(&h.app, s.member_id).await.unwrap();
    assert_eq!(anna.display_name, "Anna");
    assert_eq!(anna.invited_by, Some(admin.id));
    assert_eq!(anna.role, "member");

    // The invite and the link are both spent.
    assert!(auth::check_invite(&h.app, &raw, h.now()).await.is_err());
    assert!(auth::redeem(&h.app, &token, h.now()).await.is_err());
    let err = auth::start_join(&h.app, &raw, "b@example.org", "B", h.now())
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Forbidden(_)));
}

#[tokio::test]
async fn invites_expire_and_can_be_revoked() {
    let h = h().await;
    let admin = h.admin().await;
    let (_, raw) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
        .await
        .unwrap();
    h.advance(Duration::days(8));
    assert!(auth::check_invite(&h.app, &raw, h.now()).await.is_err());

    let (inv, raw) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
        .await
        .unwrap();
    assert_eq!(
        auth::open_invites(&h.app, &admin, h.now())
            .await
            .unwrap()
            .len(),
        1
    );
    // Someone starts joining, then the invite is revoked before they confirm.
    auth::start_join(&h.app, &raw, "late@example.org", "Late", h.now())
        .await
        .unwrap();
    let token = h.last_link_token();
    auth::revoke_invite(&h.app, &admin, inv.id, h.now())
        .await
        .unwrap();
    assert!(auth::redeem(&h.app, &token, h.now()).await.is_err());
    assert!(
        auth::open_invites(&h.app, &admin, h.now())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn invite_rules() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    // Only admins make admins.
    assert!(
        auth::create_invite(&h.app, Some(&anna), "admin", h.now())
            .await
            .is_err()
    );
    // An existing member's address can't join again.
    let (_, raw) = auth::create_invite(&h.app, Some(&anna), "member", h.now())
        .await
        .unwrap();
    auth::start_join(&h.app, &raw, "anna@example.org", "Anna 2", h.now())
        .await
        .unwrap();
    let mail = h.mail.take().pop().unwrap();
    assert_eq!(mail.to, "anna@example.org");
    assert!(mail.text.contains("a member there already") && mail.text.contains("/login\n"));
    // A quota limits open invites for members, not admins.
    let s = Settings {
        invite_quota: 1,
        ..Default::default()
    };
    settings::save(&h.app, &s).await.unwrap();
    let err = auth::create_invite(&h.app, Some(&anna), "member", h.now())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("open invite"));
    for _ in 0..3 {
        auth::create_invite(&h.app, Some(&admin), "member", h.now())
            .await
            .unwrap();
    }
    // Bad input is reported, not stored.
    let (_, raw) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
        .await
        .unwrap();
    assert!(
        auth::start_join(&h.app, &raw, "not-an-email", "X", h.now())
            .await
            .is_err()
    );
    assert!(
        auth::start_join(&h.app, &raw, "x@example.org", " ", h.now())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn sign_in_links() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    h.mail.take();

    // Unknown addresses get the same answer and no email.
    auth::request_login(&h.app, "nobody@example.org", h.now())
        .await
        .unwrap();
    assert!(h.mail.take().is_empty());
    assert!(
        auth::request_login(&h.app, "nonsense", h.now())
            .await
            .is_err()
    );

    auth::request_login(&h.app, "ANNA@example.org", h.now())
        .await
        .unwrap();
    let token = h.last_link_token();
    let s = auth::redeem(&h.app, &token, h.now()).await.unwrap();
    assert_eq!(s.member_id, anna.id);
    assert!(!s.joined);
    assert_eq!(
        auth::session(&h.app, &s.raw_id, h.now())
            .await
            .unwrap()
            .unwrap()
            .id,
        anna.id
    );

    // Links expire after 20 minutes.
    auth::request_login(&h.app, "anna@example.org", h.now())
        .await
        .unwrap();
    let late = h.last_link_token();
    h.advance(Duration::minutes(21));
    assert!(auth::redeem(&h.app, &late, h.now()).await.is_err());

    // Suspension ends sessions and blocks new ones.
    h.mail.take();
    members::set_status(&h.app, &admin, anna.id, "suspended")
        .await
        .unwrap();
    assert!(
        auth::session(&h.app, &s.raw_id, h.now())
            .await
            .unwrap()
            .is_none()
    );
    auth::request_login(&h.app, "anna@example.org", h.now())
        .await
        .unwrap();
    assert!(h.mail.take().is_empty());

    auth::logout(&h.app, &s.raw_id).await.unwrap();
    auth::cleanup(&h.app, h.now()).await.unwrap();
}

#[tokio::test]
async fn sessions_expire_unless_used() {
    let h = h().await;
    let admin = h.admin().await;
    auth::request_login(&h.app, &admin.email, h.now())
        .await
        .unwrap();
    let s = auth::redeem(&h.app, &h.last_link_token(), h.now())
        .await
        .unwrap();
    h.advance(Duration::days(80));
    assert!(
        auth::session(&h.app, &s.raw_id, h.now())
            .await
            .unwrap()
            .is_some()
    );
    h.advance(Duration::days(80)); // used 80 days ago: still inside the renewed 90
    assert!(
        auth::session(&h.app, &s.raw_id, h.now())
            .await
            .unwrap()
            .is_some()
    );
    h.advance(Duration::days(91));
    assert!(
        auth::session(&h.app, &s.raw_id, h.now())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn admin_safeguards() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    assert!(
        members::set_status(&h.app, &anna, admin.id, "removed")
            .await
            .is_err()
    );
    assert!(
        members::set_status(&h.app, &admin, admin.id, "removed")
            .await
            .is_err()
    );
    assert!(
        members::set_role(&h.app, &admin, admin.id, "member")
            .await
            .is_err()
    );
    members::set_role(&h.app, &admin, anna.id, "admin")
        .await
        .unwrap();
    members::set_role(&h.app, &admin, admin.id, "member")
        .await
        .unwrap();
    let anna = h.reload(&anna).await;
    assert!(
        members::set_status(&h.app, &anna, admin.id, "bogus")
            .await
            .is_err()
    );
    members::set_status(&h.app, &anna, admin.id, "removed")
        .await
        .unwrap();

    let tree = auth::invite_tree(&h.app).await.unwrap();
    assert_eq!(tree[0].0.id, admin.id);
    assert_eq!(tree[1].0.id, anna.id);
    assert_eq!(tree[1].1, vec![admin.id]);
}

#[tokio::test]
async fn profiles() {
    let h = h().await;
    let admin = h.admin().await;
    let m = members::update_profile(&h.app, &admin, " Ada  L ", "Hi\r\nthere", "weekly")
        .await
        .unwrap();
    assert_eq!(
        (m.display_name.as_str(), m.bio.as_str(), m.digest.as_str()),
        ("Ada L", "Hi\nthere", "weekly")
    );
    assert!(
        members::update_profile(&h.app, &admin, "Ada", "", "hourly")
            .await
            .is_err()
    );
    assert!(
        members::update_profile(&h.app, &admin, "", "", "off")
            .await
            .is_err()
    );
}

// ---------------------------------------------------------------- boards

#[tokio::test]
async fn boards_are_managed_by_admins() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    assert!(boards::create(&h.app, &anna, "Mine", "").await.is_err());
    let a = h.board(&admin, "Ruoka & juoma").await;
    let b = boards::create(&h.app, &admin, "Ruoka juoma", "dup slug")
        .await
        .unwrap();
    assert_eq!(a.slug, "ruoka-juoma");
    assert_eq!(b.slug, "ruoka-juoma-2");
    let c = h.board(&admin, "🎲").await;
    assert_eq!(c.slug, "board");
    assert!(boards::create(&h.app, &admin, "  ", "").await.is_err());

    boards::shift(&h.app, &admin, c.id, true).await.unwrap();
    let order: Vec<i64> = boards::list(&h.app)
        .await
        .unwrap()
        .iter()
        .map(|b| b.id)
        .collect();
    assert_eq!(order, vec![a.id, c.id, b.id]);
    boards::shift(&h.app, &admin, a.id, true).await.unwrap(); // already first
    boards::update(&h.app, &admin, a.id, "Food", "Eating", "")
        .await
        .unwrap();
    let a2 = boards::by_slug(&h.app, "ruoka-juoma").await.unwrap();
    assert_eq!(
        (a2.name.as_str(), a2.description.as_str()),
        ("Food", "Eating")
    );

    posts::new_thread(&h.app, &anna, a.id, "Soup", "Recipes?", true, h.now())
        .await
        .unwrap();
    assert!(boards::delete(&h.app, &admin, a.id).await.is_err());
    boards::delete(&h.app, &admin, b.id).await.unwrap();
    assert_eq!(boards::list(&h.app).await.unwrap().len(), 2);
}

// ---------------------------------------------------------------- slowness

#[tokio::test]
async fn posts_arrive_at_the_next_slot_after_the_hold() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ville = h.join(Some(&admin), "Ville", "member").await;
    let board = h.board(&admin, "General").await;

    h.set(hel(2026, 12, 19, 17, 50));
    let (thread, post) =
        posts::new_thread(&h.app, &anna, board.id, "Hello", "First!", true, h.now())
            .await
            .unwrap();
    assert_eq!(post.status, "waiting");
    let eta = posts::delivery_eta(&h.app, &anna, h.now()).await.unwrap();
    assert_eq!(eta, hel(2026, 12, 20, 7, 0), "17:50 misses the 18:00 slot");

    // Ville can't see it; Anna sees it as waiting.
    assert!(posts::thread_page(&h.app, &ville, thread.id).await.is_err());
    let tp = posts::thread_page(&h.app, &anna, thread.id).await.unwrap();
    assert!(tp.posts.is_empty());
    assert_eq!(tp.waiting.len(), 1);
    assert_eq!(tp.waiting[0].1, hel(2026, 12, 20, 7, 0));

    h.set(hel(2026, 12, 19, 18, 0));
    assert_eq!(h.deliver().await, 0);
    // Still editable while waiting, without an "edited" mark.
    let p = posts::edit(
        &h.app,
        &anna,
        post.id,
        Some("Hello all"),
        "First, edited quietly",
        h.now(),
    )
    .await
    .unwrap();
    assert_eq!(p.edited_at, None);

    h.set(hel(2026, 12, 20, 7, 0));
    assert_eq!(h.deliver().await, 1);
    assert_eq!(h.deliver().await, 0, "delivery is idempotent");
    let tp = posts::thread_page(&h.app, &ville, thread.id).await.unwrap();
    assert_eq!(tp.thread.title, "Hello all");
    assert_eq!(tp.posts.len(), 1);
    assert_eq!(tp.posts[0].post.body_md, "First, edited quietly");
    assert_eq!(tp.posts[0].post.seq, Some(1));

    // Typo fixes in the first minutes after delivery aren't marked; later
    // edits are.
    h.advance(Duration::minutes(4));
    let p = posts::edit(&h.app, &anna, post.id, None, "First, fixed", h.now())
        .await
        .unwrap();
    assert!(p.edited_at.is_none());
    h.advance(Duration::minutes(2));
    let p = posts::edit(&h.app, &anna, post.id, None, "First, edited later", h.now())
        .await
        .unwrap();
    assert!(p.edited_at.is_some());
    // Saving the same text again isn't an edit.
    let again = posts::edit(&h.app, &anna, post.id, None, "First, edited later", h.now())
        .await
        .unwrap();
    assert_eq!(again.edited_at, p.edited_at);
    assert!(
        posts::edit(&h.app, &ville, post.id, None, "mine now", h.now())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_missed_slot_is_caught_up() {
    let h = h().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    h.set(hel(2026, 12, 19, 10, 0));
    posts::new_thread(&h.app, &admin, board.id, "T", "x", true, h.now())
        .await
        .unwrap();
    // The server was down from 17:00 until 23:00.
    h.set(hel(2026, 12, 19, 23, 0));
    assert_eq!(h.deliver().await, 1);
}

#[tokio::test]
async fn delivery_order_follows_sending_not_drafting() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &admin, board.id, "T", "opening", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;

    // Anna drafts first but sends second.
    let anna_draft = posts::save_reply(&h.app, &anna, t.id, "drafted early", h.now())
        .await
        .unwrap();
    h.advance(Duration::minutes(5));
    let admin_reply = posts::save_reply(&h.app, &admin, t.id, "drafted late", h.now())
        .await
        .unwrap();
    posts::send(&h.app, &admin, admin_reply.id, h.now())
        .await
        .unwrap();
    h.advance(Duration::minutes(5));
    posts::send(&h.app, &anna, anna_draft.id, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 20, 7, 0));
    assert_eq!(h.deliver().await, 2);

    let tp = posts::thread_page(&h.app, &anna, t.id).await.unwrap();
    let bodies: Vec<&str> = tp.posts.iter().map(|v| v.post.body_md.as_str()).collect();
    assert_eq!(bodies, ["opening", "drafted late", "drafted early"]);
}

#[tokio::test]
async fn withdrawing_and_drafts() {
    let h = h().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &admin, board.id, "T", "opening", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;

    let d = posts::save_reply(&h.app, &admin, t.id, "first try", h.now())
        .await
        .unwrap();
    // Saving again updates the same draft.
    let d2 = posts::save_reply(&h.app, &admin, t.id, "second try", h.now())
        .await
        .unwrap();
    assert_eq!(d.id, d2.id);
    assert!(posts::send(&h.app, &admin, d.id, h.now()).await.is_ok());
    assert!(
        posts::send(&h.app, &admin, d.id, h.now()).await.is_err(),
        "already sent"
    );

    // A new draft starts while the first waits; withdrawing merges them.
    let other = posts::save_reply(&h.app, &admin, t.id, "an afterthought", h.now())
        .await
        .unwrap();
    let merged = posts::withdraw(&h.app, &admin, d.id).await.unwrap();
    assert_eq!(merged.id, other.id);
    assert_eq!(merged.body_md, "an afterthought\n\nsecond try");
    assert!(posts::get_post(&h.app, d.id).await.is_err());

    // Withdrawing with no other draft simply makes it a draft again.
    posts::send(&h.app, &admin, merged.id, h.now())
        .await
        .unwrap();
    let back = posts::withdraw(&h.app, &admin, merged.id).await.unwrap();
    assert_eq!(
        (back.id, back.status.as_str(), back.sent_at.as_deref()),
        (merged.id, "draft", None)
    );
    assert!(
        posts::withdraw(&h.app, &admin, back.id).await.is_err(),
        "not waiting"
    );

    // Empty drafts can't be sent; discarding a reply keeps the thread.
    let empty = posts::save_reply(&h.app, &admin, t.id, "  ", h.now())
        .await
        .unwrap();
    assert!(
        posts::send(&h.app, &admin, empty.id, h.now())
            .await
            .is_err()
    );
    assert_eq!(
        posts::discard_draft(&h.app, &admin, empty.id)
            .await
            .unwrap(),
        Some(t.id)
    );
}

#[tokio::test]
async fn new_thread_drafts() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let (t, p) = posts::new_thread(
        &h.app,
        &anna,
        board.id,
        "Idea",
        "half a thought",
        false,
        h.now(),
    )
    .await
    .unwrap();
    assert_eq!(p.status, "draft");
    // Drafts are private and can't be replied to.
    assert!(posts::thread_page(&h.app, &admin, t.id).await.is_err());
    assert!(
        posts::save_reply(&h.app, &admin, t.id, "hi", h.now())
            .await
            .is_err()
    );
    let (rows, _) = posts::board_threads(&h.app, &admin, board.id, 0)
        .await
        .unwrap();
    assert!(rows.is_empty());
    let (rows, _) = posts::board_threads(&h.app, &anna, board.id, 0)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let q = posts::my_queue(&h.app, &anna).await.unwrap();
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].eta, None);
    assert_eq!(posts::queue_counts(&h.app, &anna).await.unwrap(), (1, 0));
    assert!(
        posts::new_thread(&h.app, &anna, board.id, "", "x", true, h.now())
            .await
            .is_err()
    );
    assert!(
        posts::new_thread(&h.app, &anna, 999, "T", "x", true, h.now())
            .await
            .is_err()
    );

    // Discarding the only draft removes the thread.
    assert_eq!(
        posts::discard_draft(&h.app, &anna, p.id).await.unwrap(),
        None
    );
    assert!(posts::get_thread(&h.app, t.id).await.is_err());
}

#[tokio::test]
async fn posts_per_thread_per_day() {
    let h = h().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let s = Settings {
        posts_per_thread_per_day: 1,
        ..Default::default()
    };
    settings::save(&h.app, &s).await.unwrap();
    h.set(hel(2026, 12, 19, 9, 0));
    let (t, _) = posts::new_thread(&h.app, &admin, board.id, "T", "opening", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;
    let d = posts::save_reply(&h.app, &admin, t.id, "again today", h.now())
        .await
        .unwrap();
    let err = posts::send(&h.app, &admin, d.id, h.now())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("per thread per day"));
    // After local midnight it's a new day.
    h.set(hel(2026, 12, 20, 0, 5));
    posts::send(&h.app, &admin, d.id, h.now()).await.unwrap();
}

#[tokio::test]
async fn a_post_sent_for_later_counts_on_its_own_day() {
    let h = h().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let s = Settings {
        posts_per_thread_per_day: 1,
        ..Default::default()
    };
    settings::save(&h.app, &s).await.unwrap();
    h.set(hel(2026, 12, 19, 9, 0));
    let (t, _) = posts::new_thread(&h.app, &admin, board.id, "T", "opening", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 20, 18, 0));
    h.deliver().await;
    let send = async |not_before: Option<chrono::DateTime<chrono::Utc>>| {
        let d = posts::save_reply(&h.app, &admin, t.id, "more", h.now())
            .await
            .unwrap();
        posts::send_at(&h.app, &admin, d.id, not_before, h.now())
            .await
            .map_err(|e| e.to_string())
    };
    let friday = hel(2026, 12, 25, 8, 0);
    send(Some(friday)).await.unwrap();
    // Another for that day is one too many, whenever it's written.
    let err = send(Some(hel(2026, 12, 25, 23, 30))).await.unwrap_err();
    assert!(err.contains("choose another day"), "{err}");
    h.set(hel(2026, 12, 21, 10, 0));
    assert!(send(Some(friday)).await.is_err());
    // It doesn't use up the day it was written on, or the one after its own.
    send(None).await.unwrap();
    assert!(send(None).await.unwrap_err().contains("send it tomorrow"));
    send(Some(hel(2026, 12, 26, 0, 0))).await.unwrap();
    // On the day itself it counts, delivered or not.
    h.set(hel(2026, 12, 25, 7, 0));
    assert!(send(None).await.is_err());
    h.set(hel(2026, 12, 25, 21, 0));
    h.deliver().await;
    assert!(send(None).await.is_err());
}

#[tokio::test]
async fn admin_announcements_skip_the_queue() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let (t, p) = posts::new_thread(
        &h.app,
        &admin,
        board.id,
        "Server moves tonight",
        "Down 22–23.",
        true,
        h.now(),
    )
    .await
    .unwrap();
    let (_, ap) = posts::new_thread(&h.app, &anna, board.id, "Me too", "x", true, h.now())
        .await
        .unwrap();
    assert!(
        posts::deliver_now(&h.app, &anna, ap.id, h.now())
            .await
            .is_err()
    );
    assert!(
        posts::deliver_now(&h.app, &admin, ap.id, h.now())
            .await
            .is_err(),
        "only their own"
    );
    posts::deliver_now(&h.app, &admin, p.id, h.now())
        .await
        .unwrap();
    assert_eq!(
        posts::thread_page(&h.app, &anna, t.id)
            .await
            .unwrap()
            .posts
            .len(),
        1
    );
    assert!(
        posts::deliver_now(&h.app, &admin, p.id, h.now())
            .await
            .is_err(),
        "not waiting any more"
    );
}

// ---------------------------------------------------------------- reading

#[tokio::test]
async fn new_since_last_visit() {
    let h = h().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let (t, _) = posts::new_thread(&h.app, &admin, board.id, "Welcome", "Hi all", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;

    let u = posts::unread(&h.app, &anna).await.unwrap();
    assert_eq!(u.len(), 1);
    assert!(u[0].is_new_thread);
    assert_eq!(u[0].authors, vec!["Admin".to_string()]);
    // Your own posts are never news to you.
    assert!(posts::unread(&h.app, &admin).await.unwrap().is_empty());

    let tp = posts::thread_page(&h.app, &anna, t.id).await.unwrap();
    assert_eq!(tp.first_unread_id, Some(tp.posts[0].post.id));
    assert!(
        posts::unread(&h.app, &anna).await.unwrap().is_empty(),
        "reading marks it read"
    );

    // Two replies later, Anna resumes at the first one.
    let ville = h.join(Some(&admin), "Ville", "member").await;
    for (m, text) in [(&admin, "one"), (&ville, "two")] {
        let d = posts::save_reply(&h.app, m, t.id, text, h.now())
            .await
            .unwrap();
        posts::send(&h.app, m, d.id, h.now()).await.unwrap();
    }
    h.set(hel(2026, 12, 20, 7, 0));
    h.deliver().await;
    let u = posts::unread(&h.app, &anna).await.unwrap();
    assert_eq!(u[0].new_posts, 2);
    assert!(!u[0].is_new_thread);
    assert_eq!(u[0].authors, vec!["Admin".to_string(), "Ville".to_string()]);
    let tp = posts::thread_page(&h.app, &anna, t.id).await.unwrap();
    assert_eq!(tp.first_unread_id, Some(tp.posts[1].post.id));
    let (rows, more) = posts::board_threads(&h.app, &anna, board.id, 0)
        .await
        .unwrap();
    assert!(!rows[0].unread() && !more);
    assert_eq!(rows[0].last_post.as_ref().unwrap().0, "Ville");

    // A newcomer doesn't start with a backlog.
    let late = h.join(Some(&admin), "Late", "member").await;
    assert!(posts::unread(&h.app, &late).await.unwrap().is_empty());

    // Mark everything read.
    let d = posts::save_reply(&h.app, &admin, t.id, "three", h.now())
        .await
        .unwrap();
    posts::send(&h.app, &admin, d.id, h.now()).await.unwrap();
    h.set(hel(2026, 12, 20, 18, 0));
    h.deliver().await;
    assert_eq!(posts::unread(&h.app, &late).await.unwrap().len(), 1);
    let list = posts::unread(&h.app, &late).await.unwrap();
    assert!(
        posts::mark_listed_read(&h.app, &late, &[list[0].last_unread_seq])
            .await
            .unwrap()
    );
    assert!(posts::unread(&h.app, &late).await.unwrap().is_empty());
}

#[tokio::test]
async fn deleted_last_post_still_bounds_the_listed_thread() {
    let h = common::h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let (thread, _) = posts::new_thread(&h.app, &anna, board.id, "T", "First", true, h.now())
        .await
        .unwrap();
    let reply = posts::save_reply(&h.app, &anna, thread.id, "Last", h.now())
        .await
        .unwrap();
    posts::send(&h.app, &anna, reply.id, h.now()).await.unwrap();
    let list = posts::unread(&h.app, &admin).await.unwrap();
    assert_eq!(list[0].new_posts, 2);

    posts::delete(&h.app, &anna, reply.id).await.unwrap();
    assert!(
        posts::mark_listed_read(&h.app, &admin, &[list[0].last_unread_seq])
            .await
            .unwrap()
    );
    assert!(posts::unread(&h.app, &admin).await.unwrap().is_empty());
}

#[tokio::test]
async fn deleting_posts() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let (t, p) = posts::new_thread(&h.app, &anna, board.id, "T", "regrettable", true, h.now())
        .await
        .unwrap();
    assert!(
        posts::delete(&h.app, &anna, p.id).await.is_err(),
        "withdraw it instead"
    );
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;
    let ville = h.join(Some(&admin), "Ville", "member").await;
    assert!(posts::delete(&h.app, &ville, p.id).await.is_err());
    posts::delete(&h.app, &anna, p.id).await.unwrap();
    posts::delete(&h.app, &anna, p.id).await.unwrap(); // twice is fine
    let tp = posts::thread_page(&h.app, &admin, t.id).await.unwrap();
    assert_eq!(tp.posts[0].post.status, "deleted");
    assert_eq!(tp.posts[0].post.body_md, "");
    assert!(
        posts::edit(&h.app, &anna, p.id, None, "back", h.now())
            .await
            .is_err()
    );

    // Removing a member's posts at their request.
    let d = posts::save_reply(&h.app, &anna, t.id, "a draft", h.now())
        .await
        .unwrap();
    let (t2, _) = posts::new_thread(&h.app, &anna, board.id, "Second", "kept?", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 20, 7, 0));
    h.deliver().await;
    let (t3, _) = posts::new_thread(&h.app, &anna, board.id, "Unsent", "x", false, h.now())
        .await
        .unwrap();
    assert!(posts::delete_all_by(&h.app, &anna, anna.id).await.is_err());
    assert_eq!(
        posts::delete_all_by(&h.app, &admin, anna.id).await.unwrap(),
        3
    );
    assert!(posts::get_post(&h.app, d.id).await.is_err());
    assert!(
        posts::get_thread(&h.app, t3.id).await.is_err(),
        "an unsent thread goes entirely"
    );
    let tp = posts::thread_page(&h.app, &admin, t2.id).await.unwrap();
    assert_eq!(tp.posts[0].post.status, "deleted");
}

// ---------------------------------------------------------------- digests

#[tokio::test]
async fn daily_digest_has_unread_posts_in_full() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ville = h.join(Some(&admin), "Ville", "member").await;
    let board = h.board(&admin, "Food").await;
    h.mail.take();

    h.set(hel(2026, 12, 19, 20, 0));
    posts::new_thread(
        &h.app,
        &anna,
        board.id,
        "Soup",
        "Here is **my** recipe.\n\n![pot](/uploads/1)",
        true,
        h.now(),
    )
    .await
    .unwrap();
    // 07:00: the delivery and the digest happen in the same tick.
    h.set(hel(2026, 12, 20, 7, 0));
    slowpost::scheduler::tick(&h.app).await.unwrap();
    let mail = h.mail.take();
    let to: Vec<&str> = mail.iter().map(|e| e.to.as_str()).collect();
    assert!(to.contains(&"ville@example.org"));
    assert!(to.contains(&"admin@example.org"));
    assert!(!to.contains(&"anna@example.org"), "not your own posts");
    let v = mail.iter().find(|e| e.to == "ville@example.org").unwrap();
    assert_eq!(v.subject, "Slowpost: 1 new post in 1 thread");
    assert!(v.text.contains("Here is **my** recipe."));
    assert!(v.text.contains("http://forum.test/t/"));
    let html = v.html.as_ref().unwrap();
    assert!(html.contains("<strong>my</strong>"));
    assert!(html.contains("href=\"http://forum.test/uploads/1\""));
    assert!(!html.contains("<img"));

    // The same run doesn't happen twice.
    slowpost::scheduler::tick(&h.app).await.unwrap();
    assert!(h.mail.take().is_empty());

    // What you've already read on the site isn't mailed again.
    let ville = h.reload(&ville).await;
    let (t, _) = posts::new_thread(&h.app, &anna, board.id, "Bread", "Sourdough", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 20, 18, 0));
    h.deliver().await;
    posts::thread_page(&h.app, &ville, t.id).await.unwrap();
    h.set(hel(2026, 12, 21, 7, 0));
    slowpost::scheduler::tick(&h.app).await.unwrap();
    let mail = h.mail.take();
    assert!(mail.iter().any(|e| e.to == "admin@example.org"));
    assert!(!mail.iter().any(|e| e.to == "ville@example.org"));
}

#[tokio::test]
async fn weekly_and_off_digests() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    members::update_profile(&h.app, &admin, "Admin", "", "weekly")
        .await
        .unwrap();
    members::update_profile(&h.app, &anna, "Anna", "", "off")
        .await
        .unwrap();
    let ville = h.join(Some(&admin), "Ville", "member").await;
    h.mail.take();

    posts::new_thread(
        &h.app,
        &ville,
        board.id,
        "Hi",
        "Saturday post",
        true,
        h.now(),
    )
    .await
    .unwrap();
    // Sunday 07:00: daily members only, and there are none with news.
    h.set(hel(2026, 12, 20, 7, 0));
    slowpost::scheduler::tick(&h.app).await.unwrap();
    assert!(h.mail.take().is_empty());
    // Monday 07:00: the weekly digest.
    h.set(hel(2026, 12, 21, 7, 0));
    slowpost::scheduler::tick(&h.app).await.unwrap();
    let mail = h.mail.take();
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0].to, "admin@example.org");
}

#[tokio::test]
async fn a_failed_digest_is_retried_with_the_next_one() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    h.mail.take();
    posts::new_thread(&h.app, &anna, board.id, "One", "first", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 20, 7, 0));
    *h.mail.fail.lock().unwrap() = true;
    slowpost::scheduler::tick(&h.app).await.unwrap();
    *h.mail.fail.lock().unwrap() = false;
    posts::new_thread(&h.app, &anna, board.id, "Two", "second", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 21, 7, 0));
    slowpost::scheduler::tick(&h.app).await.unwrap();
    let mail = h.mail.take();
    assert_eq!(mail.len(), 1);
    assert!(mail[0].text.contains("first") && mail[0].text.contains("second"));
}

#[tokio::test]
async fn huge_digests_are_split() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &anna, board.id, "Long", "start", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;
    for i in 0..digest::MAX_POSTS + 5 {
        let d = posts::save_reply(&h.app, &anna, t.id, &format!("reply {i}"), h.now())
            .await
            .unwrap();
        posts::send(&h.app, &anna, d.id, h.now()).await.unwrap();
    }
    h.set(hel(2026, 12, 20, 7, 0));
    assert_eq!(h.deliver().await, digest::MAX_POSTS + 5);
    let admin_m = h.reload(&admin).await;
    let s = settings::load(&h.app).await.unwrap();
    let (email, upto) = digest::build(&h.app, &admin_m, &s, i64::MAX).await.unwrap();
    let email = email.unwrap();
    assert!(email.text.contains("and 6 more posts on the forum"));
    // The digest covers the first MAX_POSTS; the rest wait for the next one.
    assert_eq!(upto, digest::MAX_POSTS as i64);
}

// ---------------------------------------------------------------- images

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 120, 40]));
    let mut b = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 85)
        .encode_image(&img)
        .unwrap();
    b
}

#[tokio::test]
async fn images_belong_to_posts_and_follow_their_visibility() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Photos").await;
    let (t, p) = posts::new_thread(&h.app, &anna, board.id, "Sunset", "Look", false, h.now())
        .await
        .unwrap();
    let u = uploads::store(
        &h.app,
        &anna,
        Some(p.id),
        jpeg(1200, 800),
        Kind::Post {
            full_quality: false,
        },
        h.now(),
    )
    .await
    .unwrap();
    assert_eq!((u.width, u.height), (1200, 800));
    assert!(h.dir.path().join("uploads").join(&u.path).exists());
    assert!(h.dir.path().join("uploads").join(&u.thumb_path).exists());
    assert!(uploads::can_view(&h.app, &anna, &u).await.unwrap());
    assert!(
        !uploads::can_view(&h.app, &admin, &u).await.unwrap(),
        "not before delivery"
    );
    let (mut file, len, mime) = uploads::open(&h.app, &u, true).await.unwrap();
    let mut bytes = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut file, &mut bytes)
        .await
        .unwrap();
    assert_eq!(bytes.len() as u64, len);
    assert_eq!(mime, "image/jpeg");
    assert_eq!(image::load_from_memory(&bytes).unwrap().width(), 480);

    // Someone else can't attach to Anna's post.
    let err = uploads::store(
        &h.app,
        &admin,
        Some(p.id),
        jpeg(10, 10),
        Kind::Post {
            full_quality: false,
        },
        h.now(),
    )
    .await;
    assert!(err.is_err());

    let body = format!("Look\n\n![](/uploads/{})", u.id);
    posts::edit(&h.app, &anna, p.id, None, &body, h.now())
        .await
        .unwrap();
    posts::send(&h.app, &anna, p.id, h.now()).await.unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;
    assert!(uploads::can_view(&h.app, &admin, &u).await.unwrap());

    // Deleting the post deletes the files.
    posts::delete(&h.app, &anna, p.id).await.unwrap();
    assert!(uploads::get(&h.app, u.id).await.is_err());
    assert!(!h.dir.path().join("uploads").join(&u.path).exists());
    let _ = t;
}

#[tokio::test]
async fn upload_limits_and_avatars() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Photos").await;
    let (_, p) = posts::new_thread(&h.app, &anna, board.id, "T", "x", false, h.now())
        .await
        .unwrap();
    let s = Settings {
        max_upload_mb: 1,
        storage_quota_mb: 1,
        ..Default::default()
    };
    settings::save(&h.app, &s).await.unwrap();

    let big = vec![0xFFu8; 1024 * 1024 + 1];
    let err = uploads::store(
        &h.app,
        &anna,
        Some(p.id),
        big,
        Kind::Post {
            full_quality: false,
        },
        h.now(),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("1 MB limit"));
    let err = uploads::store(
        &h.app,
        &anna,
        Some(p.id),
        b"GIF89a".to_vec(),
        Kind::Post {
            full_quality: false,
        },
        h.now(),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("JPEG"));

    // The quota counts what's stored.
    for _ in 0..40 {
        if uploads::store(
            &h.app,
            &anna,
            Some(p.id),
            jpeg(1500, 1500),
            Kind::Post { full_quality: true },
            h.now(),
        )
        .await
        .is_err()
        {
            break;
        }
    }
    let used = uploads::storage_used(&h.app, Some(anna.id)).await.unwrap();
    assert!(used <= 1024 * 1024, "used {used}");
    let err = uploads::store(
        &h.app,
        &anna,
        Some(p.id),
        jpeg(1500, 1500),
        Kind::Post { full_quality: true },
        h.now(),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("storage"));

    // Avatars: anyone signed in can see them; replacing deletes the old one.
    let a1 = uploads::store(&h.app, &anna, None, jpeg(300, 200), Kind::Avatar, h.now())
        .await
        .unwrap();
    members::set_avatar(&h.app, &anna, Some(a1.id))
        .await
        .unwrap();
    assert!(uploads::can_view(&h.app, &admin, &a1).await.unwrap());
    let anna = h.reload(&anna).await;
    let a2 = uploads::store(&h.app, &anna, None, jpeg(300, 200), Kind::Avatar, h.now())
        .await
        .unwrap();
    members::set_avatar(&h.app, &anna, Some(a2.id))
        .await
        .unwrap();
    assert!(uploads::get(&h.app, a1.id).await.is_err());
    let anna = h.reload(&anna).await;
    members::set_avatar(&h.app, &anna, None).await.unwrap();
    assert!(uploads::get(&h.app, a2.id).await.is_err());
    // An orphan upload nobody uses as an avatar is private.
    let orphan = uploads::store(&h.app, &anna, None, jpeg(30, 20), Kind::Avatar, h.now())
        .await
        .unwrap();
    assert!(!uploads::can_view(&h.app, &admin, &orphan).await.unwrap());
}

/// Lets `n` statements of another future go first. The pool is a fair queue
/// with one connection, so the statements of two futures take turns.
async fn later<T>(h: &common::H, n: usize, f: impl Future<Output = T>) -> T {
    for _ in 0..n {
        sqlx::query("SELECT 1").execute(&h.app.db).await.unwrap();
    }
    f.await
}

#[tokio::test]
async fn a_draft_is_sent_or_discarded_never_both() {
    for n in 0..14 {
        let h = h_instant().await;
        let admin = h.admin().await;
        let board = h.board(&admin, "General").await;
        let (t, _) = posts::new_thread(&h.app, &admin, board.id, "T", "Hi", true, h.now())
            .await
            .unwrap();
        let draft = async || {
            posts::save_reply(&h.app, &admin, t.id, "Me too", h.now())
                .await
                .unwrap()
                .id
        };
        // Sent and discarded.
        let d = draft().await;
        let (sent, gone) = tokio::join!(
            posts::send(&h.app, &admin, d, h.now()),
            later(&h, n, posts::discard_draft(&h.app, &admin, d)),
        );
        let there = posts::get_post(&h.app, d).await.is_ok();
        assert_eq!((sent.is_ok(), gone.is_ok()), (there, !there), "{n}");
        // Sent twice: one of them does it, and its place in the thread stays.
        let d = draft().await;
        let (a, b) = tokio::join!(
            posts::send(&h.app, &admin, d, h.now()),
            later(&h, n, posts::send(&h.app, &admin, d, h.now())),
        );
        assert!(a.is_ok() != b.is_ok(), "{n}: {a:?} {b:?}");
        let newest: i64 = sqlx::query_scalar("SELECT max(seq) FROM posts")
            .fetch_one(&h.app.db)
            .await
            .unwrap();
        assert_eq!(newest, if there { 3 } else { 2 }, "{n}");
        // Saved as it's sent: only a text that was checked goes out. The other
        // page's text may be empty, which a draft can be and a post can't.
        for typed in ["Me", ""] {
            let d = draft().await;
            let (saved, sent) = tokio::join!(
                later(&h, n, posts::edit(&h.app, &admin, d, None, typed, h.now())),
                posts::send(&h.app, &admin, d, h.now()),
            );
            let p = posts::get_post(&h.app, d).await.unwrap();
            let expected = match (saved.is_ok(), sent.is_ok()) {
                (true, true) => ("delivered", "Me"),
                (true, false) => ("draft", typed),
                (false, _) => ("delivered", "Me too"),
            };
            assert_eq!((p.status.as_str(), p.body_md.as_str()), expected, "{n}");
        }
    }
}

#[tokio::test]
async fn a_deleted_post_stays_empty_whoever_saves_it() {
    for n in 0..8 {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let board = h.board(&admin, "General").await;
        let (t, _) = posts::new_thread(&h.app, &admin, board.id, "T", "Hi", true, h.now())
            .await
            .unwrap();
        let (p, _) = posts::reply_now(&h.app, &anna, t.id, "Secret", h.now())
            .await
            .unwrap();
        let (deleted, _) = tokio::join!(
            later(&h, n, posts::delete(&h.app, &admin, p.id)),
            posts::edit(&h.app, &anna, p.id, None, "Secret, edited", h.now()),
        );
        deleted.unwrap();
        let p = posts::get_post(&h.app, p.id).await.unwrap();
        assert_eq!(
            (p.status.as_str(), p.body_md.as_str()),
            ("deleted", ""),
            "{n}"
        );
    }
}

#[tokio::test]
async fn an_address_asked_for_twice_at_once_is_one_address() {
    use slowpost::service::email_tokens::{Kind, get_or_create};
    let h = h().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let ask = || get_or_create(&h.app, &admin, Kind::New(board.id));
    let (a, b) = tokio::join!(ask(), ask());
    assert_eq!(a.unwrap(), b.unwrap());
}

#[tokio::test]
async fn a_post_nobody_has_seen_isnt_there_for_others() {
    use slowpost::service::moderation;
    use slowpost::service::prefs::{self, Mode};
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let board = h.board(&admin, "General").await;
    let (t, draft) = posts::new_thread(&h.app, &anna, board.id, "T", "x", false, h.now())
        .await
        .unwrap();
    for other in [&pekka, &admin] {
        for id in [draft.id, 999] {
            let app = &h.app;
            for r in [
                posts::withdraw(app, other, id).await.map(|_| ()),
                posts::discard_draft(app, other, id).await.map(|_| ()),
                posts::delete(app, other, id).await,
                posts::send(app, other, id, h.now()).await.map(|_| ()),
                posts::edit(app, other, id, None, "y", h.now())
                    .await
                    .map(|_| ()),
            ] {
                assert!(matches!(r, Err(AppError::NotFound)), "{id}: {r:?}");
            }
        }
        for id in [draft.id, 999] {
            let r = posts::deliver_now(&h.app, other, id, h.now()).await;
            assert!(matches!(r, Err(AppError::NotFound)), "{id}: {r:?}");
        }
        for id in [t.id, 999].into_iter().filter(|_| other.is_admin()) {
            for r in [
                moderation::set_locked(&h.app, other, id, true).await,
                posts::admin_update_thread(&h.app, other, id, "T", board.id).await,
            ] {
                assert!(matches!(r, Err(AppError::NotFound)), "{id}: {r:?}");
            }
        }
        for id in [t.id, 999] {
            let r = prefs::set(&h.app, other, id, Mode::Followed).await;
            assert!(matches!(r, Err(AppError::NotFound)), "{id}: {r:?}");
        }
    }
    let err = posts::delete(&h.app, &anna, draft.id).await.unwrap_err();
    assert!(err.to_string().contains("discard it instead"));
}
