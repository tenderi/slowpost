//! Reading and writing: the front page, boards, threads, the writing box,
//! the member's own queue, and images.

use super::layout::{self, Composer};
use super::{
    Ctx, Flash, MultiForm, Path, Query, Round, TEXT_LIMIT, UPLOAD_LIMIT, Viewer, WebError,
    WebResult, allow_body, go, go_error, with_v,
};
use crate::domain::markdown;
use crate::i18n::{self, Lang, t, tf};
use crate::service::posts::{self, Post};
use crate::service::uploads::{self, Kind};
use crate::service::writing::{self, Pages};
use crate::service::{
    App, AppError, away, boards, bookmarks, email_tokens, members, notes, prefs, reports, search,
};
use axum::Router;
use axum::extract::{Form, Multipart, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use maud::{Html, html};
use serde::Deserialize;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/", get(home))
        // Its handler sets its own limit, from the number of threads.
        .route(
            "/read-all",
            post(read_all).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/boards", get(boards_index))
        .route("/b/{slug}", get(board))
        .route(
            "/b/{slug}/new",
            get(new_thread_page)
                .post(new_thread)
                .layer(allow_body(UPLOAD_LIMIT)),
        )
        .route("/t/{id}", get(thread))
        .route(
            "/t/{id}/reply",
            get(to_the_reply)
                .post(reply)
                .layer(allow_body(UPLOAD_LIMIT)),
        )
        .route("/t/{id}/pref", post(thread_pref))
        .route("/t/{id}/note", post(thread_note))
        .route("/t/{id}/admin", post(thread_admin))
        .route("/t/{id}/lock", post(thread_lock))
        .route("/t/{id}/print", get(thread_print))
        .route("/search", get(search_page))
        .route("/p/{id}", get(permalink))
        .route(
            "/p/{id}/quote",
            get(quote).post(quote_part).layer(allow_body(TEXT_LIMIT)),
        )
        .route(
            "/p/{id}/edit",
            get(edit_page).post(edit).layer(allow_body(UPLOAD_LIMIT)),
        )
        .route("/p/{id}/withdraw", post(withdraw))
        .route("/p/{id}/discard", post(discard))
        .route("/p/{id}/delete", post(delete))
        .route("/p/{id}/deliver-now", post(deliver_now))
        .route("/p/{id}/bookmark", post(bookmark_set))
        .route("/p/{id}/report", get(report_page).post(report_send))
        .route("/bookmark/clear", post(bookmark_clear))
        .route("/mine", get(mine))
        .route("/preview", post(preview).layer(allow_body(TEXT_LIMIT)))
        .route("/uploads/{id}", get(upload_full))
        .route("/uploads/{id}/thumb", get(upload_thumb))
}

// ---------------------------------------------------------------- reading

async fn home(State(app): State<App>, Viewer(me): Viewer, Query(flash): Query<Flash>) -> WebResult {
    let mut cx = Ctx::new(&app, me).await?;
    // This visit's finish line, taken before the list so both agree:
    // titles opened from here lead on to the next unread thread up to it,
    // and no further.
    let newest = posts::newest_seq(&app).await?;
    let round = Some(newest).filter(|&s| s > 0);
    let unread = posts::unread_through(&app, &cx.me, newest).await?;
    let index = board_list(&cx, round).await?;
    let (_, waiting) = cx.queue;
    let next = cx.next_delivery_label();
    let away_box = away_box(&cx, away::summary(&app, &cx.me, cx.now).await?, round);
    let bookmark = bookmarks::get(&app, &cx.me).await?;
    // Shown in its thread's row when that thread is listed, else on its own.
    let listed_bookmark = bookmark
        .as_ref()
        .filter(|b| unread.iter().any(|u| u.thread.id == b.thread_id));
    let lone_bookmark = bookmark.as_ref().filter(|_| listed_bookmark.is_none());
    // Caught up, the page itself says when more can come.
    cx.shows_delivery = unread.is_empty();
    let body = html! {
        (away_box)
        h1 { (t("New since your last visit")) }
        @if !unread.is_empty() {
            @let words: usize = unread.iter().map(|u| u.words).sum();
            p.muted.reading-time {
                @match crate::domain::reading::minutes(words) {
                    0 => (t("Less than a minute of reading.")),
                    1 => (t("About a minute of reading.")),
                    n => (tf("About {} minutes of reading.", &[&n])),
                }
            }
        }
        @if waiting > 0 {
            p.muted { a href="/mine" { @if waiting == 1 { (t("You have 1 post waiting for delivery.")) } @else { (tf("You have {} posts waiting for delivery.", &[&waiting])) } } }
        }
        @if unread.is_empty() {
            div.caught-up {
                p.big { (t("You're all caught up.")) }
                @if let Some(next) = &next {
                    p.muted { (tf("The next delivery is at {}. Nothing new will appear before then.", &[next])) }
                    p.small.muted { (layout::waiting_total(&cx.overview)) }
                }
            }
        } @else if cx.me.classic() {
            (unread_table(&cx, &unread, round, listed_bookmark))
        } @else {
            div.cards { @for u in &unread {
                article.card.unread data-nav-item {
                    p.small.muted { a href={"/b/" (u.board.slug)} { (u.board.name) } }
                    h2 { a data-nav-open href=(thread_href(u.thread.id, Some(u.first_unread.post.id), round)) { (u.thread.title) } }
                    p.small {
                        (whats_new(u))
                        " · " (latest_post(&cx, u))
                    }
                    p.excerpt { (layout::excerpt(&u.first_unread.post.body_md, 220)) }
                    @if let Some(b) = listed_bookmark.filter(|b| b.thread_id == u.thread.id) { (bookmark_link(b, round, false)) }
                }
            } }
        }
        // The end of the list, whichever layout drew it.
        @if !unread.is_empty() {
            div.caught-up {
                p { (t("That's everything. You're all caught up once you've read these.")) }
                form method="post" action="/read-all" {
                    @let listed = unread.iter().map(|u| u.last_unread_seq.to_string()).collect::<Vec<_>>().join(",");
                    input type="hidden" name="listed" value=(listed);
                    button type="submit" { (t("Mark listed threads as read")) }
                }
                @if let Some(next) = &next { p.muted.small { (tf("The next delivery is at {}.", &[next])) } }
            }
        }
        @if let Some(b) = lone_bookmark { (bookmark_link(b, round, true)) }
        h2 #alueet tabindex="-1" { (t("Boards")) }
        (index)
    };
    Ok(cx.page(t("Home"), "new", &flash, body))
}

/// Where a thread's title leads in a list: to the first post the reader
/// hasn't read, else to the top. Opening a thread marks all of it read, so a
/// link to the top would lose their place. Lists on Home pass the reading
/// round; everywhere else is live navigation, without one.
fn thread_href(thread_id: i64, first_unread_id: Option<i64>, round: Option<i64>) -> String {
    let to = match first_unread_id {
        Some(id) => format!("/t/{thread_id}#p-{id}"),
        None => format!("/t/{thread_id}"),
    };
    with_v(&to, round)
}

/// Where a thread opens after something was done in it: at `place`, a fragment
/// or nothing. But opening it marks all of it read, so if others have posted
/// since the reader last had it open, it opens at the first of their posts.
async fn back_in(
    app: &App,
    me: &crate::service::members::Member,
    thread_id: i64,
    place: &str,
    round: Option<i64>,
) -> crate::service::Result<String> {
    let new = match prefs::get(app, me, thread_id).await? {
        prefs::Mode::Muted => None,
        _ => posts::first_unread(app, me, thread_id).await?,
    };
    Ok(match new {
        Some(_) => thread_href(thread_id, new, round),
        None => with_v(&format!("/t/{thread_id}{place}"), round),
    })
}

fn at_post(id: i64) -> String {
    format!("#p-{id}")
}

/// How much is new in a thread, beside its title on a board.
fn new_posts_badge(n: i64) -> Html {
    html! {
        @if n == 1 { " " span.badge.new { (t("1 new post")) } }
        @if n > 1 { " " span.badge.new { (tf("{} new posts", &[&n])) } }
    }
}

/// The classic layout's unread list: one row per thread, titles aligned
/// in one column, the newest post on the right. Same links, order and
/// navigation hooks as the cards.
fn unread_table(
    cx: &Ctx,
    unread: &[posts::Unread],
    round: Option<i64>,
    bookmark: Option<&bookmarks::Bookmark>,
) -> Html {
    html! {
        table.forum-index.unread-list {
            caption.visually-hidden { (t("Unread threads")) }
            colgroup { col; col.board; col.latest; }
            thead { tr {
                th scope="col" { (t("Thread")) }
                th scope="col" { (t("Board")) }
                th scope="col" { (t("Latest post")) }
            } }
            tbody { @for u in unread {
                tr data-nav-item {
                    td {
                        span.mark aria-hidden="true" { "●" }
                        a.name data-nav-open href=(thread_href(u.thread.id, Some(u.first_unread.post.id), round)) { (u.thread.title) }
                        div.small { (whats_new(u)) }
                        div.excerpt.small.one-line { (layout::excerpt(&u.first_unread.post.body_md, 160)) }
                        @if let Some(b) = bookmark.filter(|b| b.thread_id == u.thread.id) { (bookmark_link(b, round, false)) }
                    }
                    td { a href={"/b/" (u.board.slug)} { (u.board.name) } }
                    td.small {
                        (u.latest.author_name)
                        @if let Some(at) = u.latest.post.delivered_at.as_deref() {
                            " · " (layout::when(crate::db::parse_ts(at), cx.now, cx.tz()))
                        }
                    }
                }
            } }
        }
    }
}

/// Who wrote what the reader hasn't read in a thread.
fn whats_new(u: &posts::Unread) -> Html {
    html! {
        @if u.is_new_thread {
            (tf("New thread by {}", &[&u.first_unread.author_name]))
            @if u.new_posts == 2 { (t(", 1 more post")) }
            @if u.new_posts > 2 { (tf(", {} more posts", &[&(u.new_posts - 1)])) }
        } @else {
            @let who = crate::domain::text::name_list(&u.authors);
            @if u.new_posts == 1 { (tf("1 new post from {}", &[&who])) }
            @else { (tf("{} new posts from {}", &[&u.new_posts, &who])) }
        }
    }
}

/// The newest unread post in a thread: who and when.
fn latest_post(cx: &Ctx, u: &posts::Unread) -> Html {
    html! {
        span.muted {
            @match u.latest.post.delivered_at.as_deref() {
                Some(at) => (tf("last post by {}, {}", &[&u.latest.author_name, &layout::when(crate::db::parse_ts(at), cx.now, cx.tz())])),
                None => (u.latest.author_name)
            }
        }
    }
}

/// The way back to the reader's bookmark, with a way to remove it. On its
/// own it names the thread; in the thread's row it needn't.
fn bookmark_link(b: &bookmarks::Bookmark, round: Option<i64>, named: bool) -> Html {
    html! {
        // A div, not a p: a form inside a p ends the paragraph early.
        div.bookmark.small {
            a href=(with_v(&format!("/t/{}#p-{}", b.thread_id, b.post_id), round)) { (t("Continue from your bookmark")) }
            @if named { " · " (b.thread_title) }
            " "
            form.inline method="post" action="/bookmark/clear" {
                button.link type="submit" { (t("Remove bookmark")) }
            }
        }
    }
}

/// The classic layout's thread list on a board: who started each thread
/// and when, and the latest post, in aligned columns. The reader's own
/// drafts and waiting threads come first, labelled.
fn thread_table(
    cx: &Ctx,
    rows: &[posts::ThreadRow],
    drafts: &std::collections::HashMap<i64, posts::Post>,
) -> Html {
    let when = |at: &str| {
        let t = crate::db::parse_ts(at);
        html! { time datetime=(crate::db::ts(t)) { (layout::when(t, cx.now, cx.tz())) } }
    };
    html! {
        table.forum-index.thread-list {
            caption.visually-hidden { (t("Threads")) }
            colgroup { col; col.who; col.latest; }
            thead { tr {
                th scope="col" { (t("Thread")) }
                th scope="col" { (t("Started by")) }
                th scope="col" { (t("Latest post")) }
            } }
            tbody { @for r in rows {
                tr data-nav-item class=[r.unread().then_some("unread")] {
                    td {
                        @match drafts.get(&r.thread.id) {
                            Some(p) if p.status == "draft" => {
                                a.name data-nav-open href={"/p/" (p.id) "/edit"} { (r.thread.title) } " " span.badge { (t("draft")) }
                            }
                            Some(_) => { a.name data-nav-open href={"/t/" (r.thread.id)} { (r.thread.title) } " " span.badge { (t("waiting")) } }
                            None => {
                                @if r.unread() { span.mark aria-hidden="true" { "●" } }
                                a.name data-nav-open href=(thread_href(r.thread.id, r.first_unread_id, None)) { (r.thread.title) }
                                (new_posts_badge(r.new_posts))
                                @if r.thread.is_locked() { " " span.badge { (t("closed")) } }
                                @match r.pref {
                                    prefs::Mode::Muted => { " " span.badge { (t("muted")) } }
                                    prefs::Mode::Followed => { " " span.badge { (t("following")) } }
                                    prefs::Mode::Normal => {}
                                }
                            }
                        }
                    }
                    td.small {
                        (r.started_by) br;
                        // The author's own unpublished thread shows when they started it.
                        span.muted { (when(r.started_at.as_deref().unwrap_or(&r.thread.created_at))) }
                    }
                    td.small {
                        @if let Some((a, at)) = &r.last_post {
                            (a) br; span.muted { (when(at)) }
                        } @else if !r.thread.is_delivered() {
                            span.muted { (t("Not delivered yet")) }
                        }
                    }
                }
            } }
        }
    }
}

/// While away: a reminder with a way back. Back again: what happened
/// meanwhile, until dismissed.
fn away_box(cx: &Ctx, summary: Option<away::Summary>, round: Option<i64>) -> Html {
    let tz = cx.tz();
    let today = cx.now.with_timezone(&tz).date_naive();
    let day = |t: chrono::DateTime<chrono::Utc>| {
        crate::i18n::day(
            crate::i18n::current(),
            t.with_timezone(&tz).date_naive(),
            today,
        )
    };
    if cx.me.is_away(cx.now) {
        let until = cx
            .me
            .away_until
            .as_deref()
            .map(|u| day(crate::db::parse_ts(u)))
            .unwrap_or_default();
        return html! {
            section.away-box {
                div.row {
                    span { (tf("You're away until {}. No digests or follow emails are sent to you meanwhile.", &[&until])) }
                    form.inline method="post" action="/away/back" {
                        input type="hidden" name="since" value=(cx.me.away_since.as_deref().unwrap_or_default());
                        button type="submit" { (t("I'm back")) }
                    }
                }
            }
        };
    }
    let Some(s) = summary else { return html! {} };
    html! {
        section.away-box aria-labelledby="away-heading" {
            h2 #away-heading { (t("While you were away")) }
            @if s.posts == 0 {
                p { (tf("Nothing new since {}.", &[&day(s.since)])) }
            } @else {
                @let posts_part = if s.posts == 1 { t("1 new post").to_string() } else { tf("{} new posts", &[&s.posts]) };
                @let threads_part = if s.threads == 1 { t("in 1 thread").to_string() } else { tf("in {} threads", &[&s.threads]) };
                p { (tf("Since {}: {} {}.", &[&day(s.since), &posts_part, &threads_part])) }
                ul.away-threads {
                    @for th in &s.top {
                        li {
                            a href=(with_v(&format!("/t/{}#p-{}", th.thread_id, th.first_post_id), round)) { (th.title) } " "
                            span.small.muted { @if th.posts == 1 { (t("1 new")) } @else { (tf("{} new", &[&th.posts])) } }
                        }
                    }
                }
                @if s.threads > s.top.len() as i64 {
                    p.small.muted { @match s.threads - s.top.len() as i64 { 1 => { (t("And 1 more thread below.")) } n => { (tf("And {} more threads below.", &[&n])) } } }
                }
            }
            form method="post" action="/away/dismiss" {
                input type="hidden" name="since" value=(cx.me.away_since.as_deref().unwrap_or_default());
                button type="submit" { (t("Got it")) }
            }
        }
    }
}

/// The forum index. Home passes its reading round, which the latest-post
/// links carry; `/boards` navigates live.
async fn board_list(cx: &Ctx, round: Option<i64>) -> WebResult<Html> {
    if cx.boards.is_empty() {
        return Ok(
            html! { p.muted { (t("There are no boards yet. An admin can create them under Admin → Boards.")) } },
        );
    }
    let latest = boards::latest_posts(&cx.app, &cx.me).await?;
    Ok(html! {
        table.forum-index aria-label=(t("Boards")) {
            thead { tr {
                th scope="col" { (t("Board")) }
                th scope="col" { (t("Latest post")) }
            } }
            tbody {
                @for board in &cx.boards {
                    tr data-nav-item {
                        th scope="row" {
                            a.name data-nav-open href={"/b/" (board.slug)} { (board.name) }
                            @if let Some(n) = cx.overview.unread_by_board.get(&board.id) {
                                " " span.count {
                                    (n)
                                    span.visually-hidden { " " (t("unread")) }
                                }
                            }
                            @if !board.description.is_empty() {
                                div.small.muted { (board.description) }
                            }
                        }
                        td {
                            @if let Some(last) = latest.get(&board.id) {
                                a href=(thread_href(last.thread_id, last.first_unread_id, round)) {
                                    (last.title)
                                }
                                div.small.muted {
                                    (last.author) " · "
                                    time datetime=(last.delivered_at) {
                                        (layout::when(crate::db::parse_ts(&last.delivered_at), cx.now, cx.tz()))
                                    }
                                }
                            } @else {
                                span.small.muted { (t("No posts to show")) }
                            }
                        }
                    }
                }
            }
        }
    })
}

#[derive(Deserialize)]
struct ReadList {
    listed: String,
}

async fn read_all(
    State(app): State<App>,
    Viewer(me): Viewer,
    req: axum::extract::Request,
) -> WebResult {
    use axum::extract::FromRequest;
    let count = posts::delivered_thread_count(&app).await?;
    // One decimal i64 and a URL-encoded comma (%2C) per row.
    let limit = "listed=".len() + count * (19 + 3);
    let (parts, body) = req.into_parts();
    if let Ok(body) = axum::body::to_bytes(body, limit).await
        && let Ok(axum::Form(ReadList { listed })) =
            axum::Form::from_request(axum::extract::Request::from_parts(parts, body.into()), &app)
                .await
        && let Ok(listed) = listed
            .split(',')
            .map(str::parse)
            .collect::<Result<Vec<i64>, _>>()
        && listed.len() <= count
        && posts::mark_listed_read(&app, &me, &listed).await?
    {
        return Ok(go("/", Some("Listed threads marked as read.")));
    }
    Ok(go_error(
        "/",
        "This list has expired. Reload the home page.",
    ))
}

async fn boards_index(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let index = board_list(&cx, None).await?;
    Ok(cx.page(
        t("Boards"),
        "boards",
        &flash,
        html! { h1 { (t("Boards")) } (index) },
    ))
}

#[derive(Deserialize)]
struct PageQuery {
    #[serde(default)]
    page: i64,
    notice: Option<String>,
    error: Option<String>,
}

async fn board(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(slug): Path<String>,
    Query(q): Query<PageQuery>,
) -> WebResult {
    let mut cx = Ctx::new(&app, me).await?;
    let b = boards::by_slug(&app, &slug).await?;
    cx.board_id = Some(b.id);
    let board_addr = email_tokens::board_address(&app, &cx.me, b.id).await?;
    let page = q.page.max(0);
    let (rows, more) = posts::board_threads(&app, &cx.me, b.id, page).await?;
    let mut drafts = std::collections::HashMap::new();
    for r in rows.iter().filter(|r| !r.thread.is_delivered()) {
        if let Some(id) = posts::first_post_id(&app, r.thread.id).await? {
            drafts.insert(r.thread.id, posts::get_post(&app, id).await?);
        }
    }
    let flash = Flash {
        notice: q.notice,
        error: q.error,
    };
    let crumbs = layout::crumbs(&[("/boards", t("Boards"))], &b.name);
    let body = html! {
        (crumbs)
        div.row {
            h1.grow { (b.name) }
            a.button.primary href={"/b/" (b.slug) "/new"} { (t("Start a thread")) }
        }
        @if !b.description.is_empty() { p.muted { (b.description) } }
        @if rows.is_empty() && page > 0 {
            p.muted { (t("There's nothing here.")) " " a href={"/b/" (b.slug)} { (t("To the newest threads")) } }
        } @else if rows.is_empty() { p.muted { (t("No threads yet. Start the first one?")) } }
        @if cx.me.classic() && !rows.is_empty() {
            (thread_table(&cx, &rows, &drafts))
        }
        @if !cx.me.classic() { ul.threads {
            @for r in &rows {
                li data-nav-item class=[r.unread().then_some("unread")] {
                    @match drafts.get(&r.thread.id) {
                        Some(p) if p.status == "draft" => {
                            a.title data-nav-open href={"/p/" (p.id) "/edit"} { (r.thread.title) } " " span.badge { (t("draft")) }
                        }
                        Some(_) => { a.title data-nav-open href={"/t/" (r.thread.id)} { (r.thread.title) } " " span.badge { (t("waiting")) } }
                        None => {
                            a.title data-nav-open href=(thread_href(r.thread.id, r.first_unread_id, None)) { (r.thread.title) }
                            (new_posts_badge(r.new_posts))
                            @if r.thread.is_locked() { " " span.badge { (t("closed")) } }
                            @match r.pref {
                                prefs::Mode::Muted => { " " span.badge { (t("muted")) } }
                                prefs::Mode::Followed => { " " span.badge { (t("following")) } }
                                prefs::Mode::Normal => {}
                            }
                        }
                    }
                    br;
                    span.small.muted {
                        @let started = crate::db::parse_ts(r.started_at.as_deref().unwrap_or(&r.thread.created_at));
                        (tf("Started by {}, {}", &[&r.started_by, &layout::when(started, cx.now, cx.tz())]))
                        @if let Some((a, at)) = &r.last_post {
                            " · " (tf("last post by {}, {}", &[a, &layout::when(crate::db::parse_ts(at), cx.now, cx.tz())]))
                        } @else if !r.thread.is_delivered() {
                            " · " (t("Not delivered yet"))
                        }
                    }
                }
            }
        } }
        nav.pager {
            @if page > 0 && !rows.is_empty() { a href={"/b/" (b.slug) "?page=" (page - 1)} { (t("← Newer")) } }
            @if more { a href={"/b/" (b.slug) "?page=" (page + 1)} { (t("Older →")) } }
        }
        @if !rows.is_empty() { (crumbs) }
        @if let Some(a) = &board_addr {
            p.small.muted.email-addr {
                (t("Start a thread by email:")) " " a href={"mailto:" (a)} { (a) } " "
                (tf("Send it from {}. The subject becomes the title. This address is yours alone.", &[&cx.me.email]))
            }
        }
    };
    Ok(cx.page(&b.name, "boards", &flash, body))
}

#[derive(Deserialize)]
struct ThreadQuery {
    quote: Option<i64>,
    notice: Option<String>,
    error: Option<String>,
    v: Option<String>,
}

// Opening a thread spends its read mark. Refuse speculative visits before
// serving the page or redirecting a permalink, since a redirect can lose
// the header. Never cache the refusal for the subsequent real visit.
fn reject_prefetch(headers: &HeaderMap) -> Option<Response> {
    let speculative = ["sec-purpose", "purpose"].iter().any(|name| {
        headers.get_all(*name).iter().any(|value| {
            value.to_str().is_ok_and(|s| {
                s.split([',', ';'])
                    .any(|token| token.trim().eq_ignore_ascii_case("prefetch"))
            })
        })
    });
    speculative
        .then(|| (StatusCode::FORBIDDEN, [(header::CACHE_CONTROL, "no-store")]).into_response())
}

async fn thread(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(q): Query<ThreadQuery>,
    headers: HeaderMap,
) -> WebResult {
    if let Some(response) = reject_prefetch(&headers) {
        return Ok(response);
    }
    let mut cx = Ctx::new(&app, me).await?;
    // A cutoff from the future (or nonsense) means live navigation.
    let newest = posts::newest_seq(&app).await?;
    cx.round = Round { v: q.v.clone() }.get().filter(|&v| v <= newest);
    let tp = posts::thread_page(&app, &cx.me, id).await?;
    cx.board_id = Some(tp.board.id);
    // The page that reads a thread doesn't count it as unread.
    cx.overview = posts::overview(&app, &cx.me).await?;
    // After this thread is marked read: where the round goes next.
    let next = match cx.round {
        Some(v) => Some(posts::round_next(&app, &cx.me, v, tp.thread.id).await?),
        None => None,
    };
    let round = cx.round;
    let pref = prefs::get(&app, &cx.me, tp.thread.id).await?;
    let note = notes::get(&app, tp.thread.id).await?;
    let may = notes::rights(&tp.thread, &note, &cx.me);
    let reply_addr = if tp.thread.is_delivered() {
        email_tokens::reply_address(&app, &cx.me, tp.thread.id).await?
    } else {
        None
    };
    if tp.posts.is_empty() && tp.waiting.is_empty() {
        // Only the author's own unsent first draft: that's edited elsewhere.
        if let Some(first) = tp.first_post_id {
            return Ok(Redirect::to(&with_v(&format!("/p/{first}/edit"), cx.round)).into_response());
        }
        return Err(AppError::NotFound.into());
    }
    let planned = layout::local_input(tp.draft.as_ref().and_then(Post::not_before), cx.tz());
    let mut reply_body = tp
        .draft
        .as_ref()
        .map(|d| d.body_md.clone())
        .unwrap_or_default();
    if let Some(qid) = q.quote
        && let Some(v) = tp
            .posts
            .iter()
            .find(|v| v.post.id == qid && v.post.status == "delivered")
    {
        reply_body.push_str(markdown::quote_gap(&reply_body));
        reply_body.push_str(&quotation(v, &v.post.body_md));
    }
    let saved = bookmarks::get(&app, &cx.me).await?;
    // Posts are offered "Move bookmark here" wherever the bookmark is; the
    // marker and the fold only care about one in this thread.
    let bookmark = saved
        .as_ref()
        .filter(|b| b.thread_id == tp.thread.id)
        .map(|b| b.post_id);
    let mut pc = cx.post_ctx(&tp.authors);
    let may_reply = tp.thread.is_delivered() && tp.thread.is_open_to(&cx.me);
    pc.may_reply = may_reply;
    pc.bookmark = saved.map(|b| b.post_id);
    let read_before = tp
        .first_unread_id
        .is_some_and(|f| tp.posts.first().is_some_and(|p| p.post.id != f));
    let flash = Flash {
        notice: q.notice,
        error: q.error,
    };
    // A long run of posts read before folds away, still in the page.
    let first_unread_at = tp
        .first_unread_id
        .and_then(|f| tp.posts.iter().position(|v| v.post.id == f));
    // Nor may the fold hide the bookmark.
    let bookmark_at = bookmark.and_then(|b| tp.posts.iter().position(|v| v.post.id == b));
    let keep_from = match (first_unread_at, bookmark_at) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let fold = crate::domain::reading::fold(tp.posts.len(), keep_from)
        .unwrap_or(tp.posts.len()..tp.posts.len());
    let show = |posts: &[posts::PostView]| {
        html! {
            @for v in posts {
                @if read_before && Some(v.post.id) == tp.first_unread_id {
                    div.divider id="new" { span { (t("New since your last visit")) } }
                } @else if Some(v.post.id) == bookmark {
                    div.divider.bookmark id="bookmark" { span { (t("You stopped here")) } }
                }
                (layout::post(v, &pc))
            }
        }
    };
    let board_href = format!("/b/{}", tp.board.slug);
    let crumbs = layout::crumbs(
        &[("/boards", t("Boards")), (&board_href, &tp.board.name)],
        &tp.thread.title,
    );
    let was = writing::version(tp.draft.as_ref().map(|d| (None, d.body_md.as_str())));
    let body = html! {
        (crumbs)
        div.row.title-row {
            h1.grow { (tp.thread.title) }
            @if tp.thread.is_delivered() { (pref_form(tp.thread.id, pref, round)) }
        }
        @if tp.thread.is_delivered() {
            p.small.print-link {
                @if may_reply { a href="#reply" { (t("Write a reply")) } " · " }
                a href={"/t/" (tp.thread.id) "/print"} { (t("Print view")) }
            }
        }
        (note_box(&cx.me, tp.thread.id, &note, may, round))
        @if cx.me.is_admin() && tp.thread.is_delivered() {
            details.menu.admin-thread {
                summary.small { (t("Admin: rename, move or close")) }
                div {
                    form.row method="post" action=(with_v(&format!("/t/{}/lock", tp.thread.id), round)) {
                        @if tp.thread.is_locked() {
                            input type="hidden" name="locked" value="0";
                            button type="submit" { (t("Reopen for replies")) }
                        } @else {
                            input type="hidden" name="locked" value="1";
                            button type="submit" { (t("Close to new replies")) }
                        }
                    }
                    form.row method="post" action=(with_v(&format!("/t/{}/admin", tp.thread.id), round)) {
                        input type="text" name="title" value=(tp.thread.title) maxlength="150" aria-label=(t("Title")) required;
                        select name="board_id" aria-label=(t("Board")) {
                            @for b in &cx.boards {
                                option value=(b.id) selected[b.id == tp.board.id] { (b.name) }
                            }
                        }
                        button type="submit" { (t("Save")) }
                    }
                }
            }
        }
        div.thread {
            (show(&tp.posts[..fold.start]))
            @if !fold.is_empty() {
                details.fold {
                    summary { (tf("Show {} earlier posts", &[&fold.len()])) }
                    (show(&tp.posts[fold.clone()]))
                }
            }
            (show(&tp.posts[fold.end..]))
            @for (v, eta) in &tp.waiting { (layout::waiting_post(v, *eta, &pc)) }
        }
        // Shown by the script beside a post whose quote didn't arrive.
        template #quote-failed {
            p.quote-failed role="alert" {
                (t("Couldn't get the quote. Your reply is as you left it.")) " "
                button.link type="button" { (t("Try again")) }
            }
        }
        @if let Some(next) = &next { (round_box(next, round)) }
        @if tp.thread.is_locked() {
            p.closed-note { (t("An admin closed this thread to new replies.")) }
        }
        @if may_reply {
            section #reply {
                h2 { (t("Reply")) }
                (layout::composer(&Composer {
                    action: &with_v(&format!("/t/{}/reply", tp.thread.id), round),
                    title: None,
                    body: &reply_body,
                    eta: cx.eta_label(),
                    status: "new",
                    autosave: true,
                    author: &cx.me,
                    switched: None,
                    send_at: &planned,
                    was: &was,
                    unsaved: false,
                }))
                @if let Some(a) = &reply_addr {
                    p.small.muted.email-addr {
                        (t("Or reply by email:")) " " a href={"mailto:" (a)} { (a) } " "
                        (tf("(private to you; send it from {})", &[&cx.me.email]))
                    }
                }
                @if let Some(d) = &tp.draft {
                    details.confirm {
                        summary.small { (t("Discard this draft")) }
                        form method="post" action=(with_v(&format!("/p/{}/discard", d.id), round)) { button.danger type="submit" { (t("Discard the draft and its images")) } }
                    }
                }
            }
        }
        (crumbs)
    };
    Ok(cx.page(&tp.thread.title, "boards", &flash, body))
}

/// The whole thread in one column, for paper or a PDF. Opening it marks
/// nothing read.
async fn thread_print(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let (thread, board, posts) = posts::thread_for_print(&app, &cx.me, id).await?;
    let tz = cx.tz();
    // Paper outlives "this year": every date carries its year.
    let date = |at: &str| {
        let d = crate::db::parse_ts(at);
        layout::when(d, d + chrono::Duration::days(400), tz)
    };
    let site = cx.settings.instance_name.clone();
    let body = html! {
        main.print {
            p.back { a href={"/t/" (thread.id)} { (t("Back to the thread")) } }
            header {
                p.small.muted { (site) " · " (board.name) }
                h1 { (thread.title) }
            }
            @for v in &posts {
                @if v.post.status == "deleted" {
                    article.post.deleted { p.muted { (tf("A post by {} was deleted.", &[&v.author_name])) } }
                } @else {
                    article.post {
                        header {
                            b.author { (v.author_name) }
                            @if let Some(at) = v.post.delivered_at.as_deref() { " · " span.muted { (date(at)) } }
                            @if v.post.edited_at.is_some() { " · " span.muted { (t("edited")) } }
                        }
                        div.body lang=(crate::i18n::content().code()) { (layout::render_body_in(&v.post.body_md, &format!("p{}", v.post.id))) }
                    }
                }
            }
        }
    };
    Ok(layout::print_page(&thread.title, &site, body).into_response())
}

/// The end of a thread in a reading round: on to the next unread thread up
/// to the round's cutoff, or the end of the list.
fn round_box(next: &posts::RoundNext, round: Option<i64>) -> Html {
    html! {
        nav.round aria-label=(t("Reading list")) {
            @match next {
                posts::RoundNext::Next(u) => {
                    span.muted { (t("Next unread:")) } " "
                    a href=(thread_href(u.thread.id, Some(u.first_unread.post.id), round)) { (u.thread.title) }
                }
                posts::RoundNext::Done { more } => {
                    p { (t("You've gone through the reading list.")) }
                    @if *more {
                        p { (t("New posts have arrived.")) " " a href="/" { (t("Show new posts")) } }
                    }
                }
            }
        }
    }
}

/// The thread note, if the viewer may see it, and its form, if they may
/// edit it.
fn note_box(
    me: &crate::service::members::Member,
    thread_id: i64,
    note: &notes::Note,
    may: notes::Rights,
    round: Option<i64>,
) -> Html {
    let lang = crate::i18n::content().code();
    html! {
        @if may.see {
            aside.thread-note aria-label=(t("Thread note")) {
                div.body lang=(lang) { (layout::render_body_in(&note.body_md, &format!("n{thread_id}"))) }
                @if !note.visible {
                    p.small.muted {
                        @if may.reveal { (t("Only you can see this note until you make it visible.")) }
                        @else { (t("Hidden from others by the thread's starter.")) }
                    }
                }
            }
        }
        @if may.edit {
            details.menu.note-edit {
                summary.small {
                    @if note.body_md.is_empty() { (t("Add a thread note")) } @else { (t("Edit the thread note")) }
                }
                form.stack data-guard method="post" action=(layout::as_me(&with_v(&format!("/t/{thread_id}/note"), round), me)) {
                    textarea name="note" rows="5" maxlength="2000" lang=(lang) aria-label=(t("Thread note")) { (note.body_md) }
                    p.small.muted { (t("A short summary at the top of the thread: decisions so far, dates, links. Markdown works. Leave it empty to remove the note.")) }
                    @if may.reveal {
                        label.check { input type="checkbox" name="visible" checked[note.visible]; " " (t("Show the note to everyone")) }
                    } @else if note.visible {
                        label.check { input type="checkbox" name="visible" checked; " " (t("Keep the note visible")) }
                    }
                    div { button type="submit" { (t("Save the note")) } }
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct NoteForm {
    #[serde(default)]
    note: String,
    visible: Option<String>,
}

async fn thread_note(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
    axum::Form(f): axum::Form<NoteForm>,
) -> WebResult {
    let top = with_v(&format!("/t/{id}"), r.get());
    match notes::save(&app, &me, id, &f.note, f.visible.is_some(), app.now()).await {
        Ok(()) => Ok(go(
            &back_in(&app, &me, id, "", r.get()).await?,
            Some("Thread note saved."),
        )),
        Err(AppError::Invalid(m)) => Ok(go_error(&top, &m)),
        Err(e) => Err(e.into()),
    }
}

fn pref_form(thread_id: i64, pref: prefs::Mode, round: Option<i64>) -> Html {
    let opt = |m: prefs::Mode, label: &str, hint: &str| {
        html! {
            button type="submit" name="mode" value=(m.as_str()) class=[(pref == m).then_some("on")] title=(hint) aria-pressed=(pref == m) { (label) }
        }
    };
    html! {
        form.segmented method="post" action=(with_v(&format!("/t/{thread_id}/pref"), round)) {
            (opt(prefs::Mode::Normal, t("Normal"), t("On Home and in your digest")))
            (opt(prefs::Mode::Followed, t("Follow"), t("Email me after each delivery in this thread")))
            (opt(prefs::Mode::Muted, t("Mute"), t("Keep this thread off Home and out of the digest")))
        }
    }
}

#[derive(Deserialize)]
struct PrefForm {
    mode: String,
}

async fn thread_pref(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
    axum::Form(f): axum::Form<PrefForm>,
) -> WebResult {
    let mode = prefs::Mode::parse(&f.mode).ok_or(AppError::Invalid("Unknown choice.".into()))?;
    prefs::set(&app, &me, id, mode).await?;
    let to = back_in(&app, &me, id, "", r.get()).await?;
    Ok(match mode {
        prefs::Mode::Normal => go(&to, Some("This thread is back to normal.")),
        prefs::Mode::Followed => go(
            &to,
            Some(
                "Following: you'll get an email after each delivery in this thread, and it stays out of your digest.",
            ),
        ),
        prefs::Mode::Muted => go(
            &to,
            Some(
                "Muted: this thread stays off Home and out of your digest. You can still open it from its board.",
            ),
        ),
    })
}

#[derive(Deserialize)]
struct ThreadAdminForm {
    title: String,
    board_id: i64,
}

async fn thread_admin(
    State(app): State<App>,
    super::Admin(me): super::Admin,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
    axum::Form(f): axum::Form<ThreadAdminForm>,
) -> WebResult {
    let top = with_v(&format!("/t/{id}"), r.get());
    match posts::admin_update_thread(&app, &me, id, &f.title, f.board_id).await {
        Ok(()) => Ok(go(
            &back_in(&app, &me, id, "", r.get()).await?,
            Some("Thread updated."),
        )),
        Err(AppError::Invalid(e)) => Ok(go_error(&top, &e)),
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
struct LockForm {
    locked: u8,
}

async fn thread_lock(
    State(app): State<App>,
    super::Admin(me): super::Admin,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
    axum::Form(f): axum::Form<LockForm>,
) -> WebResult {
    let top = with_v(&format!("/t/{id}"), r.get());
    let locked = f.locked == 1;
    match crate::service::moderation::set_locked(&app, &me, id, locked).await {
        Ok(()) => Ok(go(
            &back_in(&app, &me, id, "", r.get()).await?,
            Some(if locked {
                "Thread closed to new replies."
            } else {
                "Thread reopened."
            }),
        )),
        Err(AppError::Invalid(e)) => Ok(go_error(&top, &e)),
        Err(e) => Err(e.into()),
    }
}

/// The post a report would be about: delivered, and someone else's.
async fn reportable(
    app: &App,
    me: &crate::service::members::Member,
    id: i64,
) -> Result<(Post, posts::Thread, crate::service::members::Member), WebError> {
    let p = posts::get_post(app, id).await?;
    if p.status != "delivered" || p.author_id == me.id {
        return Err(AppError::NotFound.into());
    }
    let t = posts::get_thread(app, p.thread_id).await?;
    let author = members::get(app, p.author_id).await?;
    Ok((p, t, author))
}

fn report_form(
    me: &crate::service::members::Member,
    p: &Post,
    th: &posts::Thread,
    author: &crate::service::members::Member,
    reason: &str,
    round: Option<i64>,
) -> Html {
    let name = author.display_name.as_str();
    let back = with_v(&format!("/t/{}#p-{}", p.thread_id, p.id), round);
    // Drawn for this account: sent from another after a switch, it's refused.
    let action = layout::as_me(&with_v(&format!("/p/{}/report", p.id), round), me);
    html! {
        (layout::crumbs(&[(&with_v(&format!("/t/{}", th.id), round), &th.title)], t("Report a post")))
        h1 { (t("Report a post")) }
        p { (tf("A post by {} in the thread “{}”.", &[&name, &th.title])) " " a href=(back) { (t("Show the post")) } }
        p.small.muted {
            @if author.is_admin() {
                (tf("Only the admins see the report and who sent it. {} is an admin, so they can see it too under Admin → Reports, but they aren't emailed about it.", &[&name]))
            } @else {
                // The same for everyone: who else is an admin is a secret.
                (t("Only the admins see the report and who sent it. If the writer is also one of them, they can see it too, but nobody emails them about it."))
            }
        }
        form.stack method="post" action=(action) {
            label { (t("What is wrong?")) " " span.hint { (t("a sentence or two is enough")) }
                textarea name="reason" rows="4" required maxlength=(reports::MAX_REASON) { (reason) } }
            div.row {
                button.primary type="submit" { (t("Send to the admins")) }
                a href=(back) { (t("Cancel")) }
            }
        }
    }
}

async fn report_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(flash): Query<Flash>,
    Query(r): Query<Round>,
) -> WebResult {
    let (p, th, author) = reportable(&app, &me, id).await?;
    let cx = Ctx::new(&app, me).await?;
    let body = report_form(&cx.me, &p, &th, &author, "", r.get());
    Ok(cx.page(t("Report a post"), "boards", &flash, body))
}

#[derive(Deserialize)]
struct ReportForm {
    #[serde(default)]
    reason: String,
}

async fn report_send(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
    Form(f): Form<ReportForm>,
) -> WebResult {
    let round = r.get();
    let (p, th, author) = reportable(&app, &me, id).await?;
    match reports::report(&app, &me, id, &f.reason, app.now()).await {
        Ok(()) => Ok(go(
            &back_in(&app, &me, p.thread_id, &at_post(p.id), round).await?,
            Some("Thank you. The admins have been told."),
        )),
        Err(AppError::Invalid(m)) => {
            // Keep what was typed.
            let cx = Ctx::new(&app, me).await?;
            let flash = Flash {
                notice: None,
                error: Some(m),
            };
            let body = report_form(&cx.me, &p, &th, &author, &f.reason, round);
            let mut r = cx.page(t("Report a post"), "boards", &flash, body);
            *r.status_mut() = StatusCode::BAD_REQUEST;
            Ok(r)
        }
        Err(e) => Err(e.into()),
    }
}

async fn permalink(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> WebResult {
    if let Some(response) = reject_prefetch(&headers) {
        return Ok(response);
    }

    let p = posts::get_post(&app, id).await?;
    let t = posts::get_thread(&app, p.thread_id).await?;
    if !(p.status == "delivered" || p.status == "deleted" || p.author_id == me.id)
        || !t.visible_to(&me)
    {
        return Err(AppError::NotFound.into());
    }
    Ok(Redirect::to(&format!("/t/{}#p-{}", p.thread_id, p.id)).into_response())
}

/// `text`, from the post `v`, as a quotation in the language of the forum's
/// posts: it becomes part of one.
fn quotation(v: &posts::PostView, text: &str) -> String {
    let wrote = i18n::tr(i18n::content(), "{} wrote:");
    markdown::quote(&v.author_name, wrote, text, v.post.id)
}

/// Quotations for the reply box, as Markdown. The script adds them to a reply
/// being written without leaving the page. Reading one changes nothing: no
/// read mark moves.
async fn quote(State(app): State<App>, Viewer(me): Viewer, Path(id): Path<i64>) -> WebResult {
    let v = posts::quotable(&app, &me, id).await?;
    Ok(markdown_text(quotation(&v, &v.post.body_md)))
}

#[derive(Deserialize)]
struct QuotePart {
    text: String,
    /// Some of it was in a spoiler: this is the spoiler's name.
    spoiler: Option<String>,
}

/// The same for the part a reader selected. A POST only because a selection
/// can be longer than an address.
async fn quote_part(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Form(f): Form<QuotePart>,
) -> WebResult {
    let v = posts::quotable(&app, &me, id).await?;
    let text = match &f.spoiler {
        Some(title) => markdown::hide(title, &f.text),
        None => f.text,
    };
    Ok(markdown_text(quotation(&v, &text)))
}

fn markdown_text(md: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/markdown; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        md,
    )
        .into_response()
}

async fn bookmark_set(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
) -> WebResult {
    bookmarks::set(&app, &me, id, app.now()).await?;
    Ok(go(
        "/",
        Some("Bookmark saved. It's here on Home when you come back."),
    ))
}

async fn bookmark_clear(State(app): State<App>, Viewer(me): Viewer) -> WebResult {
    bookmarks::clear(&app, &me).await?;
    Ok(go("/", Some("Bookmark removed.")))
}

async fn mine(State(app): State<App>, Viewer(me): Viewer, Query(flash): Query<Flash>) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let q = posts::my_queue(&app, &cx.me).await?;
    let (waiting, drafts): (Vec<_>, Vec<_>) = q.iter().partition(|x| x.post.status == "waiting");
    let row = |x: &posts::Queued| {
        html! {
            li data-nav-item {
                a data-nav-open href={"/p/" (x.post.id) "/edit"} { (x.thread.title) }
                span.small.muted { " " (tf("in {}", &[&x.board.name])) }
                @if let Some(eta) = x.eta { " " span.badge { (tf("delivered at {}", &[&layout::slot_label(eta, cx.now, cx.tz())])) } }
                @let ex = layout::excerpt(&x.post.body_md, 140);
                @if !ex.is_empty() { br; span.small { (ex) } }
            }
        }
    };
    let body = html! {
        h1 { (t("Your drafts and waiting posts")) }
        h2 { (t("Waiting for delivery")) }
        @if waiting.is_empty() { p.muted { (t("Nothing is waiting.")) } }
        ul.queue { @for x in &waiting { (row(x)) } }
        p.muted.small { (t("Waiting posts can still be edited or withdrawn until they're delivered.")) }
        h2 { (t("Drafts")) }
        @if drafts.is_empty() { p.muted { (t("No drafts.")) } }
        ul.queue { @for x in &drafts { (row(x)) } }
    };
    Ok(cx.page(t("Yours"), "mine", &flash, body))
}

// ---------------------------------------------------------------- writing

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Send,
    Draft,
    Save,
    Upload,
    /// The script saves the draft now and then.
    Autosave,
    /// The script adds an image and puts it in the text itself.
    Attach,
}

impl Act {
    /// Asked for by the script, which reads the answer; there is no page.
    fn quiet(self) -> bool {
        matches!(self, Act::Autosave | Act::Attach)
    }
}

fn act(f: &MultiForm) -> Act {
    match f.get("action") {
        "upload" => Act::Upload,
        "autosave" => Act::Autosave,
        "attach" => Act::Attach,
        // Without JavaScript, a chosen image arrives with whichever button
        // was pressed. Add it and keep the post as a draft to check, rather
        // than send without it or drop it.
        _ if f.file.is_some() => Act::Upload,
        "send" => Act::Send,
        "save" => Act::Save,
        _ => Act::Draft,
    }
}

/// The form's "send later" time, if one was given.
fn later(cx: &Ctx, f: &MultiForm) -> Result<Option<chrono::DateTime<chrono::Utc>>, String> {
    match f.get("send_at").trim() {
        "" => Ok(None),
        v => crate::domain::schedule::parse_local(v, cx.tz()).map(Some),
    }
}

/// Saves the form's "send later" time with a draft that isn't being sent,
/// so it's there when the draft is opened again. A time that doesn't parse
/// changes nothing; sending says what's wrong with it.
async fn keep_plan(app: &App, cx: &Ctx, post_id: i64, f: &MultiForm) -> Result<(), AppError> {
    if let Ok(nb) = later(cx, f) {
        posts::plan(app, &cx.me, post_id, nb).await?;
    }
    Ok(())
}

/// The notice after adding an image: a member who pressed Send learns
/// that the post still waits for them.
fn image_notice(f: &MultiForm, usual: &'static str) -> &'static str {
    if f.get("action") == "send" {
        "Image added. Check your post, then press Send."
    } else {
        usual
    }
}

/// Whether a post isn't there any more: its author can have discarded it on
/// another page while its image was worked on.
async fn is_gone(app: &App, post_id: i64) -> Result<bool, AppError> {
    match posts::get_post(app, post_id).await {
        Ok(p) => Ok(p.status == "deleted"),
        Err(AppError::NotFound) => Ok(true),
        Err(e) => Err(e),
    }
}

/// Stores the form's image for a post and returns the Markdown that shows it.
async fn store_image(
    app: &App,
    cx_me: &crate::service::members::Member,
    post: &Post,
    f: &MultiForm,
) -> Result<String, AppError> {
    let Some(bytes) = f.file.clone() else {
        return Err(AppError::Invalid(
            "Choose an image file first, then press Upload.".into(),
        ));
    };
    let u = uploads::store(
        app,
        cx_me,
        Some(post.id),
        bytes,
        Kind::Post {
            full_quality: f.checked("full_quality"),
        },
        app.now(),
    )
    .await?;
    Ok(format!("![](/uploads/{})", u.id))
}

/// Stores the form's image and adds it to the end of the post. That can take
/// a while, so it goes to the text as it's stored by then: more may have been
/// written meanwhile.
async fn add_image(
    app: &App,
    cx: &Ctx,
    post: &Post,
    f: &MultiForm,
    pages: tokio::sync::MutexGuard<'_, Pages>,
) -> Result<(), AppError> {
    // Nobody else's writing waits for the image.
    drop(pages);
    let image = store_image(app, &cx.me, post, f).await?;
    let mut pages = app.pages.lock().await;
    let now = posts::get_post(app, post.id).await?;
    if post.status == "draft" && now.status != "draft" {
        return Err(AppError::Invalid(
            "The post was sent while the image was being added, so the image was left out.".into(),
        ));
    }
    let base = now.body_md.trim_end();
    let gap = if base.is_empty() { "" } else { "\n\n" };
    let body = format!("{base}{gap}{image}\n");
    posts::edit(app, &cx.me, post.id, None, &body, app.now()).await?;
    // The page that sent the image is drawn again with it. If it's opened
    // once more with Back, its text is the older one.
    pages.forget(post.id);
    Ok(())
}

/// The stand-in for the title of a draft that has none yet, in either
/// language, or nothing at all. It must never be published.
fn untitled(title: &str) -> bool {
    let title = title.trim();
    title.is_empty()
        || Lang::ALL
            .iter()
            .any(|l| i18n::tr(*l, "Untitled draft") == title)
}

/// Whether the form holds just what is stored. It's compared as it would be
/// stored; older posts and titles may have letters in two pieces, which are
/// put together only when they're saved again.
fn same_text(f: &MultiForm, title: Option<&str>, body: &str) -> bool {
    use crate::domain::text;
    let same_title = match (title, f.fields.get("title")) {
        (Some(stored), Some(sent)) => {
            text::title(sent).is_ok_and(|s| s == text::composed(stored))
                || (untitled(sent) && untitled(stored))
        }
        _ => true,
    };
    same_title
        && text::body(f.get("body"), false).is_ok_and(|b| b == text::composed(body.trim_end()))
}

/// Throws away the draft that was only started for an image, when the image
/// couldn't be added. Not if the draft has been written in since then, or got
/// another image: it's a draft like any other by now.
async fn undo_draft(app: &App, cx: &Ctx, post_id: i64, write: u64) -> Result<(), AppError> {
    let pages = app.pages.lock().await;
    let draft = posts::get_post(app, post_id).await;
    if draft.is_ok_and(|p| p.status == "draft")
        && pages.untouched(post_id, write)
        && uploads::of_posts(app, &[post_id]).await?.is_empty()
    {
        posts::discard_draft(app, &cx.me, post_id).await?;
    }
    Ok(())
}

/// Whether this is an autosave that something later from its own page got
/// ahead of. There is nothing to save, and nothing to tell the writer.
fn overtaken(pages: &Pages, f: &MultiForm, a: Act) -> bool {
    a == Act::Autosave && pages.is_late(f.get("page"), f.get("turn"))
}

/// Whether the text was changed after the form was drawn, by anything but
/// the form's own page (see `service::writing`).
fn outdated(pages: &Pages, f: &MultiForm, stored: Option<(&Post, Option<&str>)>) -> bool {
    // A page opened before the server knew to ask.
    let Some(was) = f.fields.get("was") else {
        return false;
    };
    let page = f.get("page");
    match (stored, pages.post_of(page)) {
        (Some((p, title)), _) => {
            *was != writing::version(Some((title, &p.body_md)))
                && !same_text(f, title, &p.body_md)
                && !pages.is_last(page, p.id)
        }
        // This page's draft is gone. If the page wrote in it last, it also
        // sent it, and what comes now was written after that.
        (None, Some(gone)) => !pages.is_last(page, gone),
        (None, None) => *was != writing::version(None),
    }
}

/// The post the form's page has written already, if any: the answer to an
/// autosave can get lost, and a button can be clicked twice.
async fn written_by_page(app: &App, cx: &Ctx, pages: &Pages, f: &MultiForm) -> Option<Post> {
    let p = posts::get_post(app, pages.post_of(f.get("page"))?)
        .await
        .ok()?;
    (p.author_id == cx.me.id).then_some(p)
}

fn is_sent(p: &Post) -> bool {
    matches!(p.status.as_str(), "waiting" | "delivered")
}

/// The answer to the second click on Send: the same as to the first.
async fn sent_already(app: &App, cx: &Ctx, p: &Post, place: &str, round: Option<i64>) -> WebResult {
    let notice = match posts::waiting_eta(app, &cx.me, p).await? {
        Some(eta) => cx.sent_notice(eta),
        None => t("Posted.").to_string(),
    };
    let to = back_in(app, &cx.me, p.thread_id, place, round).await?;
    Ok(go(&to, Some(&notice)))
}

/// Tells the script that nothing was saved, since the text has changed
/// somewhere else.
fn not_saved() -> Response {
    StatusCode::CONFLICT.into_response()
}

/// Tells the script what became of its image.
fn image_answer(r: Result<String, AppError>, saved: [(&str, String); 2]) -> WebResult {
    Ok(match r {
        Ok(image) => (saved, image).into_response(),
        Err(AppError::Invalid(m)) => (StatusCode::BAD_REQUEST, i18n::msg(&m)).into_response(),
        Err(e) => return Err(e.into()),
    })
}

/// The writing page when the text was changed somewhere else after it was
/// opened. What was written here stays in the box, with what is stored below
/// it; the next press of a button is made knowing both.
fn both_texts(
    cx: &Ctx,
    heading: &str,
    c: Composer<'_>,
    stored: Option<(Option<&str>, &str)>,
) -> Response {
    let why = match (stored, c.status) {
        (None, _) => {
            "The draft on this page was sent or discarded after you opened it, so nothing was saved. If you still want the text below, send or save it again."
        }
        (_, "waiting" | "delivered") => {
            "This was sent or changed after you opened this page, so nothing was saved. Both versions are below. Saving yours replaces the other."
        }
        _ => {
            "This draft was changed on another page after you opened this one, so nothing was saved. Both versions are below. Saving or sending yours replaces the other."
        }
    };
    let flash = Flash {
        notice: None,
        error: Some(why.to_string()),
    };
    let body = html! {
        h1 { (heading) }
        (layout::composer(&c))
        @if let Some((title, stored)) = stored {
            section.stored-text {
                h2 { (t("The version that is saved now")) }
                @if let Some(title) = title {
                    input type="text" readonly value=(title) lang=(i18n::content().code()) aria-label=(t("Title"));
                }
                textarea readonly rows="14" lang=(i18n::content().code()) aria-label=(t("The version that is saved now")) { (stored) }
            }
        }
    };
    let mut r = cx.page(heading, "boards", &flash, body);
    *r.status_mut() = StatusCode::CONFLICT;
    r
}

/// Whether a writing form was opened under another account than the one
/// sending it (see `alter_egos`). Nothing may be saved then, not even a
/// draft: it would go out under the wrong name.
fn written_as_another(f: &MultiForm, me: &crate::service::members::Member) -> bool {
    f.fields.get("as").is_some_and(|v| *v != me.id.to_string())
}

/// The account a writer chose to continue as, on a form given back after a
/// switch. It's named, so a second switch can't redirect the choice.
fn continue_as(f: &MultiForm) -> Option<i64> {
    f.get("action").strip_prefix("continue-")?.parse().ok()
}

/// The answer to a new post written under another account, or to the choice
/// that follows; `None` when the form is simply its sender's. Saves nothing.
/// The form stays its author's, without autosave, until the writer chooses
/// the account they're using now.
async fn after_switch(
    app: &App,
    cx: &Ctx,
    f: &MultiForm,
    heading: &str,
    action: &str,
    title: Option<&str>,
) -> WebResult<Option<Response>> {
    let choice = continue_as(f);
    if choice.is_none() && !written_as_another(f, &cx.me) {
        return Ok(None);
    }
    let chosen = choice == Some(cx.me.id);
    let author = if chosen {
        cx.me.clone()
    } else {
        form_author(app, f).await?
    };
    let c = Composer {
        action,
        title,
        body: f.get("body"),
        eta: cx.eta_label(),
        status: "new",
        autosave: chosen,
        author: &author,
        switched: (!chosen).then_some(&cx.me),
        send_at: f.get("send_at"),
        was: if chosen { "new" } else { f.get("was") },
        unsaved: true,
    };
    if chosen {
        let flash = Flash {
            notice: Some(tf(
                "You're writing as {} now. Nothing has been saved or sent yet.",
                &[&cx.me.display_name],
            )),
            error: None,
        };
        let body = html! { h1 { (heading) } (layout::composer(&c)) };
        return Ok(Some(cx.page(heading, "boards", &flash, body)));
    }
    let why = tf(
        "You've switched accounts since you opened this page, so nothing was saved. This was written as {}, and you're now {}. Switch back in another tab and send it again, or continue under the new name.",
        &[&author.display_name, &cx.me.display_name],
    );
    Ok(Some(compose_again(cx, heading, c, &why)))
}

/// The member a writing form was drawn for.
async fn form_author(app: &App, f: &MultiForm) -> WebResult<crate::service::members::Member> {
    let id = f.get("as").parse().map_err(|_| AppError::NotFound)?;
    Ok(crate::service::members::get(app, id).await?)
}

fn saved_silently() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// The writing page again, with what was typed and what went wrong.
fn compose_again(cx: &Ctx, heading: &str, c: Composer<'_>, error: &str) -> Response {
    let flash = Flash {
        notice: None,
        error: Some(error.to_string()),
    };
    let mut r = cx.page(
        heading,
        "boards",
        &flash,
        html! { h1 { (heading) } (layout::composer(&c)) },
    );
    *r.status_mut() = StatusCode::BAD_REQUEST;
    r
}

async fn new_thread_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(slug): Path<String>,
    Query(flash): Query<Flash>,
) -> WebResult {
    let mut cx = Ctx::new(&app, me).await?;
    let b = boards::by_slug(&app, &slug).await?;
    cx.board_id = Some(b.id);
    let body = html! {
        (layout::crumbs(&[("/boards", t("Boards")), (&format!("/b/{}", b.slug), &b.name)], t("Start a thread")))
        h1 { (t("Start a thread")) }
        (layout::composer(&Composer {
            action: &format!("/b/{}/new", b.slug),
            title: Some(""),
            body: &b.template,
            eta: cx.eta_label(),
            status: "new",
            autosave: true,
            author: &cx.me,
            switched: None,
            send_at: "",
            was: "new",
            unsaved: false,
        }))
    };
    Ok(cx.page(t("Start a thread"), "boards", &flash, body))
}

async fn new_thread(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(slug): Path<String>,
    mp: Multipart,
) -> WebResult {
    let f = MultiForm::read(mp).await?;
    let b = boards::by_slug(&app, &slug).await?;
    let a = act(&f);
    let (title, body) = (f.get("title"), f.get("body"));
    if a == Act::Autosave && title.trim().is_empty() && body.trim().is_empty() {
        return Ok(saved_silently());
    }
    let cx = Ctx::new(&app, me).await?;
    let action = format!("/b/{}/new", b.slug);
    let again = |msg: &str| {
        compose_again(
            &cx,
            t("Start a thread"),
            Composer {
                action: &action,
                title: Some(title),
                body,
                eta: cx.eta_label(),
                status: "new",
                autosave: true,
                author: &cx.me,
                switched: None,
                send_at: f.get("send_at"),
                was: "new",
                unsaved: true,
            },
            msg,
        )
    };
    if let Some(r) = after_switch(&app, &cx, &f, t("Start a thread"), &action, Some(title)).await? {
        return Ok(r);
    }
    if a == Act::Send && untitled(title) {
        return Ok(again("The thread needs a title."));
    }
    let title = if untitled(title) {
        t("Untitled draft")
    } else {
        title
    };
    // A post sent for later starts as a draft and is then sent with its
    // time; the time is checked first, so a bad one leaves nothing behind.
    let later = match later(&cx, &f) {
        Ok(Some(nb)) if a == Act::Send => match posts::check_schedule(nb, cx.now) {
            Ok(()) => Some(nb),
            Err(AppError::Invalid(m)) => return Ok(again(&m)),
            Err(e) => return Err(e.into()),
        },
        Ok(_) => None,
        Err(m) if a == Act::Send => return Ok(again(&m)),
        Err(_) => None,
    };
    let mut pages = app.pages.lock().await;
    if overtaken(&pages, &f, a) {
        return Ok(saved_silently());
    }
    let written = written_by_page(&app, &cx, &pages, &f).await;
    if let Some(p) = written.as_ref().filter(|p| a == Act::Send && is_sent(p)) {
        let th = posts::get_thread(&app, p.thread_id).await?;
        if same_text(&f, Some(&th.title), &p.body_md) {
            return sent_already(&app, &cx, p, "", None).await;
        }
    }
    let draft = written.filter(|p| p.status == "draft" && pages.is_last(f.get("page"), p.id));
    let is_new = draft.is_none();
    let send_now = a == Act::Send && later.is_none() && is_new;
    let stored = match draft {
        Some(d) => match posts::edit(&app, &cx.me, d.id, Some(title), body, cx.now).await {
            Ok(p) => posts::get_thread(&app, p.thread_id).await.map(|th| (th, p)),
            Err(e) => Err(e),
        },
        None => posts::new_thread(&app, &cx.me, b.id, title, body, send_now, cx.now).await,
    };
    let (thread, post) = match stored {
        Ok(x) => x,
        Err(AppError::Invalid(m)) => return Ok(again(&m)),
        Err(e) => return Err(e.into()),
    };
    let write = pages.wrote(f.get("page"), f.get("turn"), post.id);
    // Before sending too: if the send is refused, the draft keeps its time.
    keep_plan(&app, &cx, post.id, &f).await?;
    let edit_url = format!("/p/{}/edit", post.id);
    let saved = [
        ("x-edit-url", edit_url.clone()),
        (
            "x-was",
            writing::version(Some((Some(&thread.title), &post.body_md))),
        ),
    ];
    Ok(match a {
        Act::Autosave => (saved, StatusCode::NO_CONTENT).into_response(),
        Act::Attach => {
            drop(pages);
            let image = store_image(&app, &cx.me, &post, &f).await;
            if image.is_err() && is_new {
                undo_draft(&app, &cx, post.id, write).await?;
            }
            image_answer(image, saved)?
        }
        Act::Send => {
            let eta = if send_now {
                posts::delivery_eta(&app, &cx.me, cx.now).await?
            } else {
                match posts::send_at(&app, &cx.me, post.id, later, cx.now).await {
                    Ok(eta) => eta,
                    Err(AppError::Invalid(m)) => {
                        return Ok(go_error(&edit_url, &format!("{m} Your draft is saved.")));
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            go(&format!("/t/{}", thread.id), Some(&cx.sent_notice(eta)))
        }
        Act::Upload => match add_image(&app, &cx, &post, &f, pages).await {
            Ok(()) => go(
                &format!("{edit_url}#compose"),
                Some(image_notice(&f, "Image added. Your draft is saved.")),
            ),
            Err(AppError::Invalid(m)) if is_gone(&app, post.id).await? => go_error("/mine", &m),
            Err(AppError::Invalid(m)) => go_error(&edit_url, &format!("{m} Your draft is saved.")),
            Err(e) => return Err(e.into()),
        },
        Act::Draft | Act::Save => go(&edit_url, Some("Draft saved. You'll find it under Yours.")),
    })
}

async fn reply(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
    mp: Multipart,
) -> WebResult {
    let f = MultiForm::read(mp).await?;
    let a = act(&f);
    let body = f.get("body");
    let thread = posts::get_thread(&app, id).await?;
    if !thread.visible_to(&me) {
        return Err(AppError::NotFound.into());
    }
    if a == Act::Autosave
        && body.trim().is_empty()
        && !written_as_another(&f, &me)
        && posts::reply_draft(&app, &me, id).await?.is_none()
    {
        return Ok(saved_silently());
    }
    let cx = Ctx::new(&app, me).await?;
    let round = r.get();
    // Every way back keeps the round's cutoff: `back` before its fragment.
    let back_to = |frag: &str| with_v(&format!("/t/{id}{frag}"), round);
    let action = with_v(&format!("/t/{id}/reply"), round);
    if let Some(r) = after_switch(&app, &cx, &f, t("Reply"), &action, None).await? {
        return Ok(r);
    }
    let mut pages = app.pages.lock().await;
    if overtaken(&pages, &f, a) {
        return Ok(saved_silently());
    }
    if a == Act::Send
        && let Some(p) = written_by_page(&app, &cx, &pages, &f).await
        && is_sent(&p)
        && p.thread_id == id
        && same_text(&f, None, &p.body_md)
    {
        return sent_already(&app, &cx, &p, &at_post(p.id), round).await;
    }
    let stored = posts::reply_draft(&app, &cx.me, id).await?;
    let was = writing::version(stored.as_ref().map(|p| (None, p.body_md.as_str())));
    let given_back = Composer {
        action: &action,
        title: None,
        body,
        eta: cx.eta_label(),
        status: "new",
        autosave: false,
        author: &cx.me,
        switched: None,
        send_at: f.get("send_at"),
        was: &was,
        unsaved: true,
    };
    // An image alone changes no text, unless it has to start the draft.
    let writes = a != Act::Attach || stored.is_none();
    if writes && outdated(&pages, &f, stored.as_ref().map(|p| (p, None))) {
        return Ok(if a.quiet() {
            not_saved()
        } else {
            let stored = stored.as_ref().map(|p| (None, p.body_md.as_str()));
            both_texts(&cx, t("Reply"), given_back, stored)
        });
    }
    let is_new = stored.is_none();
    let mut started = None;
    let draft = match stored {
        // The script has saved the text already; this is only the image.
        Some(d) if a == Act::Attach => d,
        _ => match posts::save_reply(&app, &cx.me, id, body, cx.now).await {
            Ok(d) => d,
            Err(AppError::Invalid(m)) => {
                return Ok(compose_again(&cx, t("Reply"), given_back, &m));
            }
            Err(e) => return Err(e.into()),
        },
    };
    if writes {
        let write = pages.wrote(f.get("page"), f.get("turn"), draft.id);
        started = is_new.then_some(write);
        // Before sending too: if the send is refused, the draft keeps its time.
        keep_plan(&app, &cx, draft.id, &f).await?;
    }
    let saved = [
        ("x-edit-url", String::new()),
        (
            "x-was",
            // Only for text that came from this page: with the name of a
            // newer one, the page could save its older text over it.
            if writes {
                writing::version(Some((None, draft.body_md.as_str())))
            } else {
                String::new()
            },
        ),
    ];
    Ok(match a {
        Act::Autosave => (saved, StatusCode::NO_CONTENT).into_response(),
        Act::Attach => {
            drop(pages);
            let image = store_image(&app, &cx.me, &draft, &f).await;
            if let (Err(_), Some(write)) = (&image, started) {
                undo_draft(&app, &cx, draft.id, write).await?;
            }
            image_answer(image, saved)?
        }
        Act::Draft | Act::Save => go(
            &back_in(&app, &cx.me, id, "#reply", round).await?,
            Some("Draft saved."),
        ),
        Act::Upload => match add_image(&app, &cx, &draft, &f, pages).await {
            Ok(()) => go(
                &back_to("#reply"),
                Some(image_notice(&f, "Image added. Your draft is saved.")),
            ),
            Err(AppError::Invalid(m)) if is_gone(&app, draft.id).await? => {
                go_error(&back_to("#reply"), &m)
            }
            Err(AppError::Invalid(m)) => {
                go_error(&back_to("#reply"), &format!("{m} Your draft is saved."))
            }
            Err(e) => return Err(e.into()),
        },
        Act::Send => {
            let sent = match later(&cx, &f) {
                Ok(nb) => posts::send_at(&app, &cx.me, draft.id, nb, cx.now).await,
                Err(m) => Err(AppError::Invalid(m)),
            };
            match sent {
                Ok(eta) => go(
                    &back_in(&app, &cx.me, id, &at_post(draft.id), round).await?,
                    Some(&cx.sent_notice(eta)),
                ),
                Err(AppError::Invalid(m)) => {
                    go_error(&back_to("#reply"), &format!("{m} Your draft is saved."))
                }
                Err(e) => return Err(e.into()),
            }
        }
    })
}

/// A refused reply is shown at the address it was sent to. Opening that
/// address, or changing the language there, leads back to the thread.
async fn to_the_reply(Path(id): Path<i64>, Query(r): Query<Round>) -> Response {
    Redirect::to(&format!("{}#reply", with_v(&format!("/t/{id}"), r.get()))).into_response()
}

async fn own_post(app: &App, me: &crate::service::members::Member, id: i64) -> WebResult<Post> {
    let p = posts::get_post(app, id).await?;
    if p.author_id != me.id {
        return Err(AppError::NotFound.into());
    }
    Ok(p)
}

async fn edit_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(flash): Query<Flash>,
    Query(r): Query<Round>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let round = r.get();
    let p = own_post(&app, &cx.me, id).await?;
    if p.status == "deleted" {
        return Err(AppError::Invalid("That post was deleted.".into()).into());
    }
    let th = posts::get_thread(&app, p.thread_id).await?;
    let b = boards::get(&app, th.board_id).await?;
    let is_first =
        posts::first_post_id(&app, th.id).await? == Some(p.id) && th.created_by == cx.me.id;
    let heading = match p.status.as_str() {
        "draft" => t("Edit draft"),
        "waiting" => t("Edit waiting post"),
        _ => t("Edit post"),
    };
    let eta = match p.status.as_str() {
        "waiting" => posts::waiting_eta(&app, &cx.me, &p)
            .await?
            .map(|e| layout::slot_label(e, cx.now, cx.tz())),
        "draft" => cx.eta_label(),
        _ => None,
    };
    let board_href = format!("/b/{}", b.slug);
    let thread_href = with_v(&format!("/t/{}", th.id), round);
    let mut path = vec![("/boards", t("Boards")), (&board_href, &b.name)];
    // A thread nobody else can see yet has no page to go to.
    if th.is_delivered() {
        path.push((&thread_href, &th.title));
    }
    let title = is_first.then_some(th.title.as_str());
    let was = writing::version(Some((title, &p.body_md)));
    let body = html! {
        (layout::crumbs(&path, heading))
        h1 { (heading) }
        @if p.status == "waiting" {
            @if let Some(e) = &eta { p.notice { (tf("Sent. It will be delivered at {}. You can still change it until then.", &[e])) } }
        }
        div #compose {
            (layout::composer(&Composer {
                action: &with_v(&format!("/p/{}/edit", p.id), round),
                // The stand-in would count as a title, and be published.
                title: title.map(|x| if p.status == "draft" && untitled(x) { "" } else { x }),
                body: &p.body_md,
                eta,
                status: &p.status,
                autosave: p.status == "draft",
                author: &cx.me,
                switched: None,
                send_at: &layout::local_input(p.not_before(), cx.tz()),
                was: &was,
                unsaved: false,
            }))
        }
        div.row {
            @if p.status == "waiting" {
                form.inline method="post" action=(with_v(&format!("/p/{}/withdraw", p.id), round)) { button type="submit" { (t("Withdraw to drafts")) } }
                @if cx.me.is_admin() {
                    form.inline method="post" action=(with_v(&format!("/p/{}/deliver-now", p.id), round)) { button type="submit" title=(t("For practical announcements only")) { (t("Deliver now")) } }
                }
            }
            @if p.status == "draft" {
                details.confirm {
                    summary { (t("Discard draft")) }
                    form method="post" action=(with_v(&format!("/p/{}/discard", p.id), round)) { button.danger type="submit" { (t("Discard the draft and its images")) } }
                }
            }
        }
    };
    Ok(cx.page(heading, "mine", &flash, body))
}

async fn edit(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
    mp: Multipart,
) -> WebResult {
    let f = MultiForm::read(mp).await?;
    let a = act(&f);
    let cx = Ctx::new(&app, me).await?;
    let round = r.get();
    if written_as_another(&f, &cx.me) {
        // Only its author can save it, so the form stays theirs: it works
        // once they've switched back in another tab.
        let author = form_author(&app, &f).await?;
        return Ok(compose_again(
            &cx,
            t("Edit post"),
            Composer {
                action: &with_v(&format!("/p/{id}/edit"), round),
                title: f.fields.get("title").map(String::as_str),
                body: f.get("body"),
                eta: None,
                status: if f.get("action") == "save" {
                    "delivered"
                } else {
                    "draft"
                },
                autosave: false,
                author: &author,
                switched: Some(&cx.me),
                send_at: f.get("send_at"),
                was: f.get("was"),
                unsaved: true,
            },
            "You've switched accounts since you opened this page. Switch back to the account that wrote this, in another tab, and then save.",
        ));
    }
    let mut pages = app.pages.lock().await;
    if overtaken(&pages, &f, a) {
        return Ok(saved_silently());
    }
    let p = own_post(&app, &cx.me, id).await?;
    let th = posts::get_thread(&app, p.thread_id).await?;
    let is_first =
        posts::first_post_id(&app, th.id).await? == Some(p.id) && th.created_by == cx.me.id;
    let stored_title = is_first.then_some(th.title.as_str());
    let edit_url = with_v(&format!("/p/{id}/edit"), round);
    if a == Act::Send && is_sent(&p) && same_text(&f, stored_title, &p.body_md) {
        return sent_already(&app, &cx, &p, &at_post(p.id), round).await;
    }
    // These are only on a draft's page. The post has been sent since, and an
    // old draft must not replace what others may have read.
    let too_late = is_sent(&p)
        && (matches!(f.get("action"), "draft" | "send" | "autosave") || f.get("drawn") == "draft");
    let body = f.get("body");
    let title = f.fields.get("title").map(String::as_str);
    let was = writing::version(Some((stored_title, &p.body_md)));
    let given_back = Composer {
        action: &edit_url,
        title,
        body,
        eta: None,
        status: &p.status,
        autosave: false,
        author: &cx.me,
        switched: None,
        send_at: f.get("send_at"),
        was: &was,
        unsaved: true,
    };
    if too_late || (a != Act::Attach && outdated(&pages, &f, Some((&p, stored_title)))) {
        return Ok(if a.quiet() {
            not_saved()
        } else {
            both_texts(
                &cx,
                t("Edit post"),
                given_back,
                Some((stored_title, &p.body_md)),
            )
        });
    }
    if a == Act::Attach {
        drop(pages);
        let image = store_image(&app, &cx.me, &p, &f).await;
        // No version to go on from: the page's text wasn't compared or saved.
        return image_answer(
            image,
            [("x-edit-url", String::new()), ("x-was", String::new())],
        );
    }
    let needs_title = p.status == "draft" && title.is_some_and(untitled);
    if needs_title && is_first && a == Act::Send {
        let c = Composer {
            title: Some(""),
            ..given_back
        };
        return Ok(compose_again(
            &cx,
            t("Edit draft"),
            c,
            "The thread needs a title.",
        ));
    }
    let title = if needs_title {
        Some(t("Untitled draft"))
    } else {
        title
    };
    let p = match posts::edit(&app, &cx.me, id, title, body, cx.now).await {
        Ok(p) => p,
        Err(AppError::Invalid(m)) => {
            return Ok(compose_again(&cx, t("Edit post"), given_back, &m));
        }
        Err(e) => return Err(e.into()),
    };
    pages.wrote(f.get("page"), f.get("turn"), p.id);
    // Before sending too: if the send is refused, the draft keeps its time.
    keep_plan(&app, &cx, p.id, &f).await?;
    Ok(match a {
        Act::Autosave | Act::Attach => {
            let th = posts::get_thread(&app, p.thread_id).await?;
            let title = is_first.then_some(th.title.as_str());
            let was = writing::version(Some((title, &p.body_md)));
            ([("x-was", was)], StatusCode::NO_CONTENT).into_response()
        }
        Act::Upload => match add_image(&app, &cx, &p, &f, pages).await {
            Ok(()) => go(
                &with_v(&format!("/p/{id}/edit#compose"), round),
                Some(image_notice(&f, "Image added.")),
            ),
            Err(AppError::Invalid(m)) if is_gone(&app, p.id).await? => go_error("/mine", &m),
            Err(AppError::Invalid(m)) => go_error(&edit_url, &m),
            Err(e) => return Err(e.into()),
        },
        Act::Send => {
            let sent = match later(&cx, &f) {
                Ok(nb) => posts::send_at(&app, &cx.me, p.id, nb, cx.now).await,
                Err(m) => Err(AppError::Invalid(m)),
            };
            match sent {
                Ok(eta) => go(
                    &back_in(&app, &cx.me, p.thread_id, &at_post(p.id), round).await?,
                    Some(&cx.sent_notice(eta)),
                ),
                Err(AppError::Invalid(m)) => go_error(&edit_url, &m),
                Err(e) => return Err(e.into()),
            }
        }
        Act::Draft | Act::Save => {
            if p.status == "draft" {
                go(&edit_url, Some("Draft saved."))
            } else {
                go(
                    &back_in(&app, &cx.me, p.thread_id, &at_post(p.id), round).await?,
                    Some("Saved."),
                )
            }
        }
    })
}

async fn withdraw(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
) -> WebResult {
    // The text may join a draft that a page is saving or sending just now.
    let mut pages = app.pages.lock().await;
    let d = posts::withdraw(&app, &me, id).await?;
    pages.forget(d.id);
    drop(pages);
    Ok(go(
        &with_v(&format!("/p/{}/edit", d.id), r.get()),
        Some("Withdrawn. It's a draft again; nobody saw it."),
    ))
}

async fn discard(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
) -> WebResult {
    let mut pages = app.pages.lock().await;
    let left = posts::discard_draft(&app, &me, id).await?;
    // Any page still open with it now has to ask before it starts another.
    pages.forget(id);
    drop(pages);
    Ok(match left {
        Some(t) => go(
            &back_in(&app, &me, t, "", r.get()).await?,
            Some("Draft discarded."),
        ),
        None => go("/mine", Some("Draft discarded.")),
    })
}

async fn delete(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
) -> WebResult {
    let p = posts::get_post(&app, id).await?;
    posts::delete(&app, &me, id).await?;
    Ok(go(
        &back_in(&app, &me, p.thread_id, &at_post(p.id), r.get()).await?,
        Some("The post was deleted."),
    ))
}

async fn deliver_now(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Query(r): Query<Round>,
) -> WebResult {
    let p = posts::get_post(&app, id).await?;
    posts::deliver_now(&app, &me, id, app.now()).await?;
    Ok(go(
        &back_in(&app, &me, p.thread_id, &at_post(p.id), r.get()).await?,
        Some(if me.is_admin() {
            "Delivered now."
        } else {
            "Posted."
        }),
    ))
}

async fn preview(Viewer(_me): Viewer, mp: Multipart) -> WebResult {
    let f = MultiForm::read(mp).await?;
    // What no post may hold isn't worth drawing either.
    let body = crate::domain::text::body(f.get("body"), false).map_err(AppError::Invalid)?;
    let html = layout::render_body(&body);
    Ok((
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html.into_string(),
    )
        .into_response())
}

// ---------------------------------------------------------------- images

async fn serve_upload(
    app: &App,
    me: &crate::service::members::Member,
    id: i64,
    thumb: bool,
) -> WebResult {
    let u = uploads::get(app, id).await?;
    if !uploads::can_view(app, me, &u).await? {
        return Err(WebError(AppError::NotFound));
    }
    let (file, len, mime) = uploads::open(app, &u, thumb).await?;
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_LENGTH, len.to_string()),
            // An upload never changes; only signed-in browsers have it.
            (
                header::CACHE_CONTROL,
                "private, max-age=2592000, immutable".to_string(),
            ),
            (header::CONTENT_DISPOSITION, "inline".to_string()),
        ],
        axum::body::Body::from_stream(tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024)),
    )
        .into_response())
}

async fn upload_full(State(app): State<App>, Viewer(me): Viewer, Path(id): Path<i64>) -> WebResult {
    serve_upload(&app, &me, id, false).await
}

async fn upload_thumb(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
) -> WebResult {
    serve_upload(&app, &me, id, true).await
}

// ---------------------------------------------------------------- search

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    page: i64,
    /// A board's slug; "" for every board.
    #[serde(default)]
    board: String,
    /// A member's id; 0 for anyone.
    #[serde(default)]
    author: i64,
    /// "new" for newest first.
    #[serde(default)]
    order: String,
}

/// Markdown punctuation out of a search snippet, lines joined with spaces.
fn snippet_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.split('\n') {
        let t = line
            .trim_start()
            .trim_start_matches(['#', '>'])
            .trim_start();
        let t = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .unwrap_or(t);
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        out.extend(t.chars().filter(|c| !matches!(c, '*' | '_' | '`')));
    }
    out
}

/// A snippet with \x02…\x03 around matches, as HTML with <mark>.
fn snippet(s: &str) -> Html {
    let cleaned = snippet_text(s);
    let mut parts: Vec<(String, bool)> = Vec::new();
    let mut hit = false;
    let mut cur = String::new();
    for c in cleaned.chars() {
        match c {
            '\u{2}' | '\u{3}' => {
                if !cur.is_empty() {
                    parts.push((std::mem::take(&mut cur), hit));
                }
                hit = c == '\u{2}';
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        parts.push((cur, hit));
    }
    html! {
        @for (text, hit) in parts {
            @if hit { mark { (text) } } @else { (text) }
        }
    }
}

async fn search_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(q): Query<SearchQuery>,
) -> WebResult {
    let mut cx = Ctx::new(&app, me).await?;
    cx.search = q.q.clone();
    let page = q.page.max(0);
    let people = crate::service::members::list(&app).await?;
    // An unknown board or author narrows to nothing rather than to everything.
    let board = cx.boards.iter().find(|b| b.slug == q.board);
    let filters = search::Filters {
        board_id: match (q.board.is_empty(), board) {
            (true, _) => 0,
            (false, Some(b)) => b.id,
            (false, None) => -1,
        },
        author_id: match q.author {
            0 => 0,
            id if people.iter().any(|m| m.id == id) => id,
            _ => -1,
        },
        newest: q.order == "new",
    };
    let (hits, more) = search::posts(&app, &cx.me, &q.q, filters, page).await?;
    let titles = if page == 0 {
        search::titles(&app, &q.q, filters).await?
    } else {
        Vec::new()
    };
    let enc = |s: &str| -> String { url::form_urlencoded::byte_serialize(s.as_bytes()).collect() };
    // The same search, another page.
    let page_link = |n: i64| {
        let mut u = format!("/search?q={}", enc(&q.q));
        if !q.board.is_empty() {
            u.push_str(&format!("&board={}", enc(&q.board)));
        }
        if q.author != 0 {
            u.push_str(&format!("&author={}", q.author));
        }
        if filters.newest {
            u.push_str("&order=new");
        }
        format!("{u}&page={n}")
    };
    let browsing = q.q.trim().is_empty() && filters.any();
    let body = html! {
        h1 { (t("Search")) }
        form.search-big method="get" action="/search" {
            div.row {
                input.grow type="search" name="q" value=(q.q) placeholder=(t("Words to find")) aria-label=(t("Words to find")) autofocus;
                button.primary type="submit" { (t("Search")) }
            }
            div.row.small.filters {
                label { (t("Board")) " "
                    select name="board" {
                        option value="" { (t("All boards")) }
                        @for b in &cx.boards { option value=(b.slug) selected[q.board == b.slug] { (b.name) } }
                    }
                }
                label { (t("Written by")) " "
                    select name="author" {
                        option value="0" { (t("Anyone")) }
                        @for m in &people { option value=(m.id) selected[q.author == m.id] { (m.display_name) } }
                    }
                }
                label { (t("Order")) " "
                    select name="order" {
                        option value="" { (t("Best match")) }
                        option value="new" selected[filters.newest] { (t("Newest first")) }
                    }
                }
            }
        }
        @if q.q.trim().is_empty() && !browsing {
            p.muted { (t("Search the text of every delivered post. All the words must appear; the ends of words can be left off (kahv finds kahvi).")) }
        } @else {
            @if !titles.is_empty() {
                h2 { (t("Threads")) }
                ul.threads {
                    @for th in &titles {
                        li data-nav-item { a.title data-nav-open href={"/t/" (th.thread_id)} { (th.title) } " " span.small.muted { (tf("in {}", &[&th.board_name])) } }
                    }
                }
            }
            h2 { @if browsing { (t("Posts, newest first")) } @else { (t("Posts")) } }
            @if hits.is_empty() { p.muted { (t("No posts match.")) } }
            ul.hits {
                @for h in &hits {
                    li data-nav-item {
                        a.title data-nav-open href={"/p/" (h.post_id)} { (h.thread_title) }
                        span.small.muted { " · " (h.author_name) ", " (layout::when(crate::db::parse_ts(&h.delivered_at), cx.now, cx.tz())) " · " (h.board_name) }
                        p.excerpt { (snippet(&h.snippet)) }
                    }
                }
            }
            nav.pager {
                @if page > 0 { a href=(page_link(page - 1)) { @if filters.newest || browsing { (t("← Newer")) } @else { (t("← Better matches")) } } }
                @if more { a href=(page_link(page + 1)) { (t("More →")) } }
            }
        }
    };
    let title = if q.q.trim().is_empty() {
        t("Search").to_string()
    } else {
        tf("Search: {}", &[&q.q.trim()])
    };
    Ok(cx.page(&title, "search", &Flash::default(), body))
}

#[cfg(test)]
mod tests {
    #[test]
    fn snippets_read_as_text() {
        let s = "- 2 cups red \u{2}lentils\u{3}\n- 1 **onion**\n> quoted";
        assert_eq!(
            super::snippet_text(s),
            "2 cups red \u{2}lentils\u{3} 1 onion quoted"
        );
        let html = super::snippet(s).into_string();
        assert_eq!(html, "2 cups red <mark>lentils</mark> 1 onion quoted");
    }
}
