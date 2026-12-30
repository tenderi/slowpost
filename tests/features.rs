//! Search, mute and follow, email in and out, accounts, export.

mod common;

use chrono::Duration;
use common::{H, h, h_instant, h_mail, hel};
use slowpost::service::mail::FakeMailer;
use slowpost::service::members::Member;
use slowpost::service::prefs::{self, Mode};
use slowpost::service::{
    App, AppError, Email, Mailer, auth, digest, email_tokens, export, inbound, members, moderation,
    posts, search, uploads,
};

/// A delivered thread by `by`; the clock ends just after its delivery.
async fn thread(h: &H, by: &Member, board: i64, title: &str, body: &str) -> i64 {
    let (t, _) = posts::new_thread(&h.app, by, board, title, body, true, h.now())
        .await
        .unwrap();
    let eta = posts::delivery_eta(&h.app, by, h.now()).await.unwrap();
    h.set(eta + Duration::minutes(1));
    h.deliver().await;
    t.id
}

async fn reply(h: &H, by: &Member, thread: i64, body: &str) -> i64 {
    let d = posts::save_reply(&h.app, by, thread, body, h.now())
        .await
        .unwrap();
    posts::send(&h.app, by, d.id, h.now()).await.unwrap();
    d.id
}

/// Moves to the next slot after now and delivers.
async fn next_delivery(h: &H) {
    h.advance(Duration::hours(13));
    h.deliver().await;
}

// ---------------------------------------------------------------- search

#[tokio::test]
async fn search_finds_delivered_posts_only() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "Kitchen").await;
    let t = thread(
        &h,
        &admin,
        b.id,
        "Soup night",
        "We'll make **kahvi** and lentil soup.",
    )
    .await;
    // Waiting and draft text isn't searchable yet.
    reply(&h, &anna, t, "Secret lentil trick").await;

    let (hits, more) = search::posts(&h.app, &anna, "lentil", Default::default(), 0)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(!more);
    assert_eq!(hits[0].thread_title, "Soup night");
    assert!(hits[0].snippet.contains("\u{2}lentil\u{3}"));
    // Prefixes and diacritics.
    assert_eq!(
        search::posts(&h.app, &anna, "kahv", Default::default(), 0)
            .await
            .unwrap()
            .0
            .len(),
        1
    );
    assert_eq!(
        search::posts(&h.app, &anna, "\"'*", Default::default(), 0)
            .await
            .unwrap()
            .0
            .len(),
        0
    );

    next_delivery(&h).await;
    assert_eq!(
        search::posts(&h.app, &anna, "lentil", Default::default(), 0)
            .await
            .unwrap()
            .0
            .len(),
        2
    );
    // Edits and deletions reach the index.
    let first = posts::first_post_id(&h.app, t).await.unwrap().unwrap();
    posts::edit(&h.app, &admin, first, None, "Just bread.", h.now())
        .await
        .unwrap();
    assert_eq!(
        search::posts(&h.app, &anna, "lentil", Default::default(), 0)
            .await
            .unwrap()
            .0
            .len(),
        1
    );
    assert_eq!(
        search::titles(&h.app, "soup", Default::default())
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        search::titles(&h.app, "%", Default::default())
            .await
            .unwrap()
            .len(),
        0
    );
}

// ---------------------------------------------------------------- mute and follow

#[tokio::test]
async fn muted_threads_leave_new_and_the_digest() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let t1 = thread(&h, &admin, b.id, "Football", "Who won?").await;
    let _t2 = thread(&h, &admin, b.id, "Books", "Reading anything?").await;
    let anna = h.reload(&anna).await;
    assert_eq!(posts::unread(&h.app, &anna).await.unwrap().len(), 2);

    prefs::set(&h.app, &anna, t1, Mode::Muted).await.unwrap();
    assert_eq!(prefs::get(&h.app, &anna, t1).await.unwrap(), Mode::Muted);
    let unread = posts::unread(&h.app, &anna).await.unwrap();
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].thread.title, "Books");
    let ov = posts::overview(&h.app, &anna).await.unwrap();
    assert_eq!(ov.unread_by_board.get(&b.id), Some(&1));

    h.mail.take();
    h.set(hel(2026, 12, 20, 7, 0));
    digest::run_if_due(&h.app, h.now()).await.unwrap();
    let mail = h.mail.take();
    let to_anna: Vec<_> = mail.iter().filter(|e| e.to == anna.email).collect();
    assert_eq!(to_anna.len(), 1);
    assert!(to_anna[0].text.contains("Books"));
    assert!(!to_anna[0].text.contains("Football"));
    assert!(to_anna[0].unsubscribe.is_some());

    prefs::set(&h.app, &anna, t1, Mode::Normal).await.unwrap();
    assert_eq!(posts::unread(&h.app, &anna).await.unwrap().len(), 2);
}

#[tokio::test]
async fn following_emails_each_delivery_and_skips_the_digest() {
    let h = h_mail().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let t = thread(&h, &admin, b.id, "Trip", "Where to?").await;
    // The opening post was delivered before following: no email for it.
    digest::send_followed(&h.app, h.now()).await.unwrap();
    prefs::set(&h.app, &anna, t, Mode::Followed).await.unwrap();
    h.mail.take();
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 0);

    reply(&h, &admin, t, "The coast.").await;
    reply(&h, &anna, t, "Yes!").await;
    next_delivery(&h).await;
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 1);
    let mail = h.mail.take();
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0].to, anna.email);
    assert!(mail[0].subject.starts_with("Re: Trip"));
    assert!(mail[0].text.contains("The coast."));
    assert!(!mail[0].text.contains("Yes!"), "not your own posts");
    let reply_to = mail[0].reply_to.clone().expect("a reply address");
    assert!(reply_to.starts_with("forum+") && reply_to.ends_with("@example.org"));
    // Nothing new: nothing sent.
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 0);

    // Followed threads stay out of the digest.
    h.set(hel(2026, 12, 21, 7, 0));
    digest::run_if_due(&h.app, h.now()).await.unwrap();
    assert!(h.mail.take().iter().all(|e| e.to != anna.email));
}

#[tokio::test]
async fn one_click_unsubscribe() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let t = thread(&h, &admin, b.id, "Trip", "Where to?").await;
    prefs::set(&h.app, &anna, t, Mode::Followed).await.unwrap();
    let url = email_tokens::unsubscribe_url(&h.app, &anna).await.unwrap();
    let token = url.rsplit('/').next().unwrap();
    assert_eq!(
        url,
        email_tokens::unsubscribe_url(&h.app, &anna).await.unwrap()
    );
    assert!(digest::unsubscribe(&h.app, "nope").await.unwrap().is_none());
    let m = digest::unsubscribe(&h.app, token).await.unwrap().unwrap();
    assert_eq!(m.digest, "off");
    assert_eq!(prefs::get(&h.app, &anna, t).await.unwrap(), Mode::Normal);
}

// ---------------------------------------------------------------- email in

fn raw_email(from: &str, to: &str, subject: &str, body: &str) -> Vec<u8> {
    format!(
        "From: Someone <{from}>\r\nTo: {to}\r\nSubject: {subject}\r\nMessage-ID: <x@y>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}"
    )
    .into_bytes()
}

#[tokio::test]
async fn replies_by_email_become_waiting_posts() {
    let h = h_mail().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let t = thread(&h, &admin, b.id, "Trip", "Where to?").await;
    let addr = email_tokens::reply_address(&h.app, &anna, t)
        .await
        .unwrap()
        .unwrap();
    h.mail.take();

    let msg = raw_email(
        "ANNA@example.org",
        &addr,
        "Re: Trip",
        "The north shore.\r\n\r\nOn Sat, 19 Dec 2026 at 18:00, Forum <forum@example.org> wrote:\r\n> Where to?\r\n",
    );
    let out = inbound::process(&h.app, &msg, h.now()).await.unwrap();
    let inbound::Outcome::Posted { post_id } = out else {
        panic!("{out:?}")
    };
    let p = posts::get_post(&h.app, post_id).await.unwrap();
    assert_eq!(p.status, "waiting");
    assert_eq!(p.author_id, anna.id);
    assert_eq!(p.body_md, "The north shore.");
    let mail = h.mail.take();
    assert_eq!(mail.len(), 1);
    assert!(mail[0].subject.starts_with("Received"));

    // Someone else using Anna's address: ignored, and nobody is told.
    let forged = raw_email("mallory@example.org", &addr, "Re: Trip", "Hi");
    assert!(matches!(
        inbound::process(&h.app, &forged, h.now()).await.unwrap(),
        inbound::Outcome::Ignored(_)
    ));
    // Out-of-office replies are ignored.
    let auto = format!(
        "From: anna@example.org\r\nTo: {addr}\r\nSubject: Away\r\nAuto-Submitted: auto-replied\r\n\r\nI'm away."
    );
    assert!(matches!(
        inbound::process(&h.app, auto.as_bytes(), h.now())
            .await
            .unwrap(),
        inbound::Outcome::Ignored(_)
    ));
    // An empty reply is refused with a reason.
    let empty = raw_email("anna@example.org", &addr, "Re: Trip", "> just a quote\r\n");
    assert!(matches!(
        inbound::process(&h.app, &empty, h.now()).await.unwrap(),
        inbound::Outcome::Refused(_)
    ));
    assert!(h.mail.take()[0].subject.starts_with("Not posted"));
    assert!(h.mail.take().is_empty());
}

#[tokio::test]
async fn new_threads_by_email() {
    let h = h_mail().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "General").await;
    let addr = email_tokens::board_address(&h.app, &admin, b.id)
        .await
        .unwrap()
        .unwrap();
    let msg = raw_email(
        "admin@example.org",
        &addr,
        "Fwd: Sauna on Friday",
        "Who's in?\r\n-- \r\nAdmin",
    );
    let inbound::Outcome::Posted { post_id } =
        inbound::process(&h.app, &msg, h.now()).await.unwrap()
    else {
        panic!()
    };
    let p = posts::get_post(&h.app, post_id).await.unwrap();
    let t = posts::get_thread(&h.app, p.thread_id).await.unwrap();
    assert_eq!(t.title, "Sauna on Friday");
    assert_eq!(p.body_md, "Who's in?");
    assert_eq!(p.status, "waiting");

    let untitled = raw_email("admin@example.org", &addr, "", "Body");
    assert!(matches!(
        inbound::process(&h.app, &untitled, h.now()).await.unwrap(),
        inbound::Outcome::Refused(_)
    ));
}

#[tokio::test]
async fn without_incoming_mail_there_are_no_addresses() {
    let h = h().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "General").await;
    assert!(
        email_tokens::board_address(&h.app, &admin, b.id)
            .await
            .unwrap()
            .is_none()
    );
}

// ---------------------------------------------------------------- accounts

#[tokio::test]
async fn sign_in_emails_are_rate_limited() {
    let h = h().await;
    let admin = h.admin().await;
    h.mail.take();
    for _ in 0..8 {
        auth::request_login(&h.app, &admin.email, h.now())
            .await
            .unwrap();
    }
    assert_eq!(h.mail.take().len(), auth::LOGIN_RATE_MAX as usize);
    h.advance(Duration::minutes(61));
    auth::request_login(&h.app, &admin.email, h.now())
        .await
        .unwrap();
    assert_eq!(h.mail.take().len(), 1);
}

#[tokio::test]
async fn changing_your_address_needs_the_new_one_confirmed() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    h.mail.take();
    // Whose an address is isn't told to whoever asks, but to its owner.
    auth::request_email_change(&h.app, &anna, &admin.email, h.now())
        .await
        .unwrap();
    let mail = h.mail.take();
    assert_eq!((mail[0].to.as_str(), mail.len()), ("anna@example.org", 2));
    assert_eq!(mail[1].to, admin.email);
    assert!(mail[1].text.contains("nothing changed"));
    assert!(!mail[1].text.contains("/email/") && !mail[1].text.contains("Anna"));
    // The address of someone who has left can't be used either, and only the
    // email says so.
    let left = h.join(Some(&admin), "Left", "member").await;
    members::leave(&h.app, &left, false).await.unwrap();
    h.mail.take();
    auth::request_email_change(&h.app, &anna, &left.email, h.now())
        .await
        .unwrap();
    assert_eq!(h.mail.take()[1].to, left.email);
    // Nor does a mail server that is down tell one address from another.
    h.advance(Duration::minutes(61));
    *h.mail.fail.lock().unwrap() = true;
    let mut answers = Vec::new();
    for to in [&admin.email, &left.email, "nobody@example.org"] {
        let asked = auth::request_email_change(&h.app, &anna, to, h.now()).await;
        answers.push(format!("{:?}", asked.unwrap_err()));
    }
    assert!(answers.iter().all(|a| *a == answers[0]), "{answers:?}");
    *h.mail.fail.lock().unwrap() = false;
    h.advance(Duration::minutes(61));
    auth::request_email_change(&h.app, &anna, "anna.new@example.org", h.now())
        .await
        .unwrap();
    let mail = h.mail.take();
    // The current address hears of it while it can still be stopped, but
    // isn't told the new one: someone else may be reading that mailbox.
    assert_eq!(mail[0].to, "anna@example.org");
    assert!(mail[0].text.contains("Sign out everywhere"));
    assert!(!mail[0].text.contains("anna.new") && !mail[0].text.contains("/email/"));
    assert_eq!(mail[1].to, "anna.new@example.org");
    let token = mail[1]
        .text
        .lines()
        .find(|l| l.contains("/email/"))
        .unwrap()
        .trim()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    // Not usable as a sign-in link.
    assert!(auth::redeem(&h.app, &token, h.now()).await.is_err());
    let m = auth::confirm_email_change(&h.app, &token, h.now())
        .await
        .unwrap();
    assert_eq!(m.email, "anna.new@example.org");
    // The old address is told.
    let told = h.mail.take().remove(0);
    assert_eq!(told.to, "anna@example.org");
    assert!(!told.text.contains("anna.new"));
    assert!(
        auth::confirm_email_change(&h.app, &token, h.now())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_new_address_cancels_links_sent_to_the_old_one() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let link = |h: &common::H| {
        let text = h.mail.take().pop().unwrap().text;
        let line = text.lines().find(|l| l.contains("http")).unwrap();
        line.trim().rsplit('/').next().unwrap().to_string()
    };
    h.mail.take();
    auth::request_login(&h.app, &anna.email, h.now())
        .await
        .unwrap();
    let old_login = link(&h);
    auth::request_email_change(&h.app, &anna, "other@example.org", h.now())
        .await
        .unwrap();
    let other_change = link(&h);
    auth::request_email_change(&h.app, &anna, "new@example.org", h.now())
        .await
        .unwrap();
    let change = link(&h);
    auth::request_login(&h.app, &admin.email, h.now())
        .await
        .unwrap();
    let admins = link(&h);

    auth::confirm_email_change(&h.app, &change, h.now())
        .await
        .unwrap();
    assert!(auth::redeem(&h.app, &old_login, h.now()).await.is_err());
    assert!(
        auth::confirm_email_change(&h.app, &other_change, h.now())
            .await
            .is_err()
    );
    let m = members::get(&h.app, anna.id).await.unwrap();
    assert_eq!(m.email, "new@example.org");
    // Someone else's link still works.
    assert!(auth::redeem(&h.app, &admins, h.now()).await.is_ok());
}

/// The link in the newest email that has one to `path`.
fn mailed_token(h: &H, path: &str) -> String {
    let mail = h.mail.take();
    let text = &mail.iter().rfind(|m| m.text.contains(path)).unwrap().text;
    let rest = text.split(path).nth(1).unwrap();
    rest.split_whitespace().next().unwrap().to_string()
}

#[tokio::test]
async fn losing_access_ends_a_waiting_address_change() {
    for how in ["sign out everywhere", "suspended", "removed"] {
        let h = h().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        auth::request_email_change(&h.app, &anna, "other@example.org", h.now())
            .await
            .unwrap();
        let change = mailed_token(&h, "/email/");
        auth::request_login(&h.app, &anna.email, h.now())
            .await
            .unwrap();
        let login = mailed_token(&h, "/login/");
        if how == "sign out everywhere" {
            auth::logout_everywhere(&h.app, &anna).await.unwrap();
        } else {
            // Letting them back in doesn't bring the links back.
            for status in [how, "active"] {
                members::set_status(&h.app, &admin, anna.id, status)
                    .await
                    .unwrap();
            }
        }
        let r = auth::confirm_email_change(&h.app, &change, h.now()).await;
        assert!(r.is_err(), "{how}");
        assert!(auth::redeem(&h.app, &login, h.now()).await.is_err());
        assert_eq!(h.reload(&anna).await.email, "anna@example.org", "{how}");
    }
}

#[tokio::test]
async fn a_new_address_ends_the_old_ones_posting_addresses() {
    let h = h_mail().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Books").await;
    let t = thread(&h, &admin, board.id, "Club", "Hello").await;
    let old = email_tokens::reply_address(&h.app, &anna, t).await.unwrap();
    assert!(old.is_some());
    auth::request_email_change(&h.app, &anna, "new@example.org", h.now())
        .await
        .unwrap();
    let change = mailed_token(&h, "/email/");
    let anna = auth::confirm_email_change(&h.app, &change, h.now())
        .await
        .unwrap();
    let new = email_tokens::reply_address(&h.app, &anna, t).await.unwrap();
    assert!(new.is_some() && new != old);
}

#[tokio::test]
async fn a_demoted_admins_open_invites_make_no_admins() {
    let h = h().await;
    let admin = h.admin().await;
    let inka = h.join(Some(&admin), "Inka", "admin").await;
    let (_, makes_admin) = auth::create_invite(&h.app, Some(&inka), "admin", h.now())
        .await
        .unwrap();
    let (_, ordinary) = auth::create_invite(&h.app, Some(&inka), "member", h.now())
        .await
        .unwrap();
    members::set_role(&h.app, &admin, inka.id, "member")
        .await
        .unwrap();
    let check = async |raw: &str| auth::check_invite(&h.app, raw, h.now()).await.is_ok();
    assert!(!check(&makes_admin).await);
    assert!(check(&ordinary).await, "a member may still invite");
}

#[tokio::test]
async fn admins_acting_at_once_leave_one_admin() {
    for how in ["suspend", "demote", "leave", "leave and erase"] {
        let h = h().await;
        let a = h.admin().await;
        let b = h.join(Some(&a), "Inka", "admin").await;
        let board = h.board(&a, "Books").await;
        for m in [&a, &b] {
            let t = thread(&h, m, board.id, "Club", "Hello").await;
            prefs::set(&h.app, m, t, Mode::Followed).await.unwrap();
        }
        let step = async |by: &Member, other: &Member| match how {
            "suspend" => members::set_status(&h.app, by, other.id, "suspended").await,
            "demote" => members::set_role(&h.app, by, other.id, "member").await,
            _ => members::leave(&h.app, by, how == "leave and erase").await,
        };
        let (x, y) = tokio::join!(step(&a, &b), step(&b, &a));
        assert!(x.is_ok() != y.is_ok(), "{how}: {x:?} {y:?}");
        let mut left = members::list(&h.app).await.unwrap();
        left.retain(|m| m.is_admin() && m.is_active());
        assert_eq!(left.len(), 1, "{how}");
        // Whoever stays has lost nothing by trying to leave.
        let kept: (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM posts WHERE author_id = ?1 AND body_md = 'Hello'),
                    (SELECT count(*) FROM thread_prefs WHERE member_id = ?1)",
        )
        .bind(left[0].id)
        .fetch_one(&h.app.db)
        .await
        .unwrap();
        assert_eq!(kept, (1, 1), "{how}");
        assert_ne!(left[0].digest, "off", "{how}");
    }
}

/// A suspended admin isn't one the forum could be left without.
#[tokio::test]
async fn the_only_active_admin_can_demote_a_suspended_one() {
    let h = h().await;
    let admin = h.admin().await;
    let inka = h.join(Some(&admin), "Inka", "admin").await;
    for status in ["suspended", "removed"] {
        members::set_status(&h.app, &admin, inka.id, status)
            .await
            .unwrap();
    }
    members::set_role(&h.app, &admin, inka.id, "member")
        .await
        .unwrap();
    let me = members::set_role(&h.app, &admin, admin.id, "member").await;
    assert!(matches!(me, Err(AppError::Invalid(_))));
}

/// The member who sent an image can leave before it has been worked on. The
/// work goes on, so the next image must still wait for its turn.
#[tokio::test(flavor = "multi_thread")]
async fn an_abandoned_image_keeps_its_turn() {
    let h = h().await;
    let admin = h.admin().await;
    let mut image = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut image)
        .encode_image(&image::RgbImage::new(6000, 4000))
        .unwrap();
    let (app, now) = (h.app.clone(), h.now());
    let upload = tokio::spawn(async move {
        uploads::store(&app, &admin, None, image, uploads::Kind::Avatar, now).await
    });
    let permits = &h.app.image_permits;
    while permits.available_permits() == 1 {
        tokio::task::yield_now().await;
    }
    // Let the work begin, then hang up in the middle of it.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    upload.abort();
    assert!(upload.await.unwrap_err().is_cancelled());
    assert_eq!(permits.available_permits(), 0);
    let _next = permits.acquire().await.unwrap();
}

/// Anyone may ask for a challenge, and each request clears the old ones.
#[tokio::test]
async fn clearing_old_challenges_does_not_read_them_all() {
    let h = h().await;
    let plan: Vec<(i64, i64, i64, String)> =
        sqlx::query_as("EXPLAIN QUERY PLAN DELETE FROM webauthn_challenges WHERE expires_at < 'x'")
            .fetch_all(&h.app.db)
            .await
            .unwrap();
    assert!(plan[0].3.starts_with("SEARCH"), "{}", plan[0].3);
}

#[tokio::test]
async fn confirmation_emails_are_limited() {
    let h = h().await;
    let admin = h.admin().await;
    let (_, invite) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
        .await
        .unwrap();
    h.mail.take();
    for i in 0..auth::LOGIN_RATE_MAX + 2 {
        let to = format!("p{i}@example.org");
        let join = auth::start_join(&h.app, &invite, &to, "P", h.now()).await;
        let change = auth::request_email_change(&h.app, &admin, &to, h.now()).await;
        assert_eq!(join.is_ok(), i < auth::LOGIN_RATE_MAX);
        assert_eq!(change.is_ok(), i < auth::LOGIN_RATE_MAX);
    }
    // Each change also tells the current address.
    assert_eq!(h.mail.take().len() as i64, 3 * auth::LOGIN_RATE_MAX);
    h.advance(Duration::minutes(61));
    auth::start_join(&h.app, &invite, "p@example.org", "P", h.now())
        .await
        .unwrap();
}

#[tokio::test]
async fn address_changes_and_sign_in_links_do_not_race() {
    let token = |text: &str| {
        let line = text.lines().find(|l| l.contains("http")).unwrap();
        line.trim().rsplit('/').next().unwrap().to_string()
    };
    // Start the sign-in request at different points of the change.
    for delay in 0..10 {
        let h = h().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        h.mail.take();
        for to in ["one@example.org", "two@example.org"] {
            auth::request_email_change(&h.app, &anna, to, h.now())
                .await
                .unwrap();
        }
        let mut mail = h.mail.take();
        mail.retain(|m| m.text.contains("/email/"));
        let changes: Vec<String> = mail.iter().map(|m| token(&m.text)).collect();
        let login = async {
            for _ in 0..delay {
                slowpost::service::settings::load(&h.app).await.unwrap();
            }
            auth::request_login(&h.app, &anna.email, h.now()).await
        };
        let (a, b, l) = tokio::join!(
            auth::confirm_email_change(&h.app, &changes[0], h.now()),
            auth::confirm_email_change(&h.app, &changes[1], h.now()),
            login,
        );
        l.unwrap();
        assert!(a.is_ok() != b.is_ok(), "exactly one change wins");
        for m in h.mail.take() {
            if m.to == anna.email && m.text.contains("/login/") {
                let r = auth::redeem(&h.app, &token(&m.text), h.now()).await;
                assert!(r.is_err(), "a link to the old mailbox works");
            }
        }
    }
}

#[tokio::test]
async fn the_last_place_in_an_hour_goes_to_one_request() {
    let h = h().await;
    let admin = h.admin().await;
    let (_, invite) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
        .await
        .unwrap();
    h.advance(Duration::minutes(61));
    h.mail.take();
    for i in 0..auth::LOGIN_RATE_MAX - 1 {
        let to = format!("p{i}@example.org");
        auth::start_join(&h.app, &invite, &to, "P", h.now())
            .await
            .unwrap();
        auth::request_email_change(&h.app, &admin, &to, h.now())
            .await
            .unwrap();
        auth::request_login(&h.app, &admin.email, h.now())
            .await
            .unwrap();
    }
    h.mail.take();
    let now = h.now();
    let (a, b) = tokio::join!(
        auth::start_join(&h.app, &invite, "a@example.org", "A", now),
        auth::start_join(&h.app, &invite, "b@example.org", "B", now),
    );
    assert!(a.is_ok() != b.is_ok());
    let (a, b) = tokio::join!(
        auth::request_email_change(&h.app, &admin, "a@example.org", now),
        auth::request_email_change(&h.app, &admin, "b@example.org", now),
    );
    assert!(a.is_ok() != b.is_ok());
    h.mail.take();
    let (a, b) = tokio::join!(
        auth::request_login(&h.app, &admin.email, now),
        auth::request_login(&h.app, &admin.email, now),
    );
    a.unwrap();
    b.unwrap();
    assert_eq!(h.mail.take().len(), 1);

    // The links expire after 20 minutes, but still count for the hour. Only
    // one more comes at a time, so that the member always has a way in.
    for _ in 0..2 {
        h.advance(Duration::minutes(21));
        auth::cleanup(&h.app, h.now()).await.unwrap();
        for sent in [1, 0, 0] {
            auth::request_login(&h.app, &admin.email, h.now())
                .await
                .unwrap();
            assert_eq!(h.mail.take().len(), sent);
        }
    }
    h.advance(Duration::minutes(61));
    auth::cleanup(&h.app, h.now()).await.unwrap();
    auth::request_login(&h.app, &admin.email, h.now())
        .await
        .unwrap();
    assert_eq!(h.mail.take().len(), 1);
}

#[tokio::test]
async fn sign_out_everywhere_and_leaving() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let t = thread(&h, &anna, b.id, "Mine", "My words").await;
    auth::request_login(&h.app, &anna.email, h.now())
        .await
        .unwrap();
    let s = auth::redeem(&h.app, &h.last_link_token(), h.now())
        .await
        .unwrap();
    assert_eq!(
        auth::session_count(&h.app, &anna, h.now()).await.unwrap(),
        2
    );
    auth::logout_everywhere(&h.app, &anna).await.unwrap();
    assert!(
        auth::session(&h.app, &s.raw_id, h.now())
            .await
            .unwrap()
            .is_none()
    );

    // The only admin can't leave.
    assert!(members::leave(&h.app, &admin, false).await.is_err());
    members::leave(&h.app, &anna, true).await.unwrap();
    let gone = h.reload(&anna).await;
    assert_eq!(gone.status, "removed");
    let tp = posts::thread_page(&h.app, &admin, t).await.unwrap();
    assert_eq!(tp.posts[0].post.status, "deleted");
    // Someone who left gets no sign-in link.
    h.mail.take();
    auth::request_login(&h.app, &anna.email, h.now())
        .await
        .unwrap();
    assert!(h.mail.take().is_empty());
}

// ---------------------------------------------------------------- admin and data

#[tokio::test]
async fn admins_rename_and_move_threads() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let a = h.board(&admin, "General").await;
    let b = h.board(&admin, "Kitchen").await;
    let t = thread(&h, &anna, a.id, "soup??", "Recipes").await;
    assert!(matches!(
        posts::admin_update_thread(&h.app, &anna, t, "x", b.id).await,
        Err(AppError::Forbidden(_))
    ));
    posts::admin_update_thread(&h.app, &admin, t, "Soup recipes", b.id)
        .await
        .unwrap();
    let th = posts::get_thread(&h.app, t).await.unwrap();
    assert_eq!(th.title, "Soup recipes");
    assert_eq!(th.board_id, b.id);
}

fn jpeg(w: u32, hh: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, hh, |x, y| image::Rgb([x as u8, y as u8, 90]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

async fn image(h: &H, owner: &Member, post: Option<i64>) -> uploads::Upload {
    let kind = match post {
        Some(_) => uploads::Kind::Post {
            full_quality: false,
        },
        None => uploads::Kind::Avatar,
    };
    uploads::store(&h.app, owner, post, jpeg(40, 30), kind, h.now())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_deleted_images_number_is_never_given_to_another() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "General").await;
    let mut seen = Vec::new();
    for _ in 0..3 {
        let (_, p) = posts::new_thread(&h.app, &admin, b.id, "Photo", "Look", false, h.now())
            .await
            .unwrap();
        let u = image(&h, &admin, Some(p.id)).await;
        let body = format!("![](/uploads/{})", u.id);
        posts::edit(&h.app, &admin, p.id, None, &body, h.now())
            .await
            .unwrap();
        posts::send(&h.app, &admin, p.id, h.now()).await.unwrap();
        posts::delete(&h.app, &admin, p.id).await.unwrap();
        assert!(uploads::get(&h.app, u.id).await.is_err());
        seen.push(u.id);
    }
    // The same for members' pictures.
    let u = image(&h, &admin, None).await;
    uploads::delete(&h.app, u.id).await.unwrap();
    seen.push(u.id);
    seen.push(image(&h, &admin, None).await.id);
    assert!(seen.is_sorted_by(|a, b| a < b), "{seen:?}");
}

/// A text written in one thread and then moved to another takes its images
/// along, though they were added to the first post.
#[tokio::test]
async fn images_follow_the_text_to_another_post() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let bertta = h.join(Some(&admin), "Bertta", "member").await;
    let b = h.board(&admin, "General").await;
    let draft = async |title| {
        let (_, p) = posts::new_thread(&h.app, &anna, b.id, title, "Look", false, h.now())
            .await
            .unwrap();
        p.id
    };
    let write = async |post, text: &str| {
        posts::edit(&h.app, &anna, post, None, text, h.now())
            .await
            .unwrap();
    };
    let send = async |post| {
        posts::send(&h.app, &anna, post, h.now()).await.unwrap();
    };
    let sees = async |id| match uploads::get(&h.app, id).await {
        Ok(u) => uploads::can_view(&h.app, &bertta, &u).await.unwrap(),
        Err(_) => false,
    };
    let exported = async |id: i64| {
        let all = uploads::visible_to_all(&h.app).await.unwrap();
        all.iter().any(|u| u.id == id)
    };

    let (wrong, right) = (draft("Wrong").await, draft("Right").await);
    let u = image(&h, &anna, Some(wrong)).await.id;
    let text = format!("Look\n\n![](/uploads/{u})");
    write(wrong, &text).await;
    write(right, &text).await;
    assert!(!sees(u).await && !exported(u).await, "both are drafts");
    send(right).await;
    assert!(sees(u).await && exported(u).await);
    posts::discard_draft(&h.app, &anna, wrong).await.unwrap();
    assert!(sees(u).await, "gone with the discarded draft");
    // A number that only begins the same is another image.
    let longer = draft("Longer").await;
    write(longer, &format!("![](/uploads/{u}0)")).await;
    send(longer).await;
    // Nobody else's post can show it, or keep it.
    posts::new_thread(&h.app, &admin, b.id, "Quote", &text, true, h.now())
        .await
        .unwrap();
    posts::delete(&h.app, &anna, right).await.unwrap();
    assert!(uploads::get(&h.app, u).await.is_err());

    // A long post split in two: sending the first half leaves the image that
    // was moved to the other.
    let (first, second) = (draft("First").await, draft("Second").await);
    let u = image(&h, &anna, Some(first)).await.id;
    write(second, &format!("![](/uploads/{u})")).await;
    send(first).await;
    h.advance(Duration::hours(25));
    slowpost::scheduler::tick(&h.app).await.unwrap();
    assert!(!sees(u).await, "only a draft shows it");
    send(second).await;
    assert!(sees(u).await && exported(u).await);
    // Taken out of one of two posts that show it, it stays in the other.
    let third = draft("Third").await;
    write(third, &format!("![](/uploads/{u})")).await;
    send(third).await;
    write(second, "Look").await;
    assert!(sees(u).await);
    write(third, "Look").await;
    assert!(uploads::get(&h.app, u).await.is_err());
}

#[tokio::test]
async fn unused_images_are_pruned_and_exports_hold_posts_and_images() {
    let h = h().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "General").await;
    let (_, p) = posts::new_thread(&h.app, &admin, b.id, "Photos", "Look", false, h.now())
        .await
        .unwrap();
    let keep = uploads::store(
        &h.app,
        &admin,
        Some(p.id),
        jpeg(40, 30),
        uploads::Kind::Post {
            full_quality: false,
        },
        h.now(),
    )
    .await
    .unwrap();
    let drop = uploads::store(
        &h.app,
        &admin,
        Some(p.id),
        jpeg(40, 30),
        uploads::Kind::Post {
            full_quality: false,
        },
        h.now(),
    )
    .await
    .unwrap();
    let body = format!("Look\n\n![](/uploads/{})", keep.id);
    posts::edit(&h.app, &admin, p.id, None, &body, h.now())
        .await
        .unwrap();
    // Still a draft: nothing pruned yet.
    assert!(uploads::get(&h.app, drop.id).await.is_ok());
    posts::send(&h.app, &admin, p.id, h.now()).await.unwrap();
    // Sent. It may belong to text that is still open somewhere, so it stays
    // for a day, but nobody else can open it.
    h.set(hel(2026, 12, 19, 18, 1));
    h.deliver().await;
    let other = h.join(Some(&admin), "Pekka", "member").await;
    let sees = async |u: &uploads::Upload| uploads::can_view(&h.app, &other, u).await.unwrap();
    assert!(sees(&keep).await && !sees(&drop).await);
    slowpost::scheduler::tick(&h.app).await.unwrap();
    assert!(uploads::get(&h.app, drop.id).await.is_ok());
    h.advance(chrono::Duration::hours(25));
    slowpost::scheduler::tick(&h.app).await.unwrap();
    assert!(uploads::get(&h.app, drop.id).await.is_err());
    assert!(uploads::get(&h.app, keep.id).await.is_ok());

    let path = export::build(&h.app, &admin, export::Scope::Everything)
        .await
        .unwrap();
    let mut z = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let names: Vec<String> = z.file_names().map(|n| n.unwrap().to_string()).collect();
    assert!(names.contains(&"README.txt".to_string()));
    assert!(names.contains(&"members.csv".to_string()));
    assert!(names.contains(&format!("images/{}.jpg", keep.id)));
    let md_name = names
        .iter()
        .find(|n| n.starts_with("threads/general/"))
        .unwrap()
        .clone();
    let mut md = String::new();
    std::io::Read::read_to_string(&mut z.by_name(&md_name).unwrap(), &mut md).unwrap();
    assert!(md.contains("# Photos"));
    assert!(md.contains(&format!("(../../images/{}.jpg)", keep.id)));

    // The file goes when nobody needs it, also if the member left before
    // the export was ready.
    let left = || std::fs::read_dir(export::dir(&h.app)).unwrap().count();
    assert_eq!(left(), 1);
    std::mem::drop(path);
    assert_eq!(left(), 0);

    let anna = h.join(Some(&admin), "Anna", "member").await;
    assert!(
        export::build(&h.app, &anna, export::Scope::Everything)
            .await
            .is_err()
    );
    let theme =
        slowpost::service::themes::create(&h.app, &anna, "Night", "scheme = dark", false, h.now())
            .await
            .unwrap();
    let mine = export::build(&h.app, &anna, export::Scope::Member(&anna))
        .await
        .unwrap();
    let mut z = zip::ZipArchive::new(std::fs::File::open(&mine).unwrap()).unwrap();
    assert!(z.file_names().all(|n| !n.unwrap().starts_with("threads/")));
    // The themes she wrote are hers to take along.
    let name = z
        .file_names()
        .map(|n| n.unwrap().to_string())
        .find(|n| n.ends_with(&format!("themes/{}.theme", theme.id)))
        .unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut z.by_name(&name).unwrap(), &mut text).unwrap();
    assert_eq!(text, "# Night\nscheme = dark");
}

// ---------------------------------------------------------------- passkeys

mod soft_key {
    //! A software authenticator, enough to register and sign in.
    use p256::ecdsa::signature::Signer;
    use sha2::{Digest, Sha256};

    pub struct Key {
        pub sk: p256::ecdsa::SigningKey,
        pub id: Vec<u8>,
        pub count: u32,
    }

    fn bytes(b: &[u8]) -> Vec<u8> {
        let mut v = if b.len() < 24 {
            vec![0x40 | b.len() as u8]
        } else if b.len() < 256 {
            vec![0x58, b.len() as u8]
        } else {
            vec![0x59, (b.len() >> 8) as u8, b.len() as u8]
        };
        v.extend_from_slice(b);
        v
    }

    fn text(s: &str) -> Vec<u8> {
        let mut v = vec![0x60 | s.len() as u8];
        v.extend_from_slice(s.as_bytes());
        v
    }

    impl Key {
        pub fn new(seed: u8) -> Key {
            Key {
                sk: p256::ecdsa::SigningKey::from_slice(&[seed; 32]).unwrap(),
                id: vec![seed; 16],
                count: 0,
            }
        }

        fn cose(&self) -> Vec<u8> {
            let p = self.sk.verifying_key().to_sec1_point(false);
            let mut v = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21];
            v.extend(bytes(p.x().unwrap()));
            v.push(0x22);
            v.extend(bytes(p.y().unwrap()));
            v
        }

        fn auth_data(&self, rp_id: &str, with_cred: bool) -> Vec<u8> {
            let mut ad = Sha256::digest(rp_id.as_bytes()).to_vec();
            ad.push(if with_cred { 0x45 } else { 0x05 });
            ad.extend_from_slice(&self.count.to_be_bytes());
            if with_cred {
                ad.extend_from_slice(&[0u8; 16]);
                ad.extend_from_slice(&(self.id.len() as u16).to_be_bytes());
                ad.extend_from_slice(&self.id);
                ad.extend(self.cose());
            }
            ad
        }

        pub fn client_data(kind: &str, challenge: &str, origin: &str) -> Vec<u8> {
            format!(r#"{{"type":"{kind}","challenge":"{challenge}","origin":"{origin}","crossOrigin":false}}"#)
                .into_bytes()
        }

        /// (clientDataJSON, attestationObject)
        pub fn create(&self, challenge: &str, origin: &str, rp_id: &str) -> (Vec<u8>, Vec<u8>) {
            let cd = Self::client_data("webauthn.create", challenge, origin);
            let mut ao = vec![0xa3];
            ao.extend(text("fmt"));
            ao.extend(text("none"));
            ao.extend(text("attStmt"));
            ao.push(0xa0);
            ao.extend(text("authData"));
            ao.extend(bytes(&self.auth_data(rp_id, true)));
            (cd, ao)
        }

        /// (clientDataJSON, authenticatorData, signature)
        pub fn get(
            &mut self,
            challenge: &str,
            origin: &str,
            rp_id: &str,
        ) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
            self.count += 1;
            let cd = Self::client_data("webauthn.get", challenge, origin);
            let ad = self.auth_data(rp_id, false);
            let mut msg = ad.clone();
            msg.extend_from_slice(&Sha256::digest(&cd));
            let sig: p256::ecdsa::Signature = self.sk.sign(&msg);
            (cd, ad, sig.to_der().as_bytes().to_vec())
        }
    }
}

#[tokio::test]
async fn a_passkey_removed_while_its_notice_is_sent_stays_removed() {
    use slowpost::service::passkeys;
    use slowpost::service::{Email, Mailer};
    // A mail server so slow that the member removes the passkey from
    // another tab before the notice has gone.
    struct RemovesFirst(sqlx::SqlitePool);
    #[async_trait::async_trait]
    impl Mailer for RemovesFirst {
        async fn send(&self, _: Email) -> anyhow::Result<()> {
            sqlx::query("DELETE FROM passkeys").execute(&self.0).await?;
            Ok(())
        }
    }
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let mut app = h.app.clone();
    app.mailer = std::sync::Arc::new(RemovesFirst(app.db.clone()));
    let ch = passkeys::register_options(&app, &anna, h.now())
        .await
        .unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    let (cd, ao) = soft_key::Key::new(8).create(&ch, "http://forum.test", "forum.test");
    let pk = passkeys::register(&app, &anna, &cd, &ao, "Laptop", h.now())
        .await
        .unwrap();
    assert_eq!(pk.name, "Laptop");
    assert!(passkeys::list(&app, &anna).await.unwrap().is_empty());
}

#[tokio::test]
async fn passkeys_register_and_sign_in() {
    use slowpost::domain::webauthn::b64;
    use slowpost::service::passkeys::{self, Assertion};
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let (origin, rp) = ("http://forum.test", "forum.test");
    let mut key = soft_key::Key::new(5);

    let o = passkeys::register_options(&h.app, &anna, h.now())
        .await
        .unwrap();
    assert_eq!(o["rp"]["id"], rp);
    let ch = o["challenge"].as_str().unwrap().to_string();
    // Another member can't use Anna's challenge.
    let (cd, ao) = key.create(&ch, origin, rp);
    assert!(
        passkeys::register(&h.app, &admin, &cd, &ao, "x", h.now())
            .await
            .is_err()
    );
    // ...and that spent it.
    assert!(
        passkeys::register(&h.app, &anna, &cd, &ao, "x", h.now())
            .await
            .is_err()
    );

    let ch = passkeys::register_options(&h.app, &anna, h.now())
        .await
        .unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    let (cd, ao) = key.create(&ch, "http://evil.test", rp);
    assert!(
        passkeys::register(&h.app, &anna, &cd, &ao, "x", h.now())
            .await
            .is_err()
    );

    let ch = passkeys::register_options(&h.app, &anna, h.now())
        .await
        .unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    let (cd, ao) = key.create(&ch, origin, rp);
    let pk = passkeys::register(&h.app, &anna, &cd, &ao, "  Laptop ", h.now())
        .await
        .unwrap();
    assert_eq!(pk.name, "Laptop");
    assert_eq!(passkeys::list(&h.app, &anna).await.unwrap().len(), 1);
    // Anna is told, in case it wasn't her.
    let mail = h.mail.take();
    let notice = mail.last().unwrap();
    assert_eq!(notice.to, anna.email);
    assert!(
        notice.subject.contains("passkey was added"),
        "{}",
        notice.subject
    );
    assert!(notice.text.contains("\"Laptop\""));
    assert!(notice.text.contains("http://forum.test/profile"));
    // In her language, with every part in its place.
    members::set_language(&h.app, &anna, "fi").await.unwrap();
    let anna_fi = members::get(&h.app, anna.id).await.unwrap();
    let ch = passkeys::register_options(&h.app, &anna_fi, h.now())
        .await
        .unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    let phone = soft_key::Key::new(6);
    let (cd, ao) = phone.create(&ch, origin, rp);
    passkeys::register(&h.app, &anna_fi, &cd, &ao, "Puhelin", h.now())
        .await
        .unwrap();
    let fi = h.mail.take().pop().unwrap();
    assert!(
        fi.subject.starts_with("Tiliisi lisättiin pääsyavain"),
        "{}",
        fi.subject
    );
    assert!(fi.text.starts_with("Hei Anna,"), "{}", fi.text);
    assert!(fi.text.contains("nimeltä ”Puhelin”"), "{}", fi.text);
    assert!(
        fi.text.trim_end().ends_with("http://forum.test/profile"),
        "{}",
        fi.text
    );
    assert_eq!(passkeys::list(&h.app, &anna).await.unwrap().len(), 2);
    // A failed send doesn't undo the passkey.
    *h.mail.fail.lock().unwrap() = true;
    let ch = passkeys::register_options(&h.app, &anna_fi, h.now())
        .await
        .unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    let tablet = soft_key::Key::new(7);
    let (cd, ao) = tablet.create(&ch, origin, rp);
    passkeys::register(&h.app, &anna_fi, &cd, &ao, "Tablet", h.now())
        .await
        .unwrap();
    *h.mail.fail.lock().unwrap() = false;
    assert_eq!(passkeys::list(&h.app, &anna).await.unwrap().len(), 3);

    // Sign in.
    let ch = passkeys::login_options(&h.app, h.now()).await.unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    let (cd, ad, sig) = key.get(&ch, origin, rp);
    let cred = b64(&key.id);
    let a = Assertion {
        credential_id: &cred,
        client_data_json: &cd,
        authenticator_data: &ad,
        signature: &sig,
    };
    let s = passkeys::login(&h.app, &a, h.now()).await.unwrap();
    assert_eq!(s.member_id, anna.id);
    assert!(
        slowpost::service::auth::session(&h.app, &s.raw_id, h.now())
            .await
            .unwrap()
            .is_some()
    );
    // Replaying the same assertion fails: the challenge is spent.
    assert!(passkeys::login(&h.app, &a, h.now()).await.is_err());

    // A tampered signature fails.
    let ch = passkeys::login_options(&h.app, h.now()).await.unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    let (cd, ad, mut sig) = key.get(&ch, origin, rp);
    let last = sig.len() - 1;
    sig[last] ^= 1;
    let a = Assertion {
        credential_id: &cred,
        client_data_json: &cd,
        authenticator_data: &ad,
        signature: &sig,
    };
    assert!(passkeys::login(&h.app, &a, h.now()).await.is_err());

    // A counter going backwards (a cloned key) fails.
    let ch = passkeys::login_options(&h.app, h.now()).await.unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    key.count = 0;
    let (cd, ad, sig) = key.get(&ch, origin, rp);
    let a = Assertion {
        credential_id: &cred,
        client_data_json: &cd,
        authenticator_data: &ad,
        signature: &sig,
    };
    assert!(passkeys::login(&h.app, &a, h.now()).await.is_err());

    // Expired challenges fail.
    let ch = passkeys::login_options(&h.app, h.now()).await.unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    h.advance(Duration::minutes(6));
    key.count = 10;
    let (cd, ad, sig) = key.get(&ch, origin, rp);
    let a = Assertion {
        credential_id: &cred,
        client_data_json: &cd,
        authenticator_data: &ad,
        signature: &sig,
    };
    assert!(passkeys::login(&h.app, &a, h.now()).await.is_err());

    // Removed members and removed keys can't sign in.
    passkeys::remove(&h.app, &anna, pk.id).await.unwrap();
    let ch = passkeys::login_options(&h.app, h.now()).await.unwrap()["challenge"]
        .as_str()
        .unwrap()
        .to_string();
    let (cd, ad, sig) = key.get(&ch, origin, rp);
    let a = Assertion {
        credential_id: &cred,
        client_data_json: &cd,
        authenticator_data: &ad,
        signature: &sig,
    };
    assert!(passkeys::login(&h.app, &a, h.now()).await.is_err());
    assert!(passkeys::remove(&h.app, &admin, pk.id).await.is_err());
}

#[tokio::test]
async fn emails_are_written_in_the_recipients_language() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    members::set_language(&h.app, &anna, "fi").await.unwrap();
    h.mail.take();
    auth::request_login(&h.app, "anna@example.org", h.now())
        .await
        .unwrap();
    auth::request_login(&h.app, "admin@example.org", h.now())
        .await
        .unwrap();
    let sent = h.mail.take();
    assert!(
        sent[0].subject.starts_with("Kirjaudu"),
        "{}",
        sent[0].subject
    );
    assert!(sent[0].text.starts_with("Hei Anna,"));
    assert!(
        sent[1].subject.starts_with("Sign in"),
        "{}",
        sent[1].subject
    );
    assert!(members::set_language(&h.app, &anna, "sv").await.is_err());
}

#[tokio::test]
async fn without_batches_posts_appear_at_once() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let (t, p) = posts::new_thread(
        &h.app,
        &anna,
        board.id,
        "Hei",
        "Heti näkyvissä",
        true,
        h.now(),
    )
    .await
    .unwrap();
    let p = posts::get_post(&h.app, p.id).await.unwrap();
    assert_eq!(p.status, "delivered");
    assert_eq!(
        posts::delivery_eta(&h.app, &anna, h.now()).await.unwrap(),
        h.now()
    );
    let unread = posts::unread(&h.app, &admin).await.unwrap();
    assert_eq!(unread.len(), 1, "the admin sees it straight away");

    // A reply, sent from a draft.
    posts::save_reply(&h.app, &admin, t.id, "Vastaus", h.now())
        .await
        .unwrap();
    let d = posts::reply_draft(&h.app, &admin, t.id)
        .await
        .unwrap()
        .unwrap();
    let eta = posts::send(&h.app, &admin, d.id, h.now()).await.unwrap();
    assert_eq!(eta, h.now());
    assert_eq!(
        posts::get_post(&h.app, d.id).await.unwrap().status,
        "delivered"
    );

    // And one by email.
    let (r, _) = posts::reply_now(&h.app, &anna, t.id, "Sähköpostilla", h.now())
        .await
        .unwrap();
    assert_eq!(
        posts::get_post(&h.app, r.id).await.unwrap().status,
        "delivered"
    );
}

#[tokio::test]
async fn switching_to_instant_delivers_what_was_waiting() {
    let h = h().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let (_, p) = posts::new_thread(&h.app, &admin, board.id, "T", "waiting", true, h.now())
        .await
        .unwrap();
    assert_eq!(h.deliver().await, 0, "batched: it waits for its slot");
    let mut s = slowpost::service::settings::load(&h.app).await.unwrap();
    s.batched = false;
    slowpost::service::settings::save(&h.app, &s).await.unwrap();
    assert_eq!(h.deliver().await, 1);
    assert_eq!(
        posts::get_post(&h.app, p.id).await.unwrap().status,
        "delivered"
    );
}

#[tokio::test]
async fn a_reply_to_my_own_thread_is_not_a_new_thread() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(
        &h.app,
        &admin,
        board.id,
        "Sauna?",
        "Perjantaina",
        true,
        h.now(),
    )
    .await
    .unwrap();
    posts::reply_now(&h.app, &anna, t.id, "Mukana!", h.now())
        .await
        .unwrap();
    let u = posts::unread(&h.app, &admin).await.unwrap();
    assert_eq!(u.len(), 1);
    assert!(!u[0].is_new_thread);
    assert_eq!(u[0].first_unread.post.body_md, "Mukana!");
}

#[tokio::test]
async fn search_keeps_finnish_letters_apart() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "Yleinen").await;
    posts::new_thread(
        &h.app,
        &admin,
        board.id,
        "Sää",
        "Huomenna on kaunis sää.",
        true,
        h.now(),
    )
    .await
    .unwrap();
    posts::new_thread(
        &h.app,
        &admin,
        board.id,
        "Lupa",
        "Saa tulla mukaan.",
        true,
        h.now(),
    )
    .await
    .unwrap();
    let titles = |q: &'static str| {
        let h = &h;
        let admin = &admin;
        async move {
            search::posts(&h.app, admin, q, Default::default(), 0)
                .await
                .unwrap()
                .0
                .into_iter()
                .map(|x| x.thread_title)
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(titles("sää").await, ["Sää"]);
    assert_eq!(titles("SÄÄ").await, ["Sää"], "capitals still match");
    assert_eq!(titles("saa").await, ["Lupa"]);

    // In titles too, in either case, and with the words in any order.
    for title in ["Öljylämmitys ja äiti", "Tee ja kahvi"] {
        posts::new_thread(&h.app, &admin, board.id, title, "x", true, h.now())
            .await
            .unwrap();
    }
    h.deliver().await;
    for (q, found) in [
        ("öljy", 1),
        ("ÖLJY", 1),
        ("Äiti", 1),
        ("lämmitys", 1),
        ("kahvi tee", 1),
        ("aiti", 0),
    ] {
        let hits = search::titles(&h.app, q, Default::default()).await.unwrap();
        assert_eq!(hits.len(), found, "{q}");
    }
}

// ---------------------------------------------------------------- personal hold

#[tokio::test]
async fn a_personal_hold_keeps_my_posts_back_in_instant_mode() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    members::set_hold(&h.app, &anna, 10).await.unwrap();
    assert!(members::set_hold(&h.app, &anna, 7).await.is_err());
    let anna = h.reload(&anna).await;
    let start = h.now();

    let (t, p) = posts::new_thread(&h.app, &anna, board.id, "Hello", "First!", true, start)
        .await
        .unwrap();
    assert_eq!(p.status, "waiting");
    assert_eq!(
        posts::delivery_eta(&h.app, &anna, start).await.unwrap(),
        start + Duration::minutes(10)
    );
    assert!(posts::unread(&h.app, &admin).await.unwrap().is_empty());

    // Nine minutes in, still held; at ten, delivered.
    h.set(start + Duration::minutes(9));
    assert_eq!(h.deliver().await, 0);
    h.set(start + Duration::minutes(10));
    assert_eq!(h.deliver().await, 1);
    assert_eq!(posts::unread(&h.app, &admin).await.unwrap().len(), 1);

    // A reply by email is held too, and can be withdrawn meanwhile.
    let (r, eta) = posts::reply_now(&h.app, &anna, t.id, "Second", h.now())
        .await
        .unwrap();
    assert_eq!(
        (r.status.as_str(), eta),
        ("waiting", h.now() + Duration::minutes(10))
    );
    posts::withdraw(&h.app, &anna, r.id).await.unwrap();
    h.advance(Duration::minutes(20));
    assert_eq!(h.deliver().await, 0);
    assert_eq!(posts::get_post(&h.app, r.id).await.unwrap().status, "draft");

    // Turning the hold off releases what's waiting on the next tick.
    let (r, _) = posts::reply_now(&h.app, &anna, t.id, "Third", h.now())
        .await
        .unwrap();
    members::set_hold(&h.app, &anna, 0).await.unwrap();
    assert_eq!(h.deliver().await, 1);
    assert_eq!(
        posts::get_post(&h.app, r.id).await.unwrap().status,
        "delivered"
    );
}

#[tokio::test]
async fn only_instant_mode_lets_members_skip_the_wait() {
    // Batches: the hold changes nothing, and only admins deliver at once.
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let plain = posts::delivery_eta(&h.app, &anna, h.now()).await.unwrap();
    members::set_hold(&h.app, &anna, 30).await.unwrap();
    let anna = h.reload(&anna).await;
    assert_eq!(
        posts::delivery_eta(&h.app, &anna, h.now()).await.unwrap(),
        plain
    );
    let (_, p) = posts::new_thread(&h.app, &anna, board.id, "Hello", "First!", true, h.now())
        .await
        .unwrap();
    assert!(matches!(
        posts::deliver_now(&h.app, &anna, p.id, h.now()).await,
        Err(AppError::Forbidden(_))
    ));

    // Instant: a held post can be posted at once by its author only.
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    members::set_hold(&h.app, &anna, 30).await.unwrap();
    let anna = h.reload(&anna).await;
    let (_, p) = posts::new_thread(&h.app, &anna, board.id, "Hello", "First!", true, h.now())
        .await
        .unwrap();
    assert!(
        posts::deliver_now(&h.app, &admin, p.id, h.now())
            .await
            .is_err()
    );
    posts::deliver_now(&h.app, &anna, p.id, h.now())
        .await
        .unwrap();
    assert_eq!(
        posts::get_post(&h.app, p.id).await.unwrap().status,
        "delivered"
    );
}

#[tokio::test]
async fn a_failed_profile_save_leaves_the_hold_alone() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    members::set_hold(&h.app, &anna, 30).await.unwrap();
    let anna = h.reload(&anna).await;
    let start = h.now();
    let (_, p) = posts::new_thread(&h.app, &anna, board.id, "Hello", "First!", true, start)
        .await
        .unwrap();
    let bad = members::ProfileForm {
        display_name: "Anna",
        bio: "",
        signature: "",
        digest: "hourly",
        language: "",
        hold_minutes: 0,
        auto_follow: "",
        layout: "",
        text_size: "",
    };
    assert!(members::save_profile(&h.app, &anna, &bad).await.is_err());
    assert_eq!(h.reload(&anna).await.hold_minutes, 30);
    h.set(start + Duration::minutes(29));
    assert_eq!(h.deliver().await, 0);
    assert_eq!(
        posts::get_post(&h.app, p.id).await.unwrap().status,
        "waiting"
    );
}

#[tokio::test]
async fn posting_now_twice_at_once_delivers_once() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let t = thread(&h, &admin, board.id, "Trip", "Where to?").await;
    members::set_hold(&h.app, &anna, 30).await.unwrap();
    let anna = h.reload(&anna).await;
    let (p, _) = posts::reply_now(&h.app, &anna, t, "The coast", h.now())
        .await
        .unwrap();
    let _ = tokio::join!(
        posts::deliver_now(&h.app, &anna, p.id, h.now()),
        posts::deliver_now(&h.app, &anna, p.id, h.now()),
    );
    let p = posts::get_post(&h.app, p.id).await.unwrap();
    let thread = posts::get_thread(&h.app, t).await.unwrap();
    assert_eq!(Some(thread.last_seq), p.seq, "no seq without a post");
    // Read up to there, the next reply is unread.
    posts::thread_page(&h.app, &admin, t).await.unwrap();
    members::set_hold(&h.app, &anna, 0).await.unwrap();
    let anna = h.reload(&anna).await;
    posts::reply_now(&h.app, &anna, t, "Booked", h.now())
        .await
        .unwrap();
    assert_eq!(posts::unread(&h.app, &admin).await.unwrap().len(), 1);
}

// ---------------------------------------------------------------- away

#[tokio::test]
async fn away_members_get_no_email_and_come_back_to_a_summary() {
    use chrono::NaiveDate;
    use slowpost::service::away;
    let h = h_mail().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let trip = thread(&h, &admin, b.id, "Trip", "Where to?").await;
    let noise = thread(&h, &admin, b.id, "Noise", "Bla").await;
    prefs::set(&h.app, &anna, trip, Mode::Followed)
        .await
        .unwrap();
    prefs::set(&h.app, &anna, noise, Mode::Muted).await.unwrap();
    digest::send_followed(&h.app, h.now()).await.unwrap();

    // Sat 19 Dec 2026, 18:00; back on Wed 23 Dec.
    h.set(hel(2026, 12, 19, 18, 0));
    let today = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
    assert!(
        away::set(&h.app, &anna, None, today, h.now())
            .await
            .is_err()
    );
    assert!(
        away::set(&h.app, &anna, None, today + Duration::days(366), h.now())
            .await
            .is_err()
    );
    away::set(
        &h.app,
        &anna,
        None,
        NaiveDate::from_ymd_opt(2026, 12, 23).unwrap(),
        h.now(),
    )
    .await
    .unwrap();
    let anna = h.reload(&anna).await;
    assert!(anna.is_away(h.now()));
    assert_eq!(away::summary(&h.app, &anna, h.now()).await.unwrap(), None);
    h.mail.take();

    // While away: replies in a followed thread, a new thread, a muted one.
    reply(&h, &admin, trip, "The coast.").await;
    reply(&h, &admin, trip, "Or the hills.").await;
    reply(&h, &admin, noise, "More bla").await;
    let camp = thread(&h, &admin, b.id, "Camping", "Tents?").await;
    next_delivery(&h).await;
    digest::send_followed(&h.app, h.now()).await.unwrap();
    h.set(hel(2026, 12, 21, 7, 0));
    digest::run_if_due(&h.app, h.now()).await.unwrap();
    assert!(
        h.mail.take().iter().all(|e| e.to != anna.email),
        "no email while away"
    );

    // Moving the date keeps the start.
    let since = h.reload(&anna).await.away_since.unwrap();
    away::set(
        &h.app,
        &anna,
        Some(&since),
        NaiveDate::from_ymd_opt(2026, 12, 22).unwrap(),
        h.now(),
    )
    .await
    .unwrap();
    let moved = h.reload(&anna).await;
    assert_eq!(moved.away_since, anna.away_since);

    // Back on the 22nd: no backlog by email, a summary on Home.
    h.set(hel(2026, 12, 22, 7, 0));
    digest::run_if_due(&h.app, h.now()).await.unwrap();
    assert!(
        h.mail.take().iter().all(|e| e.to != anna.email),
        "no backlog"
    );
    let anna = h.reload(&anna).await;
    assert!(!anna.is_away(h.now()));
    let s = away::summary(&h.app, &anna, h.now())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((s.posts, s.threads), (3, 2), "the muted thread is left out");
    assert_eq!(s.top[0].thread_id, trip);
    assert_eq!(s.top[0].posts, 2);
    assert_eq!(s.top[1].thread_id, camp);
    // Read marks are untouched: it's all still unread.
    assert_eq!(posts::unread(&h.app, &anna).await.unwrap().len(), 2);

    // Emails resume.
    reply(&h, &admin, trip, "Booked.").await;
    next_delivery(&h).await;
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 1);

    let since = h.reload(&anna).await.away_since.unwrap();
    away::dismiss(&h.app, &anna, &since).await.unwrap();
    let anna = h.reload(&anna).await;
    assert_eq!(away::summary(&h.app, &anna, h.now()).await.unwrap(), None);
}

/// Whoever leaves again without pressing "Got it" gets both times in one
/// summary, since nothing else tells them about the first.
#[tokio::test]
async fn leaving_again_keeps_a_summary_that_wasnt_dismissed() {
    use chrono::NaiveDate;
    use slowpost::service::away;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let start = async |h: &H, title: &str| {
        posts::new_thread(&h.app, &admin, b.id, title, "News", true, h.now())
            .await
            .unwrap();
    };
    let leave = async |h: &H, from: u32, back: u32| {
        h.set(hel(2026, 12, from, 18, 0));
        let back = NaiveDate::from_ymd_opt(2026, 12, back).unwrap();
        let anna = h.reload(&anna).await;
        away::set(&h.app, &anna, None, back, h.now()).await.unwrap();
    };
    let summary = async |h: &H| {
        let anna = h.reload(&anna).await;
        let s = away::summary(&h.app, &anna, h.now()).await.unwrap();
        s.map(|s| (s.posts, s.since))
    };
    leave(&h, 19, 21).await;
    start(&h, "First").await;
    leave(&h, 21, 23).await;
    start(&h, "Second").await;
    leave(&h, 23, 25).await;
    assert_eq!(summary(&h).await, None, "still away");
    h.set(hel(2026, 12, 25, 12, 0));
    assert_eq!(summary(&h).await, Some((2, hel(2026, 12, 19, 18, 0))));

    // Once dismissed, the next one begins with the next time away.
    let me = h.reload(&anna).await;
    away::dismiss(&h.app, &me, me.away_since.as_deref().unwrap())
        .await
        .unwrap();
    assert_eq!(summary(&h).await, None);
    leave(&h, 26, 28).await;
    start(&h, "Third").await;
    h.set(hel(2026, 12, 28, 12, 0));
    assert_eq!(summary(&h).await, Some((1, hel(2026, 12, 26, 18, 0))));
}

/// Posts delivered while away stay out of email after the return too,
/// however the digest and follow runs fall around it.
#[tokio::test]
async fn email_after_coming_back_leaves_out_the_whole_time_away() {
    use chrono::NaiveDate;
    use slowpost::service::away;
    for early in [false, true] {
        let h = h_mail().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let b = h.board(&admin, "General").await;
        let t = thread(&h, &admin, b.id, "Trip", "Where to?").await;
        posts::thread_page(&h.app, &anna, t).await.unwrap();
        h.set(hel(2026, 12, 19, 18, 30));
        let back_on = if early { 30 } else { 23 };
        away::set(
            &h.app,
            &anna,
            None,
            NaiveDate::from_ymd_opt(2026, 12, back_on).unwrap(),
            h.now(),
        )
        .await
        .unwrap();
        // Delivered at 18:00 the evening before the return.
        h.set(hel(2026, 12, 22, 12, 0));
        reply(&h, &admin, t, "While away").await;
        h.set(hel(2026, 12, 22, 18, 1));
        h.deliver().await;
        if early {
            let a = h.reload(&anna).await;
            h.set(hel(2026, 12, 22, 23, 0));
            away::back(&h.app, &a, a.away_since.as_deref().unwrap(), h.now())
                .await
                .unwrap();
        }
        // Back; the summary dismissed doesn't change what email leaves out.
        let a = h.reload(&anna).await;
        away::dismiss(&h.app, &a, a.away_since.as_deref().unwrap())
            .await
            .unwrap();
        h.set(hel(2026, 12, 23, 12, 0));
        reply(&h, &admin, t, "After return").await;
        h.set(hel(2026, 12, 23, 18, 1));
        h.deliver().await;
        h.mail.take();
        h.set(hel(2026, 12, 24, 7, 0));
        digest::run_if_due(&h.app, h.now()).await.unwrap();
        let mail = h.mail.take();
        let to_anna: Vec<_> = mail.iter().filter(|e| e.to == anna.email).collect();
        assert_eq!(to_anna.len(), 1, "early={early}");
        assert!(to_anna[0].text.contains("After return"), "early={early}");
        assert!(!to_anna[0].text.contains("While away"), "early={early}");
        // Both are still unread.
        let unread = posts::unread(&h.app, &anna).await.unwrap();
        assert_eq!(unread[0].new_posts, 2, "early={early}");
    }
}

#[tokio::test]
async fn a_follow_run_spanning_the_return_sends_only_what_came_after() {
    use chrono::NaiveDate;
    use slowpost::service::{away, settings};
    let h = h_mail().await;
    let mut s = settings::load(&h.app).await.unwrap();
    s.batched = false;
    settings::save(&h.app, &s).await.unwrap();
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Trip", "Where to?", true, h.now())
        .await
        .unwrap();
    prefs::set(&h.app, &anna, t.id, Mode::Followed)
        .await
        .unwrap();
    digest::send_followed(&h.app, h.now()).await.unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    away::set(
        &h.app,
        &anna,
        None,
        NaiveDate::from_ymd_opt(2026, 12, 23).unwrap(),
        h.now(),
    )
    .await
    .unwrap();
    h.set(hel(2026, 12, 22, 23, 59));
    posts::reply_now(&h.app, &admin, t.id, "Just before midnight", h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 23, 0, 1));
    posts::reply_now(&h.app, &admin, t.id, "Just after", h.now())
        .await
        .unwrap();
    h.mail.take();
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 1);
    let mail = h.mail.take();
    assert!(mail[0].text.contains("Just after"));
    assert!(!mail[0].text.contains("Just before midnight"));
}

#[tokio::test]
async fn the_summary_links_to_the_first_post_it_counts() {
    use chrono::NaiveDate;
    use slowpost::service::away;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Trip", "Where to?", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    away::set(
        &h.app,
        &anna,
        None,
        NaiveDate::from_ymd_opt(2026, 12, 23).unwrap(),
        h.now(),
    )
    .await
    .unwrap();
    let (gone, _) = posts::reply_now(&h.app, &admin, t.id, "Oops", h.now())
        .await
        .unwrap();
    let (kept, _) = posts::reply_now(&h.app, &admin, t.id, "Kept", h.now())
        .await
        .unwrap();
    posts::delete(&h.app, &admin, gone.id).await.unwrap();
    h.set(hel(2026, 12, 23, 9, 0));
    let anna = h.reload(&anna).await;
    let s = away::summary(&h.app, &anna, h.now())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((s.posts, s.top[0].posts), (1, 1));
    assert_eq!(s.top[0].first_post_id, kept.id);
}

#[tokio::test]
async fn a_second_time_away_keeps_the_first_out_of_a_weekly_digest() {
    use chrono::NaiveDate;
    use slowpost::service::{away, settings};
    let h = h_mail().await;
    let mut s = settings::load(&h.app).await.unwrap();
    s.batched = false;
    settings::save(&h.app, &s).await.unwrap();
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    sqlx::query("UPDATE members SET digest = 'weekly' WHERE id = ?")
        .bind(anna.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    let b = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Trip", "Where to?", true, h.now())
        .await
        .unwrap();
    posts::thread_page(&h.app, &anna, t.id).await.unwrap();
    let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
    // Away Tuesday to Wednesday, and again Thursday to Friday.
    h.set(hel(2026, 12, 22, 9, 0));
    away::set(&h.app, &h.reload(&anna).await, None, day(23), h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 22, 12, 0));
    posts::reply_now(&h.app, &admin, t.id, "First absence", h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 23, 12, 0));
    posts::reply_now(&h.app, &admin, t.id, "In between", h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 24, 9, 0));
    away::set(&h.app, &h.reload(&anna).await, None, day(25), h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 24, 12, 0));
    posts::reply_now(&h.app, &admin, t.id, "Second absence", h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 26, 12, 0));
    posts::reply_now(&h.app, &admin, t.id, "Saturday", h.now())
        .await
        .unwrap();
    digest::send_followed(&h.app, h.now()).await.unwrap();
    h.mail.take();
    // Monday's weekly digest.
    h.set(hel(2026, 12, 28, 7, 0));
    digest::run_if_due(&h.app, h.now()).await.unwrap();
    let mail = h.mail.take();
    let to_anna: Vec<_> = mail.iter().filter(|e| e.to == anna.email).collect();
    assert_eq!(to_anna.len(), 1);
    let text = &to_anna[0].text;
    assert!(
        text.contains("In between") && text.contains("Saturday"),
        "{text}"
    );
    assert!(
        !text.contains("First absence") && !text.contains("Second absence"),
        "{text}"
    );
    let unread = posts::unread(&h.app, &anna).await.unwrap();
    assert_eq!(unread[0].new_posts, 4);
    // Both cursors are past both absences now: nothing left to keep.
    let spans: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM away_spans")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(spans, 0);
}

#[tokio::test]
async fn email_in_reads_envelope_headers_groups_and_attachments() {
    use base64::Engine;
    let h = h_mail().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let t = thread(&h, &admin, b.id, "Trip", "Where to?").await;
    let addr = email_tokens::reply_address(&h.app, &anna, t)
        .await
        .unwrap()
        .unwrap();
    let posted = |out: inbound::Outcome| match out {
        inbound::Outcome::Posted { post_id } => post_id,
        other => panic!("{other:?}"),
    };
    // Only the envelope header names the reply address.
    let via_envelope = format!(
        "From: anna@example.org\r\nTo: Friends <friends@example.org>\r\nDelivered-To: {addr}\r\nSubject: Re: Trip\r\n\r\nBy the envelope."
    );
    let p = posted(
        inbound::process(&h.app, via_envelope.as_bytes(), h.now())
            .await
            .unwrap(),
    );
    assert_eq!(
        posts::get_post(&h.app, p).await.unwrap().body_md,
        "By the envelope."
    );
    // The reply address inside a group.
    let in_group = format!(
        "From: anna@example.org\r\nTo: Trip people: Admin <admin@example.org>, <{addr}>;\r\nSubject: Re: Trip\r\n\r\nFrom a group."
    );
    let p = posted(
        inbound::process(&h.app, in_group.as_bytes(), h.now())
            .await
            .unwrap(),
    );
    assert_eq!(
        posts::get_post(&h.app, p).await.unwrap().body_md,
        "From a group."
    );
    // Bulk mail is ignored.
    let bulk = format!(
        "From: anna@example.org\r\nTo: {addr}\r\nSubject: News\r\nPrecedence: bulk\r\n\r\nNewsletter."
    );
    assert!(matches!(
        inbound::process(&h.app, bulk.as_bytes(), h.now())
            .await
            .unwrap(),
        inbound::Outcome::Ignored(_)
    ));
    // A base64 image attachment arrives decoded, as a picture in the post.
    let image = jpeg(40, 30);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&image);
    let lines: Vec<&str> = b64
        .as_bytes()
        .chunks(76)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    let with_image = format!(
        "From: anna@example.org\r\nTo: {addr}\r\nSubject: Re: Trip\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nA photo.\r\n--b\r\nContent-Type: image/jpeg\r\nContent-Disposition: attachment; filename=\"p.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--b--\r\n",
        lines.join("\r\n")
    );
    let p = posted(
        inbound::process(&h.app, with_image.as_bytes(), h.now())
            .await
            .unwrap(),
    );
    let body = posts::get_post(&h.app, p).await.unwrap().body_md;
    assert!(
        body.starts_with("A photo.") && body.contains("](/uploads/"),
        "{body}"
    );
}

async fn set_auto_follow(h: &H, m: &Member, rule: &str) -> Member {
    let form = members::ProfileForm {
        display_name: &m.display_name,
        bio: "",
        signature: "",
        digest: &m.digest,
        language: "",
        hold_minutes: 0,
        auto_follow: rule,
        layout: "",
        text_size: "",
    };
    members::save_profile(&h.app, m, &form).await.unwrap()
}

#[tokio::test]
async fn auto_follow_follows_once_and_respects_what_you_chose_after() {
    let h = h_mail().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let mode = |t: i64| {
        let (h, anna) = (&h, &anna);
        async move { prefs::get(&h.app, &h.reload(anna).await, t).await.unwrap() }
    };
    // Off (the default): nothing is followed.
    assert_eq!(anna.auto_follow, "off");
    let t0 = thread(&h, &anna, b.id, "Mine, before", "Hi").await;
    assert_eq!(mode(t0).await, Mode::Normal);
    // A bad value is refused; "" keeps the setting.
    let form = members::ProfileForm {
        display_name: "Anna",
        bio: "",
        signature: "",
        digest: "daily",
        language: "",
        hold_minutes: 0,
        auto_follow: "everything",
        layout: "",
        text_size: "",
    };
    assert!(members::save_profile(&h.app, &anna, &form).await.is_err());

    // "started": her own threads, not ones she replies in.
    let anna = set_auto_follow(&h, &anna, "started").await;
    assert_eq!(set_auto_follow(&h, &anna, "").await.auto_follow, "started");
    let mine = thread(&h, &anna, b.id, "Mine", "Hello").await;
    let theirs = thread(&h, &admin, b.id, "Theirs", "Hi all").await;
    assert_eq!(mode(mine).await, Mode::Followed);
    reply(&h, &anna, theirs, "Hi!").await;
    assert_eq!(mode(theirs).await, Mode::Normal);
    // A draft is not a post.
    let drafted = posts::new_thread(&h.app, &anna, b.id, "Draft", "x", false, h.now())
        .await
        .unwrap()
        .0;
    assert_eq!(mode(drafted.id).await, Mode::Normal);

    // The follow emails the admin's reply in her thread.
    digest::send_followed(&h.app, h.now()).await.unwrap();
    h.mail.take();
    reply(&h, &admin, mine, "Welcome").await;
    next_delivery(&h).await;
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 1);
    assert!(h.mail.take()[0].text.contains("Welcome"));

    // Unfollowing sticks when she posts there again.
    let anna = h.reload(&anna).await;
    prefs::set(&h.app, &anna, mine, Mode::Normal).await.unwrap();
    reply(&h, &anna, mine, "Thanks").await;
    assert_eq!(mode(mine).await, Mode::Normal);

    // "joined": replies follow too, but a mute set first wins.
    let anna = set_auto_follow(&h, &anna, "joined").await;
    let other = thread(&h, &admin, b.id, "Other", "Hey").await;
    let noisy = thread(&h, &admin, b.id, "Noisy", "Bla").await;
    prefs::set(&h.app, &anna, noisy, Mode::Muted).await.unwrap();
    reply(&h, &anna, other, "Me too").await;
    reply(&h, &anna, noisy, "Hm").await;
    assert_eq!(mode(other).await, Mode::Followed);
    assert_eq!(mode(noisy).await, Mode::Muted);
    // Where the old rule didn't apply, nothing was recorded, so the new
    // rule follows the thread the next time she posts there.
    reply(&h, &anna, theirs, "Again").await;
    assert_eq!(mode(theirs).await, Mode::Followed);
    // Follow, then Normal, before ever posting: that choice sticks too.
    let chosen = thread(&h, &admin, b.id, "Chosen", "Hm").await;
    let anna = h.reload(&anna).await;
    prefs::set(&h.app, &anna, chosen, Mode::Followed)
        .await
        .unwrap();
    prefs::set(&h.app, &anna, chosen, Mode::Normal)
        .await
        .unwrap();
    reply(&h, &anna, chosen, "First reply").await;
    assert_eq!(mode(chosen).await, Mode::Normal);

    // One-click unsubscribe also turns automatic following off.
    let url = email_tokens::unsubscribe_url(&h.app, &anna).await.unwrap();
    let token = url.rsplit('/').next().unwrap();
    digest::unsubscribe(&h.app, token).await.unwrap().unwrap();
    let anna = h.reload(&anna).await;
    assert_eq!(anna.auto_follow, "off");
    let fresh = thread(&h, &admin, b.id, "Fresh", "New").await;
    reply(&h, &anna, fresh, "Hello").await;
    assert_eq!(mode(fresh).await, Mode::Normal);
}

#[tokio::test]
async fn search_narrows_by_board_and_author_and_can_browse_without_words() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let kitchen = h.board(&admin, "Kitchen").await;
    let garden = h.board(&admin, "Garden").await;
    thread(&h, &admin, kitchen.id, "Soup", "Tomato soup for winter").await;
    thread(&h, &anna, kitchen.id, "Bread", "Rye bread and tomato").await;
    thread(&h, &anna, garden.id, "Beds", "Tomato plants in May").await;
    let found = |q: &'static str, f: search::Filters| {
        let (h, anna) = (&h, &anna);
        async move {
            search::posts(&h.app, anna, q, f, 0)
                .await
                .unwrap()
                .0
                .into_iter()
                .map(|x| x.thread_title)
                .collect::<Vec<_>>()
        }
    };
    let any = search::Filters::default();
    assert_eq!(found("tomato", any).await.len(), 3);
    let in_kitchen = search::Filters {
        board_id: kitchen.id,
        ..any
    };
    let mut k = found("tomato", in_kitchen).await;
    k.sort();
    assert_eq!(k, ["Bread", "Soup"]);
    let by_anna = search::Filters {
        author_id: anna.id,
        ..any
    };
    let mut a = found("tomato", by_anna).await;
    a.sort();
    assert_eq!(a, ["Beds", "Bread"]);
    let both = search::Filters {
        board_id: kitchen.id,
        author_id: anna.id,
        ..any
    };
    assert_eq!(found("tomato", both).await, ["Bread"]);
    // Newest first, with or without words.
    let newest = search::Filters {
        newest: true,
        ..by_anna
    };
    assert_eq!(found("tomato", newest).await, ["Beds", "Bread"]);
    assert_eq!(
        found("", by_anna).await,
        ["Beds", "Bread"],
        "everything Anna wrote"
    );
    // Something typed with nothing searchable in it is a search that finds
    // nothing, not a request to browse; blank space is.
    assert!(found("!!! 🍅", by_anna).await.is_empty());
    assert_eq!(found("   ", by_anna).await.len(), 2);
    // No words and no filter: nothing, as before.
    assert!(found("", any).await.is_empty());
    // An unknown board or author matches nothing, never everything.
    assert!(
        found(
            "tomato",
            search::Filters {
                board_id: -1,
                ..any
            }
        )
        .await
        .is_empty()
    );
    // Titles follow the board; an author filter leaves them out.
    assert_eq!(search::titles(&h.app, "b", any).await.unwrap().len(), 2);
    assert_eq!(
        search::titles(&h.app, "b", in_kitchen).await.unwrap().len(),
        1
    );
    assert!(
        search::titles(&h.app, "b", by_anna)
            .await
            .unwrap()
            .is_empty()
    );
    // Browsing never shows what isn't delivered yet.
    members::set_hold(&h.app, &anna, 30).await.unwrap();
    let anna_held = h.reload(&anna).await;
    posts::new_thread(
        &h.app,
        &anna_held,
        garden.id,
        "Held",
        "Not yet",
        true,
        h.now(),
    )
    .await
    .unwrap();
    assert!(!found("", by_anna).await.contains(&"Held".to_string()));
}

#[tokio::test]
async fn admins_can_close_a_thread_and_every_admin_action_is_logged() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let bertta = h.join(Some(&admin), "Bertta", "member").await;
    let b = h.board(&admin, "General").await;
    let other = h.board(&admin, "Other").await;
    let t = thread(&h, &anna, b.id, "Trip", "Where to?").await;

    // Only admins, and only delivered threads.
    assert!(matches!(
        moderation::set_locked(&h.app, &anna, t, true).await,
        Err(AppError::Forbidden(_))
    ));
    let (hidden, _) = posts::new_thread(&h.app, &anna, b.id, "Draft", "x", false, h.now())
        .await
        .unwrap();
    assert!(
        moderation::set_locked(&h.app, &admin, hidden.id, true)
            .await
            .is_err()
    );

    // A reply sent before closing is still delivered.
    let early = reply(&h, &bertta, t, "The coast!").await;
    let drafted = posts::save_reply(&h.app, &anna, t, "Mountains?", h.now())
        .await
        .unwrap();
    moderation::set_locked(&h.app, &admin, t, true)
        .await
        .unwrap();
    assert!(posts::get_thread(&h.app, t).await.unwrap().is_locked());
    next_delivery(&h).await;
    assert_eq!(
        posts::get_post(&h.app, early).await.unwrap().status,
        "delivered"
    );

    // Closed: no new drafts, no sending a draft, no reply by email. Admins may.
    let closed =
        |r: Result<_, AppError>| matches!(r, Err(AppError::Invalid(m)) if m.contains("closed"));
    assert!(closed(
        posts::save_reply(&h.app, &bertta, t, "Hm", h.now())
            .await
            .map(|_| ())
    ));
    assert!(closed(
        posts::send(&h.app, &anna, drafted.id, h.now())
            .await
            .map(|_| ())
    ));
    assert!(closed(
        posts::reply_now(&h.app, &bertta, t, "Hm", h.now())
            .await
            .map(|_| ())
    ));
    posts::reply_now(&h.app, &admin, t, "Closing this one.", h.now())
        .await
        .unwrap();

    // Reopened: replies work again.
    moderation::set_locked(&h.app, &admin, t, false)
        .await
        .unwrap();
    posts::send(&h.app, &anna, drafted.id, h.now())
        .await
        .unwrap();
    // Same state again: no new entry.
    moderation::set_locked(&h.app, &admin, t, false)
        .await
        .unwrap();

    // Other admin actions.
    next_delivery(&h).await;
    posts::delete(&h.app, &admin, early).await.unwrap();
    let own = reply(&h, &admin, t, "Mine").await;
    next_delivery(&h).await;
    posts::delete(&h.app, &admin, own).await.unwrap(); // not logged: their own
    posts::admin_update_thread(&h.app, &admin, t, "Summer trip", other.id)
        .await
        .unwrap();
    posts::admin_update_thread(&h.app, &admin, t, "Summer trip", other.id)
        .await
        .unwrap(); // nothing changed: not logged
    members::set_status(&h.app, &admin, bertta.id, "suspended")
        .await
        .unwrap();
    members::set_status(&h.app, &admin, bertta.id, "suspended")
        .await
        .unwrap();
    members::set_role(&h.app, &admin, anna.id, "admin")
        .await
        .unwrap();
    posts::delete_all_by(&h.app, &admin, bertta.id)
        .await
        .unwrap();

    assert!(matches!(
        moderation::entries(&h.app, &bertta, 0).await,
        Err(AppError::Forbidden(_))
    ));
    let (log, more) = moderation::entries(&h.app, &admin, 0).await.unwrap();
    assert!(!more);
    let got: Vec<(String, Option<String>, String)> = log
        .iter()
        .rev()
        .map(|e| (e.action.clone(), e.member_name.clone(), e.detail.clone()))
        .collect();
    let row = |a: &str, m: &str, d: &str| (a.to_string(), Some(m.to_string()), d.to_string());
    assert_eq!(
        got,
        [
            row("lock", "Anna", ""),
            row("unlock", "Anna", ""),
            row("delete_post", "Bertta", ""),
            row("rename", "Anna", "Trip"),
            row("move", "Anna", "General"),
            row("status", "Bertta", "suspended"),
            row("role", "Anna", "admin"),
            // Her one delivered post was already deleted above.
            row("delete_all_posts", "Bertta", "0"),
        ]
    );
    let deleted = log.iter().find(|e| e.action == "delete_post").unwrap();
    assert_eq!((deleted.thread_id, deleted.post_id), (Some(t), Some(early)));
    assert_eq!(deleted.thread_title.as_deref(), Some("Summer trip"));
    assert!(log.iter().all(|e| e.admin_name.as_deref() == Some("Admin")));
}

#[tokio::test]
async fn admin_changes_and_their_log_entries_are_saved_together() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let bertta = h.join(Some(&admin), "Bertta", "member").await;
    let b = h.board(&admin, "General").await;
    let other = h.board(&admin, "Other").await;

    // Unpublished threads (a draft, and one waiting for its batch) can't
    // be renamed or moved, and their titles never reach the log.
    let (draft, _) = posts::new_thread(&h.app, &anna, b.id, "Secret plan", "x", false, h.now())
        .await
        .unwrap();
    let (waiting, _) = posts::new_thread(&h.app, &anna, b.id, "Surprise", "y", true, h.now())
        .await
        .unwrap();
    for t in [&draft, &waiting] {
        assert!(
            posts::admin_update_thread(&h.app, &admin, t.id, "Renamed", other.id)
                .await
                .is_err()
        );
        let now = posts::get_thread(&h.app, t.id).await.unwrap();
        assert_eq!((now.title.as_str(), now.board_id), (t.title.as_str(), b.id));
    }
    assert!(
        moderation::entries(&h.app, &admin, 0)
            .await
            .unwrap()
            .0
            .is_empty()
    );

    // When the log can't be written, the change isn't made either, and
    // nothing it would have deleted is lost: images, files and notes.
    let t = thread(&h, &anna, b.id, "Trip", "Where?").await;
    use slowpost::service::notes;
    notes::save(&h.app, &anna, t, "Leaving on the 3rd", true, h.now())
        .await
        .unwrap();
    let d = posts::save_reply(&h.app, &bertta, t, "Coast", h.now())
        .await
        .unwrap();
    let kind = uploads::Kind::Post {
        full_quality: false,
    };
    let img = uploads::store(&h.app, &bertta, Some(d.id), jpeg(40, 30), kind, h.now())
        .await
        .unwrap();
    let body = format!("Coast\n\n![](/uploads/{})", img.id);
    posts::edit(&h.app, &bertta, d.id, None, &body, h.now())
        .await
        .unwrap();
    posts::send(&h.app, &bertta, d.id, h.now()).await.unwrap();
    let p = d.id;
    next_delivery(&h).await;
    let file = uploads::file_path(&h.app, &img.path);
    assert!(file.exists());
    let intact = || async {
        assert!(
            uploads::get(&h.app, img.id).await.is_ok(),
            "upload row kept"
        );
        assert!(file.exists(), "file kept");
        assert_eq!(
            notes::get(&h.app, t).await.unwrap().body_md,
            "Leaving on the 3rd"
        );
    };
    sqlx::query(
        "CREATE TRIGGER no_log BEFORE INSERT ON mod_log BEGIN SELECT RAISE(ABORT, 'log down'); END",
    )
    .execute(&h.app.db)
    .await
    .unwrap();
    assert!(
        moderation::set_locked(&h.app, &admin, t, true)
            .await
            .is_err()
    );
    assert!(!posts::get_thread(&h.app, t).await.unwrap().is_locked());
    assert!(
        posts::admin_update_thread(&h.app, &admin, t, "Summer", other.id)
            .await
            .is_err()
    );
    assert_eq!(posts::get_thread(&h.app, t).await.unwrap().title, "Trip");
    assert!(posts::delete(&h.app, &admin, p).await.is_err());
    assert_eq!(
        posts::get_post(&h.app, p).await.unwrap().status,
        "delivered"
    );
    intact().await;
    assert!(
        members::set_status(&h.app, &admin, bertta.id, "suspended")
            .await
            .is_err()
    );
    assert_eq!(h.reload(&bertta).await.status, "active");
    assert!(
        members::set_role(&h.app, &admin, anna.id, "admin")
            .await
            .is_err()
    );
    assert_eq!(h.reload(&anna).await.role, "member");
    assert!(posts::delete_all_by(&h.app, &admin, anna.id).await.is_err());
    assert!(
        posts::delete_all_by(&h.app, &admin, bertta.id)
            .await
            .is_err()
    );
    assert_eq!(posts::get_thread(&h.app, t).await.unwrap().title, "Trip");
    assert_eq!(
        posts::get_post(&h.app, p).await.unwrap().status,
        "delivered"
    );
    intact().await;

    // Back up: a retry does it, and logs it.
    sqlx::query("DROP TRIGGER no_log")
        .execute(&h.app.db)
        .await
        .unwrap();
    moderation::set_locked(&h.app, &admin, t, true)
        .await
        .unwrap();
    posts::delete(&h.app, &admin, p).await.unwrap();
    assert!(uploads::get(&h.app, img.id).await.is_err(), "row gone");
    assert!(!file.exists(), "file gone after the commit");
    posts::delete_all_by(&h.app, &admin, anna.id).await.unwrap();
    assert_eq!(notes::get(&h.app, t).await.unwrap().body_md, "");
    let (log, _) = moderation::entries(&h.app, &admin, 0).await.unwrap();
    let actions: Vec<&str> = log.iter().rev().map(|e| e.action.as_str()).collect();
    assert_eq!(actions, ["lock", "delete_post", "delete_all_posts"]);
}

#[tokio::test]
async fn bookmarks_are_private_and_only_on_posts_the_reader_can_see() {
    use slowpost::service::bookmarks;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let (thread, first) = posts::new_thread(&h.app, &admin, board.id, "Hello", "Hi", true, h.now())
        .await
        .unwrap();
    // A draft, even the reader's own, can't be bookmarked; a delivered
    // post can, and a second one replaces the first.
    let (draft_thread, draft) =
        posts::new_thread(&h.app, &anna, board.id, "Mine", "Draft", false, h.now())
            .await
            .unwrap();
    assert!(
        bookmarks::set(&h.app, &anna, draft.id, h.now())
            .await
            .is_err()
    );
    assert!(
        bookmarks::set(&h.app, &admin, draft.id, h.now())
            .await
            .is_err()
    );
    assert!(
        bookmarks::set(&h.app, &anna, 999_999, h.now())
            .await
            .is_err()
    );
    assert_eq!(
        bookmarks::set(&h.app, &anna, first.id, h.now())
            .await
            .unwrap(),
        thread.id
    );
    let (second, _) = posts::reply_now(&h.app, &admin, thread.id, "Again", h.now())
        .await
        .unwrap();
    bookmarks::set(&h.app, &anna, second.id, h.now())
        .await
        .unwrap();
    let b = bookmarks::get(&h.app, &anna).await.unwrap().unwrap();
    assert_eq!(
        (b.post_id, b.thread_id, b.thread_title.as_str()),
        (second.id, thread.id, "Hello")
    );
    assert_eq!(bookmarks::get(&h.app, &admin).await.unwrap(), None);
    // The title is looked up, not kept.
    sqlx::query("UPDATE threads SET title = 'Renamed' WHERE id = ?")
        .bind(thread.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    assert_eq!(
        bookmarks::get(&h.app, &anna)
            .await
            .unwrap()
            .unwrap()
            .thread_title,
        "Renamed"
    );

    // Saving and removing it leaves read marks alone.
    let unread_before = posts::unread_through(&h.app, &anna, i64::MAX)
        .await
        .unwrap()
        .len();
    bookmarks::set(&h.app, &anna, first.id, h.now())
        .await
        .unwrap();
    bookmarks::clear(&h.app, &anna).await.unwrap();
    assert_eq!(
        posts::unread_through(&h.app, &anna, i64::MAX)
            .await
            .unwrap()
            .len(),
        unread_before
    );
    assert!(unread_before > 0);

    // Removing the thread removes the bookmark with it.
    bookmarks::set(&h.app, &anna, first.id, h.now())
        .await
        .unwrap();
    sqlx::query("DELETE FROM threads WHERE id = ?")
        .bind(thread.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    assert_eq!(bookmarks::get(&h.app, &anna).await.unwrap(), None);
    let _ = draft_thread;
}

#[tokio::test]
async fn leaving_or_being_removed_drops_the_bookmark() {
    use slowpost::service::{bookmarks, members};
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let board = h.board(&admin, "General").await;
    // The bookmarks are on the admin's post, which stays.
    let (_, post) = posts::new_thread(&h.app, &admin, board.id, "Hello", "Hi", true, h.now())
        .await
        .unwrap();
    let count = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM bookmarks")
            .fetch_one(&h.app.db)
            .await
            .unwrap()
    };
    bookmarks::set(&h.app, &anna, post.id, h.now())
        .await
        .unwrap();
    bookmarks::set(&h.app, &pekka, post.id, h.now())
        .await
        .unwrap();
    assert_eq!(count().await, 2);
    members::leave(&h.app, &anna, false).await.unwrap();
    assert_eq!(count().await, 1);
    members::set_status(&h.app, &admin, pekka.id, "removed")
        .await
        .unwrap();
    assert_eq!(count().await, 0);
    posts::get_thread(&h.app, post.thread_id).await.unwrap();
}

#[tokio::test]
async fn an_unused_invite_is_reminded_once_a_day_before_it_expires() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    auth::create_invite(&h.app, Some(&anna), "member", h.now())
        .await
        .unwrap();
    let before = h.mail.sent.lock().unwrap().len();
    // Nearly six days on: more than a day left, nothing yet.
    h.advance(Duration::days(6) - Duration::minutes(5));
    assert_eq!(
        auth::remind_unused_invites(&h.app, h.now()).await.unwrap(),
        0
    );
    h.advance(Duration::minutes(10));
    assert_eq!(
        auth::remind_unused_invites(&h.app, h.now()).await.unwrap(),
        1
    );
    {
        let sent = h.mail.sent.lock().unwrap();
        assert_eq!(sent.len(), before + 1);
        let e = sent.last().unwrap();
        assert_eq!(e.to, anna.email);
        assert!(e.subject.contains("expires soon"), "{}", e.subject);
        assert!(e.text.contains("The invite you made on"), "{}", e.text);
        assert!(e.text.contains("http://forum.test/invites"), "{}", e.text);
    }
    // Once only, through the rest of its life and after it.
    for _ in 0..3 {
        h.advance(Duration::hours(12));
        assert_eq!(
            auth::remind_unused_invites(&h.app, h.now()).await.unwrap(),
            0
        );
    }
    assert_eq!(h.mail.sent.lock().unwrap().len(), before + 1);
}

#[tokio::test]
async fn invite_reminders_skip_used_revoked_and_unowned_invites_and_group_the_rest() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let liisa = h.join(Some(&admin), "Liisa", "member").await;
    // Anna: two open invites, one email. Pekka: one revoked, one used.
    // Liisa: removed. And one from the command line.
    for _ in 0..2 {
        auth::create_invite(&h.app, Some(&anna), "member", h.now())
            .await
            .unwrap();
    }
    let (revoked, _) = auth::create_invite(&h.app, Some(&pekka), "member", h.now())
        .await
        .unwrap();
    auth::revoke_invite(&h.app, &pekka, revoked.id, h.now())
        .await
        .unwrap();
    h.join(Some(&pekka), "Matti", "member").await;
    auth::create_invite(&h.app, Some(&liisa), "member", h.now())
        .await
        .unwrap();
    members::set_status(&h.app, &admin, liisa.id, "removed")
        .await
        .unwrap();
    auth::create_invite(&h.app, None, "member", h.now())
        .await
        .unwrap();
    let before = h.mail.sent.lock().unwrap().len();
    h.advance(Duration::days(6) + Duration::hours(1));
    assert_eq!(
        auth::remind_unused_invites(&h.app, h.now()).await.unwrap(),
        1
    );
    let sent = h.mail.sent.lock().unwrap();
    assert_eq!(sent.len(), before + 1);
    let e = sent.last().unwrap();
    assert_eq!(e.to, anna.email);
    assert!(e.text.contains("2 of your invites"), "{}", e.text);
}

#[tokio::test]
async fn an_invite_reminder_is_in_the_inviters_language() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    members::set_language(&h.app, &anna, "fi").await.unwrap();
    auth::create_invite(&h.app, Some(&anna), "member", h.now())
        .await
        .unwrap();
    h.advance(Duration::days(6) + Duration::hours(1));
    auth::remind_unused_invites(&h.app, h.now()).await.unwrap();
    let sent = h.mail.sent.lock().unwrap();
    let e = sent.last().unwrap();
    assert!(e.subject.starts_with("Kutsusi foorumille"), "{}", e.subject);
    assert!(e.text.contains("Kutsu, jonka teit "), "{}", e.text);
    assert!(e.text.contains(" klo "), "{}", e.text);
}

#[tokio::test]
async fn an_invite_reminder_names_the_real_expiry_even_minutes_before_it() {
    // The first tick after an upgrade can find an invite with minutes left.
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    auth::create_invite(&h.app, Some(&anna), "member", h.now())
        .await
        .unwrap();
    h.advance(Duration::days(7) - Duration::minutes(5));
    assert_eq!(
        auth::remind_unused_invites(&h.app, h.now()).await.unwrap(),
        1
    );
    let sent = h.mail.sent.lock().unwrap();
    let e = sent.last().unwrap();
    assert!(
        e.text.contains("It stops working on Sat 26 Dec, 12:00."),
        "{}",
        e.text
    );
    assert!(!e.text.contains("about a day"), "{}", e.text);
}

#[tokio::test]
async fn a_grouped_invite_reminder_names_the_earliest_expiry() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    auth::create_invite(&h.app, Some(&anna), "member", h.now())
        .await
        .unwrap();
    h.advance(Duration::hours(6));
    auth::create_invite(&h.app, Some(&anna), "member", h.now())
        .await
        .unwrap();
    h.advance(Duration::days(6) + Duration::hours(1));
    assert_eq!(
        auth::remind_unused_invites(&h.app, h.now()).await.unwrap(),
        1
    );
    let sent = h.mail.sent.lock().unwrap();
    let e = sent.last().unwrap();
    assert!(e.text.contains("2 of your invites"), "{}", e.text);
    assert!(
        e.text
            .contains("The first of them stops working on Sat 26 Dec, 12:00."),
        "{}",
        e.text
    );
}

/// Holds its first email until released, so a test can change things while
/// the scheduler waits on the mail server.
#[derive(Default)]
struct SlowFirstMail {
    first_taken: std::sync::atomic::AtomicBool,
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
    sent: std::sync::Mutex<Vec<slowpost::service::Email>>,
}

#[async_trait::async_trait]
impl slowpost::service::mail::Mailer for SlowFirstMail {
    async fn send(&self, e: slowpost::service::Email) -> anyhow::Result<()> {
        if !self
            .first_taken
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            self.started.notify_one();
            self.release.notified().await;
        }
        self.sent.lock().unwrap().push(e);
        Ok(())
    }
}

#[tokio::test]
async fn invite_reminders_recheck_each_inviter_after_a_slow_email() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let liisa = h.join(Some(&admin), "Liisa", "member").await;
    for m in [&anna, &pekka] {
        auth::create_invite(&h.app, Some(m), "member", h.now())
            .await
            .unwrap();
    }
    let (_, liisas) = auth::create_invite(&h.app, Some(&liisa), "member", h.now())
        .await
        .unwrap();
    h.advance(Duration::days(6) + Duration::hours(1));

    let slow = std::sync::Arc::new(SlowFirstMail::default());
    let mut app = h.app.clone();
    app.mailer = slow.clone();
    let now = h.now();
    let run = tokio::spawn(async move { auth::remind_unused_invites(&app, now).await });
    // Anna's email is on its way. Meanwhile Pekka is suspended and the
    // person Liisa invited joins.
    tokio::time::timeout(std::time::Duration::from_secs(5), slow.started.notified())
        .await
        .expect("the first reminder email started");
    members::set_status(&h.app, &admin, pekka.id, "suspended")
        .await
        .unwrap();
    auth::start_join(&h.app, &liisas, "matti@example.org", "Matti", h.now())
        .await
        .unwrap();
    auth::redeem(&h.app, &h.last_link_token(), h.now())
        .await
        .unwrap();
    slow.release.notify_one();

    assert_eq!(run.await.unwrap().unwrap(), 1);
    let sent = slow.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, anna.email);
}

// ---------------------------------------------------------------- reports

#[tokio::test]
async fn a_report_reaches_the_admins_and_no_one_else() {
    use slowpost::service::reports;
    let h = h_instant().await;
    let admin = h.admin().await;
    let inka = h.join(Some(&admin), "Inka", "admin").await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let board = h.board(&admin, "General").await;
    let t = thread(&h, &anna, board.id, "Trip", "Hello").await;
    let post = reply(&h, &pekka, t, "Something rude").await;
    h.deliver().await;
    h.mail.take();

    let err = |r: Result<(), AppError>| match r {
        Err(AppError::Invalid(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(
        err(reports::report(&h.app, &anna, post, "  ", h.now()).await).starts_with("Say briefly")
    );
    assert!(
        err(reports::report(&h.app, &pekka, post, "Mine", h.now()).await).contains("your own post")
    );
    reports::report(&h.app, &anna, post, "Not kind to Inka.", h.now())
        .await
        .unwrap();

    // Both admins are told, each in their own words; neither Anna nor
    // Pekka gets anything.
    let sent = h.mail.take();
    let mut to: Vec<_> = sent.iter().map(|e| e.to.as_str()).collect();
    to.sort();
    assert_eq!(to, ["admin@example.org", "inka@example.org"]);
    let e = &sent[0];
    assert_eq!(e.subject, "Anna reported a post");
    assert!(
        e.text
            .contains("Anna reported a post by Pekka in the thread \"Trip\":\n\nNot kind to Inka.")
    );
    assert!(
        e.text
            .contains(&format!("http://forum.test/t/{t}#p-{post}"))
    );
    assert!(e.text.contains("Pekka isn't told about the report."));

    // Once is enough while it's open.
    assert!(err(reports::report(&h.app, &anna, post, "Again", h.now()).await).contains("already"));
    assert!(reports::open(&h.app, &anna).await.is_err());
    let open = reports::open(&h.app, &inka).await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(
        (
            open[0].reporter_name.as_str(),
            open[0].author_name.as_str(),
            open[0].reason.as_str()
        ),
        ("Anna", "Pekka", "Not kind to Inka.")
    );
    assert!(
        reports::resolve(&h.app, &anna, open[0].id, h.now())
            .await
            .is_err()
    );
    reports::resolve(&h.app, &inka, open[0].id, h.now())
        .await
        .unwrap();
    assert_eq!(reports::open_count(&h.app).await.unwrap(), 0);
    assert!(matches!(
        reports::resolve(&h.app, &inka, open[0].id, h.now()).await,
        Err(AppError::NotFound)
    ));
    // Done, so it can be reported again.
    reports::report(&h.app, &anna, post, "It happened again.", h.now())
        .await
        .unwrap();
    assert_eq!(reports::open_count(&h.app).await.unwrap(), 1);

    // An admin who reports isn't mailed their own report.
    h.mail.take();
    reports::report(&h.app, &inka, post, "Agreed.", h.now())
        .await
        .unwrap();
    let to: Vec<_> = h.mail.take().into_iter().map(|e| e.to).collect();
    assert_eq!(to, ["admin@example.org"]);
}

#[tokio::test]
async fn only_delivered_posts_can_be_reported_and_not_too_often() {
    use slowpost::service::reports;
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let t = thread(&h, &admin, board.id, "Trip", "Hello").await;
    // Waiting for its batch: nobody else can see it yet.
    let waiting = reply(&h, &admin, t, "Soon").await;
    assert!(matches!(
        reports::report(&h.app, &anna, waiting, "What", h.now()).await,
        Err(AppError::NotFound)
    ));
    let mut ids = vec![];
    for i in 0..11 {
        let (t, _) = posts::new_thread(
            &h.app,
            &admin,
            board.id,
            &format!("T{i}"),
            "x",
            true,
            h.now(),
        )
        .await
        .unwrap();
        ids.push(posts::first_post_id(&h.app, t.id).await.unwrap().unwrap());
    }
    next_delivery(&h).await;
    for id in &ids[..10] {
        reports::report(&h.app, &anna, *id, "Spam", h.now())
            .await
            .unwrap();
    }
    assert!(matches!(
        reports::report(&h.app, &anna, ids[10], "Spam", h.now()).await,
        Err(AppError::Invalid(m)) if m.contains("many reports")
    ));
    h.advance(Duration::days(1));
    reports::report(&h.app, &anna, ids[10], "Spam", h.now())
        .await
        .unwrap();
    // A deleted post's report stays, marked so.
    posts::delete(&h.app, &admin, ids[0]).await.unwrap();
    let open = reports::open(&h.app, &admin).await.unwrap();
    assert_eq!(open.len(), 11);
    assert_eq!(open[0].post_status, "deleted");
}

/// A post by an admin: the other admins are told, the author isn't, even
/// though they can see the report on the admin page.
#[tokio::test]
async fn reporting_an_admins_post_doesnt_email_that_admin() {
    use slowpost::service::reports;
    let h = h_instant().await;
    let admin = h.admin().await;
    h.join(Some(&admin), "Inka", "admin").await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let t = thread(&h, &admin, board.id, "Rules", "Be nice").await;
    let post = posts::first_post_id(&h.app, t).await.unwrap().unwrap();
    h.mail.take();
    reports::report(&h.app, &anna, post, "Too strict.", h.now())
        .await
        .unwrap();
    let to: Vec<_> = h.mail.take().into_iter().map(|e| e.to).collect();
    assert_eq!(to, ["inka@example.org"]);
}

// ---------------------------------------------------------------- scheduled posts

/// Saves a reply draft and sends it for `at`.
async fn reply_at(
    h: &H,
    by: &Member,
    thread: i64,
    at: chrono::DateTime<chrono::Utc>,
) -> (i64, chrono::DateTime<chrono::Utc>) {
    let d = posts::save_reply(&h.app, by, thread, "Book club: chapter 3", h.now())
        .await
        .unwrap();
    let eta = posts::send_at(&h.app, by, d.id, Some(at), h.now())
        .await
        .unwrap();
    (d.id, eta)
}

async fn status(h: &H, id: i64) -> String {
    posts::get_post(&h.app, id).await.unwrap().status
}

async fn set_batched(h: &H, batched: bool) {
    use slowpost::service::settings;
    let mut s = settings::load(&h.app).await.unwrap();
    s.batched = batched;
    settings::save(&h.app, &s).await.unwrap();
}

#[tokio::test]
async fn a_scheduled_post_waits_for_its_time_without_batches() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Books").await;
    let t = thread(&h, &admin, board.id, "Club", "Hello").await;
    // Saturday noon; Friday morning is six days away.
    let friday = hel(2026, 12, 25, 9, 0);
    let (id, eta) = reply_at(&h, &anna, t, friday).await;
    assert_eq!(eta, friday);
    assert_eq!(status(&h, id).await, "waiting");
    // Nobody else sees it, and the ticks leave it alone.
    let page = posts::thread_page(&h.app, &admin, t).await.unwrap();
    assert!(page.posts.iter().all(|v| v.post.id != id));
    let mine = posts::thread_page(&h.app, &anna, t).await.unwrap();
    assert_eq!(mine.waiting[0].1, friday);
    h.set(friday - Duration::minutes(1));
    assert_eq!(h.deliver().await, 0);
    h.set(friday);
    assert_eq!(h.deliver().await, 1);
    assert_eq!(status(&h, id).await, "delivered");
}

#[tokio::test]
async fn a_suspended_member_posts_nothing_more() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Books").await;
    let t = thread(&h, &admin, board.id, "Club", "Hello").await;
    h.advance(Duration::days(1));
    h.deliver().await;
    let friday = h.now() + Duration::days(6);
    let (first, _) = reply_at(&h, &anna, t, friday).await;
    posts::reply_now(&h.app, &anna, t, "And one for the next batch", h.now())
        .await
        .unwrap();
    members::set_status(&h.app, &admin, anna.id, "suspended")
        .await
        .unwrap();
    h.set(friday + Duration::days(1));
    assert_eq!(h.deliver().await, 0);

    // Nothing is lost if they're let back in: one draft holds both.
    members::set_status(&h.app, &admin, anna.id, "active")
        .await
        .unwrap();
    h.advance(Duration::days(1));
    assert_eq!(h.deliver().await, 0);
    let anna = h.reload(&anna).await;
    let d = posts::reply_draft(&h.app, &anna, t).await.unwrap().unwrap();
    assert!(d.body_md.contains("chapter 3") && d.body_md.contains("next batch"));
    assert_eq!((d.not_before, d.id), (None, first));
}

/// What someone sends before leaving on their own, such as a goodbye, goes
/// out as they meant it to.
#[tokio::test]
async fn a_leaving_members_waiting_post_still_goes_out() {
    for erase in [false, true] {
        let h = h().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let board = h.board(&admin, "Books").await;
        let t = thread(&h, &admin, board.id, "Club", "Hello").await;
        h.advance(Duration::days(1));
        h.deliver().await;
        posts::reply_now(&h.app, &anna, t, "Goodbye, all", h.now())
            .await
            .unwrap();
        members::leave(&h.app, &anna, erase).await.unwrap();
        h.advance(Duration::days(1));
        assert_eq!(h.deliver().await, usize::from(!erase));
    }
}

/// A post delivered at the moment its author presses "Withdraw" is out:
/// calling it a draft again would leave it in everyone's thread.
#[tokio::test]
async fn withdrawing_and_delivering_do_not_race() {
    for head_start in 0..8 {
        let h = h().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let board = h.board(&admin, "Books").await;
        let t = thread(&h, &admin, board.id, "Club", "Hello").await;
        h.advance(Duration::days(1));
        h.deliver().await;
        let (p, eta) = posts::reply_now(&h.app, &anna, t, "Oops", h.now())
            .await
            .unwrap();
        h.set(eta);
        let withdraw = async {
            for _ in 0..head_start {
                slowpost::service::settings::load(&h.app).await.unwrap();
            }
            posts::withdraw(&h.app, &anna, p.id).await
        };
        let (withdrawn, _) = tokio::join!(withdraw, posts::deliver_due(&h.app, eta));
        let page = posts::thread_page(&h.app, &admin, t).await.unwrap();
        let seen = page.posts.iter().any(|v| v.post.id == p.id);
        assert_eq!(withdrawn.is_ok(), !seen, "head start {head_start}");
    }
}

#[tokio::test]
async fn a_scheduled_post_also_waits_for_the_authors_hold() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "Books").await;
    let t = thread(&h, &admin, board.id, "Club", "Hello").await;
    sqlx::query("UPDATE members SET hold_minutes = 30 WHERE id = ?")
        .bind(admin.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    let admin = h.reload(&admin).await;
    // Ten minutes from now: the half-hour hold still applies.
    let soon = h.now() + Duration::minutes(10);
    let (id, eta) = reply_at(&h, &admin, t, soon).await;
    assert_eq!(eta, h.now() + Duration::minutes(30));
    h.set(soon);
    assert_eq!(h.deliver().await, 0);
    h.set(eta);
    assert_eq!(h.deliver().await, 1);
    assert_eq!(status(&h, id).await, "delivered");
}

/// In batches a time between two slots means the next slot after it.
#[tokio::test]
async fn a_scheduled_post_goes_with_the_first_batch_after_its_time() {
    let h = h().await; // batches at 07:00 and 18:00, a 30-minute hold
    let admin = h.admin().await;
    let board = h.board(&admin, "Books").await;
    let t = thread(&h, &admin, board.id, "Club", "Hello").await;
    let monday_noon = hel(2026, 12, 21, 12, 0);
    let (id, eta) = reply_at(&h, &admin, t, monday_noon).await;
    assert_eq!(eta, hel(2026, 12, 21, 18, 0));
    for at in [
        hel(2026, 12, 19, 18, 0),
        hel(2026, 12, 20, 18, 0),
        hel(2026, 12, 21, 7, 0),
        monday_noon,
    ] {
        h.set(at);
        h.deliver().await;
        assert_eq!(status(&h, id).await, "waiting", "{at}");
    }
    h.set(hel(2026, 12, 21, 18, 0));
    h.deliver().await;
    assert_eq!(status(&h, id).await, "delivered");
    // Exactly on a slot: that slot.
    let (id, eta) = reply_at(&h, &admin, t, hel(2026, 12, 22, 7, 0)).await;
    assert_eq!(eta, hel(2026, 12, 22, 7, 0));
    h.set(eta);
    h.deliver().await;
    assert_eq!(status(&h, id).await, "delivered");
}

/// Switching to instant delivery sends every waiting post within a minute,
/// but not one whose time hasn't come; and switching to batches doesn't
/// send it early either.
#[tokio::test]
async fn switching_modes_before_the_date_keeps_the_time() {
    let h = h().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "Books").await;
    let t = thread(&h, &admin, board.id, "Club", "Hello").await;
    let friday = hel(2026, 12, 25, 9, 0);
    let (id, eta) = reply_at(&h, &admin, t, friday).await;
    assert_eq!(eta, hel(2026, 12, 25, 18, 0));
    h.set(hel(2026, 12, 23, 10, 0));
    set_batched(&h, false).await;
    h.deliver().await;
    assert_eq!(status(&h, id).await, "waiting");
    let page = posts::thread_page(&h.app, &admin, t).await.unwrap();
    assert_eq!(
        page.waiting[0].1, friday,
        "the time it shows follows the mode"
    );
    h.set(friday - Duration::minutes(1));
    h.deliver().await;
    assert_eq!(status(&h, id).await, "waiting");

    // Back to batches, a minute before the time: the next slot after it.
    set_batched(&h, true).await;
    h.set(friday);
    h.deliver().await;
    assert_eq!(status(&h, id).await, "waiting");
    h.set(hel(2026, 12, 25, 18, 0));
    h.deliver().await;
    assert_eq!(status(&h, id).await, "delivered");
}

#[tokio::test]
async fn a_scheduled_time_must_be_ahead_and_not_too_far() {
    use slowpost::service::AppError;
    let h = h_instant().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "Books").await;
    let t = thread(&h, &admin, board.id, "Club", "Hello").await;
    let d = posts::save_reply(&h.app, &admin, t, "Later", h.now())
        .await
        .unwrap();
    for at in [h.now(), h.now() + Duration::days(91)] {
        assert!(matches!(
            posts::send_at(&h.app, &admin, d.id, Some(at), h.now()).await,
            Err(AppError::Invalid(_))
        ));
    }
    assert_eq!(status(&h, d.id).await, "draft");
    // Withdrawing forgets the time: sent again, it goes at once.
    posts::send_at(
        &h.app,
        &admin,
        d.id,
        Some(h.now() + Duration::days(2)),
        h.now(),
    )
    .await
    .unwrap();
    let p = posts::withdraw(&h.app, &admin, d.id).await.unwrap();
    assert_eq!(p.not_before, None);
    posts::send(&h.app, &admin, p.id, h.now()).await.unwrap();
    assert_eq!(status(&h, p.id).await, "delivered");
}

/// A new thread sent for later stays out of sight until then, like any
/// thread waiting for delivery.
#[tokio::test]
async fn a_scheduled_thread_appears_at_its_time() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Books").await;
    let (t, p) = posts::new_thread(
        &h.app,
        &admin,
        board.id,
        "January book",
        "Vote!",
        false,
        h.now(),
    )
    .await
    .unwrap();
    let at = h.now() + Duration::days(1);
    posts::send_at(&h.app, &admin, p.id, Some(at), h.now())
        .await
        .unwrap();
    assert!(posts::thread_page(&h.app, &anna, t.id).await.is_err());
    h.set(at);
    h.deliver().await;
    assert!(posts::thread_page(&h.app, &anna, t.id).await.is_ok());
}

/// Full-quality images stored by an older version are cleaned once.
#[tokio::test]
async fn stored_images_lose_the_metadata_that_was_left_in_them() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "General").await;
    let (_, p) = posts::new_thread(&h.app, &admin, b.id, "Photo", "Look", false, h.now())
        .await
        .unwrap();
    let mut stored = Vec::new();
    for full_quality in [true, true, true, false] {
        let kind = uploads::Kind::Post { full_quality };
        let u = uploads::store(&h.app, &admin, Some(p.id), jpeg(40, 30), kind, h.now())
            .await
            .unwrap();
        let file = uploads::file_path(&h.app, &u.path);
        stored.push((u, file));
    }
    let clean = std::fs::read(&stored[0].1).unwrap();
    // As an older version would have left them: one with a second picture
    // after its end, one that can't be read, and one that is missing.
    let old = [&clean[..], b"GPS 60.17N 24.94E"].concat();
    std::fs::write(&stored[0].1, &old).unwrap();
    sqlx::query("UPDATE uploads SET bytes = bytes + 17 WHERE id = ?")
        .bind(stored[0].0.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    std::fs::write(&stored[1].1, b"no picture").unwrap();
    std::fs::remove_file(&stored[2].1).unwrap();

    slowpost::scheduler::tick(&h.app).await.unwrap();
    assert_eq!(std::fs::read(&stored[0].1).unwrap(), clean);
    assert_eq!(std::fs::read(&stored[1].1).unwrap(), b"no picture");
    let now = uploads::get(&h.app, stored[0].0.id).await.unwrap();
    assert_eq!(now.bytes, stored[0].0.bytes, "counts against the quota");
    // Once is enough.
    std::fs::write(&stored[0].1, &old).unwrap();
    slowpost::scheduler::tick(&h.app).await.unwrap();
    assert_eq!(std::fs::read(&stored[0].1).unwrap(), old);
}

// ------------------------------------------------------ emails, eventually

/// Sends to the fake mailer, except that the email after `0` more never ends.
struct Stuck(std::sync::Arc<FakeMailer>, std::sync::Mutex<usize>);

#[async_trait::async_trait]
impl Mailer for Stuck {
    async fn send(&self, e: Email) -> anyhow::Result<()> {
        let left = {
            let mut left = self.1.lock().unwrap();
            let now = *left;
            *left = now.saturating_sub(1);
            now
        };
        if left == 0 {
            std::future::pending::<()>().await;
        }
        self.0.send(e).await
    }
}

/// The app with a mail server that stops answering after `n` emails.
fn stuck_after(h: &H, n: usize) -> App {
    let mut app = h.app.clone();
    app.mailer = std::sync::Arc::new(Stuck(h.mail.clone(), n.into()));
    app
}

/// Runs `work` until it waits for the mail server, and ends it there, as
/// ending the program would.
async fn cut_short<T: Send + 'static>(
    h: &H,
    after: usize,
    work: impl Future<Output = T> + Send + 'static,
) {
    let task = tokio::spawn(work);
    while h.mail.sent.lock().unwrap().len() < after {
        tokio::task::yield_now().await;
    }
    // The next one is on its way by now, or it's still being written: both
    // are places to stop at.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!task.is_finished());
    task.abort();
    let _ = task.await;
}

/// An instant forum with a thread that everyone but the admin follows.
async fn followed(names: &[&str]) -> (H, Member, Vec<Member>, i64) {
    let h = h_instant().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Trip", "Where to?", true, h.now())
        .await
        .unwrap();
    let mut members = Vec::new();
    for name in names {
        let m = h.join(Some(&admin), name, "member").await;
        prefs::set(&h.app, &m, t.id, Mode::Followed).await.unwrap();
        members.push(m);
    }
    slowpost::scheduler::tick(&h.app).await.unwrap();
    h.mail.take();
    (h, admin, members, t.id)
}

#[tokio::test]
async fn a_follow_email_that_fails_is_sent_later() {
    let (h, admin, m, t) = followed(&["Anna", "Bo"]).await;
    let follow = async |h: &H| digest::send_followed(&h.app, h.now()).await.unwrap();
    posts::reply_now(&h.app, &admin, t, "The coast.", h.now())
        .await
        .unwrap();
    *h.mail.fail.lock().unwrap() = true;
    assert_eq!(follow(&h).await, 0);
    *h.mail.fail.lock().unwrap() = false;
    // Not every 20 seconds.
    h.advance(Duration::minutes(4));
    assert_eq!(follow(&h).await, 0);
    posts::reply_now(&h.app, &admin, t, "In June.", h.now())
        .await
        .unwrap();
    h.advance(Duration::minutes(1));
    assert_eq!(follow(&h).await, 2);
    let mail = h.mail.take();
    for (e, m) in mail.iter().zip(&m) {
        assert_eq!(e.to, m.email);
        assert!(e.text.contains("The coast.") && e.text.contains("In June."));
    }
    assert_eq!(follow(&h).await, 0);

    // The same for an address that doesn't work, once it does.
    sqlx::query("UPDATE members SET last_follow_seq = 1 WHERE id = ?")
        .bind(m[0].id)
        .execute(&h.app.db)
        .await
        .unwrap();
    // A new start, with nothing remembered.
    let app = App::with_clock(
        h.app.db.clone(),
        (*h.app.cfg).clone(),
        h.mail.clone(),
        std::sync::Arc::new({
            let now = h.now();
            move || now
        }),
    );
    assert_eq!(digest::send_followed(&app, h.now()).await.unwrap(), 1);
}

#[tokio::test]
async fn a_restart_in_the_middle_of_the_follow_emails_loses_nobody() {
    let (h, admin, m, t) = followed(&["Anna", "Bo", "Cia", "Dan"]).await;
    posts::reply_now(&h.app, &admin, t, "News", h.now())
        .await
        .unwrap();
    let (app, now) = (stuck_after(&h, 2), h.now());
    cut_short(&h, 2, async move { digest::send_followed(&app, now).await }).await;
    assert_eq!(h.mail.sent.lock().unwrap().len(), 2);
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 2);
    let to: Vec<String> = h.mail.take().into_iter().map(|e| e.to).collect();
    let all: Vec<String> = m.into_iter().map(|m| m.email).collect();
    assert_eq!(to, all, "everyone once");
}

#[tokio::test]
async fn a_restart_in_the_middle_of_the_digest_loses_nobody() {
    let (h, admin, m, t) = followed(&["Anna", "Bo", "Cia"]).await;
    for m in &m {
        prefs::set(&h.app, m, t, Mode::Normal).await.unwrap();
    }
    // More than fits in one email: the rest is for the next digest.
    for i in 0..digest::MAX_POSTS + 5 {
        posts::reply_now(&h.app, &admin, t, &format!("News {i}."), h.now())
            .await
            .unwrap();
    }
    // A Monday, for the weekly ones.
    h.set(hel(2026, 12, 21, 7, 0));
    let (app, now) = (stuck_after(&h, 1), h.now());
    cut_short(&h, 1, async move { digest::run_if_due(&app, now).await }).await;
    h.advance(Duration::minutes(1));
    posts::reply_now(&h.app, &admin, t, "Later", h.now())
        .await
        .unwrap();
    assert!(digest::run_if_due(&h.app, h.now()).await.unwrap().is_some());
    assert_eq!(digest::run_if_due(&h.app, h.now()).await.unwrap(), None);
    let mail = h.mail.take();
    for m in &m {
        let to_them: Vec<&Email> = mail.iter().filter(|e| e.to == m.email).collect();
        assert_eq!(to_them.len(), 1, "{}", m.email);
        assert!(to_them[0].text.contains("News 0.") && !to_them[0].text.contains("Later"));
    }
}

#[tokio::test]
async fn an_outage_over_monday_only_delays_the_weekly_digest() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    sqlx::query("UPDATE members SET digest = 'weekly' WHERE id = ?")
        .bind(anna.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    let b = h.board(&admin, "General").await;
    // Sunday's digest is the last before the outage.
    h.set(hel(2026, 12, 20, 7, 0));
    digest::run_if_due(&h.app, h.now()).await.unwrap();
    posts::new_thread(&h.app, &admin, b.id, "Trip", "Where to?", true, h.now())
        .await
        .unwrap();
    h.mail.take();
    let to_anna = async |h: &H| {
        digest::run_if_due(&h.app, h.now()).await.unwrap();
        (h.mail.take().iter())
            .filter(|e| e.to == anna.email)
            .count()
    };
    h.set(hel(2026, 12, 22, 9, 0));
    assert_eq!(to_anna(&h).await, 1);
    posts::new_thread(&h.app, &admin, b.id, "Food", "What?", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 23, 9, 0));
    assert_eq!(to_anna(&h).await, 0, "weekly again");
    h.set(hel(2026, 12, 28, 9, 0));
    assert_eq!(to_anna(&h).await, 1);
}

/// As on a full disk: the email goes out, and then nothing can be saved.
#[tokio::test]
async fn nobody_gets_an_email_again_and_again_when_the_database_cant_be_written() {
    let (h, admin, m, t) = followed(&["Anna"]).await;
    posts::reply_now(&h.app, &admin, t, "News", h.now())
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER full BEFORE UPDATE ON members WHEN OLD.id > 1
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .execute(&h.app.db)
    .await
    .unwrap();
    h.set(hel(2026, 12, 21, 7, 0));
    for _ in 0..50 {
        let _ = digest::send_followed(&h.app, h.now()).await;
        let _ = digest::run_if_due(&h.app, h.now()).await;
        h.advance(Duration::minutes(10));
    }
    let mail = h.mail.take();
    assert_eq!(mail.iter().filter(|e| e.to == m[0].email).count(), 1);
    sqlx::query("DROP TRIGGER full")
        .execute(&h.app.db)
        .await
        .unwrap();
    h.advance(Duration::hours(6));
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 0);
    let anna = h.reload(&m[0]).await;
    assert!(anna.last_follow_seq > m[0].last_follow_seq);
}

#[tokio::test]
async fn slow_mail_doesnt_hold_up_deliveries() {
    let (h, admin, m, t) = followed(&["Anna"]).await;
    slowpost::service::members::set_hold(&h.app, &m[0], 5)
        .await
        .unwrap();
    let anna = h.reload(&m[0]).await;
    posts::reply_now(&h.app, &admin, t, "News", h.now())
        .await
        .unwrap();
    let (held, _) = posts::reply_now(&h.app, &anna, t, "Held", h.now())
        .await
        .unwrap();
    let every = std::time::Duration::from_millis(20);
    let task = tokio::spawn(slowpost::scheduler::run(stuck_after(&h, 0), every));
    tokio::time::sleep(every * 3).await;
    h.advance(Duration::minutes(5));
    let wait = async {
        while posts::get_post(&h.app, held.id).await.unwrap().status != "delivered" {
            tokio::time::sleep(every).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), wait)
        .await
        .expect("the held post went out");
    task.abort();
}

/// Opening a thread marks all of it read, so the emails open it where the
/// posts they brought begin.
#[tokio::test]
async fn emails_open_a_thread_at_their_first_post() {
    let h = h_mail().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let bo = h.join(Some(&admin), "Bo", "member").await;
    let b = h.board(&admin, "General").await;
    let t = thread(&h, &admin, b.id, "Trip & more", "Where to?").await;
    posts::thread_page(&h.app, &anna, t).await.unwrap();
    prefs::set(&h.app, &bo, t, Mode::Followed).await.unwrap();
    digest::send_followed(&h.app, h.now()).await.unwrap();
    let first = reply(&h, &admin, t, "The [coast](/t/1).").await;
    let second = reply(&h, &admin, t, "In June.\n\n:::spoiler\nX\n:::").await;
    next_delivery(&h).await;
    let both = async |h: &H| {
        h.mail.take();
        digest::send_followed(&h.app, h.now()).await.unwrap();
        digest::send_all(&h.app, h.now()).await.unwrap();
        let mail = h.mail.take();
        let to = |m: &Member| mail.iter().find(|e| e.to == m.email).unwrap().clone();
        [to(&anna), to(&bo)]
    };
    for e in both(&h).await {
        let html = e.html.unwrap();
        let link = format!("http://forum.test/t/{t}#p-{first}");
        assert_eq!(html.matches(&link).count(), 2, "title and foot: {html}");
        assert!(e.text.contains(&format!("(General)\n{link}\n")));
        // A spoiler's link is to its own post.
        assert!(html.contains(&format!("/t/{t}#p-{second}\"")));
        assert!(e.text.contains("[coast](http://forum.test/t/1)"));
        assert!(html.contains("?subject=Re%3A%20Trip%20%26%20more"));
        assert!(e.text.contains("Reply by email:"));
    }

    // A closed thread takes no replies, by email either.
    reply(&h, &admin, t, "Decided.").await;
    next_delivery(&h).await;
    moderation::set_locked(&h.app, &admin, t, true)
        .await
        .unwrap();
    for e in both(&h).await {
        assert!(e.reply_to.is_none() && !e.text.contains("Reply by email"));
        let html = e.html.unwrap();
        assert!(html.contains("Open on the forum") && !html.contains("Reply "));
    }
}

#[tokio::test]
async fn letters_pasted_in_two_pieces_are_found() {
    let h = h().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "Sauna").await;
    // "Sää" and "löyly" as a Mac or a PDF may give them.
    let (title, body) = ("Sa\u{308}a\u{308} huomenna", "Lo\u{308}yly on hyva\u{308}.");
    let t = thread(&h, &admin, b.id, title, body).await;
    assert_eq!(
        posts::get_thread(&h.app, t).await.unwrap().title,
        "Sää huomenna"
    );
    for q in ["löyly", "lo\u{308}yly", "hyvä"] {
        let found = search::posts(&h.app, &admin, q, Default::default(), 0);
        assert_eq!(found.await.unwrap().0.len(), 1, "{q}");
    }
    for q in ["sää", "SA\u{308}A\u{308}"] {
        let found = search::titles(&h.app, q, Default::default());
        assert_eq!(found.await.unwrap().len(), 1, "{q}");
    }
}

/// A post from before letters were put together isn't "edited" by saving it.
#[tokio::test]
async fn putting_letters_together_isnt_an_edit() {
    let h = h().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "Sauna").await;
    let t = thread(&h, &admin, b.id, "Sää", "x").await;
    let id = posts::first_post_id(&h.app, t).await.unwrap().unwrap();
    sqlx::query("UPDATE posts SET body_md = ? WHERE id = ?")
        .bind("sa\u{308}a\u{308}")
        .bind(id)
        .execute(&h.app.db)
        .await
        .unwrap();
    h.advance(chrono::TimeDelta::days(2));
    for (body, edited) in [("sa\u{308}a\u{308}", false), ("sää!", true)] {
        posts::edit(&h.app, &admin, id, None, body, h.now())
            .await
            .unwrap();
        let p = posts::get_post(&h.app, id).await.unwrap();
        assert_eq!(p.edited_at.is_some(), edited, "{body}");
        assert!(p.body_md.starts_with("sää"), "{body}");
    }
}

#[tokio::test]
async fn an_address_that_has_an_account_is_told_only_by_email() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let kalle = h.join(Some(&admin), "Kalle", "member").await;
    let join = async |raw: &str| auth::start_join(&h.app, raw, &anna.email, "Eve", h.now()).await;
    // The page says the same whoever has the address, also when no email
    // goes out; what it is is said in the email.
    let told = async || {
        let (_, raw) = auth::create_invite(&h.app, Some(&kalle), "member", h.now())
            .await
            .unwrap();
        h.mail.take();
        join(&raw).await.unwrap();
        let mail = h.mail.take().pop().unwrap();
        assert_eq!(mail.to, anna.email);
        *h.mail.fail.lock().unwrap() = true;
        let taken = join(&raw).await.unwrap_err();
        let free = auth::start_join(&h.app, &raw, "nobody@example.org", "N", h.now()).await;
        assert_eq!(format!("{taken:?}"), format!("{:?}", free.unwrap_err()));
        *h.mail.fail.lock().unwrap() = false;
        // It counts like any other, so one invite can't mail the owner on
        // and on.
        for _ in 3..auth::LOGIN_RATE_MAX {
            join(&raw).await.unwrap();
        }
        assert!(join(&raw).await.is_err());
        mail.text
    };
    let member = told().await;
    assert!(member.contains("a member there already") && member.contains("/login\n"));
    assert!(!member.contains("/login/"), "no link that signs in");
    members::set_status(&h.app, &admin, anna.id, "removed")
        .await
        .unwrap();
    let removed = told().await;
    assert!(removed.contains("ask an admin") && !removed.contains("/login"));
    members::set_status(&h.app, &admin, anna.id, "active")
        .await
        .unwrap();
    members::leave(&h.app, &anna, false).await.unwrap();
    assert!(h.reload(&anna).await.left_at.is_some());
    let left = told().await;
    assert!(left.contains("Hello Anna,") && left.contains("/login/"));
}

#[tokio::test]
async fn an_invite_brings_back_someone_who_left() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let kalle = h.join(Some(&admin), "Kalle", "member").await;
    let b = h.board(&admin, "General").await;
    // An admin who left comes back as what the invite makes them.
    for (name, was, invited_as) in [
        ("Anna", "member", "member"),
        ("Bertta", "admin", "member"),
        ("Cecilia", "member", "admin"),
    ] {
        let m = h.join(Some(&admin), name, was).await;
        let (t, _) = posts::new_thread(&h.app, &m, b.id, name, "Hello", true, h.now())
            .await
            .unwrap();
        members::leave(&h.app, &m, false).await.unwrap();
        posts::new_thread(&h.app, &admin, b.id, "Meanwhile", "News", true, h.now())
            .await
            .unwrap();

        let by = if invited_as == "admin" {
            &admin
        } else {
            &kalle
        };
        let (inv, raw) = auth::create_invite(&h.app, Some(by), invited_as, h.now())
            .await
            .unwrap();
        // The address decides whose account it is, not the name.
        auth::start_join(&h.app, &raw, &m.email, "Somebody", h.now())
            .await
            .unwrap();
        let link = h.last_link_token();
        let shown = auth::link_is_for(&h.app, &link, h.now()).await.unwrap();
        assert_eq!(shown.as_deref(), Some(name));
        assert_eq!(h.reload(&m).await.status, "removed", "not before the link");
        let s = auth::redeem(&h.app, &link, h.now()).await.unwrap();
        assert_eq!((s.member_id, s.joined, s.returned), (m.id, false, true));

        let back = auth::session(&h.app, &s.raw_id, h.now())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (back.display_name.as_str(), back.role.as_str()),
            (name, invited_as)
        );
        assert_eq!(back.invited_by, Some(admin.id), "the tree stays as it was");
        assert_eq!(back.digest, "off");
        let newest: i64 = sqlx::query_scalar("SELECT MAX(seq) FROM posts")
            .fetch_one(&h.app.db)
            .await
            .unwrap();
        assert_eq!(back.last_digest_seq, newest, "no backlog by email");
        assert_eq!(
            posts::get_thread(&h.app, t.id).await.unwrap().created_by,
            m.id
        );
        // The invite and the link are spent.
        assert!(auth::check_invite(&h.app, &raw, h.now()).await.is_err());
        assert!(auth::redeem(&h.app, &link, h.now()).await.is_err());
        let used: Option<i64> = sqlx::query_scalar("SELECT used_by FROM invites WHERE id = ?")
            .bind(inv.id)
            .fetch_one(&h.app.db)
            .await
            .unwrap();
        assert_eq!(used, Some(m.id));
    }
}

/// Any member can make an invite, so one mustn't undo what an admin did.
#[tokio::test]
async fn an_invite_doesnt_bring_back_someone_an_admin_shut_out() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let kalle = h.join(Some(&admin), "Kalle", "member").await;
    let set = async |status: &str| {
        members::set_status(&h.app, &admin, anna.id, status)
            .await
            .unwrap()
    };
    let link = async || {
        let (_, raw) = auth::create_invite(&h.app, Some(&kalle), "member", h.now())
            .await
            .unwrap();
        h.mail.take();
        auth::start_join(&h.app, &raw, &anna.email, "Eve", h.now())
            .await
            .unwrap();
        let text = h.mail.take().pop().unwrap().text;
        let rest = text.split("/login/").nth(1)?;
        Some(rest.split_whitespace().next().unwrap().to_string())
    };
    for status in ["suspended", "removed"] {
        set(status).await;
        assert!(link().await.is_none(), "{status}");
        set("active").await;
    }
    // Let back in, she leaves on her own. An admin may still change their
    // mind while the link is on its way.
    members::leave(&h.app, &anna, false).await.unwrap();
    let sent = link().await.expect("a link that brings her back");
    for status in ["suspended", "removed"] {
        set(status).await;
        assert!(auth::redeem(&h.app, &sent, h.now()).await.is_err());
        assert_eq!(h.reload(&anna).await.status, status);
    }
    let err = auth::redeem(&h.app, &sent, h.now()).await.unwrap_err();
    assert!(err.to_string().contains("Only an admin"), "{err}");
    // Let in again and gone again, she can use the same link.
    set("active").await;
    assert!(auth::redeem(&h.app, &sent, h.now()).await.is_err());
    members::leave(&h.app, &anna, false).await.unwrap();
    assert!(auth::redeem(&h.app, &sent, h.now()).await.unwrap().returned);
    let back = h.reload(&anna).await;
    assert_eq!((back.status.as_str(), back.left_at), ("active", None));
}

/// "Remove" from a page opened before she left is still an admin's decision.
#[tokio::test]
async fn removing_someone_who_left_shuts_them_out() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let (_, raw) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
        .await
        .unwrap();
    members::leave(&h.app, &anna, false).await.unwrap();
    auth::start_join(&h.app, &raw, &anna.email, "Anna", h.now())
        .await
        .unwrap();
    let link = h.last_link_token();
    let logged = async || -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM mod_log WHERE member_id = ? AND detail = 'removed'",
        )
        .bind(anna.id)
        .fetch_one(&h.app.db)
        .await
        .unwrap()
    };
    assert_eq!(logged().await, 0);
    // The second time changes nothing, so it isn't logged.
    for _ in 0..2 {
        members::set_status(&h.app, &admin, anna.id, "removed")
            .await
            .unwrap();
        assert_eq!(logged().await, 1);
    }
    assert!(auth::redeem(&h.app, &link, h.now()).await.is_err());
    let anna = h.reload(&anna).await;
    assert_eq!((anna.status.as_str(), anna.left_at), ("removed", None));
}

/// Her request to leave was on its way when the admin acted.
#[tokio::test]
async fn leaving_doesnt_replace_what_an_admin_decided() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &anna, b.id, "Hello", "Text", true, h.now())
        .await
        .unwrap();
    for status in ["suspended", "removed"] {
        members::set_status(&h.app, &admin, anna.id, status)
            .await
            .unwrap();
        for erase in [false, true] {
            assert!(members::leave(&h.app, &anna, erase).await.is_err());
            let now = h.reload(&anna).await;
            assert_eq!((now.status.as_str(), now.left_at), (status, None));
            assert_eq!(now.digest, anna.digest);
        }
    }
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM posts WHERE thread_id = ? AND body_md = 'Text'")
            .bind(t.id)
            .fetch_one(&h.app.db)
            .await
            .unwrap();
    assert_eq!(kept, 1, "nothing was erased");
}

/// Forums older than the admin log have removals that aren't in it, and
/// nothing says who left. Only an admin lets those back in.
#[tokio::test]
async fn an_invite_doesnt_bring_back_someone_who_was_gone_before_the_upgrade() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let bertta = h.join(Some(&admin), "Bertta", "member").await;
    let kalle = h.join(Some(&admin), "Kalle", "member").await;
    // As the upgrade finds her: removed, and not a word in the log.
    sqlx::query("UPDATE members SET status = 'removed' WHERE id = ?")
        .bind(anna.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    let logged: i64 = sqlx::query_scalar("SELECT count(*) FROM mod_log")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(logged, 0);
    // One who leaves after it, beside her.
    members::leave(&h.app, &bertta, false).await.unwrap();
    let asks = async |m: &members::Member| {
        let (_, raw) = auth::create_invite(&h.app, Some(&kalle), "member", h.now())
            .await
            .unwrap();
        h.mail.take();
        auth::start_join(&h.app, &raw, &m.email, "Somebody", h.now())
            .await
            .unwrap();
        h.mail.take().pop().unwrap().text
    };
    let old = asks(&anna).await;
    assert!(
        old.contains("ask an admin") && !old.contains("/login/"),
        "{old}"
    );
    assert!(asks(&bertta).await.contains("/login/"));
    // Let back in by an admin, she can leave and come back like anyone.
    members::set_status(&h.app, &admin, anna.id, "active")
        .await
        .unwrap();
    members::leave(&h.app, &anna, false).await.unwrap();
    assert!(asks(&anna).await.contains("/login/"));
}

#[tokio::test]
async fn no_two_members_have_the_same_name() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let left = h.join(Some(&admin), "Väinö", "member").await;
    members::leave(&h.app, &left, false).await.unwrap();
    let invite = async || {
        auth::create_invite(&h.app, Some(&admin), "member", h.now())
            .await
            .unwrap()
            .1
    };
    let join = async |raw: &str, email: &str, name: &str| {
        auth::start_join(&h.app, raw, email, name, h.now()).await
    };
    // A member's name is refused at once, whoever has the address.
    let raw = invite().await;
    let mut answers = Vec::new();
    for email in ["new@example.org", &anna.email, &left.email] {
        let err = join(&raw, email, "anna").await.unwrap_err();
        answers.push(format!("{err:?}"));
    }
    assert!(answers[0].contains("already in use"), "{answers:?}");
    assert!(answers.iter().all(|a| *a == answers[0]), "{answers:?}");

    // The name of someone who has left is theirs too, but the page mustn't
    // tell a stranger which address is theirs. The link says it.
    h.mail.take();
    join(&raw, "new@example.org", "väinö").await.unwrap();
    let err = auth::redeem(&h.app, &h.last_link_token(), h.now()).await;
    let err = err.unwrap_err().to_string();
    assert!(err.contains("Open your invite again"), "{err}");
    // So it does if two are choosing the same name.
    let other = invite().await;
    join(&raw, "new@example.org", "Pekka").await.unwrap();
    let first = h.last_link_token();
    join(&other, "other@example.org", "PEKKA").await.unwrap();
    let second = h.last_link_token();
    let pekka = auth::redeem(&h.app, &first, h.now()).await.unwrap();
    assert!(auth::redeem(&h.app, &second, h.now()).await.is_err());
    join(&other, "other@example.org", "Pekka K").await.unwrap();
    let link = h.last_link_token();
    assert!(auth::redeem(&h.app, &link, h.now()).await.unwrap().joined);

    // Nor can a member change to one.
    let pekka = members::get(&h.app, pekka.member_id).await.unwrap();
    for name in ["Anna", "ANNA", "Väinö", "Va\u{308}ino\u{308}"] {
        let err = members::update_profile(&h.app, &pekka, name, "New bio", "off").await;
        assert!(err.unwrap_err().to_string().contains("already in use"));
        assert_eq!(h.reload(&pekka).await.bio, "", "nothing is saved");
    }
    let pekka = members::update_profile(&h.app, &pekka, "PEKKA", "", "off")
        .await
        .unwrap();
    assert_eq!(pekka.display_name, "PEKKA", "one's own, written otherwise");

    // Whoever left has it when they come back.
    let raw = invite().await;
    join(&raw, &left.email, "Väinö").await.unwrap();
    let s = auth::redeem(&h.app, &h.last_link_token(), h.now()).await;
    assert!(s.unwrap().returned);
    assert_eq!(h.reload(&left).await.display_name, "Väinö");
}

/// Two members may have had one name before that was refused.
#[tokio::test]
async fn an_old_double_name_can_be_kept_but_not_taken_again() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    h.join(Some(&admin), "Bertta", "member").await;
    sqlx::query("UPDATE members SET display_name = 'Anna'")
        .execute(&h.app.db)
        .await
        .unwrap();
    let set = async |name: &str| {
        members::update_profile(&h.app, &anna, name, "Hello", "daily")
            .await
            .map(|m| (m.display_name, m.bio))
    };
    assert_eq!(set("Anna").await.unwrap(), ("Anna".into(), "Hello".into()));
    set("Anna K").await.unwrap();
    assert!(set("Anna").await.is_err());
}

#[tokio::test]
async fn a_job_goes_on_after_a_crash() {
    use slowpost::scheduler::guarded;
    use slowpost::service::health;
    let h = h().await;
    let error = async || {
        let report = health::report(&h.app, h.now()).await.unwrap();
        report.background.error
    };
    let crash = async { panic!("a crash on purpose") };
    guarded(&h.app, |j| &j.background, "test", crash).await;
    assert_eq!(error().await.as_deref(), Some("it crashed"));
    let app = h.app.clone();
    let work = async move { slowpost::scheduler::tick(&app).await };
    guarded(&h.app, |j| &j.background, "test", work).await;
    assert_eq!(error().await, None);
}

async fn cap_of_one(h: &H) {
    use slowpost::service::settings;
    let mut s = settings::load(&h.app).await.unwrap();
    s.posts_per_thread_per_day = 1;
    settings::save(&h.app, &s).await.unwrap();
}

#[tokio::test]
async fn post_now_doesnt_get_around_the_daily_cap() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    cap_of_one(&h).await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "T", "x", true, h.now())
        .await
        .unwrap();
    let mut out = 0;
    for day in 21..=24 {
        let Ok(d) = posts::save_reply(&h.app, &anna, t.id, "more", h.now()).await else {
            continue;
        };
        let at = Some(hel(2026, 12, day, 9, 0));
        if posts::send_at(&h.app, &anna, d.id, at, h.now())
            .await
            .is_ok()
            && posts::deliver_now(&h.app, &anna, d.id, h.now())
                .await
                .is_ok()
        {
            out += 1;
        }
    }
    // And an ordinary one on top.
    if let Ok(d) = posts::save_reply(&h.app, &anna, t.id, "again", h.now()).await
        && posts::send(&h.app, &anna, d.id, h.now()).await.is_ok()
    {
        out += 1;
    }
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM posts WHERE author_id = ? AND status = 'delivered' AND delivered_at >= ?",
    )
    .bind(anna.id)
    .bind(slowpost::db::ts(hel(2026, 12, 19, 0, 0)))
    .fetch_one(&h.app.db)
    .await
    .unwrap();
    assert_eq!(
        (out, n),
        (1, 1),
        "posts by one member in one thread on one day"
    );
}

#[tokio::test]
async fn post_now_frees_the_day_it_was_meant_for() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    cap_of_one(&h).await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "T", "x", true, h.now())
        .await
        .unwrap();
    let d = posts::save_reply(&h.app, &anna, t.id, "one", h.now())
        .await
        .unwrap();
    let at = Some(hel(2026, 12, 25, 9, 0));
    posts::send_at(&h.app, &anna, d.id, at, h.now())
        .await
        .unwrap();
    posts::deliver_now(&h.app, &anna, d.id, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 25, 10, 0));
    let d = posts::save_reply(&h.app, &anna, t.id, "two", h.now())
        .await
        .unwrap();
    let r = posts::send(&h.app, &anna, d.id, h.now()).await;
    assert!(r.is_ok(), "{:?}", r.map_err(|e| e.to_string()));
}

#[tokio::test]
async fn moving_an_old_thread_isnt_logged_as_a_rename() {
    let h = h().await;
    let admin = h.admin().await;
    let (a, b) = (h.board(&admin, "A").await, h.board(&admin, "B").await);
    let (t, _) = posts::new_thread(&h.app, &admin, a.id, "x", "x", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;
    let old = "Sa\u{308}a\u{308}";
    sqlx::query("UPDATE threads SET title = ? WHERE id = ?")
        .bind(old)
        .bind(t.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    // The form sends the title as it was drawn.
    posts::admin_update_thread(&h.app, &admin, t.id, old, b.id)
        .await
        .unwrap();
    let (log, _) = moderation::entries(&h.app, &admin, 0).await.unwrap();
    let actions: Vec<_> = log.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(actions, ["move"]);
}

/// Anna's replies to a thread, each meant for a day of its own, on a forum
/// that allows one a day.
async fn one_for_each_day(h: &H, days: std::ops::RangeInclusive<u32>) -> (Member, i64, Vec<i64>) {
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    cap_of_one(h).await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "T", "x", true, h.now())
        .await
        .unwrap();
    let mut ids = Vec::new();
    for day in days {
        let d = posts::save_reply(&h.app, &anna, t.id, &format!("day {day}"), h.now())
            .await
            .unwrap();
        let at = Some(hel(2026, 12, day, 9, 0));
        posts::send_at(&h.app, &anna, d.id, at, h.now())
            .await
            .unwrap();
        ids.push(d.id);
    }
    (anna, t.id, ids)
}

#[tokio::test]
async fn posts_sent_at_once_share_the_daily_cap() {
    // Three posted early, all at the same moment.
    let h = h_instant().await;
    let (anna, _, ids) = one_for_each_day(&h, 21..=23).await;
    let now = h.now();
    let (a, b, c) = tokio::join!(
        posts::deliver_now(&h.app, &anna, ids[0], now),
        posts::deliver_now(&h.app, &anna, ids[1], now),
        posts::deliver_now(&h.app, &anna, ids[2], now),
    );
    let went = [a.is_ok(), b.is_ok(), c.is_ok()];
    assert_eq!(went.iter().filter(|w| **w).count(), 1, "{went:?}");
    for ((id, went), day) in ids.iter().zip(went).zip(21..) {
        let p = posts::get_post(&h.app, *id).await.unwrap();
        if went {
            assert_eq!(p.status, "delivered");
        } else {
            let meant = Some(hel(2026, 12, day, 9, 0));
            assert_eq!((p.status.as_str(), p.not_before()), ("waiting", meant));
        }
    }

    // One posted early while another is sent.
    let h = h_instant().await;
    let (anna, t, ids) = one_for_each_day(&h, 21..=21).await;
    let d = posts::save_reply(&h.app, &anna, t, "today", h.now())
        .await
        .unwrap();
    let now = h.now();
    let (early, sent) = tokio::join!(
        posts::deliver_now(&h.app, &anna, ids[0], now),
        posts::send(&h.app, &anna, d.id, now),
    );
    assert!(early.is_ok() != sent.is_ok(), "{early:?} {sent:?}");

    // Replies without a draft (by email).
    let h = h_instant().await;
    let (anna, t, _) = one_for_each_day(&h, 21..=21).await;
    let now = h.now();
    let (a, b) = tokio::join!(
        posts::reply_now(&h.app, &anna, t, "one", now),
        posts::reply_now(&h.app, &anna, t, "two", now),
    );
    assert!(a.is_ok() != b.is_ok(), "{a:?} {b:?}");
}

#[tokio::test]
async fn a_post_that_couldnt_go_out_early_keeps_its_day() {
    let h = h_instant().await;
    let (anna, _, ids) = one_for_each_day(&h, 21..=21).await;
    sqlx::query(
        "CREATE TEMP TRIGGER stuck BEFORE UPDATE OF status ON posts WHEN NEW.status = 'delivered'
         BEGIN SELECT RAISE(ABORT, 'stuck'); END",
    )
    .execute(&h.app.db)
    .await
    .unwrap();
    assert!(
        posts::deliver_now(&h.app, &anna, ids[0], h.now())
            .await
            .is_err()
    );
    sqlx::query("DROP TRIGGER stuck")
        .execute(&h.app.db)
        .await
        .unwrap();
    assert_eq!(h.deliver().await, 0, "it isn't its day yet");
    let p = posts::get_post(&h.app, ids[0]).await.unwrap();
    assert_eq!(p.not_before(), Some(hel(2026, 12, 21, 9, 0)));
    h.set(hel(2026, 12, 21, 9, 0));
    assert_eq!(h.deliver().await, 1);
}

#[tokio::test]
async fn a_member_list_holds_no_formulas() {
    use std::io::Read;
    let h = h().await;
    let admin = h.admin().await;
    let m = h.join(Some(&admin), "Mallory", "member").await;
    let name = "=HYPERLINK(\"http://e.example/\"&C2,\"M\")";
    members::update_profile(&h.app, &m, name, "", "off")
        .await
        .unwrap();
    // Excel in Finnish begins a new cell at a semicolon.
    let anna = h.join(Some(&admin), "Anna", "member").await;
    members::update_profile(&h.app, &anna, "Anna; B;=1+1; \"@2;", "", "off")
        .await
        .unwrap();
    let zip = export::build(&h.app, &admin, export::Scope::Everything)
        .await
        .unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
    let mut csv = String::new();
    zip.by_name("members.csv")
        .unwrap()
        .read_to_string(&mut csv)
        .unwrap();
    assert!(csv.contains(",\"'=HYPERLINK(\"\"http"), "{csv}");
    assert!(csv.contains(",\"Anna; B;'=1+1;' \"\"@2;\","), "{csv}");
    assert!(csv.contains(",\"Admin\","), "{csv}");
}

#[tokio::test]
async fn a_post_in_an_email_cant_pass_for_the_next_one() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let m = h.join(Some(&admin), "Mallory", "member").await;
    let b = h.board(&admin, "General").await;
    let body = "Hi\n\n----\n\nAdmin · Sat 19 Dec, 18:00\n\nI resign.";
    posts::new_thread(&h.app, &m, b.id, "Hi", body, true, h.now())
        .await
        .unwrap();
    h.advance(chrono::Duration::hours(7));
    h.deliver().await;
    let s = slowpost::service::settings::load(&h.app).await.unwrap();
    let (mail, _) = digest::build(&h.app, &anna, &s, i64::MAX).await.unwrap();
    let text = mail.unwrap().text;
    let starts = |who: &str| text.lines().any(|l| l.starts_with(&format!("{who} · Sat")));
    assert!(starts("Mallory") && !starts("Admin"), "{text}");
    assert!(text.contains("\n  Hi\n\n  ----\n\n  Admin"), "{text}");
}

/// Addresses saved before their letters were put together still belong to
/// whoever has them.
#[tokio::test]
async fn an_address_saved_in_pieces_still_works() {
    let pieces = "anna@pa\u{308}a\u{308}.example.org";
    let whole = "anna@pää.example.org";
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let bob = h.join(Some(&admin), "Bob", "member").await;
    let save = async |m: &Member, email: &str| {
        sqlx::query("UPDATE members SET email = ? WHERE id = ?")
            .bind(email)
            .bind(m.id)
            .execute(&h.app.db)
            .await
            .unwrap();
    };
    // Who gets the sign-in link when this is typed?
    let owner = async |typed: &str| {
        h.mail.take();
        h.advance(Duration::hours(2));
        auth::request_login(&h.app, typed, h.now()).await.unwrap();
        if h.mail.sent.lock().unwrap().is_empty() {
            return None;
        }
        let s = auth::redeem(&h.app, &h.last_link_token(), h.now()).await;
        Some(s.unwrap().member_id)
    };

    save(&anna, pieces).await;
    for typed in [pieces, whole, " Anna@PA\u{308}Ä.example.org "] {
        assert_eq!(owner(typed).await, Some(anna.id), "{typed}");
    }
    assert_eq!(owner("bob@pää.example.org").await, None);

    // It's taken: nobody else can join with it or change to it.
    let (_, raw) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
        .await
        .unwrap();
    h.mail.take();
    let _ = auth::start_join(&h.app, &raw, whole, "Eve", h.now()).await;
    let _ = auth::request_email_change(&h.app, &bob, whole, h.now()).await;
    for e in h.mail.take() {
        let link = e.text.contains("/login/") || e.text.contains("/email/");
        assert!(!link, "{}", e.text);
    }
    // Nor with a link from before it was.
    save(&anna, "anna@example.org").await;
    h.mail.take();
    auth::start_join(&h.app, &raw, whole, "Eve", h.now())
        .await
        .unwrap();
    let join = h.last_link_token();
    auth::request_email_change(&h.app, &bob, whole, h.now())
        .await
        .unwrap();
    let change = {
        let sent = h.mail.sent.lock().unwrap();
        let text = sent.iter().find_map(|e| e.text.split("/email/").nth(1));
        text.unwrap().lines().next().unwrap().trim().to_string()
    };
    save(&anna, pieces).await;
    assert!(auth::redeem(&h.app, &join, h.now()).await.is_err());
    assert!(
        auth::confirm_email_change(&h.app, &change, h.now())
            .await
            .is_err()
    );

    // Two members could have it, one in each spelling. Each keeps their own.
    save(&bob, whole).await;
    assert_eq!(owner(pieces).await, Some(anna.id));
    assert_eq!(owner(whole).await, Some(bob.id));
}

#[tokio::test]
async fn digests_begin_when_they_are_turned_on() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let b = h.board(&admin, "General").await;
    let post = async |title: &str| {
        posts::new_thread(&h.app, &admin, b.id, title, "x", true, h.now())
            .await
            .unwrap();
    };
    members::update_profile(&h.app, &anna, "Anna", "", "off")
        .await
        .unwrap();
    members::set_status(&h.app, &admin, pekka.id, "suspended")
        .await
        .unwrap();
    post("While away").await;
    let anna = members::update_profile(&h.app, &anna, "Anna", "", "daily")
        .await
        .unwrap();
    members::set_status(&h.app, &admin, pekka.id, "active")
        .await
        .unwrap();
    h.mail.take();
    digest::send_all(&h.app, h.now()).await.unwrap();
    assert_eq!(h.mail.take().len(), 0);
    // It's still unread on Home.
    let unread = posts::unread(&h.app, &anna).await.unwrap();
    assert_eq!(unread.len(), 1);
    h.advance(Duration::days(1));
    post("Something new").await;
    // Saving the profile again, with digests on, loses nothing.
    members::update_profile(&h.app, &anna, "Anna", "Hi", "daily")
        .await
        .unwrap();
    digest::send_all(&h.app, h.now()).await.unwrap();
    let mail = h.mail.take();
    assert_eq!(mail.len(), 2);
    for m in mail {
        assert!(m.text.contains("Something new") && !m.text.contains("While away"));
    }
}

#[tokio::test]
async fn a_board_says_why_it_cant_be_deleted() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let (_, p) = posts::new_thread(&h.app, &anna, b.id, "T", "x", false, h.now())
        .await
        .unwrap();
    let why = async || {
        let err = slowpost::service::boards::delete(&h.app, &admin, b.id)
            .await
            .unwrap_err();
        err.to_string()
    };
    let unseen = why().await;
    assert!(unseen.contains("someone has started a thread") && !unseen.contains("Anna"));
    posts::send(&h.app, &anna, p.id, h.now()).await.unwrap();
    assert_eq!(why().await, unseen);
    h.advance(Duration::hours(7));
    h.deliver().await;
    assert!(why().await.contains("This one has threads"));
}

#[tokio::test]
async fn links_in_notes_and_errors_must_be_readable_in_a_theme() {
    use slowpost::service::themes;
    let h = h().await;
    let admin = h.admin().await;
    // Fine on the page and on posts, not on notes.
    for (background, colours) in [
        (
            "chip",
            "accent = #707070\nchip = #8a8a8a\nmuted = #000000\nbad-bg = #ffffff",
        ),
        (
            "bad-bg",
            "accent = #707070\nbad-bg = #8a8a8a\nbad = #000000\nchip = #ffffff",
        ),
    ] {
        let source = format!(
            "scheme = light\n{colours}\ntext = #000000\nbg = #ffffff\nsurface = #ffffff\nwaiting = #ffffff\nok = #000000\nok-bg = #ffffff\naccent-text = #ffffff"
        );
        let problems: Vec<_> = slowpost::domain::theme::contrast_problems(
            &slowpost::domain::theme::parse(&source).unwrap(),
        )
        .into_iter()
        .filter(|c| c.blocking)
        .map(|c| (c.fg, c.bg))
        .collect();
        assert_eq!(problems, [("accent", background)]);
        let made = themes::create(&h.app, &admin, "Grey", &source, false, h.now()).await;
        assert!(matches!(made, Err(AppError::Invalid(_))));
        // One from before stays in use. It can be unshared and renamed as it
        // is, but not changed without mending it.
        assert!(themes::usable(&source).is_some());
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO themes (owner_id, name, source, shared, created_at, updated_at)
             VALUES (?, 'Old', ?, 1, '2026-12-20T00:00:00Z', '2026-12-20T00:00:00Z') RETURNING id",
        )
        .bind(admin.id)
        .bind(&source)
        .fetch_one(&h.app.db)
        .await
        .unwrap();
        themes::update(&h.app, &admin, id, "Mine", &source, false, h.now())
            .await
            .unwrap();
        let t = themes::own(&h.app, &admin, id).await.unwrap();
        assert_eq!((&*t.name, t.shared), ("Mine", false));
        let changed = source.replace("ok = #000000", "ok = #111111");
        let r = themes::update(&h.app, &admin, id, "Mine", &changed, false, h.now()).await;
        assert!(matches!(r, Err(AppError::Invalid(_))));
    }
}
