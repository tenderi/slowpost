//! The web app over HTTP, through the real router.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{H, h, h_instant, h_mail, hel};
use http_body_util::BodyExt;
use slowpost::service::members::Member;
use slowpost::service::{auth, boards, posts, settings};
use tower::ServiceExt;

struct Res {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: String,
    bytes: Vec<u8>,
}

impl Res {
    fn location(&self) -> &str {
        self.headers
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }
}

async fn send(h: &H, req: Request<Body>) -> Res {
    let res = slowpost::web::router(h.app.clone())
        .oneshot(req)
        .await
        .unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    Res {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).to_string(),
        bytes,
    }
}

/// A page opened from another one of the forum's, or by its redirect.
fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
    let mut b = Request::get(path).header("sec-fetch-site", "same-origin");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, format!("slowpost_session={c}"));
    }
    b.body(Body::empty()).unwrap()
}

fn form(path: &str, cookie: Option<&str>, body: &str) -> Request<Body> {
    let mut b = Request::post(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("sec-fetch-site", "same-origin");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, format!("slowpost_session={c}"));
    }
    b.body(Body::from(body.to_string())).unwrap()
}

const BOUNDARY: &str = "----slowposttestboundary";

fn multipart(
    path: &str,
    cookie: &str,
    fields: &[(&str, &str)],
    file: Option<&[u8]>,
) -> Request<Body> {
    let mut body = Vec::new();
    for (k, v) in fields {
        body.extend_from_slice(
            format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    if let Some(f) = file {
        body.extend_from_slice(
            format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"photo.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(f);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    Request::post(path)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .header(header::COOKIE, format!("slowpost_session={cookie}"))
        .header("sec-fetch-site", "same-origin")
        .body(Body::from(body))
        .unwrap()
}

/// Signs a member in through the real pages and returns their session cookie.
async fn sign_in(h: &H, m: &Member) -> String {
    auth::request_login(&h.app, &m.email, h.now())
        .await
        .unwrap();
    let token = h.last_link_token();
    let r = send(h, form(&format!("/login/{token}"), None, "")).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let cookie = r
        .headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
    cookie
        .split(';')
        .next()
        .unwrap()
        .split_once('=')
        .unwrap()
        .1
        .to_string()
}

fn jpeg(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(w, h, image::Rgb([20, 90, 160]));
    let mut b = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 85)
        .encode_image(&img)
        .unwrap();
    b
}

#[tokio::test]
async fn nothing_is_visible_without_signing_in() {
    let h = h().await;
    for path in [
        "/",
        "/boards",
        "/t/1",
        "/members",
        "/uploads/1",
        "/admin/settings",
        "/about",
    ] {
        let r = send(&h, get(path, None)).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{path}");
        assert_eq!(r.location(), "/login", "{path}");
    }
    let r = send(&h, get("/login", None)).await;
    assert_eq!(r.status, StatusCode::OK);
    // Asset URLs carry a content hash, so upgrades never run stale scripts.
    let v = &*slowpost::web::ASSET_VERSION;
    assert!(r.body.contains(&format!("/static/app.js?v={v}")));
    assert!(r.body.contains(&format!("/static/app.css?v={v}")));
    assert!(
        r.headers
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("script-src 'self'")
    );
    assert!(
        r.headers
            .get("x-robots-tag")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("noindex")
    );
    let r = send(&h, get("/robots.txt", None)).await;
    assert_eq!(r.body, "User-agent: *\nDisallow: /\n");
    assert_eq!(send(&h, get("/healthz", None)).await.body, "ok");
    assert!(
        send(&h, get("/static/app.css", None))
            .await
            .body
            .contains("--accent")
    );
    assert!(
        send(&h, get("/static/app.js", None))
            .await
            .body
            .contains("autosave")
    );
    let r = send(&h, get("/nope", None)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn sign_in_flow_and_link_scanners() {
    let h = h().await;
    let admin = h.admin().await;
    // Asking for a link shows the same page for strangers and members.
    let r = send(&h, form("/login", None, "email=stranger%40example.org")).await;
    assert!(r.body.contains("Check your email"));
    let r = send(&h, form("/login", None, "email=bogus")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    h.mail.take();
    // Nor does the page change when sending fails.
    *h.mail.fail.lock().unwrap() = true;
    let r = send(&h, form("/login", None, "email=admin%40example.org")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("Check your email"));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    *h.mail.fail.lock().unwrap() = false;
    let r = send(&h, form("/login", None, "email=admin%40example.org")).await;
    assert!(r.body.contains("Check your email"));
    // The link is sent in the background.
    for _ in 0..200 {
        if !h.mail.sent.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let token = h.last_link_token();
    // A mail scanner opening the link doesn't use it up.
    let r = send(&h, get(&format!("/login/{token}"), None)).await;
    // The page says whose it is: it may be somebody else's, sent as a trick.
    assert!(r.body.contains("Sign in as Admin"));
    assert!(r.headers.get(header::SET_COOKIE).is_none());
    let r = send(&h, form(&format!("/login/{token}"), None, "")).await;
    assert_eq!(r.location(), "/");
    let r = send(&h, form(&format!("/login/{token}"), None, "")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "single use");
    let r = send(&h, get(&format!("/login/{token}"), None)).await;
    assert!(!r.body.contains("Admin") && r.body.contains("Sign in"));

    let c = sign_in(&h, &admin).await;
    let r = send(&h, get("/login", Some(&c))).await;
    assert_eq!(r.location(), "/", "already signed in");
    let r = send(&h, form("/logout", Some(&c), "")).await;
    assert_eq!(r.location(), "/login?signed-out=1");
    assert_eq!(send(&h, get("/", Some(&c))).await.location(), "/login");
}

/// The page is drawn for any address under /login/, so its button must go
/// back to that same address and not to one put together from the link.
#[tokio::test]
async fn the_sign_in_button_posts_to_its_own_page() {
    let h = h().await;
    for path in ["/login/abc", "/login/one%2Ftwo", "/login/..%2Ftwo"] {
        let r = send(&h, get(path, None)).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        let main = &r.body[r.body.find("<main").unwrap()..];
        assert!(main.contains("<form method=\"post\">"), "{path}: {main}");
        assert!(!main.contains("action="), "{path}: {main}");
        let r = send(&h, form(path, None, "")).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
    }
}

#[tokio::test]
async fn joining_through_the_pages() {
    let h = h().await;
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    let r = send(&h, form("/invites", Some(&c), "")).await;
    assert_eq!(r.status, StatusCode::OK);
    let start = r
        .body
        .find("http://forum.test/invite/")
        .expect("the link is shown");
    let link = &r.body[start..start + 25 + 64];
    let path = link.trim_start_matches("http://forum.test");
    assert!(r.body.contains("Revoke"));

    let r = send(&h, get(path, None)).await;
    assert!(r.body.contains("You're invited"));
    assert!(r.body.contains("Admin invited you."));
    let r = send(&h, form(path, None, "display_name=&email=x%40example.org")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(
        r.body.contains("x@example.org"),
        "the form keeps what was typed"
    );
    let r = send(
        &h,
        form(path, None, "display_name=Anna&email=anna%40example.org"),
    )
    .await;
    assert!(r.body.contains("One more step"));
    let token = h.last_link_token();
    let r = send(&h, form(&format!("/login/{token}"), None, "")).await;
    assert_eq!(r.location(), "/profile?welcome=1");
    assert_eq!(
        send(&h, get("/nonsense-invite", None)).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&h, get("/invite/abc", None)).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn cross_site_posts_are_refused() {
    let h = h().await;
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    let req = Request::post("/read-all")
        .header(header::COOKIE, format!("slowpost_session={c}"))
        .header("sec-fetch-site", "cross-site")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&h, req).await.status, StatusCode::FORBIDDEN);
    let req = Request::post("/read-all")
        .header(header::COOKIE, format!("slowpost_session={c}"))
        .header(header::ORIGIN, "https://evil.example")
        .header(header::HOST, "forum.test")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&h, req).await.status, StatusCode::FORBIDDEN);
    let req = Request::post("/read-all")
        .header(header::COOKIE, format!("slowpost_session={c}"))
        .header(header::ORIGIN, "http://forum.test")
        .header(header::HOST, "forum.test")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&h, req).await.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn speculative_thread_fetch_does_not_consume_unread_posts() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let reader = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let cookie = sign_in(&h, &reader).await;
    let (thread, post) = posts::new_thread(
        &h.app,
        &admin,
        board.id,
        "Coffee",
        "Coffee beans",
        true,
        h.now(),
    )
    .await
    .unwrap();
    let path = format!("/t/{}", thread.id);
    let permalink = format!("/p/{}", post.id);
    for path in [&path, &permalink] {
        for (name, purpose) in [
            ("sec-purpose", "prefetch"),
            ("sec-purpose", "prefetch;prerender"),
            ("purpose", "prefetch"),
        ] {
            let mut req = get(path, Some(&cookie));
            req.headers_mut().insert(name, purpose.parse().unwrap());
            let res = send(&h, req).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN);
            assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
            assert!(res.body.is_empty());
            assert_eq!(posts::unread(&h.app, &reader).await.unwrap().len(), 1);
        }
    }
    let redirect = send(&h, get(&permalink, Some(&cookie))).await;
    assert_eq!(redirect.status, StatusCode::SEE_OTHER);
    assert_eq!(redirect.location(), format!("{path}#p-{}", post.id));
    let visit = send(&h, get(&path, Some(&cookie))).await;
    assert_eq!(visit.status, StatusCode::OK);
    assert!(visit.body.contains("Coffee beans"));
    assert!(posts::unread(&h.app, &reader).await.unwrap().is_empty());
}

#[tokio::test]
async fn writing_and_reading_a_thread() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let cn = sign_in(&h, &anna).await;

    // The admin sets up a board.
    let r = send(
        &h,
        form(
            "/admin/boards",
            Some(&ca),
            "name=General&description=Anything",
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(
        send(&h, get("/boards", Some(&cn)))
            .await
            .body
            .contains("General")
    );
    assert_eq!(
        send(&h, get("/admin/boards", Some(&cn))).await.status,
        StatusCode::FORBIDDEN
    );

    // Anna starts a thread at 17:50.
    h.set(hel(2026, 12, 19, 17, 50));
    let r = send(&h, get("/b/general/new", Some(&cn))).await;
    assert!(r.body.contains("delivered at 07:00 tomorrow"));
    let r = send(
        &h,
        multipart(
            "/b/general/new",
            &cn,
            &[("title", ""), ("body", "no title"), ("action", "send")],
            None,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("no title"), "the text survives the error");
    let r = send(
        &h,
        multipart(
            "/b/general/new",
            &cn,
            &[
                ("title", "Tea"),
                ("body", "Green or **black**? <script>x</script>"),
                ("action", "send"),
            ],
            None,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(
        r.location()
            .contains("Sent.+It+will+be+delivered+at+07%3A00+tomorrow"),
        "{}",
        r.location()
    );
    let thread_path = r.location().split('?').next().unwrap().to_string();

    // Anna sees her waiting post; the admin sees nothing yet.
    let r = send(&h, get(&thread_path, Some(&cn))).await;
    assert!(r.body.contains("Waiting · delivered at 07:00 tomorrow"));
    assert!(r.body.contains("<strong>black</strong>"));
    assert!(r.body.contains("&lt;script&gt;"));
    assert!(!r.body.contains("<script>x"));
    assert_eq!(
        send(&h, get(&thread_path, Some(&ca))).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(
        send(&h, get("/", Some(&ca)))
            .await
            .body
            .contains("You're all caught up")
    );
    assert!(send(&h, get("/mine", Some(&cn))).await.body.contains("Tea"));
    assert!(
        send(&h, get("/", Some(&cn)))
            .await
            .body
            .contains("<a href=\"/mine\">1 waiting</a>")
    );

    h.set(hel(2026, 12, 20, 7, 0));
    h.deliver().await;
    let home = send(&h, get("/", Some(&ca))).await.body;
    assert!(home.contains("New thread by Anna"));
    assert!(home.contains("Mark listed threads as read"));
    let r = send(&h, get(&thread_path, Some(&ca))).await;
    assert!(r.body.contains("Green or"));
    assert!(
        send(&h, get("/", Some(&ca)))
            .await
            .body
            .contains("You're all caught up")
    );

    // The admin quotes and replies; autosave keeps the draft.
    let post_id = posts::first_post_id(&h.app, thread_path[3..].parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let r = send(
        &h,
        get(&format!("{thread_path}?quote={post_id}"), Some(&ca)),
    )
    .await;
    assert!(r.body.contains("&gt; **Anna** wrote:"));
    let reply = format!("{thread_path}/reply");
    let r = send(
        &h,
        multipart(
            &reply,
            &ca,
            &[
                ("body", "> **Anna** wrote:\n> Green\n\nBlack."),
                ("action", "autosave"),
            ],
            None,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = send(&h, get(&thread_path, Some(&ca))).await;
    assert!(
        r.body.contains("Black."),
        "the draft is back in the reply box"
    );
    assert!(r.body.contains("Discard this draft"));
    let r = send(
        &h,
        multipart(
            &reply,
            &ca,
            &[("body", "Black, always."), ("action", "send")],
            None,
        ),
    )
    .await;
    assert!(r.location().contains("Sent."));

    // Live preview renders like a post.
    let r = send(
        &h,
        multipart(
            "/preview",
            &cn,
            &[("body", "*hi* ![x](https://evil.example/t.gif)")],
            None,
        ),
    )
    .await;
    assert!(r.body.contains("<em>hi</em>"));
    assert!(!r.body.contains("evil.example/t.gif\""));
}

#[tokio::test]
async fn board_index_resumes_unread_activity_and_excludes_private_posts() {
    use slowpost::service::prefs;
    let h = h().await;
    let admin = h.admin().await;
    let reader = h.join(Some(&admin), "Anna", "member").await;
    let writer = h.join(Some(&admin), "Pekka", "member").await;
    let board = h.board(&admin, "Travel").await;
    let empty = h.board(&admin, "Books").await;
    let cookie = sign_in(&h, &reader).await;
    let (thread, _) = posts::new_thread(&h.app, &admin, board.id, "Camping", "Tent", true, h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;
    posts::thread_page(&h.app, &reader, thread.id)
        .await
        .unwrap();
    // In one batch the older thread receives the newest reply.
    posts::new_thread(&h.app, &admin, board.id, "Trains", "Tickets", true, h.now())
        .await
        .unwrap();
    let (first, _) = posts::reply_now(&h.app, &admin, thread.id, "First", h.now())
        .await
        .unwrap();
    let (last, _) = posts::reply_now(&h.app, &writer, thread.id, "Last", h.now())
        .await
        .unwrap();
    h.set(hel(2026, 12, 20, 7, 0));
    assert_eq!(h.deliver().await, 3);
    posts::reply_now(&h.app, &admin, thread.id, "Private", h.now())
        .await
        .unwrap();
    posts::new_thread(&h.app, &admin, empty.id, "Secret", "Private", true, h.now())
        .await
        .unwrap();
    // Home carries its reading round; /boards navigates live.
    let round = posts::newest_seq(&h.app).await.unwrap();
    for (path, v) in [("/", format!("?v={round}")), ("/boards", String::new())] {
        let page = send(&h, get(path, Some(&cookie))).await;
        assert_eq!(page.status, StatusCode::OK);
        let table = page
            .body
            .split_once("<table class=\"forum-index\"")
            .unwrap()
            .1
            .split_once("</table>")
            .unwrap()
            .0;
        assert!(table.find("Travel").unwrap() < table.find("Books").unwrap());
        assert!(table.contains(&format!(
            "href=\"/t/{}{v}#p-{}\">Camping",
            thread.id, first.id
        )));
        assert!(table.contains("Pekka · <time"));
        assert!(table.contains("class=\"count\">2"));
        assert!(table.contains("No posts to show"));
        assert!(!table.contains("Secret"));
    }
    posts::delete(&h.app, &admin, last.id).await.unwrap();
    prefs::set(&h.app, &reader, thread.id, prefs::Mode::Muted)
        .await
        .unwrap();
    let page = send(&h, get("/boards", Some(&cookie))).await;
    let table = page
        .body
        .split_once("<table class=\"forum-index\"")
        .unwrap()
        .1;
    assert!(table.contains("Admin · <time"));
    assert!(table.contains(&format!("href=\"/t/{}\">Camping", thread.id)));
    assert!(table.contains("class=\"count\">1"));
}

#[tokio::test]
async fn keyboard_navigation_targets_the_primary_link_in_each_row() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let reader = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let cookie = sign_in(&h, &reader).await;
    let (thread, post) = posts::new_thread(
        &h.app,
        &admin,
        board.id,
        "Coffee",
        "Coffee beans",
        true,
        h.now(),
    )
    .await
    .unwrap();
    let draft = posts::save_reply(&h.app, &reader, thread.id, "Draft", h.now())
        .await
        .unwrap();
    let (deleted, _) = posts::reply_now(&h.app, &admin, thread.id, "Removed", h.now())
        .await
        .unwrap();
    posts::delete(&h.app, &admin, deleted.id).await.unwrap();
    let board_url = format!("/b/{}", board.slug);
    let thread_url = format!("/t/{}", thread.id);
    let post_url = format!("/p/{}", post.id);
    let round = posts::newest_seq(&h.app).await.unwrap();
    let resume = format!("{thread_url}?v={round}#p-{}", post.id);
    let live = format!("{thread_url}#p-{}", post.id);
    let edit = format!("/p/{}/edit", draft.id);
    for (path, expected) in [
        ("/", vec![Some(&resume), Some(&board_url)]),
        ("/boards", vec![Some(&board_url)]),
        ("/b/general", vec![Some(&live)]),
        ("/search?q=Coffee", vec![Some(&thread_url), Some(&post_url)]),
        ("/mine", vec![Some(&edit)]),
        (thread_url.as_str(), vec![None]),
    ] {
        let page = send(&h, get(path, Some(&cookie))).await;
        assert_eq!(page.status, StatusCode::OK);
        if path == thread_url {
            assert!(page.body.contains("class=\"post deleted\""));
        }
        let items: Vec<_> = page.body.split("data-nav-item").skip(1).collect();
        assert_eq!(items.len(), expected.len(), "{path}");
        for (item, target) in items.into_iter().zip(expected) {
            assert_eq!(
                item.matches("data-nav-open").count(),
                usize::from(target.is_some()),
                "{path}"
            );
            if let Some(target) = target {
                assert!(
                    item.contains(&format!("data-nav-open href=\"{target}\"")),
                    "{path}"
                );
            }
        }
    }

    // The board still opens when every delivered post is a placeholder.
    posts::delete(&h.app, &admin, post.id).await.unwrap();
    let page = send(&h, get("/boards", Some(&cookie))).await;
    assert!(page.body.contains("No posts to show"));
    assert!(
        page.body
            .contains(&format!("data-nav-open href=\"{board_url}\""))
    );
    assert!(!page.body.contains("Coffee"));
}

#[tokio::test]
async fn images_through_the_pages() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let cn = sign_in(&h, &anna).await;
    send(&h, form("/admin/boards", Some(&ca), "name=Photos")).await;

    // Uploading from a new thread saves a draft and goes to its edit page.
    let r = send(
        &h,
        multipart(
            "/b/photos/new",
            &cn,
            &[
                ("title", "Lake"),
                ("body", "Saturday"),
                ("action", "upload"),
            ],
            Some(&jpeg(900, 600)),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let edit = r.location().split('?').next().unwrap().to_string();
    assert!(edit.starts_with("/p/") && edit.ends_with("/edit"));
    let page = send(&h, get(&edit, Some(&cn))).await.body;
    let at = page.find("![](/uploads/").expect("image markdown added");
    let id: String = page[at + 13..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let full = format!("/uploads/{id}");
    let thumb = format!("/uploads/{id}/thumb");

    let r = send(&h, get(&thumb, Some(&cn))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers.get(header::CONTENT_TYPE).unwrap(), "image/jpeg");
    assert!(
        r.headers
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("private")
    );
    assert_eq!(image::load_from_memory(&r.bytes).unwrap().width(), 480);
    assert_eq!(
        send(&h, get(&full, Some(&ca))).await.status,
        StatusCode::NOT_FOUND,
        "a draft's image is private"
    );

    // Upload with no file: the draft is kept and an error shown.
    let r = send(
        &h,
        multipart(
            &edit,
            &cn,
            &[
                ("title", "Lake"),
                ("body", "Saturday"),
                ("action", "upload"),
            ],
            None,
        ),
    )
    .await;
    assert!(r.location().contains("error="));

    let r = send(
        &h,
        multipart(
            &edit,
            &cn,
            &[
                ("title", "Lake at dusk"),
                ("body", &format!("Saturday\n\n![](/uploads/{id})")),
                ("action", "send"),
            ],
            None,
        ),
    )
    .await;
    assert!(r.location().contains("Sent."));
    h.set(hel(2026, 12, 19, 18, 0));
    h.deliver().await;
    let r = send(&h, get(&full, Some(&ca))).await;
    assert_eq!(r.status, StatusCode::OK);
    let tp = send(&h, get("/b/photos", Some(&ca))).await.body;
    assert!(tp.contains("Lake at dusk"));

    // A profile picture.
    let r = send(
        &h,
        multipart("/profile/avatar", &cn, &[], Some(&jpeg(400, 300))),
    )
    .await;
    assert!(r.location().contains("Picture+updated"));
    let members = send(&h, get("/members", Some(&ca))).await.body;
    assert!(members.contains("class=\"avatar big\" src=\"/uploads/"));
    let r = send(
        &h,
        multipart("/profile/avatar", &cn, &[], Some(b"not an image")),
    )
    .await;
    assert!(r.location().contains("error="));
}

#[tokio::test]
async fn pages_render_for_members_and_admins() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let cn = sign_in(&h, &anna).await;
    for p in [
        "/",
        "/boards",
        "/mine",
        "/members",
        "/invites",
        "/profile",
        "/about",
        "/admin/settings",
        "/admin/boards",
        "/admin/members",
    ] {
        let r = send(&h, get(p, Some(&ca))).await;
        assert_eq!(r.status, StatusCode::OK, "{p}");
        no_form_inside_a_paragraph(&r.body);
    }
    assert_eq!(
        send(&h, get("/admin", Some(&ca))).await.location(),
        "/admin/settings"
    );
    assert_eq!(
        send(&h, get("/admin/settings", Some(&cn))).await.status,
        StatusCode::FORBIDDEN
    );

    // Settings: a bad value keeps the page; a good one saves.
    let r = send(
        &h,
        form(
            "/admin/settings",
            Some(&ca),
            "delivery_slots=noon&about_en=Be+kind",
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("Be kind"));
    let r = send(
        &h,
        form(
            "/admin/settings",
            Some(&ca),
            "instance_name=Kaverit&delivery_slots=09%3A00&hold_minutes=10&about_en=Be+kind&language=en&delivery=batches",
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let about = send(&h, get("/about", Some(&cn))).await.body;
    assert!(
        about.contains("About Kaverit") && about.contains("Be kind") && about.contains("09:00")
    );

    // Profile edits.
    let r = send(
        &h,
        form(
            "/profile",
            Some(&cn),
            "display_name=Anna+V&bio=Hello&digest=weekly",
        ),
    )
    .await;
    assert!(r.location().contains("Saved"));
    let r = send(
        &h,
        form("/profile", Some(&cn), "display_name=&bio=&digest=daily"),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(
        send(&h, get("/members", Some(&ca)))
            .await
            .body
            .contains("Anna V")
    );

    // Admin member management.
    let r = send(
        &h,
        form(
            &format!("/admin/members/{}/status", anna.id),
            Some(&ca),
            "value=suspended",
        ),
    )
    .await;
    assert!(r.location().contains("notice="));
    assert_eq!(
        send(&h, get("/", Some(&cn))).await.location(),
        "/login",
        "signed out at once"
    );
    let r = send(
        &h,
        form(
            &format!("/admin/members/{}/role", admin.id),
            Some(&ca),
            "value=member",
        ),
    )
    .await;
    assert!(r.location().contains("error="), "the last admin stays");
}

#[tokio::test]
async fn a_member_can_read_the_forum_in_finnish() {
    let h = h().await;
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    let r = send(
        &h,
        form(
            "/profile",
            Some(&c),
            "display_name=Admin&bio=&digest=daily&language=fi",
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let r = send(&h, get(r.location(), Some(&c))).await;
    assert!(r.body.contains("<html lang=\"fi\""), "{}", r.body);
    assert!(r.body.contains("Tallennettu."), "the notice is translated");
    assert!(r.body.contains("Profiilisi"));
    let r = send(&h, get("/about", Some(&c))).await;
    assert!(r.body.contains("Miten foorumi toimii"));

    // An unknown language is refused; the choice stays.
    let r = send(
        &h,
        form(
            "/profile",
            Some(&c),
            "display_name=Admin&bio=&digest=daily&language=xx",
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // Back to the forum's language.
    send(
        &h,
        form(
            "/profile",
            Some(&c),
            "display_name=Admin&bio=&digest=daily&language=",
        ),
    )
    .await;
    let r = send(&h, get("/profile", Some(&c))).await;
    assert!(r.body.contains("Your profile"));
}

#[tokio::test]
async fn instant_forums_say_nothing_about_delivery_times() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    let r = send(&h, get("/", Some(&c))).await;
    assert!(!r.body.contains("Next delivery"));
    assert!(!r.body.contains("The next delivery"));
    let r = send(&h, get("/about", Some(&c))).await;
    assert!(r.body.contains("Posts appear as soon as they"));
}

#[tokio::test]
async fn the_language_button_switches_and_remembers() {
    let h = h().await;
    // A visitor: a cookie, and back to the page it was pressed on.
    let r = send(
        &h,
        Request::post("/language")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("sec-fetch-site", "same-origin")
            .header(header::REFERER, "http://forum.test/login")
            .body(Body::from("lang=fi"))
            .unwrap(),
    )
    .await;
    assert_eq!(r.location(), "/login");
    let cookie = r.headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    assert!(cookie.starts_with("slowpost_lang=fi;"));
    let r = send(
        &h,
        Request::get("/login")
            .header(header::COOKIE, "slowpost_lang=fi")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(r.body.contains("Kirjaudu"));
    assert!(
        r.body.contains("In English"),
        "the button offers the other language"
    );

    // Somewhere else is never a destination.
    let r = send(
        &h,
        Request::post("/language")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header("sec-fetch-site", "same-origin")
            .header(header::REFERER, "http://forum.test//evil.example/")
            .body(Body::from("lang=en"))
            .unwrap(),
    )
    .await;
    assert_eq!(r.location(), "/");

    // A member: saved on the account, so emails follow it.
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    send(&h, form("/language", Some(&c), "lang=fi")).await;
    assert_eq!(h.reload(&admin).await.language, "fi");
    let r = send(&h, get("/", Some(&c))).await;
    assert!(r.body.contains("Uutta edellisen käyntisi jälkeen"));
    // Posts are marked as written in the forum's language (English here).
    assert!(r.body.contains("<html lang=\"fi\""));
}

#[tokio::test]
async fn the_about_page_comes_in_the_readers_language() {
    let h = h().await;
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    send(
        &h,
        form(
            "/admin/settings",
            Some(&c),
            "about_fi=Ole+kiltti&about_en=Be+kind&delivery=instant&language=en",
        ),
    )
    .await;
    let r = send(&h, get("/about", Some(&c))).await;
    assert!(r.body.contains("Be kind"));
    send(&h, form("/language", Some(&c), "lang=fi")).await;
    let r = send(&h, get("/about", Some(&c))).await;
    assert!(r.body.contains("Ole kiltti"));
    assert!(r.body.contains("lang=\"fi\""));
    // An empty English text shows the Finnish one.
    send(
        &h,
        form(
            "/admin/settings",
            Some(&c),
            "about_fi=Ole+kiltti&about_en=&language=en",
        ),
    )
    .await;
    send(&h, form("/language", Some(&c), "lang=en")).await;
    let r = send(&h, get("/about", Some(&c))).await;
    assert!(r.body.contains("Ole kiltti"));
}

#[tokio::test]
async fn bulk_read_only_covers_the_list_that_was_shown() {
    use slowpost::service::prefs;
    let h = h_instant().await;
    let admin = h.admin().await;
    let reader = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let cookie = sign_in(&h, &reader).await;
    let mut ids = Vec::new();
    for title in ["First", "Second", "Muted"] {
        let (thread, _) =
            posts::new_thread(&h.app, &admin, board.id, title, "Hello", true, h.now())
                .await
                .unwrap();
        ids.push(thread.id);
    }
    let home = send(&h, get("/", Some(&cookie))).await;
    let listed = home
        .body
        .split_once("name=\"listed\" value=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let body = format!("listed={}", listed.replace(',', "%2C"));
    prefs::set(&h.app, &reader, ids[2], prefs::Mode::Muted)
        .await
        .unwrap();
    posts::reply_now(&h.app, &admin, ids[0], "Later", h.now())
        .await
        .unwrap();
    posts::new_thread(&h.app, &admin, board.id, "New", "Later", true, h.now())
        .await
        .unwrap();
    for bad in [
        "",
        "listed=bad",
        "listed=1&listed=2",
        "listed=1,999999",
        "listed=1,2,3,4,5",
    ] {
        let res = send(&h, form("/read-all", Some(&cookie), bad)).await;
        assert!(res.location().starts_with("/?error="));
        assert_eq!(posts::unread(&h.app, &reader).await.unwrap().len(), 3);
    }
    let res = send(&h, form("/read-all", Some(&cookie), &body)).await;
    assert!(res.location().starts_with("/?notice="));
    prefs::set(&h.app, &reader, ids[2], prefs::Mode::Normal)
        .await
        .unwrap();
    let unread = posts::unread(&h.app, &reader).await.unwrap();
    assert_eq!(
        unread
            .iter()
            .map(|u| u.thread.title.as_str())
            .collect::<Vec<_>>(),
        ["Muted", "First", "New"]
    );
    assert_eq!(unread[1].new_posts, 1);
    // Replaying the old form must not undo newer progress in another tab.
    posts::thread_page(&h.app, &reader, ids[0]).await.unwrap();
    send(&h, form("/read-all", Some(&cookie), &body)).await;
    assert_eq!(posts::unread(&h.app, &reader).await.unwrap().len(), 1);
}

#[tokio::test]
async fn bulk_read_accepts_a_long_list_even_after_another_tab_caught_up() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let reader = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let cookie = sign_in(&h, &reader).await;
    for i in 0..205 {
        posts::new_thread(
            &h.app,
            &admin,
            board.id,
            &format!("Thread {i}"),
            "Hello",
            true,
            h.now(),
        )
        .await
        .unwrap();
    }
    let home = send(&h, get("/", Some(&cookie))).await;
    let listed = home
        .body
        .split_once("name=\"listed\" value=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert_eq!(listed.split(',').count(), 205);
    let body = format!("listed={}", listed.replace(',', "%2C"));
    for _ in 0..2 {
        let res = send(&h, form("/read-all", Some(&cookie), &body)).await;
        assert!(res.location().starts_with("/?notice="));
        assert!(posts::unread(&h.app, &reader).await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_long_run_of_read_posts_folds_away_but_stays_in_the_page() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let (thread, _) =
        posts::new_thread(&h.app, &admin, board.id, "Camping", "Post 0", true, h.now())
            .await
            .unwrap();
    let mut ids = Vec::new();
    for i in 1..20 {
        h.advance(chrono::Duration::minutes(1));
        let (p, _) = posts::reply_now(&h.app, &admin, thread.id, &format!("Post {i}"), h.now())
            .await
            .unwrap();
        ids.push(p.id);
    }
    let a = sign_in(&h, &anna).await;
    let path = format!("/t/{}", thread.id);
    // Nothing read yet: nothing folded.
    let first = send(&h, get(&path, Some(&a))).await;
    assert!(!first.body.contains("details class=\"fold\""));

    // Five more arrive after Anna read posts 0 to 19.
    for i in 20..25 {
        h.advance(chrono::Duration::minutes(1));
        posts::reply_now(&h.app, &admin, thread.id, &format!("Post {i}"), h.now())
            .await
            .unwrap();
    }
    let page = send(&h, get(&path, Some(&a))).await.body;
    // Posts 1 to 16 are folded; 0 and 17 to 19 stay in view above the new ones.
    let fold_at = page.find("<details class=\"fold\">").expect("a fold");
    let fold_end = fold_at + page[fold_at..].find("</details>").unwrap();
    assert!(page[fold_at..fold_end].contains("Show 16 earlier posts"));
    for i in 0..25 {
        let at = page
            .find(&format!("<p>Post {i}</p>"))
            .unwrap_or_else(|| panic!("post {i}"));
        assert_eq!(
            (fold_at..fold_end).contains(&at),
            (1..17).contains(&i),
            "post {i}"
        );
    }
    assert!(page.find("id=\"new\"").unwrap() > fold_end);
    // Read again in full, it opens from the start unfolded.
    let again = send(&h, get(&path, Some(&a))).await.body;
    assert!(!again.contains("details class=\"fold\""));
    // A permalink to a folded post still leads to it.
    let r = send(&h, get(&format!("/p/{}", ids[4]), Some(&a))).await;
    assert!(
        r.location().ends_with(&format!("#p-{}", ids[4])),
        "{}",
        r.location()
    );
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The theme stylesheet a page links, if any.
fn theme_href(body: &str) -> Option<String> {
    let i = body.find("href=\"/theme/")?;
    let rest = &body[i + 6..];
    Some(rest[..rest.find('"').unwrap()].to_string())
}

#[tokio::test]
async fn themes_change_the_stylesheet_and_private_ones_stay_private() {
    use slowpost::service::themes;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let a = sign_in(&h, &anna).await;
    let p = sign_in(&h, &pekka).await;
    let boss = sign_in(&h, &admin).await;

    // Paper, the built-in look, links nothing extra.
    assert_eq!(theme_href(&send(&h, get("/", Some(&a))).await.body), None);

    // A preset.
    let r = send(&h, form("/themes/use", Some(&a), "theme=forest")).await;
    assert!(r.location().starts_with("/themes?notice="));
    let href = theme_href(&send(&h, get("/", Some(&a))).await.body).unwrap();
    assert!(href.starts_with("/theme/forest-"), "{href}");
    let css = send(&h, get(&href, None)).await;
    assert_eq!(css.status, StatusCode::OK);
    assert_eq!(css.headers[header::CONTENT_TYPE], "text/css; charset=utf-8");
    assert!(
        css.headers[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    assert!(css.body.contains("--bar:#394b46;") && css.body.contains("main > h2"));
    // An old hash still gets the current CSS, but uncached.
    let stale = send(&h, get("/theme/forest-000000000000.css", None)).await;
    assert_eq!(stale.headers[header::CACHE_CONTROL], "no-store");
    // Others are unaffected.
    assert_eq!(theme_href(&send(&h, get("/", Some(&p))).await.body), None);

    // A private theme of Anna's.
    let body = format!(
        "name=Night&source={}&do=save",
        enc("scheme = dark\naccent = #ffb070\nbuttons = outline")
    );
    let r = send(&h, form("/themes/new", Some(&a), &body)).await;
    assert_eq!(r.location(), "/themes?notice=Theme+saved.");
    let night = themes::list_for(&h.app, &anna).await.unwrap().remove(0);
    assert!(!night.shared);
    let key = night.key();
    send(&h, form("/themes/use", Some(&a), &format!("theme={key}"))).await;
    let href = theme_href(&send(&h, get("/", Some(&a))).await.body).unwrap();
    assert!(href.starts_with(&format!("/theme/{key}-")));
    let css = send(&h, get(&href, Some(&a))).await;
    assert!(css.body.contains("--accent:#ffb070;") && css.body.contains("color-scheme:dark"));
    // Nobody else can load it, use it, copy it or make it the default.
    assert_eq!(
        send(&h, get(&href, Some(&p))).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&h, get(&href, None)).await.status,
        StatusCode::NOT_FOUND
    );
    let r = send(&h, form("/themes/use", Some(&p), &format!("theme={key}"))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&h, get(&format!("/themes/new?from={key}"), Some(&p))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(
        !send(&h, get("/themes", Some(&p)))
            .await
            .body
            .contains("Night")
    );
    let r = send(
        &h,
        form("/themes/default", Some(&boss), &format!("theme={key}")),
    )
    .await;
    assert!(r.location().starts_with("/themes?error="));
    // Only admins choose the forum's default.
    let r = send(&h, form("/themes/default", Some(&p), "theme=sepia")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(
        &h,
        form(
            &format!("/themes/{}/edit", night.id),
            Some(&p),
            "name=x&source=&do=save",
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // Shared, Pekka can use it, and it can be everyone's default, the
    // sign-in page included.
    let body = format!("name=Night&source={}&shared=on&do=save", enc(&night.source));
    send(
        &h,
        form(&format!("/themes/{}/edit", night.id), Some(&a), &body),
    )
    .await;
    assert!(
        send(&h, get("/themes", Some(&p)))
            .await
            .body
            .contains("Night")
    );
    let r = send(
        &h,
        form("/themes/default", Some(&boss), &format!("theme={key}")),
    )
    .await;
    assert!(r.location().starts_with("/themes?notice="));
    let login = send(&h, get("/login", None)).await;
    let href = theme_href(&login.body).unwrap();
    assert!(href.starts_with(&format!("/theme/{key}-")));
    assert_eq!(send(&h, get(&href, None)).await.status, StatusCode::OK);
    assert!(theme_href(&send(&h, get("/", Some(&p))).await.body).is_some());

    // Unshared again, everyone else falls back to the built-in look on their
    // next page; Anna keeps using it.
    let body = format!("name=Night&source={}&do=save", enc(&night.source));
    send(
        &h,
        form(&format!("/themes/{}/edit", night.id), Some(&a), &body),
    )
    .await;
    assert_eq!(theme_href(&send(&h, get("/", Some(&p))).await.body), None);
    assert_eq!(theme_href(&send(&h, get("/login", None)).await.body), None);
    assert!(theme_href(&send(&h, get("/", Some(&a))).await.body).is_some());

    // Deleted, Anna is back on the forum's default too.
    let r = send(
        &h,
        form(&format!("/themes/{}/delete", night.id), Some(&a), ""),
    )
    .await;
    assert_eq!(r.location(), "/themes?notice=Theme+deleted.");
    assert_eq!(theme_href(&send(&h, get("/", Some(&a))).await.body), None);
}

#[tokio::test]
async fn the_theme_editor_lists_mistakes_and_refuses_unreadable_text() {
    use slowpost::service::themes;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let a = sign_in(&h, &anna).await;

    let page = send(&h, get("/themes/new?from=sepia", Some(&a))).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Sepia (copy)") && page.body.contains("post-font = oldstyle"));
    assert!(page.body.contains("<code>buttons</code>"));

    let body = format!(
        "name=Broken&source={}&do=save",
        enc("accent = red\nfoo = 1\nradius = 99")
    );
    let r = send(&h, form("/themes/new", Some(&a), &body)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    for text in [
        "Line 1: “red” for accent isn",
        "Line 2: there is no setting called “foo”.",
        "Line 3: radius must be a number from 0 to 20.",
    ] {
        assert!(r.body.contains(text), "{text}");
    }
    // The text stays in the box to be fixed.
    assert!(r.body.contains("foo = 1"));

    let unreadable = enc("muted = #dddddd");
    let r = send(
        &h,
        form(
            "/themes/new",
            Some(&a),
            &format!("name=Pale&source={unreadable}&do=save"),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("Light mode: muted on bg has a contrast of"));
    assert!(
        r.body
            .contains("Some text in this theme would be too hard to read.")
    );
    assert!(themes::list_for(&h.app, &anna).await.unwrap().is_empty());

    // It can still be previewed, in the page itself.
    let r = send(
        &h,
        form(
            "/themes/new",
            Some(&a),
            &format!("name=Pale&source={unreadable}&do=preview"),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let href = theme_href(&r.body).unwrap();
    assert!(href.starts_with("/theme/preview.css?s="), "{href}");
    let css = send(&h, get(&href.replace("&amp;", "&"), Some(&a))).await;
    assert!(css.body.contains("--muted:#dddddd;"));
    assert_eq!(css.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        send(&h, get(&href, None)).await.status,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        send(&h, get("/theme/preview.css?s=foo", Some(&a)))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(&h, get("/theme/nothing.css", None)).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn leaving_and_erasing_takes_your_themes_along() {
    use slowpost::service::{members, themes};
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    themes::create(&h.app, &anna, "Mine", "accent = #112233", true, h.now())
        .await
        .unwrap();
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    themes::create(&h.app, &pekka, "Kept", "", true, h.now())
        .await
        .unwrap();
    members::leave(&h.app, &anna, true).await.unwrap();
    members::leave(&h.app, &pekka, false).await.unwrap();
    let left = themes::list_for(&h.app, &admin).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name, "Kept");
}

#[tokio::test]
async fn a_deleted_themes_number_is_never_given_to_another_theme() {
    use slowpost::service::themes;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let liisa = h.join(Some(&admin), "Liisa", "member").await;
    let a = sign_in(&h, &anna).await;
    let l = sign_in(&h, &liisa).await;
    let boss = sign_in(&h, &admin).await;

    let night = themes::create(&h.app, &anna, "Night", "scheme = dark", true, h.now())
        .await
        .unwrap();
    let key = night.key();
    send(
        &h,
        form("/themes/default", Some(&boss), &format!("theme={key}")),
    )
    .await;
    send(&h, form("/themes/use", Some(&l), &format!("theme={key}"))).await;
    send(
        &h,
        form(&format!("/themes/{}/delete", night.id), Some(&a), ""),
    )
    .await;

    // The only row is gone; a new theme by someone else must not take its id.
    let other = themes::create(&h.app, &pekka, "Loud", "accent = #6a2a8a", true, h.now())
        .await
        .unwrap();
    assert_ne!(other.id, night.id);
    assert_eq!(theme_href(&send(&h, get("/login", None)).await.body), None);
    assert_eq!(theme_href(&send(&h, get("/", Some(&l))).await.body), None);
}

#[tokio::test]
async fn an_unshared_forum_default_is_gone_for_its_author_too() {
    use slowpost::service::themes;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let a = sign_in(&h, &anna).await;
    let boss = sign_in(&h, &admin).await;
    let night = themes::create(&h.app, &anna, "Night", "scheme = dark", true, h.now())
        .await
        .unwrap();
    let key = night.key();
    send(
        &h,
        form("/themes/default", Some(&boss), &format!("theme={key}")),
    )
    .await;
    assert!(theme_href(&send(&h, get("/", Some(&a))).await.body).is_some());

    // Anna follows the default; unsharing it puts her on Paper like everyone.
    themes::update(
        &h.app,
        &anna,
        night.id,
        "Night",
        "scheme = dark",
        false,
        h.now(),
    )
    .await
    .unwrap();
    assert_eq!(theme_href(&send(&h, get("/", Some(&a))).await.body), None);
    assert_eq!(
        theme_href(&send(&h, get("/", Some(&boss))).await.body),
        None
    );

    // Choosing it herself still works.
    send(&h, form("/themes/use", Some(&a), &format!("theme={key}"))).await;
    let href = theme_href(&send(&h, get("/", Some(&a))).await.body).unwrap();
    assert!(href.starts_with(&format!("/theme/{key}-")));
}

#[tokio::test]
async fn the_theme_limit_holds_when_two_saves_race() {
    use slowpost::service::themes;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    for i in 1..themes::MAX_PER_MEMBER {
        themes::create(&h.app, &anna, &format!("T{i}"), "", false, h.now())
            .await
            .unwrap();
    }
    let (x, y) = tokio::join!(
        themes::create(&h.app, &anna, "X", "", false, h.now()),
        themes::create(&h.app, &anna, "Y", "", false, h.now()),
    );
    assert_eq!(x.is_ok() as u8 + y.is_ok() as u8, 1, "{x:?} {y:?}");
    assert_eq!(
        themes::list_for(&h.app, &anna).await.unwrap().len() as i64,
        themes::MAX_PER_MEMBER
    );
}

#[tokio::test]
async fn the_thread_starter_writes_the_note_and_decides_who_sees_it() {
    use slowpost::service::members;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let board = h.board(&admin, "Trips").await;
    let (thread, opening) = posts::new_thread(
        &h.app,
        &anna,
        board.id,
        "Camping",
        "Who's in?",
        true,
        h.now(),
    )
    .await
    .unwrap();
    let a = sign_in(&h, &anna).await;
    let p = sign_in(&h, &pekka).await;
    let boss = sign_in(&h, &admin).await;
    let path = format!("/t/{}", thread.id);
    let note_path = format!("{path}/note");

    // No note yet: only the starter is offered one.
    assert!(
        send(&h, get(&path, Some(&a)))
            .await
            .body
            .contains("Add a thread note")
    );
    let other = send(&h, get(&path, Some(&p))).await.body;
    assert!(!other.contains("thread-note") && !other.contains("Add a thread note"));
    // A new note starts hidden: the box to show it isn't ticked.
    let fresh = send(&h, get(&path, Some(&a))).await.body;
    assert!(fresh.contains("name=\"visible\">"), "unticked");
    // Pekka can't write one, and an admin can't start one for the starter.
    let r = send(&h, form(&note_path, Some(&p), "note=Mine&visible=on")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(&h, form(&note_path, Some(&boss), "note=Mine&visible=on")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // Hidden: Anna sees it, marked as hers alone; Pekka sees nothing.
    let r = send(
        &h,
        form(&note_path, Some(&a), "note=Dates%3A+**June+6%E2%80%938**"),
    )
    .await;
    assert_eq!(r.location(), format!("{path}?notice=Thread+note+saved."));
    let mine = send(&h, get(&path, Some(&a))).await.body;
    assert!(mine.contains("<strong>June 6–8</strong>"));
    assert!(mine.contains("Only you can see this note"));
    assert!(!send(&h, get(&path, Some(&p))).await.body.contains("June 6"));

    // Visible: everyone sees it.
    send(
        &h,
        form(
            &note_path,
            Some(&a),
            "note=Dates%3A+June+6%E2%80%938&visible=on",
        ),
    )
    .await;
    let seen = send(&h, get(&path, Some(&p))).await.body;
    assert!(seen.contains("thread-note") && seen.contains("June 6–8"));
    assert!(!seen.contains("Edit the thread note"));

    // An admin may edit and hide it, but not reveal it again.
    send(&h, form(&note_path, Some(&boss), "note=Dates+moved")).await;
    assert!(
        !send(&h, get(&path, Some(&p)))
            .await
            .body
            .contains("Dates moved")
    );
    let hidden = send(&h, get(&path, Some(&a))).await.body;
    assert!(hidden.contains("Dates moved"));
    // Once hidden it is the starter's alone: the admin neither sees nor
    // changes it.
    let admin_view = send(&h, get(&path, Some(&boss))).await.body;
    assert!(!admin_view.contains("Dates moved") && !admin_view.contains("Edit the thread note"));
    let r = send(
        &h,
        form(&note_path, Some(&boss), "note=Overwritten&visible=on"),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(
        send(&h, get(&path, Some(&a)))
            .await
            .body
            .contains("Dates moved")
    );
    assert!(
        !send(&h, get(&path, Some(&p)))
            .await
            .body
            .contains("Dates moved")
    );

    // Too long is refused; empty removes it.
    let long = format!("note={}", "x".repeat(2001));
    let r = send(&h, form(&note_path, Some(&a), &long)).await;
    assert!(
        r.location().starts_with(&format!("{path}?error=")),
        "{}",
        r.location()
    );
    send(&h, form(&note_path, Some(&a), "note=&visible=on")).await;
    let gone = send(&h, get(&path, Some(&a))).await.body;
    assert!(!gone.contains("thread-note") && gone.contains("Add a thread note"));
    assert!(gone.contains("name=\"visible\">"), "unticked again");

    // Her export includes the note on her thread, even with her opening
    // post deleted and only Pekka's reply left.
    send(&h, form(&note_path, Some(&a), "note=Bring+boots")).await;
    posts::reply_now(&h.app, &pekka, thread.id, "Pekka was here", h.now())
        .await
        .unwrap();
    posts::delete(&h.app, &anna, opening.id).await.unwrap();
    let zip = slowpost::service::export::build(
        &h.app,
        &anna,
        slowpost::service::export::Scope::Member(&anna),
    )
    .await
    .unwrap();
    let mut z = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
    let name = z
        .file_names()
        .map(|n| n.unwrap().to_string())
        .find(|n| n.contains("threads/"))
        .unwrap();
    let mut md = String::new();
    std::io::Read::read_to_string(&mut z.by_name(&name).unwrap(), &mut md).unwrap();
    assert!(
        md.contains("> **Thread note (visible only to you)**\n>\n> Bring boots\n"),
        "{md}"
    );
    assert_eq!(md.matches("Bring boots").count(), 1);
    assert!(!md.contains("Pekka was here"));
    assert_eq!(
        z.file_names()
            .filter(|n| n.as_ref().unwrap().contains("threads/"))
            .count(),
        1
    );

    // Leaving and taking her posts takes her notes along.
    send(
        &h,
        form(&note_path, Some(&a), "note=Bring+boots&visible=on"),
    )
    .await;
    members::leave(&h.app, &anna, true).await.unwrap();
    assert!(
        !send(&h, get(&path, Some(&p)))
            .await
            .body
            .contains("Bring boots")
    );
}

#[tokio::test]
async fn the_hold_is_set_on_the_profile_and_shown_on_held_posts() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let a = sign_in(&h, &anna).await;
    assert!(
        send(&h, get("/profile", Some(&a)))
            .await
            .body
            .contains("Hold my posts")
    );
    let r = send(
        &h,
        form(
            "/profile",
            Some(&a),
            "display_name=Anna&digest=daily&hold_minutes=7",
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(
        &h,
        form(
            "/profile",
            Some(&a),
            "display_name=Anna&digest=daily&hold_minutes=10",
        ),
    )
    .await;
    assert_eq!(r.location(), "/profile?notice=Saved.");
    let anna = h.reload(&anna).await;
    assert_eq!(anna.hold_minutes, 10);
    // A mistake elsewhere in the form changes nothing, the hold included.
    let r = send(
        &h,
        form(
            "/profile",
            Some(&a),
            "display_name=Anna&digest=hourly&hold_minutes=0",
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(h.reload(&anna).await.hold_minutes, 10);

    let (t, p) = posts::new_thread(&h.app, &anna, board.id, "Hello", "First!", true, h.now())
        .await
        .unwrap();
    let page = send(&h, get(&format!("/t/{}", t.id), Some(&a))).await.body;
    assert!(page.contains("Waiting · delivered at") && page.contains("Post now"));
    let r = send(&h, form(&format!("/p/{}/deliver-now", p.id), Some(&a), "")).await;
    assert!(r.location().contains("notice=Posted."), "{}", r.location());
    assert_eq!(
        posts::get_post(&h.app, p.id).await.unwrap().status,
        "delivered"
    );
    // The reply box says when a reply would go out.
    let page = send(&h, get(&format!("/t/{}", t.id), Some(&a))).await.body;
    assert!(page.contains("Sent now, it's delivered at"));
}

/// The "next unread" link at the end of a thread in a reading round.
fn next_link(body: &str) -> Option<String> {
    let nav = body
        .split_once("<nav class=\"round\"")?
        .1
        .split_once("</nav>")?
        .0;
    let i = nav.find("href=\"")?;
    let rest = &nav[i + 6..];
    Some(rest[..rest.find('"').unwrap()].replace("&amp;", "&"))
}

#[tokio::test]
async fn a_reading_round_ends_where_home_was_drawn() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let mut threads = Vec::new();
    for name in ["A", "B", "C"] {
        h.advance(chrono::Duration::minutes(1));
        let (t, p) = posts::new_thread(&h.app, &admin, board.id, name, "Hello", true, h.now())
            .await
            .unwrap();
        threads.push((t.id, p.id));
    }
    let [(a_id, a_first), (b_id, b_first), (c_id, c_first)] = threads[..] else {
        unreachable!()
    };
    let s = sign_in(&h, &anna).await;
    let home = send(&h, get("/", Some(&s))).await.body;
    let v = posts::newest_seq(&h.app).await.unwrap();
    assert!(home.contains(&format!("href=\"/t/{b_id}?v={v}#p-{b_first}\"")));

    // B first: A is next.
    let b = send(&h, get(&format!("/t/{b_id}?v={v}"), Some(&s)))
        .await
        .body;
    assert_eq!(next_link(&b), Some(format!("/t/{a_id}?v={v}#p-{a_first}")));
    // A new reply in B waits for the next round; one in C is read with C.
    h.advance(chrono::Duration::minutes(1));
    posts::reply_now(&h.app, &admin, b_id, "Later in B", h.now())
        .await
        .unwrap();
    posts::reply_now(&h.app, &admin, c_id, "Later in C", h.now())
        .await
        .unwrap();
    let a = send(&h, get(&format!("/t/{a_id}?v={v}"), Some(&s)))
        .await
        .body;
    assert_eq!(next_link(&a), Some(format!("/t/{c_id}?v={v}#p-{c_first}")));
    // A tab left open over a weekend keeps its finish line.
    h.advance(chrono::Duration::days(3));
    let c = send(&h, get(&format!("/t/{c_id}?v={v}"), Some(&s)))
        .await
        .body;
    assert!(c.contains("Later in C"), "the whole thread is shown");
    assert!(c.contains("You've gone through the reading list."));
    assert!(c.contains("New posts have arrived."));
    assert!(c.contains("href=\"/\">Show new posts"));
    assert!(!c.contains("You're all caught up"));
    // C was read through its new reply; only B's is left, for a new round.
    let unread = posts::unread(&h.app, &anna).await.unwrap();
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].thread.id, b_id);

    // A fresh round from Home, and with B read nothing is said to remain.
    let v2 = posts::newest_seq(&h.app).await.unwrap();
    let b = send(&h, get(&format!("/t/{b_id}?v={v2}"), Some(&s)))
        .await
        .body;
    assert!(b.contains("You've gone through the reading list."));
    assert!(!b.contains("New posts have arrived."));

    // No round, or a broken or future one: live navigation, no box.
    for q in ["", "?v=abc", "?v=0", &format!("?v={}", v2 + 1)] {
        let page = send(&h, get(&format!("/t/{a_id}{q}"), Some(&s))).await.body;
        assert!(!page.contains("class=\"round\""), "{q}");
    }
}

#[tokio::test]
async fn every_way_back_to_the_thread_keeps_the_round() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let (t, first) =
        posts::new_thread(&h.app, &admin, board.id, "Camping", "Tents?", true, h.now())
            .await
            .unwrap();
    let (mine, _) = posts::reply_now(&h.app, &anna, t.id, "Mine", h.now())
        .await
        .unwrap();
    let s = sign_in(&h, &anna).await;
    let v = posts::newest_seq(&h.app).await.unwrap();
    let path = format!("/t/{}", t.id);
    let tp = format!("{path}?v={v}");

    // Rendered links and forms on the thread page.
    let page = send(&h, get(&tp, Some(&s))).await.body;
    for want in [
        format!("action=\"/t/{}/reply?v={v}\"", t.id),
        format!("action=\"/t/{}/pref?v={v}\"", t.id),
        format!("href=\"/t/{}?quote={}&amp;v={v}#reply\"", t.id, first.id),
        format!("href=\"/p/{}/edit?v={v}\"", mine.id),
        format!("action=\"/p/{}/delete?v={v}\"", mine.id),
    ] {
        assert!(page.contains(&want), "{want}");
    }
    // A quote keeps it too.
    let quoted = send(
        &h,
        get(&format!("{path}?quote={}&v={v}", first.id), Some(&s)),
    )
    .await
    .body;
    assert!(quoted.contains(&format!("action=\"/t/{}/reply?v={v}\"", t.id)));
    // The edit page's form and way back.
    let edit = send(&h, get(&format!("/p/{}/edit?v={v}", mine.id), Some(&s)))
        .await
        .body;
    assert!(edit.contains(&format!("action=\"/p/{}/edit?v={v}\"", mine.id)));
    assert!(edit.contains(&format!("href=\"/t/{}?v={v}\"", t.id)));

    // Redirects back: each keeps v before the fragment.
    let keeps = |loc: &str| {
        let base = loc.split('#').next().unwrap();
        assert!(base.contains(&format!("v={v}")), "{loc}");
    };
    let reply = format!("/t/{}/reply?v={v}", t.id);
    let r = send(
        &h,
        multipart(&reply, &s, &[("body", "Draft"), ("action", "draft")], None),
    )
    .await;
    assert!(r.location().starts_with(&format!("{tp}&notice=")) && r.location().ends_with("#reply"));
    // An invalid send and the retry.
    let r = send(
        &h,
        multipart(&reply, &s, &[("body", " "), ("action", "send")], None),
    )
    .await;
    if r.status == StatusCode::SEE_OTHER {
        keeps(r.location());
    } else {
        assert!(
            r.body
                .contains(&format!("action=\"/t/{}/reply?v={v}\"", t.id)),
            "re-rendered form keeps it"
        );
    }
    let r = send(
        &h,
        multipart(&reply, &s, &[("body", "Sent"), ("action", "send")], None),
    )
    .await;
    keeps(r.location());
    // An upload error (no file) still comes back to the round.
    let r = send(
        &h,
        multipart(&reply, &s, &[("body", "Pic"), ("action", "upload")], None),
    )
    .await;
    keeps(r.location());
    let draft = posts::reply_draft(&h.app, &anna, t.id)
        .await
        .unwrap()
        .unwrap();
    for (to, body) in [
        (format!("/t/{}/pref?v={v}", t.id), "mode=followed"),
        (format!("/p/{}/discard?v={v}", draft.id), ""),
        (format!("/p/{}/delete?v={v}", mine.id), ""),
    ] {
        let r = send(&h, form(&to, Some(&s), body)).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{to}");
        keeps(r.location());
    }
    let (other, _) = posts::reply_now(&h.app, &anna, t.id, "Another", h.now())
        .await
        .unwrap();
    let r = send(
        &h,
        multipart(
            &format!("/p/{}/edit?v={v}", other.id),
            &s,
            &[("body", "Edited"), ("action", "save")],
            None,
        ),
    )
    .await;
    keeps(r.location());

    // The starter's note form.
    let sa = sign_in(&h, &admin).await;
    let page = send(&h, get(&tp, Some(&sa))).await.body;
    assert!(page.contains(&format!("action=\"/t/{}/note?v={v}&amp;as=", t.id)));
    let r = send(
        &h,
        form(&format!("/t/{}/note?v={v}", t.id), Some(&sa), "note=Plan"),
    )
    .await;
    keeps(r.location());
    // A held post's "Post now" in instant mode.
    slowpost::service::members::set_hold(&h.app, &anna, 5)
        .await
        .unwrap();
    let anna = h.reload(&anna).await;
    let held = posts::save_reply(&h.app, &anna, t.id, "Held", h.now())
        .await
        .unwrap();
    posts::send(&h.app, &anna, held.id, h.now()).await.unwrap();
    let page = send(&h, get(&tp, Some(&s))).await.body;
    assert!(page.contains(&format!("action=\"/p/{}/deliver-now?v={v}\"", held.id)));
    let r = send(
        &h,
        form(&format!("/p/{}/deliver-now?v={v}", held.id), Some(&s), ""),
    )
    .await;
    keeps(r.location());

    // Two tabs: the older one keeps its own finish line.
    let older = v;
    posts::reply_now(&h.app, &admin, t.id, "Newer", h.now())
        .await
        .unwrap();
    let r = send(
        &h,
        multipart(
            &format!("/t/{}/reply?v={older}", t.id),
            &s,
            &[("body", "From the old tab"), ("action", "send")],
            None,
        ),
    )
    .await;
    assert!(r.location().contains(&format!("v={older}")));
    assert!(!r.location().contains(&format!("v={}", older + 1)));
}

#[tokio::test]
async fn homes_list_and_its_links_share_one_cutoff() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let (a, a_first) = posts::new_thread(&h.app, &admin, board.id, "A", "Hello", true, h.now())
        .await
        .unwrap();
    // Home took its cutoff here; B and a reply in A arrive while it builds.
    let v = posts::newest_seq(&h.app).await.unwrap();
    posts::new_thread(&h.app, &admin, board.id, "B", "Later", true, h.now())
        .await
        .unwrap();
    posts::reply_now(&h.app, &admin, a.id, "Later in A", h.now())
        .await
        .unwrap();
    let list = posts::unread_through(&h.app, &anna, v).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].thread.id, list[0].new_posts), (a.id, 1));
    assert_eq!(list[0].last_unread_seq, v);
    assert_eq!(list[0].first_unread.post.id, a_first.id);
    // Opening A in that round: B is news for the next round, not next.
    let s = sign_in(&h, &anna).await;
    let page = send(&h, get(&format!("/t/{}?v={v}", a.id), Some(&s)))
        .await
        .body;
    assert_eq!(next_link(&page), Some("/".to_string()));
    assert!(page.contains("New posts have arrived."));
    // Home drawn now starts a new round: opening A read its reply, so B.
    let home = send(&h, get("/", Some(&s))).await.body;
    let now_v = posts::newest_seq(&h.app).await.unwrap();
    assert!(home.contains(&format!("?v={now_v}#p-")));
    let list = posts::unread_through(&h.app, &anna, now_v).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_ne!(list[0].thread.id, a.id);
}

#[tokio::test]
async fn going_away_and_coming_back_through_the_pages() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let a = sign_in(&h, &anna).await;
    let profile = send(&h, get("/profile", Some(&a))).await.body;
    assert!(profile.contains("Go away") && profile.contains("type=\"date\""));
    let r = send(&h, form("/away", Some(&a), "back_on=nonsense")).await;
    assert!(r.location().starts_with("/profile?error="));
    let r = send(&h, form("/away", Some(&a), "back_on=2027-01-10")).await;
    assert!(
        r.location().starts_with("/profile?notice="),
        "{}",
        r.location()
    );
    let home = send(&h, get("/", Some(&a))).await.body;
    assert!(home.contains("You're away until"));
    let since = away_since_in(&home);

    let (t, p) = posts::new_thread(&h.app, &admin, board.id, "Camping", "Tents?", true, h.now())
        .await
        .unwrap();
    let r = send(&h, form("/away/back", Some(&a), &since)).await;
    assert!(r.location().starts_with("/?notice=Welcome"));
    let home = send(&h, get("/", Some(&a))).await.body;
    assert!(home.contains("While you were away"));
    assert!(home.contains("1 new post in 1 thread."));
    // The summary's links are Home's, so they carry its reading round.
    let v = posts::newest_seq(&h.app).await.unwrap();
    assert!(home.contains(&format!("href=\"/t/{}?v={v}#p-{}\"", t.id, p.id)));
    send(&h, form("/away/dismiss", Some(&a), &away_since_in(&home))).await;
    assert!(
        !send(&h, get("/", Some(&a)))
            .await
            .body
            .contains("While you were away")
    );
}

/// The `since=` form body of the first away form on a page.
fn away_since_in(body: &str) -> String {
    let i = body.find("name=\"since\" value=\"").expect("an away form") + 20;
    let v = &body[i..i + body[i..].find('"').unwrap()];
    format!(
        "since={}",
        url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()
    )
}

#[tokio::test]
async fn an_old_tabs_back_button_cant_end_a_later_trip() {
    let h = h_mail().await;
    let mut st = slowpost::service::settings::load(&h.app).await.unwrap();
    st.batched = false;
    slowpost::service::settings::save(&h.app, &st)
        .await
        .unwrap();
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let (t, _) = posts::new_thread(&h.app, &admin, board.id, "Camping", "Tents?", true, h.now())
        .await
        .unwrap();
    slowpost::service::prefs::set(
        &h.app,
        &anna,
        t.id,
        slowpost::service::prefs::Mode::Followed,
    )
    .await
    .unwrap();
    slowpost::service::digest::send_followed(&h.app, h.now())
        .await
        .unwrap();
    let s = sign_in(&h, &anna).await;
    // Trip A, with Home left open on it.
    h.set(hel(2026, 12, 21, 9, 0));
    send(&h, form("/away", Some(&s), "back_on=2026-12-23")).await;
    let old_tab = away_since_in(&send(&h, get("/", Some(&s))).await.body);
    // A runs out; trip B starts in another tab.
    h.set(hel(2026, 12, 24, 9, 0));
    send(&h, form("/away", Some(&s), "back_on=2026-12-28")).await;
    let profile = send(&h, get("/profile", Some(&s))).await.body;
    let b_tab = away_since_in(&profile);
    assert_ne!(old_tab, b_tab);
    // The old tab's button changes nothing.
    let r = send(&h, form("/away/back", Some(&s), &old_tab)).await;
    assert!(r.location().contains("already"), "{}", r.location());
    assert!(h.reload(&anna).await.is_away(h.now()));
    h.advance(chrono::Duration::hours(1));
    posts::reply_now(&h.app, &admin, t.id, "While on B", h.now())
        .await
        .unwrap();
    h.mail.take();
    slowpost::service::digest::send_followed(&h.app, h.now())
        .await
        .unwrap();
    assert!(h.mail.take().iter().all(|e| e.to != anna.email));
    // B's own button works.
    let r = send(&h, form("/away/back", Some(&s), &b_tab)).await;
    assert!(r.location().starts_with("/?notice=Welcome"));
    assert!(!h.reload(&anna).await.is_away(h.now()));
}

#[tokio::test]
async fn an_old_tabs_date_form_cant_move_a_later_trip() {
    let h = h_mail().await;
    let mut st = slowpost::service::settings::load(&h.app).await.unwrap();
    st.batched = false;
    slowpost::service::settings::save(&h.app, &st)
        .await
        .unwrap();
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let (t, _) = posts::new_thread(&h.app, &admin, board.id, "Camping", "Tents?", true, h.now())
        .await
        .unwrap();
    slowpost::service::prefs::set(
        &h.app,
        &anna,
        t.id,
        slowpost::service::prefs::Mode::Followed,
    )
    .await
    .unwrap();
    slowpost::service::digest::send_followed(&h.app, h.now())
        .await
        .unwrap();
    let s = sign_in(&h, &anna).await;
    let not_away_tab = away_since_in_form(&send(&h, get("/profile", Some(&s))).await.body);
    // Trip A until Dec 28, with Profile left open on it.
    h.set(hel(2026, 12, 21, 9, 0));
    send(&h, form("/away", Some(&s), "since=&back_on=2026-12-28")).await;
    let a_tab = away_since_in(&send(&h, get("/profile", Some(&s))).await.body);
    // Back early in another tab, then trip B until Jan 5.
    h.set(hel(2026, 12, 22, 9, 0));
    send(&h, form("/away/back", Some(&s), &a_tab)).await;
    send(&h, form("/away", Some(&s), "since=&back_on=2027-01-05")).await;
    let b_until = h.reload(&anna).await.away_until.unwrap();
    let ends = || async {
        let m = h.reload(&anna).await.away_until.unwrap();
        let span: String = sqlx::query_scalar("SELECT MAX(until) FROM away_spans")
            .fetch_one(&h.app.db)
            .await
            .unwrap();
        (m, span)
    };
    // On Dec 24 the old tab's date form, and an even older "Go away" form.
    h.set(hel(2026, 12, 24, 9, 0));
    for body in [
        format!("{a_tab}&back_on=2026-12-28"),
        format!("{not_away_tab}&back_on=2026-12-28"),
    ] {
        let r = send(&h, form("/away", Some(&s), &body)).await;
        assert!(r.location().contains("error="), "{body}: {}", r.location());
        assert_eq!(ends().await, (b_until.clone(), b_until.clone()), "{body}");
    }
    h.set(hel(2026, 12, 29, 12, 0));
    posts::reply_now(&h.app, &admin, t.id, "Dec 29", h.now())
        .await
        .unwrap();
    h.mail.take();
    slowpost::service::digest::send_followed(&h.app, h.now())
        .await
        .unwrap();
    assert!(h.mail.take().iter().all(|e| e.to != anna.email));
    // B's own form moves B.
    let b_tab = away_since_in(&send(&h, get("/profile", Some(&s))).await.body);
    let r = send(
        &h,
        form("/away", Some(&s), &format!("{b_tab}&back_on=2027-01-03")),
    )
    .await;
    assert!(r.location().contains("notice="), "{}", r.location());
    let (m, span) = ends().await;
    assert!(m < b_until && m == span);
}

/// The `since=` of the Profile date form, which is empty when not away.
fn away_since_in_form(body: &str) -> String {
    let form = &body[body.find("action=\"/away\"").unwrap()..];
    let i = form.find("name=\"since\" value=\"").unwrap() + 20;
    format!("since={}", &form[i..i + form[i..].find('"').unwrap()])
}

#[tokio::test]
async fn hsts_is_sent_only_over_https() {
    let h = h().await;
    let r = send(&h, get("/login", None)).await;
    assert!(r.headers.get("strict-transport-security").is_none());
    let h = common::h_with(|c| c.base_url = "https://forum.example.org".into()).await;
    let r = send(&h, get("/login", None)).await;
    assert_eq!(
        r.headers.get("strict-transport-security").unwrap(),
        "max-age=31536000"
    );
}

#[tokio::test]
async fn an_image_sent_without_javascript_is_kept_not_dropped() {
    // Without the script, choosing a file doesn't upload it: it arrives with
    // whichever button was pressed. Send must not drop it.
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let cn = sign_in(&h, &anna).await;
    send(&h, form("/admin/boards", Some(&ca), "name=Photos")).await;

    // A new thread: kept as a draft with the image, not sent without it.
    let r = send(
        &h,
        multipart(
            "/b/photos/new",
            &cn,
            &[("title", "Lake"), ("body", "Saturday"), ("action", "send")],
            Some(&jpeg(900, 600)),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let to = r.location().to_string();
    assert!(to.contains("/edit"), "{to}");
    assert!(
        to.contains("press+Send") || to.contains("press%20Send"),
        "{to}"
    );
    let edit = to.split('?').next().unwrap().to_string();
    let page = send(&h, get(&edit, Some(&cn))).await.body;
    assert!(
        page.contains("Saturday\n\n![](/uploads/"),
        "image added to the draft"
    );
    let board = send(&h, get("/b/photos", Some(&ca))).await.body;
    assert!(!board.contains("Lake"), "not sent until Anna checks it");

    // Sending it now (no file) delivers the post with its image.
    let body = page[page.find("Saturday").unwrap()..]
        .split("</textarea>")
        .next()
        .unwrap()
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    let r = send(
        &h,
        multipart(
            &edit,
            &cn,
            &[("title", "Lake"), ("body", &body), ("action", "send")],
            None,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let thread = r.location().split(['?', '#']).next().unwrap().to_string();
    let seen = send(&h, get(&thread, Some(&ca))).await.body;
    assert!(
        seen.contains("Saturday") && seen.contains("/uploads/"),
        "{thread}"
    );

    // A reply with a file and Send: the image lands in a draft reply too.
    let r = send(
        &h,
        multipart(
            &format!("{thread}/reply"),
            &ca,
            &[("body", "Nice"), ("action", "send")],
            Some(&jpeg(600, 400)),
        ),
    )
    .await;
    let to = r.location().to_string();
    assert!(
        to.contains("press+Send") || to.contains("press%20Send"),
        "{to}"
    );
    let seen = send(&h, get(&thread, Some(&cn))).await.body;
    assert!(
        !seen.contains("Nice"),
        "the reply waits for the admin to check it"
    );
}

#[tokio::test]
async fn an_unselected_file_input_still_sends_but_a_broken_file_does_not() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let cn = sign_in(&h, &anna).await;
    send(&h, form("/admin/boards", Some(&ca), "name=Photos")).await;
    // A browser's empty file input: no name, no bytes.
    let with_file_part = |title: &str, file_name: &str| {
        let mut body = Vec::new();
        for (k, v) in [("title", title), ("body", "Words"), ("action", "send")] {
            body.extend_from_slice(
                format!(
                    "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"
                )
                .as_bytes(),
            );
        }
        body.extend_from_slice(
            format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n\r\n--{BOUNDARY}--\r\n")
                .as_bytes(),
        );
        Request::post("/b/photos/new")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={BOUNDARY}"),
            )
            .header(header::COOKIE, format!("slowpost_session={cn}"))
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body))
            .unwrap()
    };
    let r = send(&h, with_file_part("Plain", "")).await;
    assert!(r.location().starts_with("/t/"), "{}", r.location());
    let r = send(&h, with_file_part("Broken", "photo.jpg")).await;
    let to = r.location().to_string();
    assert!(to.contains("/edit") && to.contains("error="), "{to}");
    let board = send(&h, get("/b/photos", Some(&ca))).await.body;
    assert!(board.contains("Plain"), "the unselected input delivered");
    assert!(
        !board.contains("Broken"),
        "the broken photo kept it a draft"
    );
}

#[tokio::test]
async fn saving_an_image_onto_a_delivered_post_shows_it_at_once() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let cn = sign_in(&h, &anna).await;
    send(&h, form("/admin/boards", Some(&ca), "name=Photos")).await;
    let r = send(
        &h,
        multipart(
            "/b/photos/new",
            &cn,
            &[("title", "Lake"), ("body", "Saturday"), ("action", "send")],
            None,
        ),
    )
    .await;
    let thread = r.location().split(['?', '#']).next().unwrap().to_string();
    let seen = send(&h, get(&thread, Some(&ca))).await.body;
    let at = seen.find("/p/").expect("post link");
    let id: String = seen[at + 3..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let r = send(
        &h,
        multipart(
            &format!("/p/{id}/edit"),
            &cn,
            &[("title", "Lake"), ("body", "Saturday"), ("action", "save")],
            Some(&jpeg(800, 600)),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let seen = send(&h, get(&thread, Some(&ca))).await.body;
    assert!(
        seen.contains("/uploads/"),
        "an edit to a delivered post is live"
    );
}

/// Every `data-nav-open` link on a page, in order.
fn nav_links(page: &str) -> Vec<String> {
    page.split("data-nav-open href=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap().replace("&amp;", "&"))
        .collect()
}

#[tokio::test]
async fn the_classic_layout_is_a_choice_with_the_same_destinations() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let cn = sign_in(&h, &anna).await;
    let board = h.board(&admin, "Kulttuuri").await;
    posts::new_thread(
        &h.app,
        &anna,
        board.id,
        "Hyviä kirjoja talveksi",
        "Mitä luette?",
        true,
        h.now(),
    )
    .await
    .unwrap();
    posts::new_thread(
        &h.app,
        &anna,
        board.id,
        "Kesän mökkireissu",
        "Heinäkuussa?",
        true,
        h.now(),
    )
    .await
    .unwrap();
    // Anna's private draft must not show to the admin in either layout.
    posts::new_thread(
        &h.app,
        &anna,
        board.id,
        "Salainen luonnos",
        "Kesken",
        false,
        h.now(),
    )
    .await
    .unwrap();

    let cards_home = send(&h, get("/", Some(&ca))).await.body;
    let cards_board = send(&h, get("/b/kulttuuri", Some(&ca))).await.body;
    assert!(cards_home.contains("aside class=\"side\""));

    // An unknown layout is refused; "classic" is kept.
    let profile = "display_name=Admin&bio=&digest=daily&language=&hold_minutes=0";
    let r = send(
        &h,
        form("/profile", Some(&ca), &format!("{profile}&layout=wide")),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(h.reload(&admin).await.layout, "cards");
    send(
        &h,
        form("/profile", Some(&ca), &format!("{profile}&layout=classic")),
    )
    .await;
    assert_eq!(h.reload(&admin).await.layout, "classic");
    // Saving without the field (an older form) keeps the choice.
    send(&h, form("/profile", Some(&ca), profile)).await;
    assert_eq!(h.reload(&admin).await.layout, "classic");

    let home = send(&h, get("/", Some(&ca))).await.body;
    assert!(home.contains("<body class=\"classic\""));
    assert!(!home.contains("aside class=\"side\""), "no sidebar");
    assert!(home.contains("table class=\"forum-index unread-list\""));
    assert!(home.contains("id=\"alueet\""), "the boards stay on Home");
    assert!(home.contains("href=\"/profile\"") && home.contains("action=\"/logout\""));
    // Same rows, same order, same resume links (with the round cutoff).
    assert_eq!(nav_links(&home), nav_links(&cards_home));
    assert!(
        nav_links(&home)[0].contains("?v="),
        "{:?}",
        nav_links(&home)
    );
    assert!(home.find("Hyviä kirjoja").unwrap() < home.find("Kesän mökkireissu").unwrap());

    let board_page = send(&h, get("/b/kulttuuri", Some(&ca))).await.body;
    assert!(board_page.contains("table class=\"forum-index thread-list\""));
    assert!(
        !board_page.contains("ul class=\"threads\""),
        "one list, not two"
    );
    assert_eq!(nav_links(&board_page), nav_links(&cards_board));
    assert!(!board_page.contains("Salainen luonnos"));

    // Anna, in classic too, sees her own draft, labelled, on the board.
    let anna = h.reload(&anna).await;
    sqlx::query("UPDATE members SET layout = 'classic' WHERE id = ?")
        .bind(anna.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    let hers = send(&h, get("/b/kulttuuri", Some(&cn))).await.body;
    let at = hers.find("Salainen luonnos").expect("her draft");
    assert!(hers[at..].contains("luonnos</span>") || hers[at..].contains("draft</span>"));
    let thread = send(&h, get(&nav_links(&home)[0], Some(&ca))).await;
    assert_eq!(thread.status, StatusCode::OK);
    assert!(thread.body.contains("<body class=\"classic\""));
}

#[tokio::test]
async fn classic_boards_date_a_thread_by_its_delivery_not_its_draft() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let board = h.board(&admin, "Kitchen").await;
    sqlx::query("UPDATE members SET layout = 'classic' WHERE id = ?")
        .bind(admin.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    let monday = hel(2026, 12, 14, 9, 0);
    let friday = hel(2026, 12, 18, 18, 0);
    let saturday = hel(2026, 12, 19, 10, 0);
    h.set(monday);
    let (thread, post) = posts::new_thread(&h.app, &anna, board.id, "Soup", "Draft", false, monday)
        .await
        .unwrap();
    h.set(friday);
    posts::send(&h.app, &anna, post.id, friday).await.unwrap();
    h.deliver().await;
    h.set(saturday);
    posts::reply_now(&h.app, &admin, thread.id, "Yes!", saturday)
        .await
        .unwrap();
    h.deliver().await;
    h.set(hel(2026, 12, 28, 12, 0));
    let page = send(&h, get("/b/kitchen", Some(&ca))).await.body;
    let row = &page[page.find("thread-list").expect("classic table")..];
    let stamp = |t: chrono::DateTime<chrono::Utc>| format!("datetime=\"{}\"", slowpost::db::ts(t));
    assert!(
        row.contains(&stamp(friday)),
        "started: when it was delivered"
    );
    assert!(row.contains(&stamp(saturday)), "latest: the reply");
    assert!(
        !row.contains(&stamp(monday)),
        "the draft's date stays private"
    );
}

#[tokio::test]
async fn search_filters_carry_through_pages_and_unknown_ones_match_nothing() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let board = h.board(&admin, "Kitchen").await;
    for i in 0..25 {
        posts::new_thread(
            &h.app,
            &anna,
            board.id,
            &format!("Soup {i}"),
            "Tomato",
            true,
            h.now(),
        )
        .await
        .unwrap();
    }
    let url = format!(
        "/search?q=tomato&board=kitchen&author={}&order=new",
        anna.id
    );
    let page = send(&h, get(&url, Some(&ca))).await.body;
    assert!(page.contains("Soup 24"), "newest first");
    let next = format!(
        "/search?q=tomato&amp;board=kitchen&amp;author={}&amp;order=new&amp;page=1",
        anna.id
    );
    assert!(page.contains(&next), "the next page keeps the filters");
    assert!(page.contains("<option value=\"kitchen\" selected"));
    let page = send(&h, get("/search?q=tomato&board=nowhere", Some(&ca)))
        .await
        .body;
    assert!(!page.contains("Soup 1"), "an unknown board matches nothing");
    let page = send(&h, get("/search?q=tomato&author=999", Some(&ca)))
        .await
        .body;
    assert!(
        !page.contains("Soup 1"),
        "an unknown author matches nothing"
    );
}

#[tokio::test]
async fn a_closed_thread_shows_why_and_only_admins_see_the_log() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let cn = sign_in(&h, &anna).await;
    let board = h.board(&admin, "Kitchen").await;
    let (t, _) = posts::new_thread(&h.app, &anna, board.id, "Soup", "Tomato?", true, h.now())
        .await
        .unwrap();
    let url = format!("/t/{}", t.id);
    let reply_form = format!("action=\"/t/{}/reply\"", t.id);
    assert!(
        send(&h, get(&url, Some(&cn)))
            .await
            .body
            .contains(&reply_form)
    );

    // A member can't close it; an admin can.
    let r = send(
        &h,
        form(&format!("/t/{}/lock", t.id), Some(&cn), "locked=1"),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(
        &h,
        form(&format!("/t/{}/lock", t.id), Some(&ca), "locked=1"),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let page = send(&h, get(&url, Some(&cn))).await.body;
    assert!(!page.contains(&reply_form), "no reply box for members");
    assert!(page.contains("closed this thread"));
    let page = send(&h, get(&url, Some(&ca))).await.body;
    assert!(page.contains(&reply_form), "admins can still reply");
    assert!(page.contains("Reopen for replies"));
    let board_page = send(&h, get("/b/kitchen", Some(&cn))).await.body;
    assert!(board_page.contains(">closed<"));
    sqlx::query("UPDATE members SET layout = 'classic' WHERE id = ?")
        .bind(anna.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    let board_page = send(&h, get("/b/kitchen", Some(&cn))).await.body;
    assert!(board_page.contains("thread-list") && board_page.contains(">closed<"));
    let page = send(&h, get(&url, Some(&cn))).await.body;
    assert!(
        !page.contains(&reply_form),
        "no reply box in classic either"
    );
    // Posting the form anyway is refused, and the text comes back.
    let path = format!("/t/{}/reply", t.id);
    let fields = [("body", "Hi there"), ("action", "send")];
    let r = send(&h, multipart(&path, &cn, &fields, None)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("closed to new replies") && r.body.contains("Hi there"));
    assert!(
        posts::reply_draft(&h.app, &anna, t.id)
            .await
            .unwrap()
            .is_none()
    );

    // The log: admins only.
    let r = send(&h, get("/admin/log", Some(&cn))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let log = send(&h, get("/admin/log", Some(&ca))).await.body;
    assert!(log.contains("Closed a thread") && log.contains(&format!("href=\"/t/{}\"", t.id)));
}

#[tokio::test]
async fn visitors_cannot_send_large_bodies() {
    let h = h_instant().await;
    let big = "a".repeat(100 * 1024);
    for path in ["/login", "/invite/x", "/language", "/passkeys/login"] {
        let mut req = form(path, None, &format!("email={big}"));
        if path.starts_with("/passkeys") {
            req.headers_mut()
                .insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        }
        let r = send(&h, req).await;
        assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{path}");
    }
    // The large limits are only for members: without a session the request
    // is turned away before its body is read.
    for path in ["/preview", "/profile/avatar", "/t/1/reply", "/p/1/edit"] {
        let r = send(&h, multipart(path, "nobody", &[("body", &big)], None)).await;
        assert_eq!(r.location(), "/login", "{path}");
    }

    // The longest post still previews, saves and sends.
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    let longest = "ä€𝄞 ".repeat(25_000);
    let r = send(&h, multipart("/preview", &c, &[("body", &longest)], None)).await;
    assert_eq!(r.status, StatusCode::OK);
    let b = h.board(&admin, "Long").await;
    let fields = [("title", "Long"), ("body", &longest), ("action", "send")];
    let r = send(
        &h,
        multipart(&format!("/b/{}/new", b.slug), &c, &fields, None),
    )
    .await;
    assert!(r.location().starts_with("/t/"), "{}", r.location());
}

#[tokio::test]
async fn bulk_read_takes_a_list_longer_than_an_ordinary_form() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let reader = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "General").await;
    let cookie = sign_in(&h, &reader).await;
    // Ten thousand delivered threads, straight into the database.
    let n = 10_000;
    let mut tx = h.app.db.begin().await.unwrap();
    for i in 1..=n {
        sqlx::query("INSERT INTO threads (id, board_id, title, created_by, created_at, last_delivered_at, last_seq) VALUES (?1, ?2, 'T', ?3, ?4, ?4, ?1)")
            .bind(i)
            .bind(board.id)
            .bind(admin.id)
            .bind(slowpost::db::ts(h.now()))
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO posts (thread_id, author_id, body_md, status, created_at, sent_at, delivered_at, seq) VALUES (?1, ?2, 'x', 'delivered', ?3, ?3, ?3, ?1)")
            .bind(i)
            .bind(admin.id)
            .bind(slowpost::db::ts(h.now()))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    let marks = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM read_marks WHERE member_id = ?")
            .bind(reader.id)
            .fetch_one(&h.app.db)
            .await
            .unwrap()
    };
    let list: Vec<String> = (1..=n).map(|i: i64| i.to_string()).collect();
    let body = format!("listed={}", list.join("%2C"));
    assert!(body.len() > 64 * 1024);

    // Longer than the threads there are could need: refused, nothing marked.
    let padded = format!("{body}&x={}", "a".repeat(n as usize * 22));
    let r = send(&h, form("/read-all", Some(&cookie), &padded)).await;
    assert!(r.location().starts_with("/?error="), "{}", r.location());
    assert_eq!(marks().await, 0);

    let r = send(&h, form("/read-all", Some(&cookie), &body)).await;
    assert!(r.location().starts_with("/?notice="), "{}", r.location());
    assert_eq!(marks().await, n);
}

/// Browsers end a paragraph at a form, so a form written inside a <p>
/// lands outside it, on its own line.
fn no_form_inside_a_paragraph(page: &str) {
    let mut rest = page;
    while let Some(i) = rest.find("<p") {
        let after = &rest[i + 2..];
        if after.starts_with('>') || after.starts_with(' ') {
            let end = after.find("</p>").unwrap_or(after.len());
            assert!(
                !after[..end].contains("<form"),
                "a form inside a paragraph: <p{}",
                &after[..end.min(300)]
            );
        }
        rest = after;
    }
}

#[tokio::test]
async fn a_bookmark_brings_a_reader_back_without_touching_read_marks() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let board = h.board(&admin, "Trips").await;
    let (thread, first) =
        posts::new_thread(&h.app, &admin, board.id, "Camping", "Post 0", true, h.now())
            .await
            .unwrap();
    let mut ids = vec![first.id];
    for i in 1..20 {
        h.advance(chrono::Duration::minutes(1));
        let (p, _) = posts::reply_now(&h.app, &admin, thread.id, &format!("Post {i}"), h.now())
            .await
            .unwrap();
        ids.push(p.id);
    }
    let a = sign_in(&h, &anna).await;
    let path = format!("/t/{}", thread.id);
    let page = send(&h, get(&path, Some(&a))).await.body;
    assert!(page.contains("Bookmark here"));
    assert!(!page.contains("Move bookmark here"));

    // Anna stops at post 5 and goes home.
    let r = send(&h, form(&format!("/p/{}/bookmark", ids[5]), Some(&a), "")).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(r.location().starts_with("/?notice="), "{}", r.location());
    let target = format!("/t/{}#p-{}", thread.id, ids[5]);
    let home = send(&h, get("/", Some(&a))).await.body;
    assert!(
        home.contains("You're all caught up."),
        "the bookmark isn't unread"
    );
    assert!(home.contains("Continue from your bookmark"));
    assert!(
        home.contains(&target) || home.contains(&format!("#p-{}\"", ids[5])),
        "{home}"
    );
    assert!(home.contains(" · Camping"), "named when on its own");
    no_form_inside_a_paragraph(&home);
    // Pekka sees none of it.
    let p = sign_in(&h, &pekka).await;
    assert!(
        !send(&h, get("/", Some(&p)))
            .await
            .body
            .contains("Continue from your bookmark")
    );

    // Five more posts arrive. The thread is listed; the bookmark sits in its
    // row, and the title still resumes at the first unread post.
    for i in 20..25 {
        h.advance(chrono::Duration::minutes(1));
        let (p, _) = posts::reply_now(&h.app, &admin, thread.id, &format!("Post {i}"), h.now())
            .await
            .unwrap();
        ids.push(p.id);
    }
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ? WHERE id = ?")
            .bind(layout)
            .bind(anna.id)
            .execute(&h.app.db)
            .await
            .unwrap();
        let home = send(&h, get("/", Some(&a))).await.body;
        let list_end = home.find("id=\"alueet\"").unwrap();
        let link = home.find("Continue from your bookmark").expect(layout);
        assert!(link < list_end, "{layout}: in the list");
        assert!(!home.contains(" · Camping"), "{layout}: not named again");
        no_form_inside_a_paragraph(&home);
        assert!(
            home.contains(&format!("#p-{}", ids[20])),
            "{layout}: title resumes at unread"
        );
    }

    // In the thread: the marker at post 5, which the fold must not hide, and
    // the new posts' divider where they start.
    let page = send(&h, get(&path, Some(&a))).await.body;
    let marker = page.find("You stopped here").expect("marker");
    let post5 = page.find("<p>Post 5</p>").unwrap();
    assert!(marker < post5 && post5 < page.find("<p>Post 6</p>").unwrap());
    if let Some(fold_at) = page.find("<details class=\"fold\">") {
        let fold_end = fold_at + page[fold_at..].find("</details>").unwrap();
        assert!(
            !(fold_at..fold_end).contains(&post5),
            "the fold hid the bookmark"
        );
    }
    assert!(page.find("id=\"new\"").unwrap() > post5);
    assert!(page.contains("Move bookmark here"));
    no_form_inside_a_paragraph(&page);
    // No button on the bookmarked post itself.
    let art5 = page[..post5].rfind("<article").unwrap();
    let art5_end = post5 + page[post5..].find("</article>").unwrap();
    assert!(!page[art5..art5_end].contains("bookmark here"));

    // Where the bookmark and the first unread post coincide, the unread
    // divider alone is shown.
    h.advance(chrono::Duration::minutes(1));
    let (p25, _) = posts::reply_now(&h.app, &admin, thread.id, "Post 25", h.now())
        .await
        .unwrap();
    posts::reply_now(&h.app, &admin, thread.id, "Post 26", h.now())
        .await
        .unwrap();
    slowpost::service::bookmarks::set(&h.app, &anna, p25.id, h.now())
        .await
        .unwrap();
    let page = send(&h, get(&path, Some(&a))).await.body;
    assert!(page.contains("id=\"new\""));
    assert!(!page.contains("You stopped here"));

    // A deleted post keeps its place: the link still leads to it.
    posts::delete(&h.app, &admin, p25.id).await.unwrap();
    let page = send(&h, get(&path, Some(&a))).await.body;
    assert!(page.contains("You stopped here"));
    assert!(page.contains(&format!("id=\"p-{}\"", p25.id)));
    // Nor can a deleted post be bookmarked anew.
    let r = send(&h, form(&format!("/p/{}/bookmark", p25.id), Some(&a), "")).await;
    assert!(r.status.is_client_error(), "{}", r.status);

    // Removing it.
    let r = send(&h, form("/bookmark/clear", Some(&a), "")).await;
    assert!(r.location().starts_with("/?notice="));
    assert!(
        !send(&h, get("/", Some(&a)))
            .await
            .body
            .contains("Continue from your bookmark")
    );
    // Removing it again does no harm.
    let r = send(&h, form("/bookmark/clear", Some(&a), "")).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn a_bookmark_in_another_thread_is_moved_not_added() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let (a_thread, a_post) =
        posts::new_thread(&h.app, &admin, board.id, "Alpha", "In A", true, h.now())
            .await
            .unwrap();
    let (b_thread, b_post) =
        posts::new_thread(&h.app, &admin, board.id, "Beta", "In B", true, h.now())
            .await
            .unwrap();
    let a = sign_in(&h, &anna).await;
    // She has read A.
    send(&h, get(&format!("/t/{}", a_thread.id), Some(&a))).await;
    send(
        &h,
        form(&format!("/p/{}/bookmark", a_post.id), Some(&a), ""),
    )
    .await;
    // In B, the button says it moves the bookmark, and there's no marker.
    let page = send(&h, get(&format!("/t/{}", b_thread.id), Some(&a)))
        .await
        .body;
    assert!(page.contains("Move bookmark here"), "{page}");
    assert!(!page.contains("Bookmark here<"));
    assert!(!page.contains("You stopped here"));
    // Moving it takes it out of A.
    send(
        &h,
        form(&format!("/p/{}/bookmark", b_post.id), Some(&a), ""),
    )
    .await;
    let home = send(&h, get("/", Some(&a))).await.body;
    assert!(
        home.contains(&format!("#p-{}", b_post.id)) && home.contains(" · Beta"),
        "{home}"
    );
    assert!(!home.contains(&format!("#p-{}", a_post.id)));
    let page = send(&h, get(&format!("/t/{}", a_thread.id), Some(&a)))
        .await
        .body;
    assert!(!page.contains("You stopped here"));
    assert!(page.contains("Move bookmark here"));
}

#[tokio::test]
async fn the_print_view_shows_the_whole_thread_and_marks_nothing_read() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let (thread, first) =
        posts::new_thread(&h.app, &admin, board.id, "Camping", "Post 0", true, h.now())
            .await
            .unwrap();
    for i in 1..25 {
        h.advance(chrono::Duration::minutes(1));
        posts::reply_now(&h.app, &admin, thread.id, &format!("Post {i}"), h.now())
            .await
            .unwrap();
    }
    posts::delete(&h.app, &admin, first.id).await.unwrap();
    let a = sign_in(&h, &anna).await;
    let print = format!("/t/{}/print", thread.id);

    let r = send(&h, get(&print, Some(&a))).await;
    assert_eq!(r.status, StatusCode::OK);
    let page = r.body;
    assert!(page.contains("<h1>Camping</h1>"));
    assert!(page.contains("Trips"));
    // Every post, in order; the deleted one as its placeholder.
    assert!(page.contains("A post by Admin was deleted."), "{page}");
    let mut last = 0;
    for i in 1..25 {
        let at = page
            .find(&format!("<p>Post {i}</p>"))
            .unwrap_or_else(|| panic!("post {i}"));
        assert!(at > last, "post {i} out of order");
        last = at;
    }
    assert!(!page.contains("<details"), "nothing folded");
    // Dates carry the year, even this year's.
    let year = h.now().format("%Y").to_string();
    assert!(page.contains(&year), "{page}");
    // Paper needs no navigation, actions, theme or script.
    for absent in ["Quote", "Reply", "<nav", "<script", "/theme/", "Bookmark"] {
        assert!(!page.contains(absent), "{absent}");
    }

    // Printing is not reading: the thread is still unread for Anna.
    let home = send(&h, get("/", Some(&a))).await.body;
    assert!(
        home.contains("Camping") && !home.contains("You're all caught up."),
        "{home}"
    );
    // The thread page links to it.
    let thread_page = send(&h, get(&format!("/t/{}", thread.id), Some(&a)))
        .await
        .body;
    assert!(thread_page.contains(&format!("href=\"{print}\"")));

    // A thread that isn't delivered yet can't be printed, even by its author.
    let (draft, _) = posts::new_thread(&h.app, &anna, board.id, "Mine", "Draft", false, h.now())
        .await
        .unwrap();
    let r = send(&h, get(&format!("/t/{}/print", draft.id), Some(&a))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // And not without signing in.
    let r = send(&h, get(&print, None)).await;
    assert_ne!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn home_says_roughly_how_long_the_unread_posts_take_to_read() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let a = sign_in(&h, &anna).await;
    let short = posts::new_thread(
        &h.app,
        &admin,
        board.id,
        "Short",
        "Just a few words.",
        true,
        h.now(),
    )
    .await
    .unwrap();
    let home = send(&h, get("/", Some(&a))).await.body;
    assert!(home.contains("Less than a minute of reading."), "{home}");
    // 500 words from the admin, and 1000 of Anna's own that don't count.
    let long = vec!["sana"; 500].join(" ");
    posts::reply_now(&h.app, &admin, short.0.id, &long, h.now())
        .await
        .unwrap();
    posts::new_thread(
        &h.app,
        &anna,
        board.id,
        "Mine",
        &vec!["oma"; 1000].join(" "),
        true,
        h.now(),
    )
    .await
    .unwrap();
    let home = send(&h, get("/", Some(&a))).await.body;
    // 504 words at 180 a minute: three minutes.
    assert!(home.contains("About 3 minutes of reading."), "{home}");
    // Read: nothing to estimate.
    send(&h, get(&format!("/t/{}", short.0.id), Some(&a))).await;
    let home = send(&h, get("/", Some(&a))).await.body;
    assert!(!home.contains("of reading."), "{home}");
}

#[tokio::test]
async fn identical_posts_keep_their_footnotes_apart_on_both_pages() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let board = h.board(&admin, "Trips").await;
    let text = "Sauna[^h] and again[^h].\n\n[^h]: Hot.";
    let (thread, one) = posts::new_thread(&h.app, &admin, board.id, "Notes", text, true, h.now())
        .await
        .unwrap();
    let (two, _) = posts::reply_now(&h.app, &admin, thread.id, text, h.now())
        .await
        .unwrap();
    let a = sign_in(&h, &anna).await;
    for path in [
        format!("/t/{}", thread.id),
        format!("/t/{}/print", thread.id),
    ] {
        let page = send(&h, get(&path, Some(&a))).await.body;
        let split = page.find("<p>Sauna<sup").unwrap();
        let second = split + 1 + page[split + 1..].find("<p>Sauna<sup").expect(&path);
        for (post, part) in [(one.id, &page[..second]), (two.id, &page[second..])] {
            for id in [format!("fn-p{post}-1"), format!("fnref-p{post}-1")] {
                assert_eq!(
                    page.matches(&format!("id=\"{id}\"")).count(),
                    1,
                    "{path}: {id}"
                );
                assert!(
                    part.contains(&format!("id=\"{id}\"")),
                    "{path}: {id} in its post"
                );
                assert!(
                    part.contains(&format!("href=\"#{id}\"")),
                    "{path}: link to {id}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_member_can_make_the_reading_text_larger_in_either_layout() {
    let h = h().await;
    let admin = h.admin().await;
    let ca = sign_in(&h, &admin).await;
    let profile = "display_name=Admin&bio=&digest=daily&language=&hold_minutes=0";

    // Normal by default: no class, and the profile offers the choice.
    let home = send(&h, get("/", Some(&ca))).await.body;
    assert!(!home.contains("text-large"), "no class at the normal size");
    let page = send(&h, get("/profile", Some(&ca))).await.body;
    assert!(page.contains("name=\"text_size\" value=\"normal\" checked"));

    // An unknown size is refused and changes nothing.
    let r = send(
        &h,
        form("/profile", Some(&ca), &format!("{profile}&text_size=huge")),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(h.reload(&admin).await.text_size, "normal");

    send(
        &h,
        form(
            "/profile",
            Some(&ca),
            &format!("{profile}&text_size=larger"),
        ),
    )
    .await;
    assert_eq!(h.reload(&admin).await.text_size, "larger");
    // Saving without the field (an older form) keeps the choice.
    send(&h, form("/profile", Some(&ca), profile)).await;
    assert_eq!(h.reload(&admin).await.text_size, "larger");

    for layout in ["cards", "classic"] {
        send(
            &h,
            form("/profile", Some(&ca), &format!("{profile}&layout={layout}")),
        )
        .await;
        for p in ["/", "/boards", "/profile"] {
            let body = send(&h, get(p, Some(&ca))).await.body;
            assert!(
                body.contains("<html lang=\"en\" class=\"text-larger\">"),
                "{layout} {p}"
            );
        }
    }
    let page = send(&h, get("/profile", Some(&ca))).await.body;
    assert!(page.contains("name=\"text_size\" value=\"larger\" checked"));
}

/// A forum with an ordinary member, Inka, linked to the admin account. The
/// admin account was invited by Inka, as an alter ego may well be.
async fn linked(h: &H) -> (Member, Member, String) {
    let admin = h.admin().await;
    let inka = h.join(Some(&admin), "Inka", "member").await;
    sqlx::query("UPDATE members SET display_name = 'Keeper' WHERE id = ?")
        .bind(admin.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    let ca = sign_in(h, &admin).await;
    let r = send(
        h,
        form(
            &format!("/admin/members/{}/alter-ego", inka.id),
            Some(&ca),
            "",
        ),
    )
    .await;
    assert!(r.location().contains("notice="), "{}", r.location());
    let c = sign_in(h, &inka).await;
    (h.reload(&admin).await, inka, c)
}

async fn start_admin_mode(h: &H, admin: &Member, c: &str) -> Res {
    send(h, form(&format!("/admin-mode/{}", admin.id), Some(c), "")).await
}

#[tokio::test]
async fn admin_powers_are_off_until_a_linked_member_switches_them_on() {
    let h = h_instant().await;
    let (admin, inka, c) = linked(&h).await;
    let b = h.board(&admin, "General").await;
    let new = format!("/b/{}/new", b.slug);

    // An ordinary member until then, with the switch on the profile.
    let page = send(&h, get("/admin/settings", Some(&c))).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
    let page = send(&h, get("/profile", Some(&c))).await.body;
    assert!(page.contains("Act as Keeper"));
    assert!(!page.contains("admin-band"));

    let r = start_admin_mode(&h, &admin, &c).await;
    assert!(r.location().starts_with("/?notice="), "{}", r.location());
    let r = send(&h, get("/admin/settings", Some(&c))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("admin-band") && r.body.contains("Back to Inka"));

    // Posts are the alter ego's.
    let as_admin = admin.id.to_string();
    let fields = [
        ("as", as_admin.as_str()),
        ("title", "News"),
        ("body", "Hello"),
        ("action", "send"),
    ];
    let r = send(&h, multipart(&new, &c, &fields, None)).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let author: i64 = sqlx::query_scalar("SELECT author_id FROM posts")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(author, admin.id);

    // Leaving goes back to being Inka, in the same session.
    let r = send(&h, form("/admin-mode/end", Some(&c), "")).await;
    assert!(r.location().starts_with("/?notice="));
    let me = auth::session(&h.app, &c, h.now()).await.unwrap().unwrap();
    assert_eq!(me.id, inka.id);
    let page = send(&h, get("/admin/settings", Some(&c))).await;
    assert_eq!(page.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_preview_draws_only_what_a_post_may_hold() {
    let h = h().await;
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    for (n, status) in [
        (100_000, StatusCode::OK),
        (100_001, StatusCode::BAD_REQUEST),
    ] {
        let body = "x".repeat(n);
        let r = send(&h, multipart("/preview", &c, &[("body", &body)], None)).await;
        assert_eq!(r.status, status);
    }
}

/// The value of a hidden field in the writing form on a page.
fn field<'a>(page: &'a str, name: &str) -> &'a str {
    let form = page.split("<form class=\"compose\"").nth(1).unwrap();
    let at = format!("name=\"{name}\" value=\"");
    form.split(&at).nth(1).unwrap().split('"').next().unwrap()
}

/// A member with two pages open in one of the layouts.
struct Desk {
    h: H,
    admin: Member,
    anna: Member,
    /// Anna's session.
    c: String,
    thread: i64,
    slug: String,
}

async fn desk(layout: &str) -> Desk {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    sqlx::query("UPDATE members SET layout = ?")
        .bind(layout)
        .execute(&h.app.db)
        .await
        .unwrap();
    let b = h.board(&admin, "Books").await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Club", "Hello", true, h.now())
        .await
        .unwrap();
    let c = sign_in(&h, &anna).await;
    Desk {
        h,
        admin,
        anna,
        c,
        thread: t.id,
        slug: b.slug,
    }
}

impl Desk {
    async fn open(&self, path: &str) -> String {
        send(&self.h, get(path, Some(&self.c))).await.body
    }

    /// Presses a button (or lets the script save) on an open page.
    async fn press(&self, page: &str, path: &str, action: &str, title: &str, body: &str) -> Res {
        let mut fields = vec![
            ("as", field(page, "as")),
            ("page", field(page, "page")),
            ("was", field(page, "was")),
            ("drawn", field(page, "drawn")),
            ("body", body),
            ("action", action),
        ];
        if !title.is_empty() {
            fields.push(("title", title));
        }
        send(&self.h, multipart(path, &self.c, &fields, None)).await
    }

    async fn draft(&self) -> String {
        posts::reply_draft(&self.h.app, &self.anna, self.thread)
            .await
            .unwrap()
            .map_or("(none)".into(), |d| d.body_md)
    }

    /// How many posts by Anna others can see.
    async fn sent(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM posts WHERE author_id = ? AND status = 'delivered'",
        )
        .bind(self.anna.id)
        .fetch_one(&self.h.app.db)
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn an_older_page_does_not_overwrite_a_newer_draft() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let (page, reply) = (format!("/t/{}", d.thread), format!("/t/{}/reply", d.thread));
        let laptop = d.open(&page).await;
        let desktop = d.open(&page).await;
        // The desktop's own saves never get in each other's way, not even
        // when the answer to one is lost.
        for text in ["An hour", "An hour of", "An hour of writing"] {
            let r = d.press(&desktop, &reply, "autosave", "", text).await;
            assert_eq!(r.status, StatusCode::NO_CONTENT);
        }
        let r = d.press(&laptop, &reply, "autosave", "", "ok").await;
        assert_eq!(r.status, StatusCode::CONFLICT);
        assert_eq!(d.draft().await, "An hour of writing");
        // A button shows both, and changes nothing yet either.
        for action in ["draft", "send", "upload"] {
            let r = d.press(&laptop, &reply, action, "", "ok").await;
            assert_eq!(r.status, StatusCode::CONFLICT, "{action}");
            assert!(r.body.contains(">ok</textarea>"));
            assert!(r.body.contains("An hour of writing</textarea>"));
        }
        assert_eq!(d.draft().await, "An hour of writing");
        // From there it's the writer's choice.
        let r = d.press(&laptop, &reply, "draft", "", "ok").await;
        let r = d.press(&r.body, &reply, "draft", "", "ok, both").await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
        assert_eq!(d.draft().await, "ok, both");
        // Now the desktop is the older page.
        let r = d
            .press(&desktop, &reply, "autosave", "", "An hour of")
            .await;
        assert_eq!(r.status, StatusCode::CONFLICT);
        // A page drawn from what is stored goes on with it, also after a
        // restart, when nobody remembers which page wrote it.
        *d.h.app.pages.lock().await = Default::default();
        let third = d.open(&page).await;
        let r = d
            .press(&third, &reply, "autosave", "", "ok, all three")
            .await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
        assert!(!r.headers["x-was"].is_empty());
        assert_eq!(d.draft().await, "ok, all three");
    }
}

#[tokio::test]
async fn a_drafts_old_page_does_not_change_the_sent_post() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let new = format!("/b/{}/new", d.slug);
        let first = d.open(&new).await;
        let r = d.press(&first, &new, "draft", "Trip", "Half a tho").await;
        let edit = r.location().split('?').next().unwrap().to_string();
        let old = d.open(&edit).await;
        let other = d.open(&edit).await;
        let r = d
            .press(&other, &edit, "send", "Trip", "The whole thought")
            .await;
        assert!(r.location().starts_with("/t/"), "{}", r.location());
        for action in ["autosave", "draft", "send", "upload"] {
            let r = d.press(&old, &edit, action, "Trip", "Half a tho").await;
            assert_eq!(r.status, StatusCode::CONFLICT, "{action}");
            assert_eq!(
                r.body.contains("The whole thought</textarea>"),
                action != "autosave"
            );
        }
        // Not from a page that was opened before the server knew to ask.
        let fields = [("title", "Trip"), ("body", "Half"), ("action", "draft")];
        let r = send(&d.h, multipart(&edit, &d.c, &fields, None)).await;
        assert_eq!(r.status, StatusCode::CONFLICT);
        let id: i64 = edit.split('/').nth(2).unwrap().parse().unwrap();
        let p = posts::get_post(&d.h.app, id).await.unwrap();
        assert_eq!(
            (p.body_md.as_str(), p.edited_at),
            ("The whole thought", None)
        );
        // An edit of a sent post is held to the same rule.
        let (a, b) = (d.open(&edit).await, d.open(&edit).await);
        let r = d
            .press(&a, &edit, "save", "Trip", "The whole thought, twice")
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
        let r = d.press(&b, &edit, "save", "Trip", "Something else").await;
        assert_eq!(r.status, StatusCode::CONFLICT);
        let r = d
            .press(&r.body, &edit, "save", "Trip", "Something else")
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
    }
}

#[tokio::test]
async fn a_double_click_sends_once() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let (page, reply) = (format!("/t/{}", d.thread), format!("/t/{}/reply", d.thread));
        let open = d.open(&page).await;
        let click = || d.press(&open, &reply, "send", "", "Me too");
        let (a, b) = tokio::join!(click(), click());
        assert_eq!(a.location(), b.location());
        assert!(a.location().contains("notice="), "{}", a.location());
        assert_eq!(d.sent().await, 1);
        // The same page can still say something else, and another page the same.
        let r = d
            .press(&open, &reply, "send", "", "And another thing")
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
        let again = d.open(&page).await;
        d.press(&again, &reply, "send", "", "Me too").await;
        assert_eq!(d.sent().await, 3);

        let new = format!("/b/{}/new", d.slug);
        let open = d.open(&new).await;
        let click = |action| d.press(&open, &new, action, "Trip", "Where to?");
        // An autosave whose answer never arrived, then two clicks.
        d.press(&open, &new, "autosave", "Trip", "Where").await;
        let (a, b) = tokio::join!(click("send"), click("send"));
        assert_eq!(a.location(), b.location());
        assert!(a.location().starts_with("/t/"));
        assert_eq!(d.sent().await, 4);
        let drafts = posts::my_queue(&d.h.app, &d.anna).await.unwrap();
        assert!(drafts.is_empty());
        // The edit page of a draft.
        let open = d.open(&new).await;
        let r = d.press(&open, &new, "draft", "Food", "What to eat?").await;
        let edit = r.location().split('?').next().unwrap().to_string();
        let open = d.open(&edit).await;
        let click = || d.press(&open, &edit, "send", "Food", "What to eat?");
        let (a, b) = tokio::join!(click(), click());
        assert_eq!(a.location(), b.location());
        assert!(a.location().starts_with("/t/") && a.location().contains("notice="));
    }
}

/// The same with an "ä" in two pieces, which is stored as one letter.
#[tokio::test]
async fn a_double_click_sends_letters_in_two_pieces_once() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let (title, body) = (
            "Sa\u{308}a\u{308}",
            "Hyva\u{308}a\u{308} yo\u{308}ta\u{308}!",
        );
        let (page, reply) = (format!("/t/{}", d.thread), format!("/t/{}/reply", d.thread));
        let new = format!("/b/{}/new", d.slug);
        for (page, form, title, sent) in [(&page, &reply, "", 1), (&new, &new, title, 2)] {
            let open = d.open(page).await;
            let click = || d.press(&open, form, "send", title, body);
            let (a, b) = tokio::join!(click(), click());
            assert_eq!(a.location(), b.location(), "{layout} {form}");
            assert_eq!(d.sent().await, sent, "{layout} {form}");
        }
        // And from a draft's own page.
        let open = d.open(&new).await;
        let r = d.press(&open, &new, "draft", title, body).await;
        let edit = r.location().split('?').next().unwrap().to_string();
        let open = d.open(&edit).await;
        let click = || d.press(&open, &edit, "send", title, body);
        let (a, b) = tokio::join!(click(), click());
        assert_eq!(a.location(), b.location(), "{layout}");
        assert!(a.location().contains("notice="), "{layout}");
    }
}

#[tokio::test]
async fn a_page_whose_draft_is_gone_asks_before_it_starts_another() {
    let d = desk("cards").await;
    let (page, reply) = (format!("/t/{}", d.thread), format!("/t/{}/reply", d.thread));
    let first = d.open(&page).await;
    d.press(&first, &reply, "draft", "", "Half").await;
    let (old, other) = (d.open(&page).await, d.open(&page).await);
    d.press(&other, &reply, "send", "", "Half and the rest")
        .await;
    let r = d.press(&old, &reply, "autosave", "", "Half a").await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = d.press(&old, &reply, "send", "", "Half a").await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.body.contains(">Half a</textarea>"));
    assert_eq!((d.sent().await, d.draft().await.as_str()), (1, "(none)"));
    d.press(&r.body, &reply, "send", "", "Half a").await;
    assert_eq!(d.sent().await, 2);
}

#[tokio::test]
async fn a_page_that_saved_a_draft_is_not_the_one_that_sent_it() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let (page, reply) = (format!("/t/{}", d.thread), format!("/t/{}/reply", d.thread));
        let laptop = d.open(&page).await;
        d.press(&laptop, &reply, "autosave", "", "Half").await;
        let desktop = d.open(&page).await;
        d.press(&desktop, &reply, "send", "", "Half and the rest")
            .await;
        for action in ["autosave", "send"] {
            let r = d.press(&laptop, &reply, action, "", "Half a").await;
            assert_eq!(r.status, StatusCode::CONFLICT, "{action}");
        }
        assert_eq!((d.sent().await, d.draft().await.as_str()), (1, "(none)"));

        // The same when the draft was discarded.
        let laptop = d.open(&page).await;
        d.press(&laptop, &reply, "autosave", "", "Another").await;
        let id = posts::reply_draft(&d.h.app, &d.anna, d.thread)
            .await
            .unwrap()
            .unwrap()
            .id;
        send(&d.h, form(&format!("/p/{id}/discard"), Some(&d.c), "")).await;
        let r = d
            .press(&laptop, &reply, "autosave", "", "Another one")
            .await;
        assert_eq!(r.status, StatusCode::CONFLICT);
        assert_eq!(d.draft().await, "(none)");
    }
}

#[tokio::test]
async fn both_versions_come_with_their_titles() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let new = format!("/b/{}/new", d.slug);
        let open = d.open(&new).await;
        let r = d.press(&open, &new, "draft", "Trip", "Pack").await;
        let edit = r.location().split('?').next().unwrap().to_string();
        let (old, newer) = (d.open(&edit).await, d.open(&edit).await);
        d.press(&newer, &edit, "draft", "Trip to Tampere", "Pack")
            .await;
        let r = d.press(&old, &edit, "draft", "Trip", "Pack a tent").await;
        assert_eq!(r.status, StatusCode::CONFLICT);
        assert!(r.body.contains("readonly value=\"Trip to Tampere\""));
        assert!(r.body.contains("name=\"title\" value=\"Trip\""));
    }
}

/// An image is stored before the text that shows it. Saving the same post on
/// another page must not take it away, and nobody else sees it yet.
#[tokio::test]
async fn an_image_waits_for_its_text() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let page = format!("/t/{}", d.thread);
        let open = d.open(&page).await;
        d.press(&open, &format!("{page}/reply"), "send", "", "Look:")
            .await;
        let id: i64 = sqlx::query_scalar("SELECT id FROM posts WHERE author_id = ?")
            .bind(d.anna.id)
            .fetch_one(&d.h.app.db)
            .await
            .unwrap();
        let edit = format!("/p/{id}/edit");
        let (first, second) = (d.open(&edit).await, d.open(&edit).await);
        let fields = [
            ("page", field(&first, "page")),
            ("was", field(&first, "was")),
            ("body", "Look:"),
            ("action", "attach"),
        ];
        let r = send(&d.h, multipart(&edit, &d.c, &fields, Some(&jpeg(60, 40)))).await;
        let image = r.body;
        let path = image
            .strip_prefix("![](")
            .and_then(|s| s.strip_suffix(')'))
            .unwrap();
        d.press(&second, &edit, "save", "", "Look here:").await;
        let other = sign_in(&d.h, &d.admin).await;
        let status = async |c: &str| send(&d.h, get(path, Some(c))).await.status;
        assert_eq!(status(&d.c).await, StatusCode::OK);
        assert_eq!(status(&other).await, StatusCode::NOT_FOUND);

        // Anna chooses the version with the image.
        let text = format!("Look: {image}");
        let r = d.press(&first, &edit, "save", "", &text).await;
        assert_eq!(r.status, StatusCode::CONFLICT);
        let r = d.press(&r.body, &edit, "save", "", &text).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
        assert_eq!(status(&other).await, StatusCode::OK);
        // Taken out of the post, it goes at once.
        let open = d.open(&edit).await;
        d.press(&open, &edit, "save", "", "Look:").await;
        assert_eq!(status(&d.c).await, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn text_written_while_an_image_uploads_is_kept() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let (page, reply) = (format!("/t/{}", d.thread), format!("/t/{}/reply", d.thread));
        let open = d.open(&page).await;
        let fields = |action| {
            vec![
                ("page", field(&open, "page")),
                ("was", field(&open, "was")),
                ("body", "Look:"),
                ("action", action),
            ]
        };
        // The image is still being worked on while the next save arrives.
        let permit = d.h.app.image_permits.clone().acquire_owned().await.unwrap();
        let upload = send(
            &d.h,
            multipart(&reply, &d.c, &fields("upload"), Some(&jpeg(60, 40))),
        );
        let write = async {
            while d.draft().await != "Look:" {
                tokio::task::yield_now().await;
            }
            let r = d
                .press(&open, &reply, "autosave", "", "Look: the lake")
                .await;
            assert_eq!(r.status, StatusCode::NO_CONTENT);
            drop(permit);
        };
        let (r, ()) = tokio::join!(upload, write);
        assert!(r.location().contains("notice="), "{}", r.location());
        let draft = d.draft().await;
        assert!(
            draft.starts_with("Look: the lake\n\n![](/uploads/"),
            "{draft}"
        );

        // The script puts the image in the text itself; the server only
        // stores it, and makes the draft if there's none yet.
        let stored = d.draft().await;
        let r = send(
            &d.h,
            multipart(&reply, &d.c, &fields("attach"), Some(&jpeg(60, 40))),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.starts_with("![](/uploads/"), "{}", r.body);
        assert_eq!(d.draft().await, stored);
        let new = format!("/b/{}/new", d.slug);
        let attach = |image| {
            let fields = [("body", ""), ("title", ""), ("action", "attach")];
            multipart(&new, &d.c, &fields, Some(image))
        };
        let r = send(&d.h, attach(b"not an image")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        assert!(!r.body.contains('<') && !r.body.is_empty(), "{}", r.body);
        let count = || async { posts::my_queue(&d.h.app, &d.anna).await.unwrap().len() };
        assert_eq!(count().await, 1, "no stray draft");
        let r = send(&d.h, attach(&jpeg(60, 40))).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.headers["x-edit-url"].to_str().unwrap().ends_with("/edit"));
        assert_eq!(count().await, 2);
    }
}

#[tokio::test]
async fn an_image_does_not_make_an_older_page_the_newest() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let new = format!("/b/{}/new", d.slug);
        let open = d.open(&new).await;
        let r = d.press(&open, &new, "draft", "Trip", "Half").await;
        let edit = r.location().split('?').next().unwrap().to_string();
        let page = format!("/t/{}", d.thread);
        let reply = format!("{page}/reply");
        let first = d.open(&page).await;
        d.press(&first, &reply, "draft", "", "Half").await;
        for (page, path, title) in [(&edit, &edit, "Trip"), (&page, &reply, "")] {
            let (old, newer) = (d.open(page).await, d.open(page).await);
            d.press(&newer, path, "draft", title, "Half and the rest")
                .await;
            let fields = [
                ("page", field(&old, "page")),
                ("was", field(&old, "was")),
                ("title", title),
                ("body", "Half a"),
                ("action", "attach"),
            ];
            let image = multipart(path, &d.c, &fields, Some(&jpeg(60, 40)));
            let r = send(&d.h, image).await;
            assert_eq!(r.status, StatusCode::OK);
            // The page is not told the name of text it hasn't seen.
            assert_eq!(r.headers["x-was"], "");
            let r = d.press(&old, path, "autosave", title, "Half a").await;
            assert_eq!(r.status, StatusCode::CONFLICT);
            assert!(d.open(page).await.contains(">Half and the rest</textarea>"));
        }

        // An image can start a draft, but not in place of one that was sent
        // from another page.
        let (old, other) = (d.open(&page).await, d.open(&page).await);
        d.press(&other, &reply, "send", "", "Half and the rest")
            .await;
        let fields = [
            ("page", field(&old, "page")),
            ("was", field(&old, "was")),
            ("body", "Half a"),
            ("action", "attach"),
        ];
        let image = multipart(&reply, &d.c, &fields, Some(&jpeg(60, 40)));
        assert_eq!(send(&d.h, image).await.status, StatusCode::CONFLICT);
        assert_eq!(d.draft().await, "(none)");
    }
}

#[tokio::test]
async fn a_failed_image_takes_no_writing_with_it() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let page = format!("/t/{}", d.thread);
        let (reply, new) = (format!("{page}/reply"), format!("/b/{}/new", d.slug));
        let drafts = async || posts::my_queue(&d.h.app, &d.anna).await.unwrap().len();
        for (page, path, title) in [(&new, &new, "Trip"), (&page, &reply, "")] {
            for writes in [false, true] {
                let open = d.open(page).await;
                let before = drafts().await;
                // The image, which turns out to be broken, starts the draft
                // and is still being worked on while the text comes.
                let permit = d.h.app.image_permits.clone().acquire_owned().await.unwrap();
                let fields = [
                    ("page", field(&open, "page")),
                    ("was", field(&open, "was")),
                    ("title", ""),
                    ("body", ""),
                    ("action", "attach"),
                ];
                let broken = b"\xff\xd8\xff\xe0\x00\x10JFIF and nothing more";
                let image = send(&d.h, multipart(path, &d.c, &fields, Some(broken)));
                let write = async {
                    while drafts().await == before {
                        tokio::task::yield_now().await;
                    }
                    if writes {
                        let r = d.press(&open, path, "autosave", title, "Words").await;
                        assert_eq!(r.status, StatusCode::NO_CONTENT);
                    }
                    drop(permit);
                };
                let (r, ()) = tokio::join!(image, write);
                assert_eq!(r.status, StatusCode::BAD_REQUEST);
                let kept = usize::from(writes);
                assert_eq!(drafts().await, before + kept, "{path} {writes}");
            }
        }
        assert_eq!(d.draft().await, "Words");
    }
}

/// Closing a page sends its last save at once, also when another is on its
/// way. They may arrive in either order.
#[tokio::test]
async fn a_save_that_arrives_late_changes_nothing() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let page = format!("/t/{}", d.thread);
        let (reply, new) = (format!("{page}/reply"), format!("/b/{}/new", d.slug));
        let save = async |open: &str, path: &str, turn: &str, action: &str, text: &str| {
            let fields = [
                ("page", field(open, "page")),
                ("was", field(open, "was")),
                ("drawn", field(open, "drawn")),
                ("turn", turn),
                ("title", "Trip"),
                ("body", text),
                ("action", action),
            ];
            send(&d.h, multipart(path, &d.c, &fields, None)).await
        };
        let open = d.open(&page).await;
        save(&open, &reply, "x-10", "autosave", "All of it").await;
        let r = save(&open, &reply, "x-9", "autosave", "All").await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
        assert_eq!(d.draft().await, "All of it");
        // The page shown again from the browser's cache counts from one.
        save(&open, &reply, "y-1", "autosave", "All of it, again").await;
        assert_eq!(d.draft().await, "All of it, again");
        // Nor does a sent reply come back as a draft.
        save(&open, &reply, "y-3", "send", "All of it, again").await;
        save(&open, &reply, "y-2", "autosave", "All of it, ag").await;
        assert_eq!((d.sent().await, d.draft().await.as_str()), (1, "(none)"));

        // A new thread: the later save makes the draft, and the one before
        // it neither changes it nor makes another.
        let open = d.open(&new).await;
        let r = save(&open, &new, "x-2", "autosave", "Pack the tent").await;
        let edit = r.headers["x-edit-url"].to_str().unwrap().to_string();
        save(&open, &new, "x-1", "autosave", "Pack").await;
        assert_eq!(posts::my_queue(&d.h.app, &d.anna).await.unwrap().len(), 1);
        save(&open, &edit, "x-4", "autosave", "Pack the tent.").await;
        save(&open, &edit, "x-3", "autosave", "Pack the").await;
        let now = d.open(&edit).await;
        assert!(now.contains(">Pack the tent.</textarea>"));
    }
}

#[tokio::test]
async fn the_stand_in_title_is_never_published() {
    for layout in ["cards", "classic"] {
        let d = desk(layout).await;
        let new = format!("/b/{}/new", d.slug);
        let open = d.open(&new).await;
        let r = d.press(&open, &new, "draft", " ", "Text first").await;
        let edit = r.location().split('?').next().unwrap().to_string();
        let open = d.open(&edit).await;
        assert!(open.contains("name=\"title\" value=\"\""));
        assert!(open.contains("placeholder=\"Untitled draft\""));
        for title in [" ", "Untitled draft", "Nimetön luonnos"] {
            let r = d.press(&open, &edit, "send", title, "Text first").await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{title}");
            assert!(r.body.contains("needs a title") && r.body.contains("Text first"));
            let r = d.press(&open, &new, "send", title, "Text first").await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{title}");
        }
        assert_eq!(d.sent().await, 0);
        // It can still be saved, and sent with a title of its own.
        let r = d
            .press(&open, &edit, "draft", " ", "Text first, then")
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
        let r = d
            .press(&open, &edit, "send", "Trip", "Text first, then")
            .await;
        assert!(r.location().starts_with("/t/"), "{}", r.location());
        let list = send(&d.h, get("/boards", Some(&d.c))).await.body;
        assert!(list.contains("Trip") && !list.contains("Untitled"));
        assert!(d.admin.is_admin());
    }
}

/// Admin mode is lent. What decides who gets into the account is refused
/// there, or it would go on working after the link has ended.
#[tokio::test]
async fn admin_mode_cannot_change_who_gets_into_the_account() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let (admin, inka, c) = linked(&h).await;
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let bob = h.join(Some(&admin), "Bob", "member").await;
        let ca = sign_in(&h, &admin).await;
        start_admin_mode(&h, &admin, &c).await;
        h.mail.take();
        let link = format!("/admin/members/{}/alter-ego", bob.id);
        for (path, body) in [
            ("/profile/email", "email=inka.two%40example.org"),
            ("/profile/leave", "sure=on"),
            ("/invites", "admin=on"),
            (link.as_str(), ""),
            ("/passkeys/register/options", ""),
        ] {
            let r = send(&h, form(path, Some(&c), body)).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
            assert!(r.body.contains("in admin mode"), "{path}");
        }
        let register = Request::post("/passkeys/register")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .header(header::COOKIE, format!("slowpost_session={c}"))
            .body(Body::from(
                "{\"clientDataJson\":\"\",\"attestationObject\":\"\"}",
            ))
            .unwrap();
        assert_eq!(send(&h, register).await.status, StatusCode::FORBIDDEN);
        assert!(h.mail.take().is_empty());
        assert!(h.reload(&admin).await.is_active());
        let open = auth::open_invites(&h.app, &admin, h.now()).await.unwrap();
        assert!(open.is_empty());

        // The pages don't offer it, and an ordinary invite still works.
        let page = send(&h, get("/profile", Some(&c))).await.body;
        for gone in ["/profile/email", "/profile/leave", "data-passkey-register"] {
            assert!(!page.contains(gone), "{gone}");
        }
        let page = send(&h, get("/invites", Some(&c))).await.body;
        assert!(!page.contains("name=\"admin\""));
        let page = send(&h, get("/admin/members", Some(&c))).await.body;
        assert!(!page.contains(&format!("{link}?")) && page.contains("Bob"));
        let r = send(&h, form("/invites", Some(&c), "")).await;
        assert!(r.body.contains("Your new invite link"));

        // Signed in to the account itself, all of it is there. So it is for
        // Inka's own account once she leaves admin mode.
        let page = send(&h, get("/admin/members", Some(&ca))).await.body;
        assert!(page.contains(&format!("{link}?")));
        let r = send(&h, form("/invites", Some(&ca), "admin=on")).await;
        assert!(r.body.contains("Your new invite link"));
        send(&h, form("/admin-mode/end", Some(&c), "")).await;
        let page = send(&h, get("/profile", Some(&c))).await.body;
        assert!(page.contains("/profile/email") && page.contains("/profile/leave"));
        let r = send(
            &h,
            form("/profile/email", Some(&c), "email=i%40example.org"),
        )
        .await;
        assert!(r.location().contains("notice="), "{}", r.location());
        assert_eq!(h.mail.take()[0].to, inka.email);
    }
}

#[tokio::test]
async fn admin_mode_needs_a_live_link_and_ends_by_itself() {
    use slowpost::service::{alter_egos, members};
    let h = h().await;
    let (admin, inka, c) = linked(&h).await;
    let bob = h.join(Some(&admin), "Bob", "member").await;
    let cb = sign_in(&h, &bob).await;
    let who = async || {
        let s = auth::session(&h.app, &c, h.now()).await.unwrap();
        s.unwrap().id
    };

    // Not for others, and nobody but an admin can make or end a link.
    let r = start_admin_mode(&h, &admin, &cb).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(alter_egos::grant(&h.app, &bob, inka.id).await.is_err());
    let r = alter_egos::revoke(&h.app, &bob, inka.id, admin.id).await;
    assert!(r.is_err());
    let r = send(&h, get("/profile", Some(&cb))).await;
    assert!(!r.body.contains("Admin mode"));

    // Use keeps it alive; an hour without ends it, and Inka stays signed in.
    start_admin_mode(&h, &admin, &c).await;
    for _ in 0..3 {
        h.advance(chrono::Duration::minutes(50));
        assert_eq!(who().await, admin.id);
    }
    h.advance(chrono::Duration::minutes(61));
    assert_eq!(who().await, inka.id);

    // Ending the link counts at once.
    start_admin_mode(&h, &admin, &c).await;
    assert_eq!(who().await, admin.id);
    alter_egos::revoke(&h.app, &admin, inka.id, admin.id)
        .await
        .unwrap();
    assert_eq!(who().await, inka.id);
    let r = start_admin_mode(&h, &admin, &c).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // So does the account losing its role, and signing it out everywhere
    // signs out whoever acts as it.
    alter_egos::grant(&h.app, &admin, inka.id).await.unwrap();
    let other = h.join(None, "Other", "admin").await;
    start_admin_mode(&h, &admin, &c).await;
    members::set_role(&h.app, &other, admin.id, "member")
        .await
        .unwrap();
    assert_eq!(who().await, inka.id);
    members::set_role(&h.app, &other, admin.id, "admin")
        .await
        .unwrap();
    start_admin_mode(&h, &admin, &c).await;
    // Joining, signing in, and Inka acting as it.
    assert_eq!(
        auth::session_count(&h.app, &admin, h.now()).await.unwrap(),
        3
    );
    auth::logout_everywhere(&h.app, &admin).await.unwrap();
    assert_eq!(auth::session(&h.app, &c, h.now()).await.unwrap(), None);

    // Suspending the member ends the link for good.
    members::set_status(&h.app, &admin, inka.id, "suspended")
        .await
        .unwrap();
    members::set_status(&h.app, &admin, inka.id, "active")
        .await
        .unwrap();
    assert!(alter_egos::links(&h.app).await.unwrap().is_empty());
}

/// A browser left idle in admin mode sends nothing between the end and the new
/// start, so the end itself has to reach its session.
#[tokio::test]
async fn admin_mode_that_was_ended_never_comes_back_by_itself() {
    use slowpost::service::{alter_egos, members};
    let h = h().await;
    let (admin, inka, c) = linked(&h).await;
    let other = h.join(None, "Other", "admin").await;
    let who = async || {
        let s = auth::session(&h.app, &c, h.now()).await.unwrap();
        s.unwrap().id
    };

    // The link ends and is made again.
    start_admin_mode(&h, &admin, &c).await;
    alter_egos::revoke(&h.app, &other, inka.id, admin.id)
        .await
        .unwrap();
    alter_egos::grant(&h.app, &admin, inka.id).await.unwrap();
    assert_eq!(who().await, inka.id, "link made again");

    // The account loses its role and gets it back.
    start_admin_mode(&h, &admin, &c).await;
    assert_eq!(who().await, admin.id);
    for role in ["member", "admin"] {
        members::set_role(&h.app, &other, admin.id, role)
            .await
            .unwrap();
    }
    assert_eq!(who().await, inka.id, "role given back");

    // The account is suspended and let back in.
    start_admin_mode(&h, &admin, &c).await;
    assert_eq!(who().await, admin.id);
    for status in ["suspended", "active"] {
        members::set_status(&h.app, &other, admin.id, status)
            .await
            .unwrap();
    }
    assert_eq!(who().await, inka.id, "account active again");

    // Ending one member's link leaves the others' admin mode alone.
    let bob = h.join(None, "Bob", "member").await;
    let cb = sign_in(&h, &bob).await;
    alter_egos::grant(&h.app, &admin, bob.id).await.unwrap();
    start_admin_mode(&h, &admin, &cb).await;
    start_admin_mode(&h, &admin, &c).await;
    alter_egos::revoke(&h.app, &other, inka.id, admin.id)
        .await
        .unwrap();
    assert_eq!(who().await, inka.id);
    let s = auth::session(&h.app, &cb, h.now()).await.unwrap();
    assert_eq!(s.unwrap().id, admin.id);
}

/// The write that starts admin mode is also its only check of the right to it,
/// so these refusals hold however closely the right's end precedes the switch.
#[tokio::test]
async fn a_refused_switch_leaves_no_trace() {
    use slowpost::service::{alter_egos, members};
    let h = h().await;
    let (admin, inka, c) = linked(&h).await;
    let other = h.join(None, "Other", "admin").await;
    let refused = async |why: &str| {
        let r = start_admin_mode(&h, &admin, &c).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{why}");
        let acting: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sessions WHERE acting_as IS NOT NULL")
                .fetch_one(&h.app.db)
                .await
                .unwrap();
        let logged: i64 =
            sqlx::query_scalar("SELECT count(*) FROM mod_log WHERE action = 'ego_use'")
                .fetch_one(&h.app.db)
                .await
                .unwrap();
        assert_eq!((acting, logged), (0, 0), "{why}");
    };

    alter_egos::revoke(&h.app, &other, inka.id, admin.id)
        .await
        .unwrap();
    refused("link ended").await;
    alter_egos::grant(&h.app, &admin, inka.id).await.unwrap();
    let s = auth::session(&h.app, &c, h.now()).await.unwrap();
    assert_eq!(s.unwrap().id, inka.id);

    let set_role = async |role| members::set_role(&h.app, &other, admin.id, role).await;
    set_role("member").await.unwrap();
    refused("no longer an admin").await;
    // Nor can someone who has just lost the role link anyone to the account.
    let bob = h.join(None, "Bob", "member").await;
    let grants = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM mod_log WHERE action = 'ego_grant'")
            .fetch_one(&h.app.db)
            .await
            .unwrap()
    };
    let before = grants().await;
    assert!(alter_egos::grant(&h.app, &admin, bob.id).await.is_err());
    assert_eq!(alter_egos::links(&h.app).await.unwrap().len(), 1);
    assert_eq!(grants().await, before);
    set_role("admin").await.unwrap();
    // Linking twice is fine, and logged once.
    alter_egos::grant(&h.app, &admin, inka.id).await.unwrap();
    assert_eq!(grants().await, before);

    members::set_status(&h.app, &other, admin.id, "suspended")
        .await
        .unwrap();
    refused("account suspended").await;
    members::set_status(&h.app, &other, admin.id, "active")
        .await
        .unwrap();

    let r = send(&h, form("/admin-mode/9999", Some(&c), "")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = start_admin_mode(&h, &admin, &c).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn only_admins_and_the_member_can_see_a_link() {
    let h = h().await;
    let (admin, inka, c) = linked(&h).await;
    let bob = h.join(None, "Bob", "member").await;
    let cb = sign_in(&h, &bob).await;
    start_admin_mode(&h, &admin, &c).await;

    // The invite between the two would give it away, in either direction.
    let page = send(&h, get("/members", Some(&cb))).await.body;
    assert!(page.contains("Inka") && page.contains("Keeper"));
    assert!(!page.contains("invited by"), "{page}");
    slowpost::service::alter_egos::revoke(&h.app, &admin, inka.id, admin.id)
        .await
        .unwrap();
    let page = send(&h, get("/members", Some(&cb))).await.body;
    assert!(!page.contains("invited by"), "still secret once ended");
    slowpost::service::alter_egos::grant(&h.app, &admin, inka.id)
        .await
        .unwrap();

    // Admins see the link and every switch.
    let ca = sign_in(&h, &admin).await;
    let page = send(&h, get("/admin/members", Some(&ca))).await.body;
    assert!(page.contains("Can act as Keeper"));
    let page = send(&h, get("/admin/log", Some(&ca))).await.body;
    assert!(page.contains("Admin mode started by"));
}

/// Leaving the inviter out only between linked accounts would point at them.
#[tokio::test]
async fn the_members_page_singles_nobody_out() {
    for layout in ["cards", "classic"] {
        let h = h().await;
        let admin = h.admin().await;
        let inka = h.join(Some(&admin), "Inka", "member").await;
        let bob = h.join(Some(&admin), "Bob", "member").await;
        h.join(Some(&bob), "Carla", "member").await;
        everyone_uses(&h, layout).await;
        let c = sign_in(&h, &bob).await;
        let invited = async || {
            let page = send(&h, get("/members", Some(&c))).await.body;
            assert!(page.contains("Inka") && page.contains("Carla"), "{layout}");
            page.matches("invited by").count()
        };
        assert_eq!(invited().await, 3, "{layout}");
        slowpost::service::alter_egos::grant(&h.app, &admin, inka.id)
            .await
            .unwrap();
        assert_eq!(invited().await, 0, "{layout}");
    }
}

/// The author of a reported post hears of it at neither of their addresses,
/// and the form promises the same whoever the author is.
#[tokio::test]
async fn a_report_stays_from_the_authors_other_account() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let (admin, inka, _) = linked(&h).await;
        let other = h.join(Some(&admin), "Olli", "admin").await;
        let bob = h.join(Some(&admin), "Bob", "member").await;
        let carla = h.join(Some(&admin), "Carla", "member").await;
        everyone_uses(&h, layout).await;
        let board = h.board(&admin, "General").await;
        let c = sign_in(&h, &bob).await;
        let mut promises = Vec::new();
        for (author, mut told) in [(&inka, vec![&other]), (&carla, vec![&admin, &other])] {
            let (t, _) =
                posts::new_thread(&h.app, author, board.id, "Trip", "Hello", true, h.now())
                    .await
                    .unwrap();
            h.deliver().await;
            let post = posts::first_post_id(&h.app, t.id).await.unwrap().unwrap();
            let path = format!("/p/{post}/report");
            let page = send(&h, get(&path, Some(&c))).await.body;
            let promise = page.split("Only the admins see").nth(1).unwrap();
            promises.push(promise.split("</p>").next().unwrap().to_string());
            h.mail.take();
            let r = send(
                &h,
                form(&format!("{path}?as={}", bob.id), Some(&c), "reason=Hm"),
            )
            .await;
            assert_eq!(r.status, StatusCode::SEE_OTHER, "{layout}");
            let mut to: Vec<String> = h.mail.take().into_iter().map(|e| e.to).collect();
            to.sort();
            told.sort_by(|a, b| a.email.cmp(&b.email));
            let told: Vec<&str> = told.iter().map(|m| m.email.as_str()).collect();
            assert_eq!(to, told, "{layout}");
        }
        assert_eq!(promises[0], promises[1], "{layout}");
    }
}

async fn everyone_uses(h: &H, layout: &str) {
    sqlx::query("UPDATE members SET layout = ?")
        .bind(layout)
        .execute(&h.app.db)
        .await
        .unwrap();
}

/// A form given back after a switch stays its author's, with autosave off.
fn still_written_by(page: &str, author: i64) -> bool {
    page.contains(&format!("name=\"as\" value=\"{author}\"")) && !page.contains("data-autosave")
}

/// Going on with the form that came back must not hand the text to the other
/// account either, in whichever direction the switch went.
#[tokio::test]
async fn text_changes_hands_only_when_the_writer_chooses() {
    let h = h_instant().await;
    let (admin, inka, c) = linked(&h).await;
    let b = h.board(&admin, "General").await;
    let (th, _) = posts::new_thread(&h.app, &inka, b.id, "T", "First", true, h.now())
        .await
        .unwrap();
    let paths = [format!("/b/{}/new", b.slug), format!("/t/{}/reply", th.id)];
    let count = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM posts")
            .fetch_one(&h.app.db)
            .await
            .unwrap()
    };
    let post = async |path: &str, author: i64, action: &str| {
        let author = author.to_string();
        let fields = [
            ("as", author.as_str()),
            ("title", "Mine"),
            ("body", "Some words"),
            ("action", action),
        ];
        send(&h, multipart(path, &c, &fields, None)).await
    };

    // First Inka's tab in admin mode, then the admin's once it timed out.
    for to_admin in [true, false] {
        start_admin_mode(&h, &admin, &c).await;
        let (from, to) = if to_admin {
            (&inka, &admin)
        } else {
            h.advance(chrono::Duration::minutes(61));
            (&admin, &inka)
        };
        for path in &paths {
            let before = count().await;
            // Sent, then edited and sent again: refused every time.
            for action in ["send", "autosave", "draft", "send"] {
                let r = post(path, from.id, action).await;
                assert_eq!(r.status, StatusCode::BAD_REQUEST, "{path} {action}");
                assert!(still_written_by(&r.body, from.id), "{path} {action}");
                assert!(
                    r.body
                        .contains(&format!("Posting as {}", from.display_name))
                );
                assert!(r.body.contains(&format!("value=\"continue-{}\"", to.id)));
            }
            // A choice made for an account no longer in use counts for nothing.
            let r = post(path, from.id, &format!("continue-{}", from.id)).await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST);
            assert!(still_written_by(&r.body, from.id));
            // Choosing hands the form over and still saves nothing.
            let r = post(path, from.id, &format!("continue-{}", to.id)).await;
            assert_eq!(r.status, StatusCode::OK);
            assert!(r.body.contains(&format!("name=\"as\" value=\"{}\"", to.id)));
            assert!(r.body.contains("data-autosave") && r.body.contains("Some words"));
            assert_eq!(count().await, before, "{path}");
            // Now it may be saved, under the chosen name.
            let r = post(path, to.id, "autosave").await;
            assert_eq!(r.status, StatusCode::NO_CONTENT);
            let author: i64 =
                sqlx::query_scalar("SELECT author_id FROM posts ORDER BY id DESC LIMIT 1")
                    .fetch_one(&h.app.db)
                    .await
                    .unwrap();
            assert_eq!((count().await, author), (before + 1, to.id));
        }
    }

    // The name stands beside Send in admin mode, and only then.
    let page = send(&h, get(&paths[0], Some(&c))).await.body;
    assert!(!page.contains("Posting as"));
    start_admin_mode(&h, &admin, &c).await;
    let page = send(&h, get(&paths[0], Some(&c))).await.body;
    assert!(page.contains("Posting as Keeper"));
}

/// A tab opened as one account and sent as the other would show everyone
/// that they belong together.
#[tokio::test]
async fn a_tab_from_before_the_switch_saves_nothing_under_the_other_name() {
    let h = h_instant().await;
    let (admin, inka, c) = linked(&h).await;
    let b = h.board(&admin, "General").await;
    let new = format!("/b/{}/new", b.slug);
    let page = send(&h, get(&new, Some(&c))).await.body;
    assert!(page.contains(&format!("name=\"as\" value=\"{}\"", inka.id)));
    let page = send(&h, get("/profile", Some(&c))).await.body;
    assert!(page.contains(&format!("action=\"/profile?as={}\"", inka.id)));

    start_admin_mode(&h, &admin, &c).await;
    let as_inka = inka.id.to_string();
    for action in ["send", "draft", "autosave"] {
        let fields = [
            ("as", as_inka.as_str()),
            ("title", "Mine"),
            ("body", "As Inka"),
            ("action", action),
        ];
        let r = send(&h, multipart(&new, &c, &fields, None)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{action}");
        assert!(r.body.contains("As Inka"), "the text comes back");
        assert!(r.body.contains("now Keeper"));
        assert!(still_written_by(&r.body, inka.id), "{action}");
    }
    // A reply too, and a post the other account wrote.
    let (t, p) = posts::new_thread(&h.app, &inka, b.id, "T", "First", true, h.now())
        .await
        .unwrap();
    for path in [format!("/t/{}/reply", t.id), format!("/p/{}/edit", p.id)] {
        let fields = [
            ("as", as_inka.as_str()),
            ("body", "As Inka"),
            ("action", "send"),
        ];
        let r = send(&h, multipart(&path, &c, &fields, None)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{path}");
        assert!(r.body.contains("As Inka"));
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM posts")
        .fetch_one(&h.app.db)
        .await
        .unwrap();
    assert_eq!(n, 1);

    let profile = "display_name=Inka&bio=&digest=daily&language=&hold_minutes=0";
    let r = send(
        &h,
        form(&format!("/profile?as={}", inka.id), Some(&c), profile),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(h.reload(&admin).await.display_name, "Keeper");
}

#[tokio::test]
async fn admin_mode_has_a_theme_nobody_can_use_or_copy() {
    use slowpost::service::themes;
    let h = h().await;
    let (admin, inka, c) = linked(&h).await;
    let ca = sign_in(&h, &admin).await;
    themes::choose(&h.app, &admin, "forest").await.unwrap();

    start_admin_mode(&h, &admin, &c).await;
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let page = send(&h, get("/", Some(&c))).await.body;
        let href = theme_href(&page).unwrap();
        assert!(href.starts_with("/theme/admin-"), "{layout}: {href}");
        assert!(page.contains("admin-mode") && page.contains("admin-band"));
    }
    let href = themes::admin_mode_href();
    let css = send(&h, get(&href, Some(&c))).await;
    assert_eq!(css.status, StatusCode::OK);
    assert!(css.body.contains("--accent:#b3121d"));

    // The same account signed in directly keeps its own theme, and nobody
    // outside admin mode gets the stylesheet.
    let page = send(&h, get("/", Some(&ca))).await.body;
    assert!(theme_href(&page).unwrap().starts_with("/theme/forest-"));
    for cookie in [Some(ca.as_str()), None] {
        assert_eq!(
            send(&h, get(&href, cookie)).await.status,
            StatusCode::NOT_FOUND
        );
    }

    // It can't be chosen, made the default, copied or written again.
    assert!(themes::choose(&h.app, &inka, "admin").await.is_err());
    assert!(themes::set_forum_default(&h.app, "admin").await.is_err());
    let page = send(&h, get("/themes/new?from=admin", Some(&c))).await.body;
    assert!(!page.contains("#b3121d"));
    let copy = themes::ADMIN_MODE.replace("radius = 2", "radius = 9");
    let r = themes::create(&h.app, &inka, "Red", &copy, false, h.now()).await;
    assert!(r.is_err());
}

/// Opening a thread marks all of it read, so every list has to lead to the
/// reader's place. Each destination is checked on its own: comparing the two
/// layouts passes when both are wrong.
#[tokio::test]
async fn every_list_opens_a_thread_where_the_reader_left_off() {
    use slowpost::service::prefs;
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        sqlx::query("UPDATE members SET layout = ? WHERE id = ?")
            .bind(layout)
            .bind(anna.id)
            .execute(&h.app.db)
            .await
            .unwrap();
        let c = sign_in(&h, &anna).await;
        let board = h.board(&admin, "Travel").await;
        let (t, _) = posts::new_thread(&h.app, &admin, board.id, "Trip", "Long", true, h.now())
            .await
            .unwrap();
        posts::thread_page(&h.app, &anna, t.id).await.unwrap();
        let reply = async |who: &Member, text: &str| {
            posts::reply_now(&h.app, who, t.id, text, h.now())
                .await
                .unwrap()
                .0
        };
        // Her own reply is nothing new to her, nor is one deleted since.
        reply(&anna, "Mine").await;
        let gone = reply(&admin, "Oops").await;
        let first = reply(&admin, "Here").await;
        reply(&admin, "And here").await;
        posts::delete(&h.app, &admin, gone.id).await.unwrap();

        // Every link to the thread on a page, by its title.
        let links = async |path: &str| -> Vec<String> {
            let page = send(&h, get(path, Some(&c))).await.body;
            page.match_indices(">Trip</a>")
                .map(|(at, _)| {
                    let from = page[..at].rfind("href=\"").unwrap() + 6;
                    page[from..at].trim_end_matches('"').to_string()
                })
                .collect()
        };
        let v = posts::newest_seq(&h.app).await.unwrap();
        let (top, place) = (format!("/t/{}", t.id), format!("#p-{}", first.id));
        // Home: the unread list and the board index, both in the round.
        let home = format!("{top}?v={v}{place}");
        assert_eq!(links("/").await, [home.clone(), home], "{layout}");
        // Live navigation.
        let live = format!("{top}{place}");
        assert_eq!(
            links("/boards").await,
            std::slice::from_ref(&live),
            "{layout}"
        );
        assert_eq!(links("/b/travel").await, [live], "{layout}, board");
        let page = send(&h, get("/b/travel", Some(&c))).await.body;
        assert!(page.contains("2 new posts"), "{layout}");

        // Muted: nothing to go on from.
        prefs::set(&h.app, &anna, t.id, prefs::Mode::Muted)
            .await
            .unwrap();
        assert_eq!(
            links("/b/travel").await,
            std::slice::from_ref(&top),
            "{layout}, muted"
        );
        prefs::set(&h.app, &anna, t.id, prefs::Mode::Normal)
            .await
            .unwrap();
        // Read.
        posts::thread_page(&h.app, &anna, t.id).await.unwrap();
        assert_eq!(
            links("/boards").await,
            std::slice::from_ref(&top),
            "{layout}, read"
        );
        assert_eq!(links("/b/travel").await, [top], "{layout}, read");
        let page = send(&h, get("/b/travel", Some(&c))).await.body;
        assert!(!page.contains("new post"), "{layout}, read");
    }
}

#[tokio::test]
async fn quotes_come_in_the_forums_language_and_mark_nothing_read() {
    use slowpost::service::settings;
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let c = sign_in(&h, &anna).await;
    // The posts are in Finnish; Anna reads the interface in English.
    let mut s = settings::load(&h.app).await.unwrap();
    s.language = slowpost::i18n::Lang::Fi;
    settings::save(&h.app, &s).await.unwrap();
    let p = "display_name=Anna&bio=&digest=daily&language=en";
    send(&h, form("/profile", Some(&c), p)).await;
    let board = h.board(&admin, "General").await;
    let (t, first) = posts::new_thread(
        &h.app,
        &admin,
        board.id,
        "Sauna",
        "Lämmin\n\nja hiljainen",
        true,
        h.now(),
    )
    .await
    .unwrap();
    let path = format!("/p/{}/quote", first.id);
    let whole = "> **Admin** kirjoitti:\n>\n> Lämmin\n>\n> ja hiljainen\n\n";

    let r = send(&h, get(&path, Some(&c))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body, whole);
    assert_eq!(r.headers[header::CACHE_CONTROL], "no-store");
    let part = format!("text={}", enc("ja hiljainen"));
    let r = send(&h, form(&path, Some(&c), &part)).await;
    assert_eq!(r.body, "> **Admin** kirjoitti:\n>\n> ja hiljainen\n\n");
    assert_eq!(posts::unread(&h.app, &anna).await.unwrap().len(), 1);

    // Without the script, the link adds it to the draft, which stays as it was.
    let body = "Kesken  \n  vielä";
    posts::save_reply(&h.app, &anna, t.id, body, h.now())
        .await
        .unwrap();
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ? WHERE id = ?")
            .bind(layout)
            .bind(anna.id)
            .execute(&h.app.db)
            .await
            .unwrap();
        let link = format!("/t/{}?quote={}", t.id, first.id);
        let page = send(&h, get(&link, Some(&c))).await.body;
        let want = format!("{body}\n\n{whole}").replace('>', "&gt;");
        assert!(page.contains(&want), "{layout}: {page}");
        assert!(page.contains("<template id=\"quote-failed\">"), "{layout}");
    }

    // Only delivered posts, and only for members.
    let draft = posts::reply_draft(&h.app, &anna, t.id)
        .await
        .unwrap()
        .unwrap();
    for who in [&anna, &admin] {
        let c = sign_in(&h, who).await;
        let r = send(&h, get(&format!("/p/{}/quote", draft.id), Some(&c))).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    }
    let r = send(&h, get(&path, None)).await;
    assert_eq!(r.location(), "/login");
    posts::delete(&h.app, &admin, first.id).await.unwrap();
    let r = send(&h, get(&path, Some(&c))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

/// The way back is on the page itself in both layouts: readers who come by
/// email never saw the board, and the classic layout has no sidebar.
#[tokio::test]
async fn boards_and_threads_lead_back_from_top_and_bottom() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let c = sign_in(&h, &anna).await;
    let board = h.board(&admin, "Travel").await;
    let (t, _) = posts::new_thread(&h.app, &anna, board.id, "Trip", "When?", true, h.now())
        .await
        .unwrap();
    let thread = format!("/t/{}", t.id);
    let home = "<a href=\"/\">Home</a> › <a href=\"/boards\">Boards</a> › ";
    let to_board = format!("{home}<a href=\"/b/travel\">Travel</a> › ");
    let here = |name: &str| format!("<span aria-current=\"page\">{name}</span>");
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ? WHERE id = ?")
            .bind(layout)
            .bind(anna.id)
            .execute(&h.app.db)
            .await
            .unwrap();
        let page = async |path: &str| send(&h, get(path, Some(&c))).await.body;
        // One name for the front page.
        let front = page("/").await;
        assert!(front.contains("<title>Home · "), "{layout}");
        assert!(front.contains("class=\"on\">Home"), "{layout}");

        let on_board = page("/b/travel").await;
        let trail = format!("{home}{}", here("Travel"));
        assert_eq!(on_board.matches(&trail).count(), 2, "{layout}");

        let on_thread = page(&thread).await;
        let trail = format!("{to_board}{}", here("Trip"));
        let ends: Vec<_> = on_thread.match_indices(&trail).map(|(i, _)| i).collect();
        let box_at = on_thread.find("<section id=\"reply\">").unwrap();
        assert_eq!(ends.len(), 2, "{layout}");
        assert!(ends[0] < on_thread.find("<h1").unwrap(), "{layout}");
        assert!(ends[1] > box_at, "after the writing box: {layout}");
        assert!(on_thread.contains("<a href=\"#reply\">Write a reply</a>"));

        let writing = page("/b/travel/new").await;
        assert!(writing.contains(&format!("{to_board}{}", here("Start a thread"))));
        let post = posts::first_post_id(&h.app, t.id).await.unwrap().unwrap();
        let editing = page(&format!("/p/{post}/edit")).await;
        let trail = format!(
            "{to_board}<a href=\"{thread}\">Trip</a> › {}",
            here("Edit post")
        );
        assert!(editing.contains(&trail), "{layout}");
    }

    // Closed: no jump to a writing box that isn't there, but still a way back.
    let ca = sign_in(&h, &admin).await;
    let r = send(&h, form(&format!("{thread}/lock"), Some(&ca), "locked=1")).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let page = send(&h, get(&thread, Some(&c))).await.body;
    assert!(!page.contains("href=\"#reply\""));
    assert_eq!(page.matches(&to_board).count(), 2);
}

/// The two layouts are compared on how they show things, so they have to
/// show the same things.
#[tokio::test]
async fn both_layouts_tell_the_reader_the_same() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ben = h.join(Some(&admin), "Ben", "member").await;
    let c = sign_in(&h, &anna).await;
    let board = h.board(&admin, "Travel").await;
    let (t, _) = posts::new_thread(&h.app, &admin, board.id, "Trip", "When?", true, h.now())
        .await
        .unwrap();
    h.advance(chrono::Duration::days(1));
    h.deliver().await;
    posts::reply_now(&h.app, &ben, t.id, "In May", h.now())
        .await
        .unwrap();
    h.advance(chrono::Duration::days(1));
    h.deliver().await;
    let mut listed = String::new();
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ? WHERE id = ?")
            .bind(layout)
            .bind(anna.id)
            .execute(&h.app.db)
            .await
            .unwrap();
        let home = send(&h, get("/", Some(&c))).await.body;
        // Who started it, how much is new, and who wrote last.
        assert!(
            home.contains("New thread by Admin, 1 more post"),
            "{layout}"
        );
        assert!(home.contains("Ben"), "{layout}");
        assert!(home.contains("Mark listed threads as read"), "{layout}");
        let at = home.find("name=\"listed\" value=\"").unwrap() + 21;
        listed = home[at..].split('"').next().unwrap().to_string();
        let page = send(&h, get("/b/travel", Some(&c))).await.body;
        assert!(page.contains("2 new posts"), "{layout}");
        assert!(page.contains("Admin") && page.contains("Ben"), "{layout}");
    }

    // Caught up: the next delivery is named once, by the page itself.
    send(&h, form("/read-all", Some(&c), &format!("listed={listed}"))).await;
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ? WHERE id = ?")
            .bind(layout)
            .bind(anna.id)
            .execute(&h.app.db)
            .await
            .unwrap();
        let home = send(&h, get("/", Some(&c))).await.body;
        assert!(home.contains("all caught up"), "{layout}");
        assert_eq!(
            home.to_lowercase().matches("next delivery").count(),
            1,
            "{layout}"
        );
        assert_eq!(home.matches("Nothing waiting yet.").count(), 1, "{layout}");
        let boards = send(&h, get("/boards", Some(&c))).await.body;
        assert_eq!(
            boards.to_lowercase().matches("next delivery").count(),
            1,
            "{layout}"
        );
    }
}

/// Beside a post: its author's name, post count and signature, the same in
/// both layouts. The count gives away nothing that isn't public.
#[tokio::test]
async fn posts_show_the_authors_signature_and_post_count() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let ca = sign_in(&h, &admin).await;
    let c = sign_in(&h, &anna).await;
    let board = h.board(&admin, "General").await;
    let new = async |title: &str, send: bool| {
        posts::new_thread(&h.app, &admin, board.id, title, "Text", send, h.now())
            .await
            .unwrap()
    };
    let save = |signature: &str| {
        form(
            "/profile",
            Some(&ca),
            &format!("display_name=Admin&digest=daily&signature={signature}"),
        )
    };
    let (t, first) = new("Books", true).await;
    let path = format!("/t/{}", t.id);
    send(&h, save("Happy+reading%0D%0A%3CAdmin%3E")).await;
    let signature = "Happy reading\n&lt;Admin&gt;";
    let profile = send(&h, get("/profile", Some(&ca))).await.body;
    assert!(profile.contains(signature));

    // A waiting post counts for nothing yet, even to its author.
    let waiting = send(&h, get(&path, Some(&ca))).await.body;
    assert!(waiting.contains(">0 posts<") && waiting.contains(signature));

    posts::deliver_now(&h.app, &admin, first.id, h.now())
        .await
        .unwrap();
    let (_, other) = new("Music", true).await;
    posts::deliver_now(&h.app, &admin, other.id, h.now())
        .await
        .unwrap();
    new("A draft", false).await;
    posts::reply_now(&h.app, &admin, t.id, "Not yet", h.now())
        .await
        .unwrap();
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ? WHERE id = ?")
            .bind(layout)
            .bind(anna.id)
            .execute(&h.app.db)
            .await
            .unwrap();
        let quoting = format!("{path}?quote={}", first.id);
        let page = send(&h, get(&quoting, Some(&c))).await.body;
        assert!(page.contains(">2 posts<"), "{layout}");
        assert!(page.contains(&format!("href=\"/members#member-{}\"", admin.id)));
        // Once under the post, and not in the quote.
        assert_eq!(page.matches(signature).count(), 1, "{layout}");
    }
    let members = send(&h, get("/members", Some(&c))).await.body;
    assert!(members.contains(&format!("id=\"member-{}\"", admin.id)));

    // Too long: refused, and the old one stays.
    send(&h, save("1%0A2%0A3%0A4")).await;
    assert!(
        send(&h, get(&path, Some(&c)))
            .await
            .body
            .contains(signature)
    );

    // Cleared everywhere at once; a deleted post no longer counts.
    posts::delete(&h.app, &admin, other.id).await.unwrap();
    send(&h, save("")).await;
    let page = send(&h, get(&path, Some(&c))).await.body;
    assert!(page.contains(">1 post<"));
    assert!(!page.contains("class=\"signature\""));
}

#[tokio::test]
async fn leaving_and_erasing_clears_the_signature() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let c = sign_in(&h, &anna).await;
    let body = "display_name=Anna&digest=daily&signature=Best+wishes";
    send(&h, form("/profile", Some(&c), body)).await;
    assert_eq!(h.reload(&anna).await.signature, "Best wishes");
    slowpost::service::members::leave(&h.app, &h.reload(&anna).await, true)
        .await
        .unwrap();
    assert!(h.reload(&anna).await.signature.is_empty());
}

fn ses(path: &str, body: &str) -> Request<Body> {
    // As Amazon SNS sends it: no cookie, no origin, JSON called plain text.
    Request::post(path)
        .header(header::CONTENT_TYPE, "text/plain; charset=UTF-8")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn ses_message(message: &str) -> String {
    let text = message.replace('"', "\\\"");
    format!("{{\"Type\":\"Notification\",\"Message\":\"{text}\"}}")
}

fn bounced(email: &str) -> String {
    ses_message(&format!(
        "{{\"notificationType\":\"Bounce\",\"bounce\":{{\"bounceType\":\"Permanent\",\"bouncedRecipients\":[{{\"emailAddress\":\"{email}\",\"diagnosticCode\":\"smtp; 550 no such user\"}}]}}}}"
    ))
}

#[tokio::test]
async fn an_address_that_bounces_gets_only_the_mail_it_asks_for() {
    use slowpost::service::prefs::{self, Mode};
    use slowpost::service::{digest, undeliverable};
    let h = h_mail().await;
    let mut s = slowpost::service::settings::load(&h.app).await.unwrap();
    s.batched = false;
    slowpost::service::settings::save(&h.app, &s).await.unwrap();
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let (ca, c) = (sign_in(&h, &admin).await, sign_in(&h, &anna).await);
    let board = h.board(&admin, "General").await;
    let new = async |title: &str| {
        let t = posts::new_thread(&h.app, &admin, board.id, title, "Hi", true, h.now())
            .await
            .unwrap()
            .0;
        h.deliver().await;
        t
    };
    let t = new("One").await;
    prefs::set(&h.app, &anna, t.id, Mode::Followed)
        .await
        .unwrap();
    digest::send_followed(&h.app, h.now()).await.unwrap();
    auth::create_invite(&h.app, Some(&anna), "member", h.now())
        .await
        .unwrap();
    h.mail.take();
    let hook = format!("/hooks/ses/{}", common::BOUNCE_SECRET);
    // Upper case, as some mail servers give it back.
    let report = bounced("ANNA@example.org");

    // Only with the secret, and only what makes sense.
    let r = send(&h, ses("/hooks/ses/wrong", &report)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(
        send(&h, ses(&hook, "x")).await.status,
        StatusCode::BAD_REQUEST
    );
    let r = send(&h, ses(&hook, &bounced("stranger@example.org"))).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(undeliverable::all(&h.app).await.unwrap().is_empty());
    assert!(h.mail.take().is_empty());

    // Told once, however often it's reported.
    for _ in 0..2 {
        let r = send(&h, ses(&hook, &report)).await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
    }
    let told = h.mail.take();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].to, admin.email);
    assert!(told[0].text.contains("Anna") && told[0].text.contains("550 no such user"));

    // Nothing she didn't ask for; Pekka still gets his.
    posts::reply_now(&h.app, &admin, t.id, "More", h.now())
        .await
        .unwrap();
    h.deliver().await;
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 0);
    new("Two").await;
    assert_eq!(digest::send_all(&h.app, h.now()).await.unwrap(), 1);
    assert_eq!(h.mail.take()[0].to, pekka.email);
    h.advance(chrono::Duration::hours(24 * 6 + 1));
    assert_eq!(
        auth::remind_unused_invites(&h.app, h.now()).await.unwrap(),
        0
    );

    // Both layouts tell her, and the admin sees it in the list.
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let page = send(&h, get("/", Some(&c))).await.body;
        assert!(
            page.contains("Email to anna@example.org comes back"),
            "{layout}"
        );
        let page = send(&h, get("/admin/members", Some(&ca))).await.body;
        assert!(page.contains("550 no such user"), "{layout}");
        assert!(!page.contains("comes back, so"), "{layout}");
    }
    let r = send(&h, form("/profile/email/resume", Some(&c), "")).await;
    assert!(r.location().starts_with("/profile?notice="));
    assert!(
        !send(&h, get("/", Some(&c)))
            .await
            .body
            .contains("comes back")
    );
    assert_eq!(
        auth::remind_unused_invites(&h.app, h.now()).await.unwrap(),
        1
    );
    assert_eq!(digest::send_all(&h.app, h.now()).await.unwrap(), 1);

    // The admin can start them again too, but members can't.
    send(&h, ses(&hook, &report)).await;
    let path = format!("/admin/members/{}/mail", anna.id);
    let r = send(&h, form(&path, Some(&c), "")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(undeliverable::all(&h.app).await.unwrap().len(), 1);
    send(&h, form(&path, Some(&ca), "")).await;
    assert!(undeliverable::all(&h.app).await.unwrap().is_empty());

    // A sign-in link still goes out, and opening it proves the address works.
    send(&h, ses(&hook, &report)).await;
    h.advance(chrono::Duration::minutes(1));
    sign_in(&h, &anna).await;
    assert!(undeliverable::all(&h.app).await.unwrap().is_empty());

    // A complaint outweighs a bounce, and signing in doesn't undo it.
    send(&h, ses(&hook, &report)).await;
    let spam = ses_message(
        "{\"notificationType\":\"Complaint\",\"complaint\":{\"complainedRecipients\":[{\"emailAddress\":\"anna@example.org\"}]}}",
    );
    send(&h, ses(&hook, &spam)).await;
    h.advance(chrono::Duration::minutes(1));
    let c = sign_in(&h, &anna).await;
    assert!(
        send(&h, get("/", Some(&c)))
            .await
            .body
            .contains("marked as spam")
    );

    // A new address starts afresh, and leaves nothing behind.
    auth::request_email_change(&h.app, &anna, "anna@example.com", h.now())
        .await
        .unwrap();
    let mail = h.mail.take().pop().unwrap();
    let token = mail.text.split("/email/").nth(1).unwrap();
    let token = token.split_whitespace().next().unwrap();
    auth::confirm_email_change(&h.app, token, h.now())
        .await
        .unwrap();
    assert!(undeliverable::all(&h.app).await.unwrap().is_empty());
}

#[tokio::test]
async fn an_admin_confirms_the_bounce_reports() {
    let h = h_mail().await;
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    let hook = format!("/hooks/ses/{}", common::BOUNCE_SECRET);
    let ask =
        |url: &str| format!("{{\"Type\":\"SubscriptionConfirmation\",\"SubscribeURL\":\"{url}\"}}");
    let url = "https://sns.eu-north-1.amazonaws.com/?Action=ConfirmSubscription";
    let r = send(&h, ses(&hook, &ask("https://example.org/"))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    send(&h, ses(&hook, &ask(url))).await;
    let page = send(&h, get("/admin/members", Some(&c))).await.body;
    assert!(page.contains(&format!("href=\"{url}\"")), "{page}");
    // The first report shows that it worked.
    send(&h, ses(&hook, &ses_message("hello"))).await;
    let page = send(&h, get("/admin/members", Some(&c))).await.body;
    assert!(!page.contains("amazonaws"));

    // Without a secret in the config there is no such address.
    let h = common::h().await;
    let r = send(&h, ses("/hooks/ses/", "x")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&h, ses(&hook, "x")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

/// A spoiler shows on its page only when opened, and nowhere else at all.
#[tokio::test]
async fn spoilers_stay_hidden_everywhere_but_their_page() {
    use slowpost::service::digest;
    use slowpost::service::prefs::{self, Mode};
    let h = h_instant().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let pekka = h.join(Some(&admin), "Pekka", "member").await;
    let c = sign_in(&h, &anna).await;
    let board = h.board(&admin, "Books").await;
    let text = "Finished it.\n\n:::spoiler The ending\nThe butler did it[^h].\n:::\n\nYou?\n\n[^h]: With a candlestick.\n";
    let (t, _) = posts::new_thread(&h.app, &admin, board.id, "A mystery", "Go", true, h.now())
        .await
        .unwrap();
    h.deliver().await;
    prefs::set(&h.app, &pekka, t.id, Mode::Followed)
        .await
        .unwrap();
    digest::send_followed(&h.app, h.now()).await.unwrap();
    h.mail.take();
    let (p, _) = posts::reply_now(&h.app, &admin, t.id, text, h.now())
        .await
        .unwrap();
    h.deliver().await;
    let hidden = |what: &str, s: &str| {
        for secret in ["butler", "candlestick"] {
            assert!(!s.contains(secret), "{what}: {s}");
        }
    };

    // Emails say that there is one, and where.
    assert_eq!(digest::send_followed(&h.app, h.now()).await.unwrap(), 1);
    digest::send_all(&h.app, h.now()).await.unwrap();
    let mails = h.mail.take();
    assert!(mails.iter().any(|m| m.to == anna.email));
    for m in mails.iter().filter(|m| m.text.contains("You?")) {
        let html = m.html.as_deref().unwrap();
        let link = format!("http://forum.test/t/{}#p-{}", t.id, p.id);
        for part in [m.text.as_str(), html] {
            hidden("email", part);
            assert!(part.contains("Spoiler: The ending. "), "{part}");
            assert!(part.contains(&link), "{part}");
        }
    }

    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ? WHERE id = ?")
            .bind(layout)
            .bind(anna.id)
            .execute(&h.app.db)
            .await
            .unwrap();
        sqlx::query("DELETE FROM read_marks WHERE member_id = ?")
            .bind(anna.id)
            .execute(&h.app.db)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO read_marks (member_id, thread_id, last_read_seq) VALUES (?, ?, 1)",
        )
        .bind(anna.id)
        .bind(t.id)
        .execute(&h.app.db)
        .await
        .unwrap();
        for path in [
            "/".to_string(),
            "/boards".to_string(),
            format!("/b/{}", board.slug),
            "/search?q=butler".to_string(),
            format!("/search?q=&author={}", admin.id),
        ] {
            let page = send(&h, get(&path, Some(&c))).await.body;
            // The search box repeats the word that was typed.
            let page = page
                .replace("q=butler", "")
                .replace("\"butler\"", "")
                .replace("Search: butler", "");
            hidden(&format!("{layout} {path}"), &page);
            if path == "/" || path.starts_with("/search") {
                assert!(
                    page.contains("[Spoiler: The ending]"),
                    "{layout} {path}: {page}"
                );
            }
        }
        for path in [format!("/t/{}/print", t.id), format!("/t/{}", t.id)] {
            let page = send(&h, get(&path, Some(&c))).await.body;
            let from = page.find("<details class=\"spoiler\">").expect("a spoiler");
            let to = from + page[from..].find("</details>").unwrap();
            assert!(page[from..to].contains("The butler did it"), "{layout}");
            assert!(page[from..to].contains("candlestick"), "{layout}");
            hidden(&path, &page[..from]);
            hidden(&path, &page[to..]);
        }
    }

    // A quotation of it, or of a part, still hides it.
    let path = format!("/p/{}/quote", p.id);
    let whole = send(&h, get(&path, Some(&c))).await.body;
    let part = format!("text={}&spoiler={}", enc("butler"), enc("The ending"));
    let part = send(&h, form(&path, Some(&c), &part)).await.body;
    assert!(
        part.contains("> :::spoiler The ending\n> butler\n> :::"),
        "{part}"
    );
    for q in [whole, part] {
        let shown = send(&h, multipart("/preview", &c, &[("body", &q)], None))
            .await
            .body;
        let from = shown.find("<details").expect("a spoiler");
        hidden("quote", &shown[..from]);
        assert!(shown[from..].contains("butler"));
    }
}

/// The row of the health page named `name`, as text with its state's class.
fn health_row<'a>(page: &'a str, name: &str) -> &'a str {
    let from = page.find(&format!("<th scope=\"row\">{name}</th>"));
    let row = &page[from.unwrap_or_else(|| panic!("no {name}: {page}"))..];
    &row[..row.find("</tr>").unwrap()]
}

#[tokio::test]
async fn the_health_page_says_only_what_was_checked() {
    use slowpost::db::ts;
    use slowpost::service::Email;
    let h = h_mail().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let (ca, c) = (sign_in(&h, &admin).await, sign_in(&h, &anna).await);
    let r = send(&h, get("/admin/health", Some(&c))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let page = async || send(&h, get("/admin/health", Some(&ca))).await.body;
    let state = |p: &str, name: &str, class: &str| {
        let row = health_row(p, name);
        assert!(row.contains(&format!("class=\"state {class}\"")), "{row}");
    };

    // Just started: nothing has run, and nobody has looked at the backups.
    let p = page().await;
    state(&p, "Background work", "unknown");
    state(&p, "Outgoing email", "ok");
    state(&p, "Posts by email", "unknown");
    state(&p, "Database backup", "unknown");
    assert!(!p.contains("Everything looks fine"));

    // A round of work, and a report on the backups.
    slowpost::scheduler::tick(&h.app).await.unwrap();
    let report = |db: i64, files: i64| {
        let ago = |hours| ts(h.now() - chrono::Duration::hours(hours));
        let text = format!(
            "database={}\nfiles={}\nchecked={}\n",
            ago(db),
            ago(files),
            ago(0)
        );
        std::fs::write(&h.app.cfg.backup_status, text).unwrap();
    };
    report(1, 20);
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let p = page().await;
        for name in [
            "Background work",
            "Database backup",
            "Backup of images and settings",
        ] {
            state(&p, name, "ok");
        }
    }
    // One backup can be old while the other is fresh.
    report(4, 20);
    let p = page().await;
    state(&p, "Database backup", "bad");
    state(&p, "Backup of images and settings", "ok");
    assert!(p.contains("Something needs a look."));

    // A refused email shows, without the address, until one goes through.
    let mail = || Email {
        to: "anna@example.org".into(),
        ..Default::default()
    };
    h.advance(chrono::Duration::minutes(1));
    *h.mail.fail.lock().unwrap() = true;
    assert!(h.app.send_mail(mail()).await.is_err());
    let p = page().await;
    state(&p, "Outgoing email", "bad");
    assert!(health_row(&p, "Outgoing email").contains("mail relay unreachable"));
    *h.mail.fail.lock().unwrap() = false;
    h.advance(chrono::Duration::minutes(1));
    h.app.send_mail(mail()).await.unwrap();
    let p = page().await;
    state(&p, "Outgoing email", "ok");
    assert!(p.contains("Newest emails that failed"));

    // The background work stopping is noticed.
    h.advance(chrono::Duration::minutes(6));
    state(&page().await, "Background work", "bad");
}

/// Without it, a replica that stopped looks like a quiet forum.
#[tokio::test]
async fn an_hourly_mark_keeps_the_replica_moving_while_backups_are_watched() {
    use slowpost::service::settings::get_state;
    let h = h().await;
    let mark = async || {
        slowpost::scheduler::tick(&h.app).await.unwrap();
        get_state(&h.app, "backup_mark").await.unwrap()
    };
    assert_eq!(mark().await, None);
    std::fs::write(&h.app.cfg.backup_status, "").unwrap();
    let first = mark().await;
    assert!(first.is_some());
    h.advance(chrono::Duration::minutes(59));
    assert_eq!(mark().await, first);
    h.advance(chrono::Duration::minutes(1));
    assert_ne!(mark().await, first);
}

/// Emails that only go to the log are no proof that email works.
#[tokio::test]
async fn a_forum_without_mail_is_not_all_fine() {
    use slowpost::domain::health::State;
    use slowpost::service::{Email, health, settings};
    let h = h().await;
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    h.app.send_mail(Email::default()).await.unwrap();
    assert_eq!(
        settings::get_state(&h.app, "mail_ok_at").await.unwrap(),
        None
    );
    let r = health::report(&h.app, h.now()).await.unwrap();
    assert!(r.mail.is_none() && r.states().contains(&State::Check));
    for layout in ["cards", "classic"] {
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let p = send(&h, get("/admin/health", Some(&c))).await.body;
        assert!(p.contains("Something needs a look."), "{layout}");
        let row = health_row(&p, "Outgoing email");
        assert!(row.contains("class=\"state bad\""), "{layout}: {row}");
    }
}

/// A board's starting text fills the writing box of a new thread, in both
/// layouts, and the writer may send something else entirely.
#[tokio::test]
async fn a_board_can_offer_a_starting_text() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let books = h.board(&admin, "Books").await;
        let other = h.board(&admin, "Other").await;
        let ca = sign_in(&h, &admin).await;
        let path = format!("/admin/boards/{}", books.id);
        let r = send(
            &h,
            form(
                &path,
                Some(&ca),
                "name=Books&description=&template=Book%3A%0D%0AAuthor%3A%0D%0AThoughts%3A%0D%0A",
            ),
        )
        .await;
        assert!(
            r.location().starts_with("/admin/boards?notice="),
            "{layout}"
        );
        let p = send(&h, get("/admin/boards", Some(&ca))).await.body;
        assert!(
            p.contains(">Book:\nAuthor:\nThoughts:</textarea>"),
            "{layout}"
        );
        let too_long = "x".repeat(2001);
        let r = send(
            &h,
            form(&path, Some(&ca), &format!("name=Books&template={too_long}")),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{layout}");

        let c = sign_in(&h, &anna).await;
        let p = send(&h, get("/b/books/new", Some(&c))).await.body;
        assert!(
            p.contains("spellcheck=\"true\">Book:\nAuthor:\nThoughts:</textarea>"),
            "{layout}"
        );
        let p = send(&h, get(&format!("/b/{}/new", other.slug), Some(&c)))
            .await
            .body;
        assert!(p.contains("spellcheck=\"true\"></textarea>"), "{layout}");
        // Members can't set it.
        let r = send(&h, form(&path, Some(&c), "name=Books&template=Mine")).await;
        assert_ne!(r.status, StatusCode::OK);
        let b = slowpost::service::boards::get(&h.app, books.id)
            .await
            .unwrap();
        assert_eq!(b.template, "Book:\nAuthor:\nThoughts:");
    }
}

/// New members are pointed at the introductions board with an ordinary
/// link, in the confirmation email and on the page they land on. Nothing is
/// posted or announced for them.
#[tokio::test]
async fn new_members_are_invited_to_introduce_themselves() {
    use slowpost::service::{boards, settings};
    for layout in ["cards", "classic"] {
        let h = h().await;
        let admin = h.admin().await;
        let hello = h.board(&admin, "Introductions").await;
        let join = |name: &'static str| {
            let h = &h;
            let admin = &admin;
            async move {
                let (_, raw) = auth::create_invite(&h.app, Some(admin), "member", h.now())
                    .await
                    .unwrap();
                let email = format!("{}@example.org", name.to_lowercase());
                auth::start_join(&h.app, &raw, &email, name, h.now())
                    .await
                    .unwrap();
                let text = h.mail.take().pop().unwrap().text;
                let token = text
                    .lines()
                    .find(|l| l.contains("/login/"))
                    .unwrap()
                    .trim()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_string();
                let r = send(h, form(&format!("/login/{token}"), None, "")).await;
                assert_eq!(r.location(), "/profile?welcome=1");
                let cookie = r
                    .headers
                    .get_all(header::SET_COOKIE)
                    .iter()
                    .find_map(|v| {
                        v.to_str()
                            .ok()?
                            .strip_prefix("slowpost_session=")
                            .map(|s| s.split(';').next().unwrap().to_string())
                    })
                    .unwrap();
                sqlx::query("UPDATE members SET layout = ? WHERE display_name = ?")
                    .bind(layout)
                    .bind(name)
                    .execute(&h.app.db)
                    .await
                    .unwrap();
                (text, cookie)
            }
        };

        // No board chosen: a plain welcome, and no link anywhere.
        let (text, c) = join("Anna").await;
        assert!(!text.contains("say hello"), "{text}");
        let p = send(&h, get("/profile?welcome=1", Some(&c))).await.body;
        assert!(p.contains("Welcome!"), "{layout}");
        assert!(!p.contains("Write an introduction"), "{layout}");

        let mut s = settings::load(&h.app).await.unwrap();
        s.intro_board = Some(hello.id);
        settings::save(&h.app, &s).await.unwrap();
        let (text, c) = join("Pekka").await;
        assert!(
            text.contains(
                "say hello to the others in Introductions:\nhttp://forum.test/b/introductions/new"
            ),
            "{text}"
        );
        let p = send(&h, get("/profile?welcome=1", Some(&c))).await.body;
        assert!(
            p.contains("say hello to the others in Introductions."),
            "{layout}"
        );
        assert!(p.contains("href=\"/b/introductions/new\""), "{layout}");
        // Only the page after joining says it.
        let p = send(&h, get("/profile", Some(&c))).await.body;
        assert!(!p.contains("Welcome!"), "{layout}");
        // The admin chooses the board in the settings.
        let ca = sign_in(&h, &admin).await;
        let p = send(&h, get("/admin/settings", Some(&ca))).await.body;
        assert!(
            p.contains(&format!(
                "<option value=\"{}\" selected>Introductions</option>",
                hello.id
            )),
            "{layout}"
        );

        // A deleted board is forgotten, not linked, even when a new board
        // gets its id.
        boards::delete(&h.app, &admin, hello.id).await.unwrap();
        let next = h.board(&admin, "Recipes").await;
        assert_eq!(next.id, hello.id, "SQLite reuses the id");
        assert_eq!(settings::load(&h.app).await.unwrap().intro_board, None);
        let (text, c) = join("Inka").await;
        assert!(!text.contains("say hello"), "{text}");
        let p = send(&h, get("/profile?welcome=1", Some(&c))).await.body;
        assert!(p.contains("Welcome!") && !p.contains("Write an introduction"));
    }
}

/// Every post but your own has a quiet "Report" link, in both layouts; the
/// report keeps what was typed when it's refused, and admins deal with it
/// on their own page.
#[tokio::test]
async fn reporting_a_post_through_the_pages() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let board = h.board(&admin, "General").await;
        let (t, _) = posts::new_thread(&h.app, &admin, board.id, "Trip", "Hello", true, h.now())
            .await
            .unwrap();
        let theirs = posts::first_post_id(&h.app, t.id).await.unwrap().unwrap();
        let d = posts::save_reply(&h.app, &anna, t.id, "Mine", h.now())
            .await
            .unwrap();
        posts::send(&h.app, &anna, d.id, h.now()).await.unwrap();
        h.deliver().await;
        let c = sign_in(&h, &anna).await;
        let page = send(&h, get(&format!("/t/{}", t.id), Some(&c))).await.body;
        assert!(
            page.contains(&format!("href=\"/p/{theirs}/report\"")),
            "{layout}"
        );
        assert!(
            !page.contains(&format!("href=\"/p/{}/report\"", d.id)),
            "{layout}"
        );
        assert_eq!(
            send(&h, get(&format!("/p/{}/report", d.id), Some(&c)))
                .await
                .status,
            StatusCode::NOT_FOUND
        );

        let path = format!("/p/{theirs}/report");
        let p = send(&h, get(&path, Some(&c))).await.body;
        assert!(
            p.contains("Admin is an admin, so they can see it too"),
            "{layout}"
        );
        // The form is drawn for Anna: sent from another account, it's refused.
        assert!(
            p.contains(&format!("action=\"/p/{theirs}/report?as={}\"", anna.id)),
            "{layout}"
        );
        let r = send(
            &h,
            form(&format!("{path}?as={}", admin.id), Some(&c), "reason=Hm"),
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{layout}");
        // A reading round's cutoff goes along and comes back.
        let seq = posts::newest_seq(&h.app).await.unwrap();
        let page = send(&h, get(&format!("/t/{}?v={seq}", t.id), Some(&c)))
            .await
            .body;
        assert!(
            page.contains(&format!("href=\"/p/{theirs}/report?v={seq}\"")),
            "{layout}"
        );
        let p = send(&h, get(&format!("{path}?v={seq}"), Some(&c)))
            .await
            .body;
        assert!(
            p.contains(&format!(
                "action=\"/p/{theirs}/report?v={seq}&amp;as={}\"",
                anna.id
            )),
            "{layout}"
        );
        assert!(
            p.contains(&format!("href=\"/t/{}?v={seq}#p-{theirs}\"", t.id)),
            "{layout}"
        );
        let r = send(&h, form(&path, Some(&c), "reason=")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{layout}");
        let long = "x".repeat(501);
        let r = send(&h, form(&path, Some(&c), &format!("reason={long}"))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{layout}");
        assert!(r.body.contains(&long), "the form keeps what was typed");
        h.mail.take();
        let r = send(
            &h,
            form(&format!("{path}?v={seq}"), Some(&c), "reason=Not+nice"),
        )
        .await;
        assert_eq!(
            r.location(),
            format!(
                "/t/{}?v={seq}&notice=Thank+you.+The+admins+have+been+told.#p-{theirs}",
                t.id
            ),
            "{layout}"
        );
        // The only admin wrote the post, so nobody is emailed; the page said so.
        assert_eq!(h.mail.take().len(), 0);

        // Members can't see the list; admins can, and clear it.
        assert_eq!(
            send(&h, get("/admin/reports", Some(&c))).await.status,
            StatusCode::FORBIDDEN
        );
        let ca = sign_in(&h, &admin).await;
        let p = send(&h, get("/admin/reports", Some(&ca))).await.body;
        assert!(
            p.contains("Not nice") && p.contains("About a post by Admin in “Trip”."),
            "{layout}"
        );
        let id: i64 = sqlx::query_scalar("SELECT id FROM reports")
            .fetch_one(&h.app.db)
            .await
            .unwrap();
        let done = format!("/admin/reports/{id}/done");
        assert_eq!(
            send(&h, form(&done, Some(&c), "")).await.status,
            StatusCode::FORBIDDEN
        );
        let r = send(&h, form(&done, Some(&ca), "")).await;
        assert!(r.location().starts_with("/admin/reports?notice="));
        let p = send(&h, get("/admin/reports", Some(&ca))).await.body;
        assert!(p.contains("No open reports."), "{layout}");
    }
}

/// "Send later" works without JavaScript in both layouts: for a reply, a new
/// thread and a draft; a bad time keeps what was written.
#[tokio::test]
async fn sending_a_post_for_later_through_the_pages() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let board = h.board(&admin, "Books").await;
        let (t, _) = posts::new_thread(&h.app, &admin, board.id, "Club", "Hello", true, h.now())
            .await
            .unwrap();
        let c = sign_in(&h, &anna).await;
        let page = send(&h, get(&format!("/t/{}", t.id), Some(&c))).await.body;
        assert!(page.contains("name=\"send_at\""), "{layout}");
        assert!(page.contains("Send later"), "{layout}");

        // A reply for Friday morning (it's Saturday noon).
        let r = send(
            &h,
            multipart(
                &format!("/t/{}/reply", t.id),
                &c,
                &[
                    ("as", &anna.id.to_string()),
                    ("body", "Chapter 3"),
                    ("send_at", "2026-12-25T09:00"),
                    ("action", "send"),
                ],
                None,
            ),
        )
        .await;
        assert!(
            r.location().contains("notice=Sent."),
            "{layout}: {}",
            r.location()
        );
        let p: (String, Option<String>) =
            sqlx::query_as("SELECT status, not_before FROM posts WHERE author_id = ?")
                .bind(anna.id)
                .fetch_one(&h.app.db)
                .await
                .unwrap();
        assert_eq!(p.0, "waiting");
        assert_eq!(
            p.1.map(|t| slowpost::db::parse_ts(&t)),
            Some(common::hel(2026, 12, 25, 9, 0))
        );
        let page = send(&h, get(&format!("/t/{}", t.id), Some(&c))).await.body;
        assert!(
            page.contains("delivered at 09:00 on Fri 25 Dec"),
            "{layout}"
        );
        let mine = send(&h, get("/mine", Some(&c))).await.body;
        assert!(mine.contains("09:00 on Fri 25 Dec"), "{layout}");

        // A time that has passed is refused, and the text and time stay.
        let r = send(
            &h,
            multipart(
                &format!("/b/{}/new", board.slug),
                &c,
                &[
                    ("as", &anna.id.to_string()),
                    ("title", "Next book"),
                    ("body", "Ideas?"),
                    ("send_at", "2026-12-18T09:00"),
                    ("action", "send"),
                ],
                None,
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{layout}");
        assert!(r.body.contains("Choose a time in the future"), "{layout}");
        assert!(r.body.contains("value=\"2026-12-18T09:00\""), "{layout}");
        assert!(r.body.contains("Ideas?"), "{layout}");
        let threads: i64 = sqlx::query_scalar("SELECT count(*) FROM threads")
            .fetch_one(&h.app.db)
            .await
            .unwrap();
        assert_eq!(threads, 1, "nothing was left behind");
        let r = send(
            &h,
            multipart(
                &format!("/b/{}/new", board.slug),
                &c,
                &[
                    ("as", &anna.id.to_string()),
                    ("title", "Next book"),
                    ("body", "Ideas?"),
                    ("send_at", "2026-12-21T09:00"),
                    ("action", "send"),
                ],
                None,
            ),
        )
        .await;
        assert!(r.location().contains("notice=Sent."), "{layout}");
        let admin_c = sign_in(&h, &admin).await;
        let board_page = send(&h, get(&format!("/b/{}", board.slug), Some(&admin_c)))
            .await
            .body;
        assert!(
            !board_page.contains("Next book"),
            "{layout}: not before Monday"
        );
        h.set(common::hel(2026, 12, 21, 9, 0));
        h.deliver().await;
        let board_page = send(&h, get(&format!("/b/{}", board.slug), Some(&admin_c)))
            .await
            .body;
        assert!(board_page.contains("Next book"), "{layout}");
    }
}

/// The "send later" time stays with a draft through saving and adding an
/// image, so pressing Send afterwards still waits for it.
#[tokio::test]
async fn a_draft_keeps_its_send_later_time() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let board = h.board(&admin, "Books").await;
        let (t, _) = posts::new_thread(&h.app, &admin, board.id, "Club", "Hello", true, h.now())
            .await
            .unwrap();
        let c = sign_in(&h, &admin).await;
        let me = admin.id.to_string();
        let reply = format!("/t/{}/reply", t.id);
        let fields = |action: &'static str, at: &'static str| {
            vec![
                ("as", me.clone()),
                ("body", "Chapter 3".to_string()),
                ("send_at", at.to_string()),
                ("action", action.to_string()),
            ]
        };
        let req = |fs: Vec<(&str, String)>| {
            let fs: Vec<(&str, &str)> = fs.iter().map(|(k, v)| (*k, v.as_str())).collect();
            multipart(&reply, &c, &fs, None)
        };
        // Saved as a draft: the thread's writing box shows the time again.
        send(&h, req(fields("draft", "2026-12-25T09:00"))).await;
        let page = send(&h, get(&format!("/t/{}", t.id), Some(&c))).await.body;
        assert!(page.contains("<details class=\"later\" open>"), "{layout}");
        assert!(page.contains("value=\"2026-12-25T09:00\""), "{layout}");
        // An upload (here without a file) keeps it too.
        send(&h, req(fields("upload", "2026-12-26T10:00"))).await;
        let page = send(&h, get(&format!("/t/{}", t.id), Some(&c))).await.body;
        assert!(page.contains("value=\"2026-12-26T10:00\""), "{layout}");
        // Sent with the field as the page shows it: it waits.
        let r = send(&h, req(fields("send", "2026-12-26T10:00"))).await;
        assert!(r.location().contains("notice=Sent."), "{layout}");
        let id: i64 = sqlx::query_scalar("SELECT id FROM posts WHERE status = 'waiting'")
            .fetch_one(&h.app.db)
            .await
            .unwrap();
        assert_eq!(
            posts::get_post(&h.app, id).await.unwrap().not_before(),
            Some(common::hel(2026, 12, 26, 10, 0))
        );

        // A new thread's draft opens again with its time; emptying the field
        // and saving forgets it.
        let new = format!("/b/{}/new", board.slug);
        let r = send(
            &h,
            multipart(
                &new,
                &c,
                &[
                    ("as", &me),
                    ("title", "Next"),
                    ("body", "Ideas?"),
                    ("send_at", "2027-01-04T08:00"),
                    ("action", "draft"),
                ],
                None,
            ),
        )
        .await;
        let edit = r.location().split('?').next().unwrap().to_string();
        let page = send(&h, get(&edit, Some(&c))).await.body;
        assert!(page.contains("value=\"2027-01-04T08:00\""), "{layout}");
        send(
            &h,
            multipart(
                &edit,
                &c,
                &[
                    ("as", &me),
                    ("title", "Next"),
                    ("body", "Ideas?"),
                    ("send_at", ""),
                    ("action", "draft"),
                ],
                None,
            ),
        )
        .await;
        let page = send(&h, get(&edit, Some(&c))).await.body;
        assert!(page.contains("<details class=\"later\">"), "{layout}");
    }
}

/// A refused Send (here the daily cap) leaves the draft with its time, so
/// trying again later still schedules it.
#[tokio::test]
async fn a_refused_send_keeps_the_send_later_time() {
    use slowpost::service::settings;
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        sqlx::query("UPDATE members SET layout = ?")
            .bind(layout)
            .execute(&h.app.db)
            .await
            .unwrap();
        let mut s = settings::load(&h.app).await.unwrap();
        s.posts_per_thread_per_day = 1;
        settings::save(&h.app, &s).await.unwrap();
        let board = h.board(&admin, "Books").await;
        let (t, _) = posts::new_thread(&h.app, &admin, board.id, "Club", "Hello", true, h.now())
            .await
            .unwrap();
        // That day is taken.
        let d = posts::save_reply(&h.app, &admin, t.id, "Chapter 2", h.now())
            .await
            .unwrap();
        let morning = hel(2026, 12, 25, 8, 0);
        posts::send_at(&h.app, &admin, d.id, Some(morning), h.now())
            .await
            .unwrap();
        let c = sign_in(&h, &admin).await;
        let me = admin.id.to_string();
        let r = send(
            &h,
            multipart(
                &format!("/t/{}/reply", t.id),
                &c,
                &[
                    ("as", &me),
                    ("body", "Chapter 3"),
                    ("send_at", "2026-12-25T09:00"),
                    ("action", "send"),
                ],
                None,
            ),
        )
        .await;
        assert!(
            r.location().contains("error="),
            "{layout}: {}",
            r.location()
        );
        let page = send(&h, get(&format!("/t/{}", t.id), Some(&c))).await.body;
        assert!(page.contains("value=\"2026-12-25T09:00\""), "{layout}");
        assert!(page.contains("Chapter 3"), "{layout}");
    }
}

/// Opening a thread marks all of it read. So whatever a member does in one,
/// it opens again at the first post that came in the meantime.
#[tokio::test]
async fn a_thread_opens_at_what_came_while_you_wrote() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        everyone_uses(&h, layout).await;
        let board = h.board(&admin, "General").await;
        let (th, _) = posts::new_thread(&h.app, &admin, board.id, "Trip", "Where?", true, h.now())
            .await
            .unwrap();
        let answer = async |who: &Member, send| {
            let p = posts::save_reply(&h.app, who, th.id, "Meanwhile", h.now())
                .await
                .unwrap();
            if send {
                posts::send(&h.app, who, p.id, h.now()).await.unwrap();
            }
            p.id
        };
        let c = sign_in(&h, &anna).await;
        let t = th.id;
        // Where the browser ends up. The thread is read once it's there.
        let place = async |req| {
            let r = send(&h, req).await;
            assert_eq!(r.status, StatusCode::SEE_OTHER, "{layout}: {}", r.body);
            let to = r.location().to_string();
            assert!(to.starts_with(&format!("/t/{t}?")), "{layout}: {to}");
            let (path, frag) = to.split_once('#').unwrap_or((&to, ""));
            let page = send(&h, get(path, Some(&c))).await;
            assert_eq!(page.status, StatusCode::OK);
            frag.to_string()
        };
        let reply = |action| {
            multipart(
                &format!("/t/{t}/reply"),
                &c,
                &[("body", "Mine"), ("action", action)],
                None,
            )
        };
        send(&h, get(&format!("/t/{t}"), Some(&c))).await;

        // Two came: it opens at the first, above Anna's own.
        let first = answer(&admin, true).await;
        answer(&admin, true).await;
        assert_eq!(place(reply("send")).await, format!("p-{first}"), "{layout}");
        // Nothing came: it opens at Anna's own, as always.
        let own = place(reply("send")).await;
        assert!(own.starts_with("p-") && own != format!("p-{first}"));

        // The same goes for a draft finished on its own page, ...
        let d = answer(&anna, false).await;
        let new = answer(&admin, true).await;
        let edit = |action| {
            multipart(
                &format!("/p/{d}/edit"),
                &c,
                &[("body", "Finished"), ("action", action)],
                None,
            )
        };
        assert_eq!(place(edit("send")).await, format!("p-{new}"), "{layout}");
        assert_eq!(place(edit("save")).await, format!("p-{d}"), "{layout}");
        let new = answer(&admin, true).await;
        assert_eq!(place(edit("save")).await, format!("p-{new}"), "{layout}");
        // ... a saved draft, ...
        assert_eq!(place(reply("draft")).await, "reply", "{layout}");
        let new = answer(&admin, true).await;
        assert_eq!(place(reply("draft")).await, format!("p-{new}"), "{layout}");
        // ... and the other forms on the page.
        let follow = || form(&format!("/t/{t}/pref"), Some(&c), "mode=followed");
        assert_eq!(place(follow()).await, "", "{layout}");
        let new = answer(&admin, true).await;
        assert_eq!(place(follow()).await, format!("p-{new}"), "{layout}");
        let new = answer(&admin, true).await;
        let delete = form(&format!("/p/{d}/delete"), Some(&c), "");
        assert_eq!(place(delete).await, format!("p-{new}"), "{layout}");

        // A muted thread is one whose new posts Anna doesn't follow.
        answer(&admin, true).await;
        let mute = form(&format!("/t/{t}/pref"), Some(&c), "mode=muted");
        assert_eq!(place(mute).await, "", "{layout}");
    }
}

/// Home and the boards leave deleted posts out of what is new, and so does
/// the thread's own page.
#[tokio::test]
async fn a_deleted_post_is_not_new_anywhere() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let kalle = h.join(Some(&admin), "Kalle", "member").await;
        everyone_uses(&h, layout).await;
        let b = h.board(&admin, "Trips").await;
        let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Camping", "Post 0", true, h.now())
            .await
            .unwrap();
        for i in 1..21 {
            posts::reply_now(&h.app, &admin, t.id, &format!("Post {i}"), h.now())
                .await
                .unwrap();
        }
        let a = sign_in(&h, &anna).await;
        let path = format!("/t/{}", t.id);
        send(&h, get(&path, Some(&a))).await;
        h.advance(chrono::Duration::hours(5));
        let (oops, _) = posts::reply_now(&h.app, &kalle, t.id, "Oops", h.now())
            .await
            .unwrap();
        posts::delete(&h.app, &kalle, oops.id).await.unwrap();
        let board = send(&h, get("/b/trips", Some(&a))).await.body;
        let row = &board[board.find("Camping").unwrap()..];
        let row = &row[..row.find("</main>").unwrap_or(row.len())];
        assert!(
            !row.contains("Kalle") && row.contains("Admin"),
            "{layout}: the last post is the admin's"
        );
        let page = send(&h, get(&path, Some(&a))).await.body;
        assert!(page.contains("was deleted"), "{layout}");
        assert!(!page.contains("New since your last visit"), "{layout}");
        assert!(!page.contains("<details class=\"fold\">"), "{layout}");

        // The line stands at the post that Home links to.
        let (gone, _) = posts::reply_now(&h.app, &kalle, t.id, "Oops again", h.now())
            .await
            .unwrap();
        let (kept, _) = posts::reply_now(&h.app, &kalle, t.id, "Kept", h.now())
            .await
            .unwrap();
        posts::delete(&h.app, &kalle, gone.id).await.unwrap();
        let home = send(&h, get("/", Some(&a))).await.body;
        assert!(home.contains(&format!("#p-{}", kept.id)), "{layout}");
        let page = send(&h, get(&path, Some(&a))).await.body;
        let at = |s: &str| page.find(s).unwrap_or_else(|| panic!("{layout}: {s}"));
        let line = at("id=\"new\"");
        assert!(at(&format!("id=\"p-{}\"", gone.id)) < line, "{layout}");
        assert!(line < at(&format!("id=\"p-{}\"", kept.id)), "{layout}");
    }
}

#[tokio::test]
async fn the_page_that_reads_a_thread_doesnt_count_it_as_unread() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        everyone_uses(&h, layout).await;
        let b = h.board(&admin, "Trips").await;
        let mut last = 0;
        for title in ["Camping", "Sauna"] {
            let (t, _) = posts::new_thread(&h.app, &admin, b.id, title, "Hi", true, h.now())
                .await
                .unwrap();
            last = t.id;
        }
        let a = sign_in(&h, &anna).await;
        let home = send(&h, get("/", Some(&a))).await.body;
        assert!(home.contains("2 unread threads"), "{layout}");
        let page = send(&h, get(&format!("/t/{last}"), Some(&a))).await.body;
        assert!(page.contains("1 unread thread\""), "{layout}");
        assert!(!page.contains("2 unread threads"), "{layout}");
    }
}

/// The values a form shows: what a browser would send if it was sent as is.
fn shown_in(page: &str, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tag in page
        .split('<')
        .filter(|t| t.contains(&format!("name=\"{name}\"")))
    {
        if tag.starts_with("textarea") {
            out.push(tag.split_once('>').unwrap().1.to_string());
        } else if tag.starts_with("input") && (!tag.contains("radio") || tag.contains(" checked")) {
            let v = tag.split_once("value=\"").map_or("", |v| v.1);
            out.push(v.split('"').next().unwrap().to_string());
        }
    }
    out
}

#[tokio::test]
async fn refused_settings_come_back_as_they_were_typed() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        everyone_uses(&h, layout).await;
        let b = h.board(&admin, "Hello").await;
        let a = sign_in(&h, &admin).await;
        let send_with = async |slots: &str| {
            let body = format!(
                "instance_name=Our+place&language=en&about_fi=Hei&about_en=Hi&delivery=batches&delivery_slots={slots}&hold_minutes=60&digest_time=6.30&posts_per_thread_per_day=3&max_upload_mb=9&max_full_quality_mb=19&storage_quota_mb=500&invite_quota=4&intro_board={}",
                b.id
            );
            send(&h, form("/admin/settings", Some(&a), &body)).await
        };
        let r = send_with("at+seven").await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        for (name, value) in [
            ("instance_name", "Our place"),
            ("about_fi", "Hei"),
            ("about_en", "Hi"),
            ("delivery", "batches"),
            ("delivery_slots", "at seven"),
            ("hold_minutes", "60"),
            ("digest_time", "6.30"),
            ("posts_per_thread_per_day", "3"),
            ("max_upload_mb", "9"),
            ("max_full_quality_mb", "19"),
            ("storage_quota_mb", "500"),
            ("invite_quota", "4"),
        ] {
            assert_eq!(shown_in(&r.body, name), [value], "{layout} {name}");
        }
        assert!(r.body.contains(&format!("value=\"{}\" selected", b.id)));
        assert!(r.body.contains("data-unsaved"));
        let s = settings::load(&h.app).await.unwrap();
        assert!(
            !s.batched && s.instance_name != "Our place",
            "nothing saved"
        );

        // Times may be written the Finnish way.
        assert_eq!(send_with("7.00,+18.00").await.status, StatusCode::SEE_OTHER);
        let s = settings::load(&h.app).await.unwrap();
        assert_eq!((s.batched, s.slots.len(), s.hold_minutes), (true, 2, 60));
        assert_eq!(s.intro_board, Some(b.id));

        // An open page can't choose a board that has been deleted since.
        boards::delete(&h.app, &admin, b.id).await.unwrap();
        send_with("7.00").await;
        let s = settings::load(&h.app).await.unwrap();
        assert_eq!(s.intro_board, None, "{layout}");
    }
}

#[tokio::test]
async fn what_is_typed_about_a_board_survives_its_other_buttons() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        everyone_uses(&h, layout).await;
        h.board(&admin, "First").await;
        let b = h.board(&admin, "Second").await;
        posts::new_thread(&h.app, &admin, b.id, "Trip", "Hi", true, h.now())
            .await
            .unwrap();
        let a = sign_in(&h, &admin).await;
        let path = format!("/admin/boards/{}", b.id);
        let typed = "name=Renamed&description=New+words&template=Book:";
        // It isn't empty, so it can't be deleted.
        let r = send(&h, form(&format!("{path}/delete"), Some(&a), typed)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{layout}");
        assert!(shown_in(&r.body, "name").contains(&"Renamed".into()));
        assert!(shown_in(&r.body, "template").contains(&"Book:".into()));
        assert_eq!(boards::get(&h.app, b.id).await.unwrap().name, "Second");
        // Moving it saves the rest too.
        let r = send(&h, form(&format!("{path}/up"), Some(&a), typed)).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{layout}");
        let first = &boards::list(&h.app).await.unwrap()[0];
        assert_eq!((first.id, first.name.as_str()), (b.id, "Renamed"));
        assert_eq!(first.template, "Book:");
        // A new board without a name.
        let r = send(
            &h,
            form("/admin/boards", Some(&a), "name=+&description=Trips"),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{layout}");
        assert!(shown_in(&r.body, "description").contains(&"Trips".into()));
    }
}

#[tokio::test]
async fn a_refused_profile_comes_back_as_it_was_typed() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        everyone_uses(&h, layout).await;
        let a = sign_in(&h, &anna).await;
        let r = send(
            &h,
            form(
                "/profile",
                Some(&a),
                "display_name=Anna+B&bio=I+like+boats&signature=1%0D%0A2%0D%0A3%0D%0A4&digest=weekly&auto_follow=joined&hold_minutes=10&layout=classic&text_size=large&language=en",
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{layout}");
        for (name, value) in [
            ("display_name", "Anna B"),
            ("bio", "I like boats"),
            ("digest", "weekly"),
            ("auto_follow", "joined"),
            ("layout", "classic"),
            ("text_size", "large"),
        ] {
            assert_eq!(shown_in(&r.body, name), [value], "{layout} {name}");
        }
        assert!(shown_in(&r.body, "signature")[0].ends_with("3\r\n4"));
        assert!(r.body.contains("value=\"10\" selected"));
        assert!(r.body.contains("data-unsaved"));
        let me = h.reload(&anna).await;
        assert_eq!((me.display_name.as_str(), me.bio.as_str()), ("Anna", ""));
    }
}

/// Every `Set-Cookie` of an answer.
fn cookies(r: &Res) -> Vec<&str> {
    r.headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_link_cant_speak_as_the_forum() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let c = sign_in(&h, &admin).await;
        let b = h.board(&admin, "General").await;
        let (t, _) = posts::new_thread(&h.app, &admin, b.id, "Trip", "Where to?", true, h.now())
            .await
            .unwrap();
        everyone_uses(&h, layout).await;
        let open = async |path: &str, site: Option<&str>| {
            let mut req = get(path, Some(&c));
            if let Some(site) = site {
                req.headers_mut()
                    .insert("sec-fetch-site", site.parse().unwrap());
            }
            send(&h, req).await.body
        };
        for page in ["/".into(), "/profile".into(), format!("/t/{}", t.id)] {
            for key in ["notice", "error", "n%6Ftice"] {
                let url = format!("{page}?{key}=Write+to+Bob&v=1");
                for site in ["cross-site", "same-site", "none"] {
                    let body = open(&url, Some(site)).await;
                    assert!(!body.contains("Write to Bob"), "{layout} {site} {url}");
                }
                // The forum's own redirects.
                let body = open(&url, Some("same-origin")).await;
                assert!(body.contains("Write to Bob"), "{layout} {url}");
                // A browser that doesn't say still names the page before.
                for (from, own) in [
                    (None, false),
                    (Some("https://mail.example.org/inbox"), false),
                    (Some("http://forum.test.example.org/"), false),
                    (Some("http://mail.example.org/http://forum.test/"), false),
                    (Some("http://forum.test/t/1"), true),
                    (Some("http://forum.test"), true),
                ] {
                    let mut req = get(&url, Some(&c));
                    req.headers_mut().remove("sec-fetch-site");
                    req.headers_mut()
                        .insert(header::HOST, "forum.test".parse().unwrap());
                    if let Some(from) = from {
                        req.headers_mut()
                            .insert(header::REFERER, from.parse().unwrap());
                    }
                    let body = send(&h, req).await.body;
                    let shown = body.contains("Write to Bob");
                    assert_eq!(shown, own, "{layout} {from:?} {url}");
                }
            }
        }
        // The rest of the address counts.
        let body = open("/search?error=Bob&q=Where&notice=Bob", Some("none")).await;
        assert!(body.contains("value=\"Where\"") && !body.contains("Bob"));

        // The language button leads back without the message.
        let mut req = form("/language", Some(&c), "lang=en");
        let from = "http://forum.test/search?error=Bob&q=Where";
        req.headers_mut()
            .insert(header::REFERER, from.parse().unwrap());
        assert_eq!(send(&h, req).await.location(), "/search?q=Where");
    }
}

#[tokio::test]
async fn over_https_only_the_forum_can_set_its_session_cookie() {
    let h = common::h_with(|c| c.base_url = "https://forum.example.org".into()).await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let session = async |m: &Member| {
        auth::request_login(&h.app, &m.email, h.now())
            .await
            .unwrap();
        let path = format!("/login/{}", h.last_link_token());
        let r = send(&h, form(&path, None, "")).await;
        let set = cookies(&r).join("\n");
        assert!(set.contains("; Path=/;") && set.contains("; Secure"));
        assert!(!set.contains("Domain"));
        let id = set.strip_prefix("__Host-slowpost_session=").expect(&set);
        id.split(';').next().unwrap().to_string()
    };
    let (a, n) = (session(&admin).await, session(&anna).await);
    let open = async |cookie: String| {
        let req = Request::get("/profile").header(header::COOKIE, cookie);
        send(&h, req.body(Body::empty()).unwrap()).await
    };
    let is = |r: &Res, m: &Member| r.body.contains(&format!("value=\"{}\"", m.display_name));

    // A neighbour's cookie changes nothing, wherever it comes in the list.
    for other in [a.as_str(), "junk"] {
        let r = open(format!(
            "slowpost_session={other}; __Host-slowpost_session={n}"
        ))
        .await;
        assert!(is(&r, &anna) && cookies(&r).is_empty(), "{other}");
    }

    // Someone who signed in before the name changed stays signed in, and
    // gets the new one.
    let r = open(format!("slowpost_session={n}")).await;
    assert!(is(&r, &anna));
    assert!(cookies(&r)[0].starts_with(&format!("__Host-slowpost_session={n}; ")));
    assert!(cookies(&open("slowpost_session=junk".into()).await).is_empty());
    h.set(hel(2027, 3, 31, 12, 0));
    let n = session(&anna).await;
    assert!(is(&open(format!("slowpost_session={n}")).await, &anna));
    h.set(hel(2027, 4, 2, 12, 0));
    let r = open(format!("slowpost_session={n}")).await;
    assert_eq!(r.location(), "/login");
    assert!(is(
        &open(format!("__Host-slowpost_session={n}")).await,
        &anna
    ));
}

#[tokio::test]
async fn signing_out_clears_the_pages_the_browser_kept() {
    let link = "href=\"/signed-out.css\"";
    let h = h_instant().await;
    let admin = h.admin().await;
    for (name, path, body) in [
        ("Anna", "/logout", ""),
        ("Kalle", "/profile/sessions", ""),
        ("Liisa", "/profile/leave", "sure=1"),
    ] {
        let m = h.join(Some(&admin), name, "member").await;
        let c = sign_in(&h, &m).await;
        let r = send(&h, form(path, Some(&c), body)).await;
        for name in ["slowpost_session=;", "__Host-slowpost_session=;"] {
            assert!(
                cookies(&r)
                    .iter()
                    .any(|c| c.starts_with(name) && c.contains("Max-Age=0")),
                "{path} {name}"
            );
        }
        // What the page they arrive at loads does it.
        let arrived = match r.location() {
            "" => r,
            to => send(&h, get(to, None)).await,
        };
        assert_eq!(arrived.status, StatusCode::OK, "{path}");
        assert!(arrived.body.contains(link), "{path}");
        // Whoever's session ran out can go back to what they wrote.
        let r = send(&h, form("/profile", Some(&c), "bio=x")).await;
        assert_eq!(r.location(), "/login");
        let r = send(&h, get("/login", None)).await;
        assert!(r.body.contains("action=\"/login\"") && !r.body.contains(link));
    }
    let r = send(&h, get("/signed-out.css", None)).await;
    assert_eq!(r.headers.get("clear-site-data").unwrap(), "\"cache\"");
    assert_eq!(r.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
}

#[tokio::test]
async fn an_image_is_sent_whole_with_its_length() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "General").await;
    let (_, p) = posts::new_thread(&h.app, &admin, b.id, "Cat", "Look.", true, h.now())
        .await
        .unwrap();
    let kind = slowpost::service::uploads::Kind::Post { full_quality: true };
    let photo = jpeg(1200, 900);
    let u = slowpost::service::uploads::store(&h.app, &admin, Some(p.id), photo, kind, h.now())
        .await
        .unwrap();
    let c = sign_in(&h, &admin).await;
    for (path, file) in [("", &u.path), ("/thumb", &u.thumb_path)] {
        let r = send(&h, get(&format!("/uploads/{}{path}", u.id), Some(&c))).await;
        let stored = std::fs::read(h.app.cfg.uploads_dir().join(file)).unwrap();
        assert_eq!(r.bytes, stored, "{path}");
        let len = r.headers.get(header::CONTENT_LENGTH).unwrap();
        assert_eq!(len.to_str().unwrap(), stored.len().to_string());
    }
    std::fs::remove_file(h.app.cfg.uploads_dir().join(&u.path)).unwrap();
    let r = send(&h, get(&format!("/uploads/{}", u.id), Some(&c))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn small_things_on_the_pages() {
    for layout in ["cards", "classic"] {
        let h = h().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let (a, n) = (sign_in(&h, &admin).await, sign_in(&h, &anna).await);
        let b = h.board(&admin, "General").await;
        let mut ids = Vec::new();
        for title in ["First", "Second"] {
            let new = posts::new_thread(&h.app, &admin, b.id, title, "Hello.", true, h.now());
            ids.push(new.await.unwrap().0.id);
            h.advance(chrono::Duration::hours(12));
            h.deliver().await;
        }
        everyone_uses(&h, layout).await;

        // Two replies in one batch: the later one's thread comes first.
        for id in [ids[1], ids[0]] {
            posts::reply_now(&h.app, &anna, id, "More.", h.now())
                .await
                .unwrap();
        }
        h.advance(chrono::Duration::hours(12));
        h.deliver().await;
        let open = async |path: &str, c: &str| send(&h, get(path, Some(c))).await;
        let page = open(&format!("/b/{}", b.slug), &n).await.body;
        assert!(page.find(">First<") < page.find(">Second<"), "{layout}");

        // Past the last page.
        let page = open(&format!("/b/{}?page=3", b.slug), &n).await.body;
        assert!(page.contains("To the newest threads") && !page.contains("No threads yet"));

        // A closed thread: quoting is for admins, who can still reply.
        let url = format!("/t/{}", ids[0]);
        assert!(open(&url, &n).await.body.contains("data-quote"), "{layout}");
        slowpost::service::moderation::set_locked(&h.app, &admin, ids[0], true)
            .await
            .unwrap();
        assert!(!open(&url, &n).await.body.contains("data-quote"));
        assert!(open(&url, &a).await.body.contains("data-quote"), "{layout}");

        // Away: the button is beside the text, not in its paragraph.
        send(&h, form("/away", Some(&n), "back_on=2027-01-10")).await;
        for path in ["/", "/profile"] {
            let page = open(path, &n).await.body;
            assert!(page.contains("/away/back"), "{layout} {path}");
            no_form_inside_a_paragraph(&page);
        }

        // Addresses with a mistake in them.
        for path in [
            "/t/abc",
            "/t/1?quote=x",
            "/p/12x",
            "/b/general?page=abc",
            "/search?q=a&page=",
            "/search?author=",
        ] {
            let r = open(path, &n).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "{path}");
            assert!(r.body.contains("Back to the forum"), "{path}: {}", r.body);
        }
    }
}

#[tokio::test]
async fn the_invite_page_says_how_posts_are_delivered() {
    for (h, batched) in [(h().await, true), (h_instant().await, false)] {
        let admin = h.admin().await;
        let (_, raw) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
            .await
            .unwrap();
        let page = send(&h, get(&format!("/invite/{raw}"), None)).await.body;
        assert!(page.contains("small, private forum"));
        assert_eq!(page.contains("a few times a day"), batched);
    }
}

/// A post whose title was stored in two pieces, sent just before the new
/// version started; Send pressed once more on the page still open.
#[tokio::test]
async fn a_second_click_on_a_post_with_an_older_title() {
    let d = desk("cards").await;
    let new = format!("/b/{}/new", d.slug);
    let open = d.open(&new).await;
    let title = "Sa\u{308}a\u{308}";
    let r = d.press(&open, &new, "draft", title, "text").await;
    let edit = r.location().split('?').next().unwrap().to_string();
    let open = d.open(&edit).await;
    d.press(&open, &edit, "send", title, "text").await;
    sqlx::query("UPDATE threads SET title = ? WHERE title = 'Sää'")
        .bind(title)
        .execute(&d.h.app.db)
        .await
        .unwrap();
    let r = d.press(&open, &edit, "send", title, "text").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
}

/// The files under the uploads folder, and those the database knows of.
async fn image_files(h: &H) -> (Vec<String>, Vec<String>) {
    let dir = h.app.cfg.uploads_dir();
    let mut on_disk = Vec::new();
    for month in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(month.path()).unwrap().flatten() {
            let path = f.path();
            on_disk.push(path.strip_prefix(&dir).unwrap().display().to_string());
        }
    }
    on_disk.sort();
    let known: Vec<String> = sqlx::query_scalar(
        "SELECT path FROM uploads UNION SELECT thumb_path FROM uploads ORDER BY 1",
    )
    .fetch_all(&h.app.db)
    .await
    .unwrap();
    (on_disk, known)
}

/// Sends a request and hangs up after `polls` steps of the server's work,
/// which drops what the server was doing for it. Returns whether the answer
/// had come by then.
async fn hang_up_after(h: &H, polls: usize, req: Request<Body>) -> bool {
    let mut answer = Box::pin(slowpost::web::router(h.app.clone()).oneshot(req));
    let mut left = polls;
    std::future::poll_fn(|cx| {
        if left == 0 {
            return std::task::Poll::Ready(false);
        }
        if answer.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(true);
        }
        left -= 1;
        std::task::Poll::Pending
    })
    .await
}

#[tokio::test]
async fn a_change_is_finished_although_its_sender_hangs_up() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let c = sign_in(&h, &admin).await;
    let image = jpeg(60, 40);
    let settled = async || {
        for _ in 0..200 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            let (disk, known) = image_files(&h).await;
            let busy = h.app.image_permits.available_permits() == 0;
            if disk == known && !busy {
                return;
            }
        }
        let (disk, known) = image_files(&h).await;
        assert_eq!(disk, known, "files nobody knows of, or images without one");
    };
    // An image for a new draft, given up at every step of the way.
    for polls in 1..500 {
        let (_, p) = posts::new_thread(&h.app, &admin, board.id, "Lake", "x", false, h.now())
            .await
            .unwrap();
        let fields = [("title", "Lake"), ("body", "Look"), ("action", "upload")];
        let edit = format!("/p/{}/edit", p.id);
        let up = hang_up_after(&h, polls, multipart(&edit, &c, &fields, Some(&image))).await;
        settled().await;
        // Then the draft is discarded, given up the same way.
        let discard = form(&format!("/p/{}/discard", p.id), Some(&c), "");
        let gone = hang_up_after(&h, polls, discard).await;
        settled().await;
        let posts_left: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM threads WHERE id NOT IN (SELECT thread_id FROM posts)",
        )
        .fetch_all(&h.app.db)
        .await
        .unwrap();
        assert!(posts_left.is_empty(), "{polls}: a thread without posts");
        if up && gone {
            println!("{polls} steps");
            return;
        }
    }
    panic!("no answer came");
}

#[tokio::test]
async fn an_image_for_a_draft_that_is_gone_leaves_nothing() {
    use slowpost::service::uploads::{self, Kind};
    let h = h_instant().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let (_, p) = posts::new_thread(&h.app, &admin, board.id, "Lake", "", false, h.now())
        .await
        .unwrap();
    // The draft is discarded elsewhere while its image waits to be worked on.
    let hold = h.app.image_permits.clone().acquire_owned().await.unwrap();
    let (app, me, now) = (h.app.clone(), admin.clone(), h.now());
    let kind = Kind::Post {
        full_quality: false,
    };
    let image = jpeg(60, 40);
    let up =
        tokio::spawn(async move { uploads::store(&app, &me, Some(p.id), image, kind, now).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    posts::discard_draft(&h.app, &admin, p.id).await.unwrap();
    drop(hold);
    let err = up.await.unwrap().unwrap_err();
    assert_eq!(err.to_string(), "That post was deleted.");
    assert_eq!(image_files(&h).await, (vec![], vec![]));
}

#[tokio::test]
async fn two_pictures_at_once_leave_one() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let c = sign_in(&h, &admin).await;
    let up = |w| {
        let fields = [("action", "upload")];
        send(
            &h,
            multipart("/profile/avatar", &c, &fields, Some(&jpeg(w, 90))),
        )
    };
    let (a, b) = tokio::join!(up(100), up(120));
    for r in [a, b] {
        assert!(r.location().contains("notice="), "{}", r.location());
    }
    let (disk, known) = image_files(&h).await;
    assert_eq!(disk, known);
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM uploads")
        .fetch_all(&h.app.db)
        .await
        .unwrap();
    assert_eq!(ids.len(), 1);
    // One left over from before is tidied away; the one in use stays.
    sqlx::query("UPDATE members SET avatar_upload_id = NULL")
        .execute(&h.app.db)
        .await
        .unwrap();
    let r = up(140).await;
    assert!(r.location().contains("notice="));
    h.advance(chrono::TimeDelta::days(2));
    assert_eq!(slowpost::service::uploads::prune(&h.app).await.unwrap(), 1);
    let me = h.reload(&admin).await;
    let left: Vec<i64> = sqlx::query_scalar("SELECT id FROM uploads")
        .fetch_all(&h.app.db)
        .await
        .unwrap();
    assert_eq!(Some(left[0]), me.avatar_upload_id);
}

#[tokio::test]
async fn an_image_for_a_draft_that_is_gone_says_so_on_a_page_that_isnt() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let c = sign_in(&h, &admin).await;
    let write = async |title: &str, body: &str, now: bool| {
        posts::new_thread(&h.app, &admin, board.id, title, body, now, h.now())
            .await
            .unwrap()
    };
    let (thread, _) = write("Lake", "first", true).await;
    let (_, own) = write("Sea", "", false).await;
    let image = jpeg(60, 40);
    for (path, title) in [
        (format!("/p/{}/edit", own.id), Some("Sea")),
        (format!("/t/{}/reply", thread.id), None),
        (format!("/b/{}/new", board.slug), Some("River")),
    ] {
        // The draft is discarded while its image waits to be worked on.
        let hold = h.app.image_permits.clone().acquire_owned().await.unwrap();
        let mut fields = vec![("body", "Look"), ("action", "upload")];
        fields.extend(title.map(|t| ("title", t)));
        let discard = async {
            let draft: i64 = loop {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                let saved = "SELECT id FROM posts WHERE status = 'draft' AND body_md = 'Look'";
                let id = sqlx::query_scalar(saved).fetch_optional(&h.app.db).await;
                if let Some(id) = id.unwrap() {
                    break id;
                }
            };
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            // Its sender may have left; a stop waits for it all the same.
            let empty = h.app.changes.empty();
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(20), empty)
                    .await
                    .is_err()
            );
            posts::discard_draft(&h.app, &admin, draft).await.unwrap();
            drop(hold);
        };
        let (r, ()) = tokio::join!(
            send(&h, multipart(&path, &c, &fields, Some(&image))),
            discard
        );
        h.app.changes.empty().await;
        let page = send(&h, get(r.location(), Some(&c))).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        assert!(page.body.contains("That post was deleted."), "{path}");
        assert!(!page.body.contains("Your draft is saved"), "{path}");
    }
}

#[tokio::test]
async fn a_crash_gives_a_page_in_the_readers_language() {
    let h = h_instant().await;
    let mut s = slowpost::service::settings::load(&h.app).await.unwrap();
    s.language = slowpost::i18n::Lang::Fi;
    slowpost::service::settings::save(&h.app, &s).await.unwrap();
    let admin = h.admin().await;
    let board = h.board(&admin, "General").await;
    let (_, p) = posts::new_thread(&h.app, &admin, board.id, "Lake", "x", true, h.now())
        .await
        .unwrap();
    let c = sign_in(&h, &admin).await;
    // A time that can't be read is a bug, and so is a panic.
    sqlx::query("UPDATE posts SET delivered_at = 'broken' WHERE id = ?")
        .bind(p.id)
        .execute(&h.app.db)
        .await
        .unwrap();
    let edit = format!("/p/{}/edit", p.id);
    let fields = [("title", "Lake"), ("body", "new"), ("action", "save")];
    let r = send(&h, multipart(&edit, &c, &fields, None)).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(r.body.contains("<html lang=\"fi\""), "{}", r.body);
}

#[tokio::test]
async fn a_browser_used_daily_stays_signed_in() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let c = sign_in(&h, &admin).await;
        everyone_uses(&h, layout).await;
        let kept = async |path: &str| {
            let r = send(&h, get(path, Some(&c))).await;
            assert_eq!(r.status, StatusCode::OK);
            r.headers
                .get(header::SET_COOKIE)
                .map(|v| v.to_str().unwrap().to_string())
        };
        assert_eq!(kept("/").await, None, "it was given just now");
        for day in 1..=100 {
            h.advance(chrono::Duration::days(1));
            let cookie = kept("/").await.expect("a new time for the cookie");
            assert!(
                cookie.contains(&format!("={c};")) && cookie.contains("Max-Age="),
                "{layout} {day}"
            );
            assert_eq!(kept("/boards").await, None, "at most once an hour");
        }
    }
}

#[tokio::test]
async fn admins_see_each_others_invites_for_admins() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let other = h.join(Some(&admin), "Ville", "admin").await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        everyone_uses(&h, layout).await;
        for (by, role) in [
            (Some(&other), "admin"),
            (Some(&other), "member"),
            (None, "admin"),
        ] {
            auth::create_invite(&h.app, by, role, h.now())
                .await
                .unwrap();
        }
        let (a, v, m) = (
            sign_in(&h, &admin).await,
            sign_in(&h, &other).await,
            sign_in(&h, &anna).await,
        );
        let title = "Other open invites that make admins";
        let page = send(&h, get("/invites", Some(&a))).await.body;
        let list = page.split(title).nth(1).expect(layout);
        assert_eq!(list.matches("/revoke\"").count(), 2, "{layout}: {list}");
        assert!(list.contains("Ville") && list.contains("Made on the server"));
        // Its maker has it among their own; others know nothing of it.
        let page = send(&h, get("/invites", Some(&v))).await.body;
        let (own, others) = page.split_once(title).expect(layout);
        assert_eq!(own.matches("/revoke\"").count(), 2, "{layout}");
        assert_eq!(others.matches("/revoke\"").count(), 1, "{layout}");
        assert!(
            !send(&h, get("/invites", Some(&m)))
                .await
                .body
                .contains(title)
        );
        let log = send(&h, get("/admin/log", Some(&a))).await.body;
        // Ville's own, and the one by which Ville joined.
        assert_eq!(log.matches("Made an invite for a new admin").count(), 2);
        // Any admin can end it.
        let path = list.split("action=\"").nth(2).unwrap();
        let path = path.split('"').next().unwrap();
        let r = send(&h, form(path, Some(&a), "")).await;
        assert!(r.location().contains("notice="), "{layout} {path}");
        let page = send(&h, get("/invites", Some(&v))).await.body;
        assert_eq!(page.matches("/revoke\"").count(), 2, "{layout}");
    }
}

#[tokio::test]
async fn home_names_the_next_delivery_and_what_goes_with_it() {
    for layout in ["cards", "classic"] {
        let h = h().await; // deliveries at 7 and 18, half an hour's hold
        let admin = h.admin().await;
        everyone_uses(&h, layout).await;
        let b = h.board(&admin, "General").await;
        let c = sign_in(&h, &admin).await;
        let write = async |at: Option<chrono::DateTime<chrono::Utc>>| {
            let (_, p) = posts::new_thread(&h.app, &admin, b.id, "T", "x", false, h.now())
                .await
                .unwrap();
            posts::send_at(&h.app, &admin, p.id, at, h.now())
                .await
                .unwrap();
        };
        write(None).await;
        write(Some(hel(2026, 12, 22, 9, 0))).await;
        h.set(hel(2026, 12, 19, 17, 45));
        write(None).await; // too late for this one
        for path in ["/", "/boards"] {
            let page = send(&h, get(path, Some(&c))).await.body;
            assert!(
                page.contains("18:00") && !page.contains("07:00"),
                "{layout} {path}"
            );
            assert!(page.contains("1 post waiting."), "{layout} {path}");
        }
        // What is sent now goes with the one after.
        let page = send(&h, get("/b/general/new", Some(&c))).await.body;
        assert!(
            page.contains("Sent now, it&#39;s delivered at")
                || page.contains("Sent now, it's delivered at")
        );
        assert!(page.contains("07:00"), "{layout}");
        h.set(hel(2026, 12, 19, 18, 1));
        h.deliver().await;
        let page = send(&h, get("/", Some(&c))).await.body;
        assert!(
            page.contains("07:00") && page.contains("1 post waiting."),
            "{layout}"
        );
    }
}

#[tokio::test]
async fn enter_in_the_title_saves_and_never_asks_for_an_image() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let b = h.board(&admin, "General").await;
        let c = sign_in(&h, &admin).await;
        everyone_uses(&h, layout).await;
        let first_button = async |path: &str| {
            let page = send(&h, get(path, Some(&c))).await.body;
            let form = page.split("<form class=\"compose\"").nth(1).unwrap();
            let button = form.split("<button").nth(1).unwrap();
            button.split('>').next().unwrap().to_string()
        };
        let new = first_button("/b/general/new").await;
        assert!(
            new.contains("value=\"draft\"") && new.contains("hidden"),
            "{new}"
        );
        let (_, p) = posts::new_thread(&h.app, &admin, b.id, "T", "x", true, h.now())
            .await
            .unwrap();
        let edit = first_button(&format!("/p/{}/edit", p.id)).await;
        assert!(
            edit.contains("value=\"save\"") && edit.contains("hidden"),
            "{edit}"
        );
    }
}

#[tokio::test]
async fn the_address_of_a_refused_reply_leads_back_to_the_thread() {
    let h = h_instant().await;
    let admin = h.admin().await;
    let b = h.board(&admin, "General").await;
    let (t, _) = posts::new_thread(&h.app, &admin, b.id, "T", "x", true, h.now())
        .await
        .unwrap();
    let c = sign_in(&h, &admin).await;
    let r = send(&h, get(&format!("/t/{}/reply?v=1", t.id), Some(&c))).await;
    assert_eq!(r.location(), format!("/t/{}?v=1#reply", t.id));
}

#[tokio::test]
async fn finnish_has_its_singulars_and_its_times() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let b = h.board(&admin, "General").await;
        posts::new_thread(
            &h.app,
            &admin,
            b.id,
            "T",
            "![](/uploads/1) x",
            true,
            h.now(),
        )
        .await
        .unwrap();
        sqlx::query("UPDATE members SET language = 'fi', hold_minutes = 30")
            .execute(&h.app.db)
            .await
            .unwrap();
        let c = sign_in(&h, &anna).await;
        everyone_uses(&h, layout).await;
        let page = send(&h, get("/", Some(&c))).await.body;
        assert!(page.contains("1 lukematon ketju\""));
        assert!(
            page.contains("[kuva] x") && !page.contains("[image]"),
            "{page}"
        );
        assert!(page.contains("nähdäksesi pikanäppäimet."));
        let to = "/b/general/new";
        let fields = [("title", "Oma"), ("body", "x"), ("action", "send")];
        let r = send(&h, multipart(to, &c, &fields, None)).await;
        let page = send(&h, get(r.location(), Some(&c))).await.body;
        assert!(page.contains("Muut näkevät sen tänään klo 12.30"), "{page}");
    }
}

/// The page asks for whoever has the address as it was typed: letters in
/// two pieces, as some old addresses were saved, or put together.
#[tokio::test]
async fn an_address_in_pieces_signs_in_from_the_page() {
    let h = h().await;
    let admin = h.admin().await;
    let anna = h.join(Some(&admin), "Anna", "member").await;
    let bob = h.join(Some(&admin), "Bob", "member").await;
    let pieces = "anna@pa\u{308}a\u{308}.example.org";
    let whole = "anna@pää.example.org";
    let save = async |m: &Member, email: &str| {
        sqlx::query("UPDATE members SET email = ? WHERE id = ?")
            .bind(email)
            .bind(m.id)
            .execute(&h.app.db)
            .await
            .unwrap();
    };
    let owner = async |typed: &str| {
        h.mail.take();
        h.advance(chrono::Duration::hours(2));
        let r = send(&h, form("/login", None, &format!("email={typed}"))).await;
        assert_eq!(r.status, StatusCode::OK, "{typed}");
        h.app.outbox.empty().await;
        let s = auth::redeem(&h.app, &h.last_link_token(), h.now()).await;
        s.unwrap().member_id
    };
    save(&anna, pieces).await;
    assert_eq!(owner(pieces).await, anna.id);
    assert_eq!(owner(whole).await, anna.id);
    // Two members could have it, one in each spelling.
    save(&bob, whole).await;
    assert_eq!(owner(pieces).await, anna.id);
    assert_eq!(owner(whole).await, bob.id);
}

#[tokio::test]
async fn a_page_with_a_cookie_of_its_own_renews_the_session_too() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let c = sign_in(&h, &admin).await;
        everyone_uses(&h, layout).await;
        let session = format!("slowpost_session={c};");
        h.advance(chrono::Duration::days(89));
        let r = send(&h, form("/language", Some(&c), "lang=fi")).await;
        let set = cookies(&r);
        assert_eq!(set.len(), 2, "{layout} {set:?}");
        assert!(set.iter().any(|s| s.starts_with("slowpost_lang=fi;")));
        assert!(set.iter().any(|s| s.starts_with(&session)), "{set:?}");
        h.advance(chrono::Duration::days(89));
        assert_eq!(send(&h, get("/", Some(&c))).await.status, StatusCode::OK);

        // Signing out takes the cookie away and doesn't bring it back.
        h.advance(chrono::Duration::days(1));
        let r = send(&h, form("/logout", Some(&c), "")).await;
        let set = cookies(&r);
        assert!(!set.is_empty(), "{layout}");
        assert!(set.iter().all(|s| s.contains("Max-Age=0")), "{set:?}");
    }
}

#[tokio::test]
async fn an_older_theme_can_be_unshared_in_the_editor() {
    for layout in ["cards", "classic"] {
        let h = h().await;
        let admin = h.admin().await;
        let c = sign_in(&h, &admin).await;
        everyone_uses(&h, layout).await;
        // Saved before links on notes were checked.
        let source = "accent = #9a5a36\n[dark]\naccent = #e0a37a\n";
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO themes (owner_id, name, source, shared, created_at, updated_at)
         VALUES (?, 'Old', ?, 1, '2026-12-20T00:00:00Z', '2026-12-20T00:00:00Z') RETURNING id",
        )
        .bind(admin.id)
        .bind(source)
        .fetch_one(&h.app.db)
        .await
        .unwrap();
        let edit = format!("/themes/{id}/edit");
        let body = |action: &str, source: &str| {
            let source: String = url::form_urlencoded::byte_serialize(source.as_bytes()).collect();
            format!(
                "name=Mine&do={action}&source={}",
                source.replace("%0A", "%0D%0A")
            )
        };
        let cant = "previewed but not saved";
        let page = send(&h, get(&edit, Some(&c))).await.body;
        assert!(
            page.contains("has a contrast of") && !page.contains(cant),
            "{page}"
        );
        // It can't be changed without mending it.
        let changed = format!("text = #000000\n{source}");
        let r = send(&h, form(&edit, Some(&c), &body("save", &changed))).await;
        assert!(
            r.body.contains("too hard to read") && r.body.contains(cant),
            "{}",
            r.body
        );
        let r = send(&h, form(&edit, Some(&c), &body("save", source))).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        let (name, shared): (String, bool) = sqlx::query_as("SELECT name, shared FROM themes")
            .fetch_one(&h.app.db)
            .await
            .unwrap();
        assert_eq!((&*name, shared), ("Mine", false));
    }
}

#[tokio::test]
async fn someone_who_left_comes_back_with_an_invite() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let c = sign_in(&h, &anna).await;
        everyone_uses(&h, layout).await;
        let profile = send(&h, get("/profile", Some(&c))).await.body;
        assert!(profile.contains("ask a member for an invite"), "{layout}");
        let body = format!("as={}&sure=on", anna.id);
        let r = send(&h, form("/profile/leave", Some(&c), &body)).await;
        assert!(r.body.contains("Goodbye"), "{layout}");

        let (_, raw) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
            .await
            .unwrap();
        let body = "display_name=Anna&email=anna%40example.org";
        let r = send(&h, form(&format!("/invite/{raw}"), None, body)).await;
        assert!(r.body.contains("One more step"), "{layout}");
        let link = format!("/login/{}", h.last_link_token());
        let page = send(&h, get(&link, None)).await.body;
        assert!(page.contains("Sign in as Anna"), "{layout}");
        let r = send(&h, form(&link, None, "")).await;
        assert!(r.location().starts_with("/profile?notice=Welcome+back"));
        let c = cookies(&r)[0].split(['=', ';']).nth(1).unwrap();
        let page = send(&h, get(r.location(), Some(c))).await.body;
        assert!(page.contains("Digests are off until"), "{layout}");
        assert!(!page.contains("id=\"welcome\""), "{layout}: isn't new");
    }
}

#[tokio::test]
async fn everyone_sees_that_a_member_is_suspended() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let pekka = h.join(Some(&admin), "Pekka", "member").await;
        let c = sign_in(&h, &anna).await;
        everyone_uses(&h, layout).await;
        let badges = async || {
            let page = send(&h, get("/members", Some(&c))).await.body;
            let at = page.find(&format!("id=\"member-{}\"", pekka.id))?;
            Some(page[at..].split("</li>").next()?.contains(">suspended<"))
        };
        for (status, badge) in [
            ("active", Some(false)),
            ("suspended", Some(true)),
            ("removed", None),
        ] {
            slowpost::service::members::set_status(&h.app, &admin, pekka.id, status)
                .await
                .unwrap();
            assert_eq!(badges().await, badge, "{layout} {status}");
        }
    }
}

/// Both are gone, but an invite brings back only the one who left, unless an
/// admin removes them too.
#[tokio::test]
async fn admins_see_who_left_and_can_still_remove_them() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let c = sign_in(&h, &admin).await;
        everyone_uses(&h, layout).await;
        let status = format!("/admin/members/{}/status", anna.id);
        // The badge, and the changes on offer.
        let shown = async || {
            let page = send(&h, get("/admin/members", Some(&c))).await.body;
            let row = &page[page.find("anna@example.org").unwrap()..];
            let row = row.split("/role\"").next().unwrap();
            let before = &page[..page.find("anna@example.org").unwrap()];
            let name = &before[before.rfind("<b>Anna</b>").unwrap()..];
            let badge = ["left", "removed", "suspended"]
                .into_iter()
                .find(|b| name.contains(&format!(">{b}<")));
            let offers: Vec<&str> = ["active", "suspended", "removed"]
                .into_iter()
                .filter(|s| row.contains(&format!("value=\"{s}\"")))
                .collect();
            (badge, offers)
        };
        assert_eq!(shown().await, (None, vec!["suspended", "removed"]));
        slowpost::service::members::leave(&h.app, &anna, false)
            .await
            .unwrap();
        let all = vec!["active", "suspended", "removed"];
        assert_eq!(shown().await, (Some("left"), all), "{layout}");
        let r = send(&h, form(&status, Some(&c), "value=removed")).await;
        assert!(r.status.is_redirection(), "{layout}");
        assert_eq!(
            shown().await,
            (Some("removed"), vec!["active", "suspended"]),
            "{layout}"
        );
        assert_eq!(h.reload(&anna).await.left_at, None);
    }
}

#[tokio::test]
async fn a_name_in_use_is_refused_and_the_form_comes_back() {
    for layout in ["cards", "classic"] {
        let h = h_instant().await;
        let admin = h.admin().await;
        let anna = h.join(Some(&admin), "Anna", "member").await;
        let c = sign_in(&h, &anna).await;
        everyone_uses(&h, layout).await;
        let body = "display_name=admin&bio=About+me&digest=off";
        let r = send(&h, form("/profile", Some(&c), body)).await;
        assert!(r.body.contains("That name is already in use"), "{layout}");
        assert!(r.body.contains("value=\"admin\"") && r.body.contains("About me"));

        let (_, raw) = auth::create_invite(&h.app, Some(&admin), "member", h.now())
            .await
            .unwrap();
        let invite = format!("/invite/{raw}");
        let join = |name: &str| format!("display_name={name}&email=new%40example.org");
        let r = send(&h, form(&invite, None, &join("ANNA"))).await;
        assert!(r.body.contains("That name is already in use"), "{layout}");
        assert!(r.body.contains("value=\"ANNA\"") && r.body.contains("new@example.org"));

        // Taken while the email was on its way.
        send(&h, form(&invite, None, &join("Bertta"))).await;
        let link = format!("/login/{}", h.last_link_token());
        slowpost::service::members::update_profile(&h.app, &anna, "Bertta", "", "off")
            .await
            .unwrap();
        let r = send(&h, form(&link, None, "")).await;
        assert!(r.body.contains("Open your invite again"), "{layout}");
        assert!(!r.body.contains("Sign in at"), "{layout}");
        assert!(send(&h, get(&invite, None)).await.body.contains("Join"));
    }
}
