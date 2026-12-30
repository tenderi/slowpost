//! Two requests that meet in the middle of a third thing: both orders, and
//! every step in between.
mod common;

use axum::body::Body;
use axum::http::{Request, header};
use common::{H, h, h_instant, h_mail};
use http_body_util::BodyExt;
use slowpost::service::members::Member;
use slowpost::service::{auth, email_tokens, inbound, members, moderation, posts};
use tower::ServiceExt;

/// Lets `n` statements of another future go first (as in tests/service.rs).
async fn later<T>(h: &H, n: usize, f: impl Future<Output = T>) -> T {
    for _ in 0..n {
        sqlx::query("SELECT 1").execute(&h.app.db).await.unwrap();
    }
    f.await
}

async fn send(h: &H, req: Request<Body>) -> (u16, String, String) {
    let res = slowpost::web::router(h.app.clone())
        .oneshot(req)
        .await
        .unwrap();
    let status = res.status().as_u16();
    let head = |n: &str| {
        res.headers()
            .get(n)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    let (loc, was) = (head("location"), head("x-was"));
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    let body = String::from_utf8_lossy(&bytes).to_string();
    (status, if loc.is_empty() { was } else { loc }, body)
}

fn get(path: &str, c: &str) -> Request<Body> {
    Request::get(path)
        .header(header::COOKIE, format!("slowpost_session={c}"))
        .body(Body::empty())
        .unwrap()
}

fn form(path: &str, c: &str) -> Request<Body> {
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("sec-fetch-site", "same-origin")
        .header(header::COOKIE, format!("slowpost_session={c}"))
        .body(Body::empty())
        .unwrap()
}

fn multipart(path: &str, c: &str, fields: &[(&str, &str)]) -> Request<Body> {
    let mut body = String::new();
    for (k, v) in fields {
        body += &format!("--BB\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n");
    }
    body += "--BB--\r\n";
    Request::post(path)
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=BB")
        .header(header::COOKIE, format!("slowpost_session={c}"))
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(body))
        .unwrap()
}

fn field<'a>(page: &'a str, name: &str) -> &'a str {
    let form = page.split("<form class=\"compose\"").nth(1).unwrap();
    let at = format!("name=\"{name}\" value=\"");
    form.split(&at).nth(1).unwrap().split('"').next().unwrap()
}

async fn sign_in(h: &H, m: &Member) -> String {
    auth::request_login(&h.app, &m.email, h.now())
        .await
        .unwrap();
    let token = h.last_link_token();
    auth::redeem(&h.app, &token, h.now()).await.unwrap().raw_id
}

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 120, 40]));
    let mut b = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 85)
        .encode_image(&img)
        .unwrap();
    b
}

/// Every post by a member: (id, status, text).
async fn all(h: &H, m: &Member) -> Vec<(i64, String, String)> {
    sqlx::query_as("SELECT id, status, body_md FROM posts WHERE author_id = ? ORDER BY id")
        .bind(m.id)
        .fetch_all(&h.app.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_emailed_post_deleted_while_its_picture_is_stored_stays_empty() {
    use base64::Engine;
    let h = h_mail().await;
    let mut s = slowpost::service::settings::load(&h.app).await.unwrap();
    s.batched = false;
    slowpost::service::settings::save(&h.app, &s).await.unwrap();
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Trip", "Where?", true, h.now())
        .await
        .unwrap();
    let addr = email_tokens::reply_address(&h.app, &anna, t.id)
        .await
        .unwrap()
        .unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg(1600, 1200));
    let lines: Vec<&str> = b64
        .as_bytes()
        .chunks(76)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    let mail = format!(
        "From: anna@example.org\r\nTo: {addr}\r\nSubject: Re: Trip\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nMy home address is 1 Example Street.\r\n--b\r\nContent-Type: image/jpeg\r\nContent-Disposition: attachment; filename=\"p.jpg\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--b--\r\n",
        lines.join("\r\n")
    );
    let delete = async {
        // The admin deletes it as soon as they see it.
        loop {
            if let Some((id, _, _)) = all(&h, &anna)
                .await
                .into_iter()
                .find(|p| p.1 == "delivered")
            {
                return posts::delete(&h.app, &admin, id).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    };
    let (_, deleted) = tokio::join!(inbound::process(&h.app, mail.as_bytes(), h.now()), delete);
    deleted.unwrap();
    let found = all(&h, &anna).await;
    assert_eq!((found[0].1.as_str(), found[0].2.as_str()), ("deleted", ""));
}

struct Two {
    h: H,
    anna: Member,
    c: String,
    thread: i64,
    waiting: i64,
    page: String,
    was: String,
}

/// Anna has a waiting post in a thread, and a reply draft that her open page
/// saved last.
async fn two() -> Two {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let b = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Trip", "Where?", true, h.now())
        .await
        .unwrap();
    h.advance(chrono::Duration::days(1));
    h.deliver().await;
    let d = posts::save_reply(&h.app, &anna, t.id, "WITHDRAWN TEXT", h.now())
        .await
        .unwrap();
    posts::send(&h.app, &anna, d.id, h.now()).await.unwrap();
    let c = sign_in(&h, &anna).await;
    let page = send(&h, get(&format!("/t/{}", t.id), &c)).await.2;
    assert!(
        page.contains(&format!("/p/{}/withdraw", d.id)),
        "the button is on the same page"
    );
    let r = send(
        &h,
        multipart(
            &format!("/t/{}/reply", t.id),
            &c,
            &[
                ("as", field(&page, "as")),
                ("page", field(&page, "page")),
                ("was", field(&page, "was")),
                ("turn", "x-1"),
                ("body", "New draft"),
                ("action", "autosave"),
            ],
        ),
    )
    .await;
    assert_eq!(r.0, 204, "{}", r.2);
    Two {
        anna,
        c,
        thread: t.id,
        waiting: d.id,
        was: r.1,
        page,
        h,
    }
}

impl Two {
    fn reply(&self, action: &str, body: &str) -> Request<Body> {
        multipart(
            &format!("/t/{}/reply", self.thread),
            &self.c,
            &[
                ("as", field(&self.page, "as")),
                ("page", field(&self.page, "page")),
                ("was", &self.was),
                ("turn", "x-2"),
                ("body", body),
                ("action", action),
            ],
        )
    }
}

#[tokio::test]
async fn withdrawn_text_survives_an_autosave_at_the_same_moment() {
    let mut lost = Vec::new();
    for n in 0..40 {
        let w = two().await;
        let (saved, withdrawn) = tokio::join!(
            send(&w.h, w.reply("autosave", "New draft, longer")),
            later(
                &w.h,
                n,
                send(&w.h, form(&format!("/p/{}/withdraw", w.waiting), &w.c))
            ),
        );
        let now = all(&w.h, &w.anna).await;
        if !now.iter().any(|p| p.2.contains("WITHDRAWN TEXT")) {
            lost.push((n, saved.0, withdrawn.0, withdrawn.1, now));
        }
    }
    assert!(lost.is_empty(), "{lost:?}");
}

#[tokio::test]
async fn withdrawn_text_isnt_sent_with_another_post() {
    let mut sent = Vec::new();
    for n in 0..60 {
        let w = two().await;
        let (s, withdrawn) = tokio::join!(
            send(&w.h, w.reply("send", "New draft, longer")),
            later(
                &w.h,
                n,
                send(&w.h, form(&format!("/p/{}/withdraw", w.waiting), &w.c))
            ),
        );
        let now = all(&w.h, &w.anna).await;
        let gone = !now.iter().any(|p| p.2.contains("WITHDRAWN TEXT"));
        let out = now.iter().any(|p| {
            p.1 == "waiting" && p.2.contains("WITHDRAWN TEXT") && p.2.contains("New draft")
        });
        if gone || out {
            sent.push((n, gone, out, s.0, s.1, withdrawn.0, withdrawn.1, now));
        }
    }
    assert!(sent.is_empty(), "{sent:?}");
}

#[tokio::test]
async fn posted_now_or_withdrawn_never_both() {
    let mut both = Vec::new();
    for n in 0..12 {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        members::set_hold(&h.app, &anna, 10).await.unwrap();
        let anna = h.reload(&anna).await;
        let b = h.board(&admin, "General").await;
        let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Trip", "Where?", true, h.now())
            .await
            .unwrap();
        let (p, _) = posts::reply_now(&h.app, &anna, t.id, "Me", h.now())
            .await
            .unwrap();
        assert_eq!(p.status, "waiting");
        let c = sign_in(&h, &anna).await;
        let (now, back) = tokio::join!(
            send(&h, form(&format!("/p/{}/deliver-now", p.id), &c)),
            later(&h, n, send(&h, form(&format!("/p/{}/withdraw", p.id), &c))),
        );
        let status = posts::get_post(&h.app, p.id).await.unwrap().status;
        if now.0 == 303 && back.0 == 303 {
            both.push((n, now.1, back.1, status));
        }
    }
    assert!(
        both.is_empty(),
        "both said yes in {} of 12 orders",
        both.len()
    );
}

#[tokio::test]
async fn a_post_is_deleted_once() {
    let mut wrong = Vec::new();
    for n in 0..8 {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let b = h.board(&admin, "General").await;
        let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Trip", "Where?", true, h.now())
            .await
            .unwrap();
        let (p, _) = posts::reply_now(&h.app, &anna, t.id, "Me", h.now())
            .await
            .unwrap();
        let (a, b) = tokio::join!(
            posts::delete(&h.app, &admin, p.id),
            later(&h, n, posts::delete(&h.app, &admin, p.id)),
        );
        a.unwrap();
        b.unwrap();
        let log = moderation::entries(&h.app, &admin, 0).await.unwrap().0;
        if log.len() != 1 {
            wrong.push((n, log.len()));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[tokio::test]
async fn a_withdrawn_post_isnt_called_deleted() {
    let mut said = Vec::new();
    for n in 0..10 {
        let w = two().await;
        let (saved, back) = tokio::join!(
            posts::edit(
                &w.h.app,
                &w.anna,
                w.waiting,
                None,
                "WITHDRAWN TEXT, edited",
                w.h.now()
            ),
            later(&w.h, n, posts::withdraw(&w.h.app, &w.anna, w.waiting)),
        );
        back.unwrap();
        if let Err(e) = saved {
            said.push((n, format!("{e:?}")));
        }
    }
    assert!(said.iter().all(|s| s.1.contains("withdrawn")), "{said:?}");
}
