//! Page chrome and shared pieces.

use crate::domain::markdown::{self, Target};
use crate::domain::text;
use crate::service::members::Member;
use crate::service::posts::PostView;
use chrono::{DateTime, Datelike, Utc};
use chrono_tz::Tz;
use maud::{DOCTYPE, Markup, PreEscaped, html};

fn head(title: &str, site: &str) -> Markup {
    html! {
        head {
            meta charset="utf-8";
            meta name="viewport" content="width=device-width, initial-scale=1";
            meta name="robots" content="noindex, nofollow, noarchive";
            meta name="referrer" content="same-origin";
            title { (title) " · " (site) }
            link rel="stylesheet" href={"/static/app.css?v=" (*super::ASSET_VERSION)};
            script src={"/static/app.js?v=" (*super::ASSET_VERSION)} defer {}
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
    pub next_delivery: String,
    /// The board the page is about, highlighted in the sidebar.
    pub board_id: Option<i64>,
    pub search: &'a str,
}

pub fn page(title: &str, f: Frame<'_>, body: Markup) -> Markup {
    let link = |href: &str, label: &str, key: &str| {
        html! { a href=(href) class=[(f.active == key).then_some("on")] { (label) } }
    };
    let (drafts, waiting) = f.queue;
    let total_unread: i64 = f.overview.unread_by_board.values().sum();
    html! {
        (DOCTYPE)
        html lang="en" {
            (head(title, f.site))
            body {
                header.top {
                    a.brand href="/" { (f.site) }
                    nav {
                        a href="/" class=[(f.active == "new").then_some("on")] {
                            "New" @if total_unread > 0 { " " span.count { (total_unread) } }
                        }
                        (link("/boards", "Boards", "boards"))
                        a href="/mine" class=[(f.active == "mine").then_some("on")] {
                            "Yours"
                            @if drafts + waiting > 0 { " " span.count.quiet title={(drafts) " draft(s), " (waiting) " waiting"} { (drafts + waiting) } }
                        }
                        (link("/members", "Members", "members"))
                        (link("/invites", "Invite", "invites"))
                        @if f.me.is_admin() { (link("/admin/settings", "Admin", "admin")) }
                    }
                    form.search method="get" action="/search" role="search" {
                        input type="search" name="q" value=(f.search) placeholder="Search posts  ( / )" aria-label="Search posts" data-search;
                    }
                    div.me {
                        a href="/profile" class=[(f.active == "profile").then_some("on")] {
                            (avatar(&f.me.display_name, f.me.avatar_upload_id, "tiny")) (f.me.display_name)
                        }
                        form.inline method="post" action="/logout" { button.link type="submit" { "Sign out" } }
                    }
                }
                div.shell {
                    aside.side {
                        section {
                            h3 { "Boards" }
                            ul.side-boards {
                                @for b in f.boards {
                                    li class=[(f.board_id == Some(b.id)).then_some("on")] {
                                        a href={"/b/" (b.slug)} { (b.name) }
                                        @if let Some(n) = f.overview.unread_by_board.get(&b.id) {
                                            span.count title={(n) " unread thread(s)"} { (n) }
                                        }
                                    }
                                }
                            }
                        }
                        section.delivery {
                            h3 { "Next delivery" }
                            p.big-time { (f.next_delivery) }
                            p.small.muted {
                                @match f.overview.waiting_total {
                                    0 => "Nothing waiting yet.",
                                    1 => "1 post waiting.",
                                    n => { (n) " posts waiting." }
                                }
                            }
                        }
                        @if drafts + waiting > 0 {
                            section {
                                h3 { "Yours" }
                                p.small {
                                    a href="/mine" {
                                        @if drafts > 0 { (drafts) " draft" @if drafts != 1 { "s" } }
                                        @if drafts > 0 && waiting > 0 { ", " }
                                        @if waiting > 0 { (waiting) " waiting" }
                                    }
                                }
                            }
                        }
                        section.keys.small.muted {
                            "Press " kbd { "?" } " for keyboard shortcuts."
                        }
                    }
                    main {
                        @if let Some(n) = f.notice { p.notice role="status" { (n) } }
                        @if let Some(e) = f.error { p.errors role="alert" { (e) } }
                        (body)
                    }
                }
                (shortcuts_help())
                footer.bottom { a href="/about" { "About this forum" } }
            }
        }
    }
}

fn shortcuts_help() -> Markup {
    html! {
        dialog #shortcuts {
            h2 { "Keyboard shortcuts" }
            table {
                tr { td { kbd { "/" } } td { "Search" } }
                tr { td { kbd { "j" } " " kbd { "k" } } td { "Next / previous post or thread" } }
                tr { td { kbd { "o" } " or " kbd { "Enter" } } td { "Open the selected thread" } }
                tr { td { kbd { "r" } } td { "Reply (in a thread)" } }
                tr { td { kbd { "q" } } td { "Quote the selected post" } }
                tr { td { kbd { "g" } " " kbd { "n" } } td { "Go to New" } }
                tr { td { kbd { "g" } " " kbd { "b" } } td { "Go to Boards" } }
                tr { td { kbd { "g" } " " kbd { "y" } } td { "Go to Yours" } }
                tr { td { kbd { "Ctrl" } " " kbd { "Enter" } } td { "Send, while writing" } }
                tr { td { kbd { "Ctrl" } " " kbd { "S" } } td { "Save the draft, while writing" } }
                tr { td { kbd { "Esc" } } td { "Leave the text box / close this" } }
            }
            form method="dialog" { button { "Close" } }
        }
    }
}

pub fn bare(title: &str, body: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" { (head(title, "Slowpost")) body.bare { (body) } }
    }
}

pub fn bare_site(title: &str, site: &str, body: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" { (head(title, site)) body.bare { (body) } }
    }
}

/// "Sat 19 Dec, 18:00", with the year when it isn't this year's.
pub fn when(t: DateTime<Utc>, now: DateTime<Utc>, tz: Tz) -> String {
    let l = t.with_timezone(&tz);
    if l.year() == now.with_timezone(&tz).year() {
        l.format("%a %-d %b, %H:%M").to_string()
    } else {
        l.format("%a %-d %b %Y, %H:%M").to_string()
    }
}

/// A short form for "delivered at": "18:00 today", "07:00 tomorrow", or a date.
pub fn slot_label(t: DateTime<Utc>, now: DateTime<Utc>, tz: Tz) -> String {
    let (l, n) = (t.with_timezone(&tz), now.with_timezone(&tz));
    let hm = l.format("%H:%M");
    if l.date_naive() == n.date_naive() {
        format!("{hm} today")
    } else if Some(l.date_naive()) == n.date_naive().succ_opt() {
        format!("{hm} tomorrow")
    } else {
        l.format("%H:%M on %a %-d %b").to_string()
    }
}

pub fn avatar(name: &str, upload: Option<i64>, size: &str) -> Markup {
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

pub fn render_body(md: &str) -> Markup {
    PreEscaped(markdown::render(md, Target::Web))
}

/// Who may do what to a post on the thread page.
pub struct PostCtx<'a> {
    pub me: &'a Member,
    pub now: DateTime<Utc>,
    pub tz: Tz,
}

pub fn post(v: &PostView, c: &PostCtx<'_>) -> Markup {
    let p = &v.post;
    let mine = p.author_id == c.me.id;
    if p.status == "deleted" {
        return html! {
            article.post.deleted id={"p-" (p.id)} {
                p.muted { "A post by " (v.author_name) " was deleted." }
            }
        };
    }
    let delivered = p.delivered_at.as_deref().map(crate::db::parse_ts);
    html! {
        article.post id={"p-" (p.id)} data-author=(v.author_name) {
            header {
                (avatar(&v.author_name, v.author_avatar, "small"))
                b.author { (v.author_name) }
                @if let Some(d) = delivered {
                    a.time href={"#p-" (p.id)} { time datetime=(crate::db::ts(d)) { (when(d, c.now, c.tz)) } }
                }
                @if let Some(e) = p.edited_at.as_deref() {
                    span.edited title={"Edited " (when(crate::db::parse_ts(e), c.now, c.tz))} { "edited" }
                }
            }
            div.body { (render_body(&p.body_md)) }
            footer.actions {
                a.quote href={"/t/" (p.thread_id) "?quote=" (p.id) "#reply"} data-quote=(p.id) { "Quote" }
                @if mine { a href={"/p/" (p.id) "/edit"} { "Edit" } }
                @if mine || c.me.is_admin() {
                    details.confirm {
                        summary { "Delete" }
                        form method="post" action={"/p/" (p.id) "/delete"} {
                            button.danger type="submit" { "Delete this post for good" }
                        }
                    }
                }
            }
        }
    }
}

pub fn waiting_post(v: &PostView, eta: DateTime<Utc>, c: &PostCtx<'_>) -> Markup {
    let p = &v.post;
    html! {
        article.post.waiting id={"p-" (p.id)} {
            header {
                (avatar(&v.author_name, v.author_avatar, "small"))
                b.author { (v.author_name) }
                span.badge { "Waiting · delivered at " (slot_label(eta, c.now, c.tz)) }
            }
            div.body { (render_body(&p.body_md)) }
            footer.actions {
                a href={"/p/" (p.id) "/edit"} { "Edit" }
                form.inline method="post" action={"/p/" (p.id) "/withdraw"} {
                    button.link type="submit" { "Withdraw to drafts" }
                }
                @if c.me.is_admin() {
                    form.inline method="post" action={"/p/" (p.id) "/deliver-now"} {
                        button.link type="submit" title="For practical announcements only" { "Deliver now" }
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
}

pub fn composer(c: &Composer<'_>) -> Markup {
    let sending = c.status == "draft" || c.status == "new";
    html! {
        form.compose method="post" action=(c.action) enctype="multipart/form-data"
            data-compose="" data-autosave=[c.autosave.then_some("on")] {
            @if let Some(t) = c.title {
                label { "Title" input type="text" name="title" value=(t) maxlength="150" required; }
            }
            div.editor {
                label {
                    span { "Your post " span.hint { "Markdown: *italic*, **bold**, > quote, - list, [link](https://…)" } }
                    textarea name="body" rows="16" { (c.body) }
                }
                div.preview aria-live="polite" {}
            }
            fieldset.images {
                legend { "Add an image " span.hint { "or drop or paste one into the text" } }
                input type="file" name="image" accept="image/jpeg,image/png,image/webp";
                label.check { input type="checkbox" name="full_quality"; " Keep full quality (for art and photography; uses more space)" }
                button type="submit" name="action" value="upload" { "Upload" }
            }
            div.row {
                @if sending {
                    button.primary type="submit" name="action" value="send" { "Send" }
                    button type="submit" name="action" value="draft" { "Save draft" }
                    @if let Some(eta) = &c.eta { span.muted.small { "Sent now, it's delivered at " (eta) "." } }
                } @else {
                    button.primary type="submit" name="action" value="save" { "Save changes" }
                    @if c.status == "delivered" { span.muted.small { "The post will be marked as edited." } }
                }
                span.saved.muted.small aria-live="polite" {}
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
