//! Page chrome and shared pieces.

use crate::domain::markdown::{self, Target};
use crate::domain::text;
use crate::i18n::{self, t, tf};
use crate::service::members::Member;
use crate::service::posts::PostView;
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use maud::{DOCTYPE, Html, html};

tokio::task_local! {
    /// The theme stylesheet for this request, resolved once by the
    /// request middleware (see `service::themes::resolve`).
    static THEME: Option<String>;
    /// In admin mode, the name of the member behind the admin account.
    static BEHIND: Option<String>;
}

pub async fn page_scope<F: std::future::Future>(
    theme: Option<String>,
    behind: Option<String>,
    f: F,
) -> F::Output {
    THEME.scope(theme, BEHIND.scope(behind, f)).await
}

/// In admin mode, the member behind the admin account.
pub fn behind() -> Option<String> {
    BEHIND.try_with(Clone::clone).ok().flatten()
}

/// A form's action, naming the member it was drawn for. A tab can outlive a
/// switch between accounts (or admin mode's time limit); `Viewer` refuses a
/// form sent under the wrong one, which could otherwise show everyone that
/// the two belong together. For forms whose content others can see.
pub fn as_me(action: &str, me: &Member) -> String {
    super::with_query(action, "as", &me.id.to_string())
}

/// The red band on every page in admin mode.
fn admin_band(me: &Member) -> Html {
    html! {
        @if let Some(name) = behind() {
            div.admin-band role="status" {
                span.grow { (tf("Admin mode: you're {}. Everything you write is posted under that name.", &[&me.display_name])) }
                form.inline method="post" action="/admin-mode/end" { button type="submit" { (tf("Back to {}", &[&name])) } }
            }
        }
    }
}

/// The theme stylesheet the current request's pages link, if any.
pub fn current_theme() -> Option<String> {
    THEME.try_with(Clone::clone).ok().flatten()
}

fn head(title: &str, site: &str, theme: Option<&str>) -> Html {
    html! {
        head {
            meta charset="utf-8";
            meta name="viewport" content="width=device-width, initial-scale=1";
            meta name="robots" content="noindex, nofollow, noarchive";
            meta name="referrer" content="same-origin";
            title { (title) " · " (site) }
            link rel="stylesheet" href={"/static/app.css?v=" (*super::ASSET_VERSION)};
            @if let Some(href) = theme { link rel="stylesheet" href=(href); }
            script src={"/static/app.js?v=" (*super::ASSET_VERSION)} defer {}
        }
    }
}

/// On every page while the member's emails have stopped: they'd otherwise
/// think the forum had gone quiet.
pub fn mail_stopped(s: &crate::service::undeliverable::Stopped, me: &Member) -> Html {
    html! {
        div.errors.mail-stopped {
            p {
                @if s.complaint() { (tf("An email to {} was marked as spam, so digests, follow emails and reminders have stopped.", &[&me.email])) }
                @else { (tf("Email to {} comes back, so digests, follow emails and reminders have stopped.", &[&me.email])) }
            }
            div.row {
                form.inline method="post" action=(as_me("/profile/email/resume", me)) { button type="submit" { (t("Start them again")) } }
                a href="/profile#email" { (t("Change address")) }
            }
        }
    }
}

/// How many posts wait for the next delivery, from everyone.
pub fn waiting_total(o: &crate::service::posts::Overview) -> String {
    match o.waiting_total {
        0 => t("Nothing waiting yet.").to_string(),
        1 => t("1 post waiting.").to_string(),
        n => tf("{} posts waiting.", &[&n]),
    }
}

/// The path from Home to where the reader is: (address, name) pairs, then the
/// page itself. The same in both layouts, and the way back to the board for
/// someone who came by email. Long pages repeat it at the end.
pub fn crumbs(path: &[(&str, &str)], here: &str) -> Html {
    html! {
        nav.crumbs.small.muted aria-label=(t("You are here")) {
            a href="/" { (t("Home")) } " › "
            @for (href, name) in path { a href=(href) { (name) } " › " }
            span aria-current="page" { (here) }
        }
    }
}

/// What every signed-in page needs to draw its frame.
pub struct Frame<'a> {
    pub me: &'a Member,
    pub site: &'a str,
    pub active: &'a str,
    pub notice: Option<&'a str>,
    pub error: Option<&'a str>,
    /// (drafts, waiting) for the "Yours" link.
    pub queue: (i64, i64),
    pub boards: &'a [crate::service::boards::Board],
    pub overview: &'a crate::service::posts::Overview,
    /// "18:00 today"
    pub next_delivery: Option<String>,
    /// The board the page is about, highlighted in the sidebar.
    pub board_id: Option<i64>,
    pub search: &'a str,
    /// The theme stylesheet, usually `current_theme()`; a preview swaps it.
    pub theme: Option<&'a str>,
}

pub fn page(title: &str, f: Frame<'_>, body: Html) -> Html {
    if f.me.classic() {
        return classic_page(title, f, body);
    }
    let link = |href: &str, label: &str, key: &str| {
        html! { a href=(href) class=[(f.active == key).then_some("on")] { (label) } }
    };
    let (drafts, waiting) = f.queue;
    let total_unread: i64 = f.overview.unread_by_board.values().sum();
    html! {
        (DOCTYPE)
        html lang=(i18n::current().code()) class=[f.me.text_class()] {
            (head(title, f.site, f.theme))
            body class=[behind().map(|_| "admin-mode")] data-error-text=(t("Something went wrong.")) {
                (admin_band(f.me))
                header.top {
                    a.brand href="/" { (f.site) }
                    nav {
                        a href="/" class=[(f.active == "new").then_some("on")] {
                            (t("Home")) @if total_unread > 0 { " " span.count title=(unread_threads(total_unread)) { (total_unread) } }
                        }
                        (link("/boards", t("Boards"), "boards"))
                        a href="/mine" class=[(f.active == "mine").then_some("on")] {
                            (t("Yours"))
                            @if drafts + waiting > 0 { " " span.count.quiet title=(tf("{} draft(s), {} waiting", &[&drafts, &waiting])) { (drafts + waiting) } }
                        }
                        (link("/members", t("Members"), "members"))
                        (link("/invites", t("Invite"), "invites"))
                        @if f.me.is_admin() { (link("/admin/settings", t("Admin"), "admin")) }
                    }
                    form.search method="get" action="/search" role="search" {
                        input type="search" name="q" value=(f.search) placeholder=(t("Search posts  ( / )")) aria-label=(t("Search posts")) data-search;
                    }
                    div.me {
                        a href="/profile" class=[(f.active == "profile").then_some("on")] {
                            (avatar(&f.me.display_name, f.me.avatar_upload_id, "tiny")) (f.me.display_name)
                        }
                        (language_switch())
                        form.inline method="post" action="/logout" { button.link type="submit" { (t("Sign out")) } }
                    }
                }
                @if f.active == "new" {
                    a.skip-boards href="#alueet" { (t("Skip to boards")) }
                }
                div.shell {
                    aside.side {
                        section {
                            h3 { (t("Boards")) }
                            ul.side-boards {
                                @for b in f.boards {
                                    li class=[(f.board_id == Some(b.id)).then_some("on")] {
                                        a href={"/b/" (b.slug)} { (b.name) }
                                        @if let Some(n) = f.overview.unread_by_board.get(&b.id) {
                                            span.count title=(unread_threads(*n)) { (n) }
                                        }
                                    }
                                }
                            }
                        }
                        @if let Some(next) = &f.next_delivery {
                            section.delivery {
                                h3 { (t("Next delivery")) }
                                p.big-time { (next) }
                                p.small.muted {
                                    (waiting_total(f.overview))
                                }
                            }
                        }
                        @if drafts + waiting > 0 {
                            section {
                                h3 { (t("Yours")) }
                                p.small {
                                    a href="/mine" {
                                        @if drafts == 1 { (t("1 draft")) }
                                        @if drafts > 1 { (tf("{} drafts", &[&drafts])) }
                                        @if drafts > 0 && waiting > 0 { ", " }
                                        @if waiting > 0 { (tf("{} waiting", &[&waiting])) }
                                    }
                                }
                            }
                        }
                        section.keys.small.muted {
                            (t("Press")) " " kbd { "?" } " " (t("for keyboard shortcuts."))
                        }
                    }
                    main {
                        @if let Some(n) = f.notice { p.notice role="status" { (i18n::msg(n)) } }
                        @if let Some(e) = f.error { p.errors role="alert" { (i18n::msg(e)) } }
                        (body)
                    }
                }
                (shortcuts_help())
                footer.bottom { a href="/about" { (t("About this forum")) } }
            }
        }
    }
}

/// The classic layout (issue #3): a masthead that scrolls away, one row of
/// navigation with the account menu, and the page below it, with no
/// sidebar. The boards live on the front page and at /boards.
fn classic_page(title: &str, f: Frame<'_>, body: Html) -> Html {
    let link = |href: &str, label: &str, key: &str| {
        html! { a href=(href) class=[(f.active == key).then_some("on")] { (label) } }
    };
    let (drafts, waiting) = f.queue;
    let total_unread: i64 = f.overview.unread_by_board.values().sum();
    html! {
        (DOCTYPE)
        html lang=(i18n::current().code()) class=[f.me.text_class()] {
            (head(title, f.site, f.theme))
            body.classic.admin-mode[behind().is_some()] data-error-text=(t("Something went wrong.")) {
                (admin_band(f.me))
                header.masthead {
                    div.mast {
                        a.brand href="/" { (f.site) }
                        form.search method="get" action="/search" role="search" {
                            input type="search" name="q" value=(f.search) placeholder=(t("Search posts  ( / )")) aria-label=(t("Search posts")) data-search;
                        }
                    }
                    nav.main aria-label=(t("Main")) {
                        a href="/" class=[(f.active == "new").then_some("on")] {
                            (t("Home")) @if total_unread > 0 { " " span.count title=(unread_threads(total_unread)) { (total_unread) } }
                        }
                        (link("/boards", t("Boards"), "boards"))
                        a href="/mine" class=[(f.active == "mine").then_some("on")] {
                            (t("Yours"))
                            @if drafts + waiting > 0 { " " span.count.quiet title=(tf("{} draft(s), {} waiting", &[&drafts, &waiting])) { (drafts + waiting) } }
                        }
                        (link("/members", t("Members"), "members"))
                        (link("/invites", t("Invite"), "invites"))
                        @if f.me.is_admin() { (link("/admin/settings", t("Admin"), "admin")) }
                        span.grow {}
                        details.menu.account {
                            summary { (avatar(&f.me.display_name, f.me.avatar_upload_id, "tiny")) " " (f.me.display_name) " ▾" }
                            div {
                                a href="/profile" { (t("Profile and settings")) }
                                a href="/themes" { (t("Themes")) }
                                form.inline method="post" action="/logout" { button.link type="submit" { (t("Sign out")) } }
                            }
                        }
                        (language_switch())
                    }
                    @if let Some(next) = &f.next_delivery {
                        p.delivery-line.small.muted {
                            (tf("Next delivery {}.", &[next])) " "
                            (waiting_total(f.overview))
                        }
                    }
                }
                @if f.active == "new" {
                    a.skip-boards href="#alueet" { (t("Skip to boards")) }
                }
                main.classic-main {
                    @if let Some(n) = f.notice { p.notice role="status" { (i18n::msg(n)) } }
                    @if let Some(e) = f.error { p.errors role="alert" { (i18n::msg(e)) } }
                    (body)
                }
                (shortcuts_help())
                footer.bottom {
                    a href="/about" { (t("About this forum")) } " · "
                    span.muted.small { (t("Press")) " " kbd { "?" } " " (t("for keyboard shortcuts.")) }
                }
            }
        }
    }
}

fn shortcuts_help() -> Html {
    html! {
        dialog #shortcuts {
            h2 { (t("Keyboard shortcuts")) }
            table {
                tr { td { kbd { "/" } } td { (t("Search")) } }
                tr { td { kbd { "j" } " " kbd { "k" } } td { (t("Next / previous post or thread")) } }
                tr { td { kbd { "o" } " / " kbd { "Enter" } } td { (t("Open the selected thread")) } }
                tr { td { kbd { "r" } } td { (t("Reply (in a thread)")) } }
                tr { td { kbd { "q" } } td { (t("Quote the selected post")) } }
                tr { td { kbd { "g" } " " kbd { "n" } } td { (t("Go to Home")) } }
                tr { td { kbd { "g" } " " kbd { "b" } } td { (t("Go to Boards")) } }
                tr { td { kbd { "g" } " " kbd { "y" } } td { (t("Go to Yours")) } }
                tr { td { kbd { "Ctrl" } " " kbd { "Enter" } } td { (t("Send, while writing")) } }
                tr { td { kbd { "Ctrl" } " " kbd { "S" } } td { (t("Save the draft, while writing")) } }
                tr { td { kbd { "Ctrl" } " " kbd { "K" } } td { (t("Make a link, while writing")) } }
                tr { td { kbd { "Ctrl" } " " kbd { "V" } } td { (t("Paste an image into the text box to add it (or drop one there)")) } }
                tr { td { kbd { "Esc" } } td { (t("Leave the text box / close this")) } }
            }
            form method="dialog" { button { (t("Close")) } }
        }
    }
}

/// A page for paper: the forum's stylesheet, but no theme (a dark theme
/// would print dark), no navigation and no script.
pub fn print_page(title: &str, site: &str, body: Html) -> Html {
    html! {
        (DOCTYPE)
        html lang=(i18n::current().code()) {
            head {
                meta charset="utf-8";
                meta name="robots" content="noindex, nofollow, noarchive";
                meta name="referrer" content="same-origin";
                title { (title) " · " (site) }
                link rel="stylesheet" href={"/static/app.css?v=" (*super::ASSET_VERSION)};
            }
            body.print { (body) }
        }
    }
}

pub fn bare(title: &str, body: Html) -> Html {
    bare_site(title, "Slowpost", body)
}

pub fn bare_site(title: &str, site: &str, body: Html) -> Html {
    html! {
        (DOCTYPE)
        html lang=(i18n::current().code()) {
            (head(title, site, current_theme().as_deref()))
            body.bare data-error-text=(t("Something went wrong.")) {
                div.corner { (language_switch()) }
                (body)
            }
        }
    }
}

/// Goes on the page that signing out leads to.
pub fn forget_pages() -> Html {
    html! { link rel="stylesheet" href="/signed-out.css"; }
}

/// One button to the other language, named in that language.
pub fn language_switch() -> Html {
    let other = match i18n::current() {
        i18n::Lang::Fi => i18n::Lang::En,
        i18n::Lang::En => i18n::Lang::Fi,
    };
    let label = match other {
        i18n::Lang::Fi => "Suomeksi",
        i18n::Lang::En => "In English",
    };
    html! {
        form.inline.lang method="post" action="/language" {
            input type="hidden" name="lang" value=(other.code());
            button.link type="submit" lang=(other.code()) { (label) }
        }
    }
}

/// "Sat 19 Dec, 18:00" in the current language, with the year when it isn't this year's.
pub fn when(t: DateTime<Utc>, now: DateTime<Utc>, tz: Tz) -> String {
    i18n::when(i18n::current(), t, now, tz)
}

/// When a post will be delivered: "18:00 today", "07:00 tomorrow", or a date.
/// A time as a `datetime-local` field shows it, in the forum's zone.
pub fn local_input(t: Option<DateTime<Utc>>, tz: Tz) -> String {
    t.map(|t| t.with_timezone(&tz).format("%Y-%m-%dT%H:%M").to_string())
        .unwrap_or_default()
}

pub fn slot_label(t: DateTime<Utc>, now: DateTime<Utc>, tz: Tz) -> String {
    i18n::slot(i18n::current(), t, now, tz)
}

pub fn avatar(name: &str, upload: Option<i64>, size: &str) -> Html {
    match upload {
        Some(id) => html! { img class={"avatar " (size)} src={"/uploads/" (id)} alt=""; },
        None => {
            // A colour from the name, so placeholders are told apart.
            let hue = name
                .bytes()
                .fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(u32::from(b)))
                % 8;
            html! { span class={"avatar initials c" (hue) " " (size)} aria-hidden="true" { (text::initials(name)) } }
        }
    }
}

/// "Spoiler" and "image" in the language of the text around them, which is
/// marked with it.
fn web() -> Target<'static> {
    Target::Web {
        spoiler: i18n::tr(i18n::content(), "Spoiler"),
        image: i18n::tr(i18n::content(), "image"),
    }
}

/// The beginning of a post, on a page in the reader's language.
pub fn excerpt(md: &str, max: usize) -> String {
    let words = markdown::Words {
        spoiler: t("Spoiler"),
        image: t("image"),
    };
    markdown::excerpt(md, max, words)
}

/// What a count of unread threads stands for.
fn unread_threads(n: i64) -> String {
    match n {
        1 => t("1 unread thread").to_string(),
        n => tf("{} unread threads", &[&n]),
    }
}

pub fn render_body(md: &str) -> Html {
    Html::from_already_escaped(markdown::render(md, web()))
}

/// A body shown among others on a page: `scope` keeps its footnote ids
/// apart from theirs (`p12` for post 12).
pub fn render_body_in(md: &str, scope: &str) -> Html {
    Html::from_already_escaped(markdown::render_in(md, web(), scope))
}

/// Who may do what to a post on the thread page.
pub struct PostCtx<'a> {
    pub authors: &'a crate::service::posts::ThreadAuthors,
    pub me: &'a Member,
    pub now: DateTime<Utc>,
    pub tz: Tz,
    /// The forum delivers in batches; otherwise a waiting post is only held
    /// by its author, who may post it at once.
    pub batched: bool,
    /// The reading round's cutoff, kept in every link and form.
    pub round: Option<i64>,
    /// The post the reader's bookmark is on, if any.
    pub bookmark: Option<i64>,
    /// Whether the page has a reply box for a quote to go to.
    pub may_reply: bool,
}

/// Who wrote a post, and how many they have written: the one statistic a
/// post shows (see DESIGN.md).
fn post_author(v: &PostView, c: &PostCtx<'_>) -> Html {
    let author = c.authors.get(&v.post.author_id);
    html! {
        (avatar(&v.author_name, v.author_avatar, "small"))
        b.author {
            @if author.is_some_and(|a| a.listed) {
                a href={"/members#member-" (v.post.author_id)} { (v.author_name) }
            } @else { (v.author_name) }
        }
        @if let Some(a) = author {
            span.post-count {
                @if a.post_count == 1 { (t("1 post")) } @else { (tf("{} posts", &[&a.post_count])) }
            }
        }
    }
}

/// The author's signature as it is now, apart from the post's own text, so
/// it stays out of quotes, search and email.
fn signature(v: &PostView, c: &PostCtx<'_>) -> Html {
    html! {
        @if let Some(a) = c.authors.get(&v.post.author_id) && !a.signature.is_empty() {
            div.signature lang=(i18n::content().code()) { (a.signature) }
        }
    }
}

pub fn post(v: &PostView, c: &PostCtx<'_>) -> Html {
    let p = &v.post;
    let mine = p.author_id == c.me.id;
    if p.status == "deleted" {
        return html! {
            article.post.deleted id={"p-" (p.id)} {
                p.muted { (tf("A post by {} was deleted.", &[&v.author_name])) }
            }
        };
    }
    let delivered = p.delivered_at.as_deref().map(crate::db::parse_ts);
    html! {
        article.post data-nav-item id={"p-" (p.id)} {
            header {
                (post_author(v, c))
                @if let Some(d) = delivered {
                    a.time href={"#p-" (p.id)} { time datetime=(crate::db::ts(d)) { (when(d, c.now, c.tz)) } }
                }
                @if let Some(e) = p.edited_at.as_deref() {
                    span.edited title=(tf("Edited {}", &[&when(crate::db::parse_ts(e), c.now, c.tz)])) { (t("edited")) }
                }
            }
            div.body lang=(i18n::content().code()) { (render_body_in(&p.body_md, &format!("p{}", p.id))) }
            (signature(v, c))
            footer.actions {
                @if c.may_reply { a.quote href=(super::with_v(&format!("/t/{}?quote={}#reply", p.thread_id, p.id), c.round)) data-quote=(p.id) { (t("Quote")) } }
                @if mine { a href=(super::with_v(&format!("/p/{}/edit", p.id), c.round)) { (t("Edit")) } }
                @if c.bookmark != Some(p.id) {
                    form.inline method="post" action=(super::with_v(&format!("/p/{}/bookmark", p.id), c.round)) {
                        button.link type="submit" {
                            @if c.bookmark.is_some() { (t("Move bookmark here")) } @else { (t("Bookmark here")) }
                        }
                    }
                }
                @if !mine {
                    a.report href=(super::with_v(&format!("/p/{}/report", p.id), c.round)) { (t("Report")) }
                }
                @if mine || c.me.is_admin() {
                    details.confirm {
                        summary { (t("Delete")) }
                        form method="post" action=(super::with_v(&format!("/p/{}/delete", p.id), c.round)) {
                            button.danger type="submit" { (t("Delete this post for good")) }
                        }
                    }
                }
            }
        }
    }
}

pub fn waiting_post(v: &PostView, eta: DateTime<Utc>, c: &PostCtx<'_>) -> Html {
    let p = &v.post;
    html! {
        article.post.waiting data-nav-item id={"p-" (p.id)} {
            header {
                (post_author(v, c))
                span.badge { (tf("Waiting · delivered at {}", &[&slot_label(eta, c.now, c.tz)])) }
            }
            div.body lang=(i18n::content().code()) { (render_body_in(&p.body_md, &format!("p{}", p.id))) }
            (signature(v, c))
            footer.actions {
                a href=(super::with_v(&format!("/p/{}/edit", p.id), c.round)) { (t("Edit")) }
                form.inline method="post" action=(super::with_v(&format!("/p/{}/withdraw", p.id), c.round)) {
                    button.link type="submit" { (t("Withdraw to drafts")) }
                }
                @if !c.batched {
                    form.inline method="post" action=(super::with_v(&format!("/p/{}/deliver-now", p.id), c.round)) {
                        button.link type="submit" { (t("Post now")) }
                    }
                } @else if c.me.is_admin() {
                    form.inline method="post" action=(super::with_v(&format!("/p/{}/deliver-now", p.id), c.round)) {
                        button.link type="submit" title=(t("For practical announcements only")) { (t("Deliver now")) }
                    }
                }
            }
        }
    }
}

/// The writing box: Markdown text, live preview, images, and the buttons.
pub struct Composer<'a> {
    pub action: &'a str,
    pub title: Option<&'a str>,
    pub body: &'a str,
    /// What sending would mean right now: "18:00 today".
    pub eta: Option<String>,
    pub status: &'a str,
    pub autosave: bool,
    /// The member the form is for. The handler refuses it from another
    /// account and gives the text back.
    pub author: &'a Member,
    /// On a form given back after a switch between accounts: the account in
    /// use now. The form stays its author's until the writer chooses.
    pub switched: Option<&'a Member>,
    /// The "send later" time as typed (`2027-01-08T09:00`), or empty.
    pub send_at: &'a str,
    /// The text the form was drawn from (see `service::writing`).
    pub was: &'a str,
    /// The form holds writing that isn't stored anywhere yet.
    pub unsaved: bool,
}

pub fn composer(c: &Composer<'_>) -> Html {
    let sending = c.status == "draft" || c.status == "new";
    html! {
        form.compose method="post" action=(c.action) enctype="multipart/form-data"
            data-compose="" data-autosave=[c.autosave.then_some("on")] data-unsaved[c.unsaved] {
            // Enter in the title presses the form's first button, seen or not.
            @if sending { button type="submit" name="action" value="draft" formnovalidate hidden {} }
            @else { button type="submit" name="action" value="save" hidden {} }
            input type="hidden" name="as" value=(c.author.id);
            // Which page this is, what it was drawn from, and for what kind
            // of post: a page left open must not undo newer writing.
            input type="hidden" name="page" value=(&crate::service::random_token()[..16]);
            @if !c.was.is_empty() { input type="hidden" name="was" value=(c.was); }
            input type="hidden" name="drawn" value=(c.status);
            @if let Some(title) = c.title {
                label { (t("Title")) input type="text" name="title" value=(title) maxlength="150" required placeholder=[(c.status == "draft").then(|| t("Untitled draft"))] lang=(i18n::content().code()); }
            }
            div.editor {
                label {
                    span { (t("Your post")) " " span.hint { (t("Markdown: *italic*, **bold**, > quote, - list, [link](https://…)")) br; (t("To hide a spoiler, write :::spoiler and a title on one line, and ::: on the line after it.")) } }
                    textarea name="body" rows="16" lang=(i18n::content().code()) spellcheck="true" { (c.body) }
                }
                div.preview aria-live="polite" data-label=(t("Preview")) data-empty=(t("What you write shows up here as it will look.")) {}
            }
            fieldset.images {
                legend { (t("Add an image")) " " span.hint { (t("or drop or paste one into the text")) } }
                // Before the file: choosing one uploads it at once.
                label.check { input type="checkbox" name="full_quality"; " " (t("Keep full quality (for art and photography; uses more space)")) }
                input type="file" name="image" accept="image/jpeg,image/png,image/webp";
                button type="submit" name="action" value="upload" formnovalidate { (t("Upload")) }
                p.errors.image-problem hidden role="alert" data-adding=(t("Adding the image")) data-text=(t("The image couldn't be added.")) {}
            }
            @if let (Some(now), "new") = (c.switched, c.status) {
                div.row {
                    button type="submit" name="action" value={"continue-" (now.id)} formnovalidate { (tf("Continue as {}", &[&now.display_name])) }
                    span.muted.small { (t("Nothing is saved or sent until you choose.")) }
                }
            }
            div.row {
                // Beside the button: the band may have scrolled out of sight.
                @if c.switched.is_some() || behind().is_some() {
                    b.posting-as { (tf("Posting as {}", &[&c.author.display_name])) }
                }
                @if sending {
                    button.primary type="submit" name="action" value="send" { (t("Send")) }
                    button type="submit" name="action" value="draft" formnovalidate { (t("Save draft")) }
                    @if let Some(eta) = &c.eta { span.muted.small { (tf("Sent now, it's delivered at {}.", &[eta])) } }
                } @else {
                    button.primary type="submit" name="action" value="save" { (t("Save changes")) }
                    @if c.status == "delivered" { span.muted.small { (t("The post will be marked as edited.")) } }
                }
                span.saved.muted.small aria-live="polite" data-label=(t("Draft saved {}")) data-failed=(t("Draft not saved"))
                    data-conflict=(t("Not saved: this draft was changed on another page. Press Save draft to see both.")) {}
            }
            @if sending {
                details.later open[!c.send_at.is_empty()] {
                    summary { (t("Send later")) }
                    label { (t("Deliver no earlier than")) " " span.hint { (t("then press Send; until then you can edit or withdraw it")) }
                        input type="datetime-local" name="send_at" value=(c.send_at); }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use chrono_tz::Europe::Helsinki;

    #[test]
    fn time_labels() {
        let now = Helsinki
            .with_ymd_and_hms(2026, 12, 19, 12, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        let t = |d, h| {
            Helsinki
                .with_ymd_and_hms(2026, 12, d, h, 0, 0)
                .unwrap()
                .with_timezone(&Utc)
        };
        assert_eq!(slot_label(t(19, 18), now, Helsinki), "18:00 today");
        assert_eq!(slot_label(t(20, 7), now, Helsinki), "07:00 tomorrow");
        assert_eq!(slot_label(t(22, 7), now, Helsinki), "07:00 on Tue 22 Dec");
        assert_eq!(when(t(19, 18), now, Helsinki), "Sat 19 Dec, 18:00");
        let old = Helsinki
            .with_ymd_and_hms(2025, 3, 1, 9, 5, 0)
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(when(old, now, Helsinki), "Sat 1 Mar 2025, 09:05");
    }

    #[test]
    fn avatars() {
        assert!(
            avatar("Anna Virtanen", None, "small")
                .into_string()
                .contains(">AV<")
        );
        assert!(
            avatar("A", Some(4), "big")
                .into_string()
                .contains("/uploads/4")
        );
    }
}
