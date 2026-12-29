//! Theme pages: choosing a theme, writing one, and the theme stylesheets.

use super::layout;
use super::{
    Admin, Ctx, Flash, Path, Query, Viewer, WebError, WebResult, go, go_error, session_id,
};
use crate::domain::theme::{self, LowContrast, Problem};
use crate::i18n::{t, tf};
use crate::service::themes::{self, Pick, ThemeRow};
use crate::service::{App, AppError, auth};
use axum::Router;
use axum::extract::{Form, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use maud::html;
use serde::Deserialize;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/themes", get(index))
        .route("/themes/use", post(choose))
        .route("/themes/default", post(set_default))
        .route("/themes/new", get(new_page).post(new_save))
        .route("/themes/{id}/edit", get(edit_page).post(edit_save))
        .route("/themes/{id}/delete", post(delete))
        .route("/theme/preview.css", get(preview_css))
        .route("/theme/{file}", get(stylesheet))
}

fn preset_name(slug: &str) -> &'static str {
    match slug {
        "paper" => t("Paper"),
        "dark" => t("Dark"),
        "contrast" => t("High contrast"),
        "forest" => t("Forest"),
        "sepia" => t("Sepia"),
        _ => t("Theme"),
    }
}

/// A theme key's name, for the page that lists `rows`.
fn key_name(key: &str, rows: &[ThemeRow]) -> String {
    match themes::parse_key(key) {
        Some(Pick::Preset(p)) => preset_name(p.slug).to_string(),
        Some(Pick::Theme(id)) => rows
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.name.clone())
            .unwrap_or_else(|| t("a theme that is no longer shared").to_string()),
        _ => preset_name("paper").to_string(),
    }
}

async fn index(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(flash): Query<Flash>,
) -> WebResult {
    let cx = Ctx::new(&app, me).await?;
    let rows = themes::list_for(&app, &cx.me).await?;
    let forum = themes::forum_default(&app).await?;
    let admin = cx.me.is_admin();
    let mine = &cx.me.theme;
    let (own, shared): (Vec<&ThemeRow>, Vec<&ThemeRow>) =
        rows.iter().partition(|r| r.owner_id == cx.me.id);

    let use_button = |key: &str| {
        html! {
            @if mine == key { span.badge.new { (t("in use")) } }
            @else {
                form.inline method="post" action="/themes/use" {
                    input type="hidden" name="theme" value=(key);
                    button type="submit" { (t("Use")) }
                }
            }
        }
    };
    let default_button = |key: &str| {
        html! {
            @if forum == key { " " span.badge { (t("forum default")) } }
            @else if admin {
                " " form.inline method="post" action="/themes/default" {
                    input type="hidden" name="theme" value=(key);
                    button.link type="submit" { (t("Make it the forum's default")) }
                }
            }
        }
    };
    let copy_link = |key: &str| html! { " " a href={"/themes/new?from=" (key)} { (t("Copy")) } };

    let body = html! {
        h1 { (t("Themes")) }
        p { (t("A theme changes the forum's colours, fonts, buttons and menus for you. It never changes what you can read or do.")) }
        @if layout::behind().is_some() { p.notice { (t("Admin mode always uses its own theme. A choice made here shows when someone signs in to this account directly.")) } }
        p { a.button.primary href="/themes/new" { (t("New theme")) } }
        ul.queue.themes {
            li {
                b { (tf("The forum's default ({})", &[&key_name(&forum, &rows)])) } " "
                (use_button(""))
            }
        }
        h2 { (t("Built in")) }
        ul.queue.themes {
            @for p in &themes::PRESETS {
                li {
                    b { (preset_name(p.slug)) } " "
                    (use_button(p.slug)) (default_button(p.slug)) (copy_link(p.slug))
                }
            }
        }
        @if !shared.is_empty() {
            h2 { (t("Shared by others")) }
            ul.queue.themes {
                @for r in &shared {
                    li {
                        b { (r.name) } " " span.small.muted { (tf("by {}", &[&r.owner_name])) } " "
                        (use_button(&r.key())) (default_button(&r.key())) (copy_link(&r.key()))
                    }
                }
            }
        }
        h2 { (t("Your themes")) }
        @if own.is_empty() { p.muted { (t("You haven't written a theme yet.")) } }
        ul.queue.themes {
            @for r in &own {
                li {
                    b { (r.name) } " "
                    span.badge { @if r.shared { (t("shared")) } @else { (t("only you")) } } " "
                    (use_button(&r.key()))
                    @if r.shared { (default_button(&r.key())) }
                    " " a href={"/themes/" (r.id) "/edit"} { (t("Edit")) }
                    (copy_link(&r.key()))
                    details.confirm {
                        summary { (t("Delete…")) }
                        form method="post" action={"/themes/" (r.id) "/delete"} {
                            p.small { (t("Anyone using this theme goes back to the forum's default.")) }
                            button.danger type="submit" { (t("Delete this theme")) }
                        }
                    }
                }
            }
        }
    };
    Ok(cx.page(t("Themes"), "profile", &flash, body))
}

#[derive(Deserialize)]
struct KeyForm {
    #[serde(default)]
    theme: String,
}

async fn choose(State(app): State<App>, Viewer(me): Viewer, Form(f): Form<KeyForm>) -> WebResult {
    themes::choose(&app, &me, &f.theme).await?;
    Ok(go("/themes", Some("Theme changed.")))
}

async fn set_default(State(app): State<App>, Admin(_): Admin, Form(f): Form<KeyForm>) -> WebResult {
    match themes::set_forum_default(&app, &f.theme).await {
        Ok(()) => Ok(go("/themes", Some("The forum's default theme changed."))),
        Err(AppError::Invalid(m)) => Ok(go_error("/themes", &m)),
        Err(e) => Err(e.into()),
    }
}

async fn delete(State(app): State<App>, Viewer(me): Viewer, Path(id): Path<i64>) -> WebResult {
    themes::delete(&app, &me, id).await?;
    Ok(go("/themes", Some("Theme deleted.")))
}

// ---------------------------------------------------------------- editor

fn problem_text(p: &Problem) -> String {
    match p {
        Problem::TooLong => tf(
            "The theme is too long: at most {} characters.",
            &[&theme::MAX_LEN],
        ),
        Problem::Syntax { line } => tf("Line {}: write a setting as key = value.", &[line]),
        Problem::UnknownKey { line, key } => {
            tf("Line {}: there is no setting called “{}”.", &[line, key])
        }
        Problem::Twice { line, key } => tf("Line {}: “{}” is set twice.", &[line, key]),
        Problem::BadColour { line, key, value } => tf(
            "Line {}: “{}” for {} isn't a colour. Write it like #8a4b2a.",
            &[line, value, key],
        ),
        Problem::OutOfRange {
            line,
            key,
            min,
            max,
        } => tf(
            "Line {}: {} must be a number from {} to {}.",
            &[line, key, min, max],
        ),
        Problem::BadChoice { line, key, options } => tf(
            "Line {}: {} must be one of: {}.",
            &[line, key, &options.join(", ")],
        ),
        Problem::UnknownSection { line, name } => tf(
            "Line {}: there is no section [{}]. The only section is [dark].",
            &[line, name],
        ),
        Problem::DarkNeedsBoth { line } => {
            tf("Line {}: a [dark] section needs scheme = both.", &[line])
        }
        Problem::OnlyColours { line, key } => tf(
            "Line {}: only colours can be set under [dark], not {}.",
            &[line, key],
        ),
    }
}

fn contrast_text(c: &LowContrast) -> String {
    let mode = if c.dark {
        t("Dark mode")
    } else {
        t("Light mode")
    };
    let ratio = format!("{:.2}", c.ratio);
    if c.blocking {
        tf(
            "{}: {} on {} has a contrast of {}:1. Text needs at least {}:1.",
            &[&mode, &c.fg, &c.bg, &ratio, &c.needed],
        )
    } else {
        tf(
            "{}: borders ({} on {}) have a contrast of only {}:1 and may be hard to see.",
            &[&mode, &c.fg, &c.bg, &ratio],
        )
    }
}

struct Editor<'a> {
    action: String,
    heading: &'static str,
    name: &'a str,
    source: &'a str,
    shared: bool,
    /// A stored theme's colours, unchanged: they can be saved.
    kept: bool,
    error: Option<String>,
}

/// The editor, with the theme's problems listed. A preview also shows the
/// page itself in the theme.
fn editor(mut cx: Ctx, e: Editor<'_>, preview: bool) -> Response {
    let parsed = theme::parse(e.source);
    let (problems, low): (Vec<String>, Vec<LowContrast>) = match &parsed {
        Ok(th) => (Vec::new(), theme::contrast_problems(th)),
        Err(ps) => (ps.iter().map(problem_text).collect(), Vec::new()),
    };
    let previewing = preview && parsed.is_ok();
    if previewing {
        cx.theme = Some(format!(
            "/theme/preview.css?s={}",
            url::form_urlencoded::byte_serialize(e.source.as_bytes()).collect::<String>()
        ));
    }
    let body = html! {
        h1 { (e.heading) }
        p { a href="/themes" { (t("← All themes")) } }
        @if let Some(err) = &e.error { p.errors role="alert" { (crate::i18n::msg(err)) } }
        @if !problems.is_empty() {
            div.errors role="alert" {
                p { (t("The theme has mistakes:")) }
                ul { @for p in &problems { li { (p) } } }
            }
        }
        @if !low.is_empty() {
            div.errors role="alert" {
                ul { @for c in &low { li { (contrast_text(c)) } } }
                @if !e.kept && low.iter().any(|c| c.blocking) {
                    p.small { (t("A theme with text this hard to read can be previewed but not saved.")) }
                }
            }
        }
        @if previewing {
            p.notice role="status" { (t("This page shows the theme as a preview. It isn't saved yet.")) }
        }
        form.stack method="post" action=(layout::as_me(&e.action, &cx.me)) {
            label { (t("Name")) input type="text" name="name" value=(e.name) maxlength="60" required; }
            label { (t("Theme"))
                textarea.theme-source name="source" rows="18" spellcheck="false" { (e.source) } }
            label.check { input type="checkbox" name="shared" checked[e.shared]; " " (t("Share with the forum, so others can use it and copy it")) }
            div.row {
                button.primary type="submit" name="do" value="save" { (t("Save")) }
                button type="submit" name="do" value="preview" { (t("Preview")) }
            }
        }
        h2 { (t("What a theme can set")) }
        p.small { (t("One setting per line, as key = value. Colours before any section are the theme's main look; with scheme = both, colours under a [dark] section are used when the device asks for dark mode. Comments go on their own line and start with #. Anything left out keeps the built-in value.")) }
        table.theme-reference {
            thead { tr { th scope="col" { (t("Setting")) } th scope="col" { (t("Values")) } } }
            tbody {
                @for (k, v) in theme::reference() {
                    tr { td { code { (k) } } td { code { (v) } } }
                }
            }
        }
    };
    let status = if problems.is_empty() && e.error.is_none() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let title = e.heading;
    (status, cx.page(title, "profile", &Flash::default(), body)).into_response()
}

#[derive(Deserialize)]
struct FromQuery {
    #[serde(default)]
    from: String,
}

async fn new_page(
    State(app): State<App>,
    Viewer(me): Viewer,
    Query(q): Query<FromQuery>,
) -> WebResult {
    let (name, source) = match themes::parse_key(&q.from) {
        Some(Pick::Preset(p)) => (
            tf("{} (copy)", &[&preset_name(p.slug)]),
            p.source.to_string(),
        ),
        Some(Pick::Theme(id)) => {
            let r = themes::visible(&app, Some(&me), id)
                .await?
                .ok_or(AppError::NotFound)?;
            (tf("{} (copy)", &[&r.name]), r.source)
        }
        _ => (String::new(), themes::STARTER.to_string()),
    };
    let cx = Ctx::new(&app, me).await?;
    Ok(editor(
        cx,
        Editor {
            action: "/themes/new".into(),
            heading: t("New theme"),
            name: &name,
            source: &source,
            shared: false,
            kept: false,
            error: None,
        },
        false,
    ))
}

#[derive(Deserialize)]
struct EditorForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    source: String,
    shared: Option<String>,
    #[serde(rename = "do", default)]
    action: String,
}

impl EditorForm {
    fn source(&self) -> String {
        self.source.replace("\r\n", "\n")
    }
}

async fn new_save(
    State(app): State<App>,
    Viewer(me): Viewer,
    Form(f): Form<EditorForm>,
) -> WebResult {
    let source = f.source();
    let shared = f.shared.is_some();
    let mut error = None;
    if f.action != "preview" {
        match themes::create(&app, &me, &f.name, &source, shared, app.now()).await {
            Ok(_) => return Ok(go("/themes", Some("Theme saved."))),
            Err(AppError::Invalid(m)) => error = Some(m),
            Err(e) => return Err(e.into()),
        }
    }
    let cx = Ctx::new(&app, me).await?;
    Ok(editor(
        cx,
        Editor {
            action: "/themes/new".into(),
            heading: t("New theme"),
            name: &f.name,
            source: &source,
            shared,
            kept: false,
            error,
        },
        f.action == "preview",
    ))
}

async fn edit_page(State(app): State<App>, Viewer(me): Viewer, Path(id): Path<i64>) -> WebResult {
    let r = themes::own(&app, &me, id).await?;
    let cx = Ctx::new(&app, me).await?;
    Ok(editor(
        cx,
        Editor {
            action: format!("/themes/{id}/edit"),
            heading: t("Edit theme"),
            name: &r.name,
            source: &r.source,
            shared: r.shared,
            kept: themes::kept(&r.source, &r.source),
            error: None,
        },
        false,
    ))
}

async fn edit_save(
    State(app): State<App>,
    Viewer(me): Viewer,
    Path(id): Path<i64>,
    Form(f): Form<EditorForm>,
) -> WebResult {
    let stored = themes::own(&app, &me, id).await?;
    let source = f.source();
    let shared = f.shared.is_some();
    let mut error = None;
    if f.action != "preview" {
        match themes::update(&app, &me, id, &f.name, &source, shared, app.now()).await {
            Ok(()) => return Ok(go("/themes", Some("Theme saved."))),
            Err(AppError::Invalid(m)) => error = Some(m),
            Err(e) => return Err(e.into()),
        }
    }
    let cx = Ctx::new(&app, me).await?;
    Ok(editor(
        cx,
        Editor {
            action: format!("/themes/{id}/edit"),
            heading: t("Edit theme"),
            name: &f.name,
            source: &source,
            shared,
            kept: themes::kept(&stored.source, &source),
            error,
        },
        f.action == "preview",
    ))
}

// ---------------------------------------------------------------- stylesheets

fn css_response(css: String, cache: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, cache),
        ],
        css,
    )
        .into_response()
}

/// `/theme/<key>-<hash>.css`. Anyone may load a preset or a shared theme
/// (the sign-in page uses the forum's default); a private theme only its
/// owner. The hash names the version, so a matching one can be cached for
/// good; a stale one gets the current CSS uncached.
async fn stylesheet(
    State(app): State<App>,
    headers: HeaderMap,
    Path(file): Path<String>,
) -> WebResult {
    let Some((key, hash)) = file.strip_suffix(".css").and_then(|s| s.rsplit_once('-')) else {
        return Err(WebError(AppError::NotFound));
    };
    let session = match session_id(&app, &headers) {
        Some(raw) => auth::session_state(&app, &raw, app.now()).await?,
        None => None,
    };
    let admin_mode = session.as_ref().is_some_and(|s| s.behind.is_some());
    let found = match themes::admin_mode_css(key).filter(|_| admin_mode) {
        Some(css) => Some(css),
        None => themes::stylesheet(&app, session.as_ref().map(|s| &s.me), key).await?,
    };
    let Some((css, current)) = found else {
        return Err(WebError(AppError::NotFound));
    };
    let cache = if hash == current {
        "private, max-age=31536000, immutable"
    } else {
        "no-store"
    };
    Ok(css_response(css, cache))
}

#[derive(Deserialize)]
struct PreviewQuery {
    #[serde(default)]
    s: String,
}

/// The editor's preview: the CSS for a theme that isn't saved. It needs to
/// parse; contrast isn't checked, so the problem can be seen.
async fn preview_css(Viewer(_): Viewer, Query(q): Query<PreviewQuery>) -> Response {
    match theme::parse(&q.s) {
        Ok(th) => css_response(theme::css(&th), "no-store"),
        Err(_) => (
            StatusCode::BAD_REQUEST,
            [(header::CACHE_CONTROL, "no-store")],
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_problem_has_text() {
        let p = theme::parse(
            "x\nfoo = 1\naccent = red\nradius = 99\nnav = big\n[x]\n[dark]\nnav = pills",
        )
        .unwrap_err();
        for text in p.iter().map(problem_text) {
            assert!(text.starts_with("Line "), "{text}");
        }
        let html: maud::Html = html! { (problem_text(&Problem::TooLong)) };
        assert!(html.into_string().contains("4000"));
    }
}
