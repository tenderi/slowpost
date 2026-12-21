//! Member posts are CommonMark. Raw HTML in a post is shown as text, never
//! interpreted; the result is sanitised again with ammonia as a second lock.
//! Images may only point at this forum's own uploads: a post can't make a
//! reader's browser fetch anything from elsewhere.

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};
use std::sync::LazyLock;

/// Where the HTML will be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<'a> {
    /// A forum page: images show as thumbnails linking to the full image.
    Web,
    /// An email: links become absolute, and images become links (a mail
    /// client can't pass the login check to load them).
    Email { base_url: &'a str },
}

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// `/uploads/123` → `Some(123)`.
pub fn upload_id(url: &str) -> Option<i64> {
    let rest = url.strip_prefix("/uploads/")?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) || rest.len() > 18 {
        return None;
    }
    rest.parse().ok()
}

/// Every `/uploads/N` a post's text mentions, as an image or a link.
pub fn referenced_uploads(md: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut rest = md;
    while let Some(i) = rest.find("/uploads/") {
        let after = &rest[i + "/uploads/".len()..];
        let digits: String = after
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .take(18)
            .collect();
        if let Ok(n) = digits.parse::<i64>()
            && !out.contains(&n)
        {
            out.push(n);
        }
        rest = after;
    }
    out
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// Quotes and lists nested deeper than this are flattened. The sanitiser's
/// work grows with the square of the depth, so a post of nothing but `>`
/// would otherwise take minutes to show, for every reader.
const MAX_NESTING: usize = 20;

/// Rewrites the event stream: raw HTML becomes text, images become our own
/// markup (or text, if they point anywhere but an upload), and nesting stops
/// at `MAX_NESTING`.
fn transform<'a>(md: &'a str, target: Target<'_>) -> Vec<Event<'a>> {
    let mut out = Vec::new();
    let mut depth = 0; // open quotes and lists, flattened ones included
    let mut image: Option<(String, String)> = None; // (dest, alt so far)
    for ev in Parser::new_ext(md, options()) {
        if let Some((_, alt)) = image.as_mut() {
            match ev {
                Event::End(TagEnd::Image) => {
                    let (dest, alt) = image.take().expect("inside an image");
                    out.push(image_html(&dest, &alt, target));
                }
                Event::Text(t) | Event::Code(t) => alt.push_str(&t),
                _ => {}
            }
            continue;
        }
        // An item is as deep as its list, so both go or both stay.
        let too_deep = match &ev {
            Event::Start(Tag::BlockQuote(_) | Tag::List(_)) => {
                depth += 1;
                depth > MAX_NESTING
            }
            Event::End(TagEnd::BlockQuote(_) | TagEnd::List(_)) => {
                depth -= 1;
                depth >= MAX_NESTING
            }
            Event::Start(Tag::Item) | Event::End(TagEnd::Item) => depth > MAX_NESTING,
            _ => false,
        };
        if too_deep {
            continue;
        }
        match ev {
            Event::Start(Tag::Image { dest_url, .. }) => {
                image = Some((dest_url.to_string(), String::new()));
            }
            Event::Html(h) | Event::InlineHtml(h) => out.push(Event::Text(h)),
            other => out.push(other),
        }
    }
    out
}

fn image_html<'a>(dest: &str, alt: &str, target: Target<'_>) -> Event<'a> {
    let alt_e = escape(alt);
    let html = match (upload_id(dest), target) {
        (Some(id), Target::Web) => format!(
            "<a class=\"img\" href=\"/uploads/{id}\"><img src=\"/uploads/{id}/thumb\" alt=\"{alt_e}\" loading=\"lazy\"></a>"
        ),
        (Some(id), Target::Email { base_url }) => {
            let label = if alt.trim().is_empty() {
                "image".to_string()
            } else {
                alt_e
            };
            format!(
                "<a href=\"{}/uploads/{id}\">[{label}]</a>",
                escape(base_url)
            )
        }
        (None, _) => format!(
            "[image: {}]",
            escape(if alt.is_empty() { dest } else { alt })
        ),
    };
    Event::Html(CowStr::from(html))
}

static WEB_CLEANER: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
    let mut b = ammonia::Builder::default();
    b.link_rel(Some("noopener noreferrer nofollow"))
        .add_tag_attributes("a", &["class"])
        .add_tag_attributes("img", &["loading"])
        .add_tag_attributes("input", &["type", "checked", "disabled"])
        .add_tags(&["input"])
        .attribute_filter(|el, attr, value| {
            let refused = (el == "img" && attr == "src" && !value.starts_with("/uploads/"))
                || (el == "a" && attr == "class" && value != "img");
            if refused { None } else { Some(value.into()) }
        });
    b
});

/// Renders a post body to safe HTML.
pub fn render(md: &str, target: Target<'_>) -> String {
    let mut raw = String::with_capacity(md.len() * 3 / 2);
    html::push_html(&mut raw, transform(md, target).into_iter());
    match target {
        Target::Web => WEB_CLEANER.clean(&raw).to_string(),
        Target::Email { base_url } => {
            let base = url::Url::parse(&format!("{base_url}/")).ok();
            let mut b = ammonia::Builder::default();
            b.link_rel(Some("noopener noreferrer nofollow"));
            if let Some(base) = base {
                b.url_relative(ammonia::UrlRelative::RewriteWithBase(base));
            }
            b.rm_tags(&["img"]);
            b.clean(&raw).to_string()
        }
    }
}

/// Plain text of a post, for excerpts and plain-text email.
pub fn plain_text(md: &str) -> String {
    let mut out = String::new();
    for ev in Parser::new_ext(md, options()) {
        match ev {
            Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => {
                out.push_str(&t)
            }
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock,
            ) => out.push(' '),
            Event::Start(Tag::Image { .. }) => out.push_str("[image] "),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first `max` characters of a post's plain text, cut at a word.
pub fn excerpt(md: &str, max: usize) -> String {
    let text = plain_text(md);
    if text.chars().count() <= max {
        return text;
    }
    let cut: String = text.chars().take(max).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max / 2 => &cut[..i],
        _ => &cut[..],
    };
    format!("{}…", cut.trim_end_matches([',', '.', ';', ':']))
}

/// A quotation of `text` (a whole post, or the part a reader selected) for
/// the start of a reply.
pub fn quote(author: &str, text: &str) -> String {
    let mut out = format!("> **{}** wrote:\n>\n", author.replace(['*', '\n'], ""));
    for line in text.trim().lines() {
        if line.trim().is_empty() {
            out.push_str(">\n");
        } else {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web(md: &str) -> String {
        render(md, Target::Web)
    }

    #[test]
    fn deep_nesting_is_flattened() {
        let max = crate::domain::text::MAX_BODY;
        for md in [
            format!("{}deep", ">".repeat(max - 4)),
            format!("{}deep", "- ".repeat(max / 2 - 2)),
            format!("{}deep", "1. ".repeat(max / 3 - 2)),
            format!("{}deep", "> - ".repeat(max / 4 - 1)),
        ] {
            let t = std::time::Instant::now();
            let h = web(&md);
            // Seconds are generous here; unflattened, these take minutes.
            assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
            assert!(h.contains("deep"));
            let opened = h.matches("<blockquote>").count()
                + h.matches("<ul>").count()
                + h.matches("<ol>").count();
            assert_eq!(opened, MAX_NESTING);
            assert_eq!(h.matches("<li>").count(), h.matches("</li>").count());
        }
        // Up to the limit nothing changes, and what follows is unaffected.
        let h = web(&format!("{}in\n\nout", ">".repeat(MAX_NESTING)));
        assert_eq!(h.matches("<blockquote>").count(), MAX_NESTING);
        assert!(h.trim_end().ends_with("<p>out</p>"), "{h}");
    }

    #[test]
    fn basic_markdown() {
        let h = web("# Hi\n\nSome *text* and `code`.\n\n- a\n- b");
        assert!(h.contains("<h1>Hi</h1>"));
        assert!(h.contains("<em>text</em>"));
        assert!(h.contains("<code>code</code>"));
        assert!(h.contains("<li>a</li>"));
        assert!(web("| a | b |\n|---|---|\n| 1 | 2 |").contains("<table>"));
        assert!(web("~~gone~~").contains("<del>gone</del>"));
    }

    #[test]
    fn raw_html_is_text() {
        let h = web("<script>alert(1)</script>\n\nhello <b onclick=x>bold</b>");
        assert!(!h.contains("<script"));
        assert!(!h.contains("<b"));
        assert!(h.contains("&lt;script&gt;"));
        assert!(h.contains("&lt;b onclick=x&gt;"));
    }

    #[test]
    fn links_are_safe() {
        let h = web("[x](javascript:alert(1)) [y](https://example.org)");
        assert!(!h.contains("javascript:"));
        assert!(h.contains("href=\"https://example.org\""));
        assert!(h.contains("rel=\"noopener noreferrer nofollow\""));
    }

    #[test]
    fn images_only_from_uploads() {
        let h = web("![cat](/uploads/12)");
        assert!(h.contains("<a class=\"img\" href=\"/uploads/12\""));
        assert!(h.contains("<img src=\"/uploads/12/thumb\" alt=\"cat\" loading=\"lazy\">"));
        let ext = web("![tracker](https://evil.example/pixel.gif)");
        assert!(!ext.contains("<img"));
        assert!(ext.contains("[image: tracker]"));
        assert!(!web("![](/uploads/12/../../x)").contains("<img"));
        let tricky = web("![\"><script>](/uploads/1)");
        assert!(tricky.contains("alt=\"&quot;"), "{tricky}");
        assert!(!tricky.contains("\"><script>"), "{tricky}");
        assert_eq!(upload_id("/uploads/7"), Some(7));
        assert_eq!(upload_id("/uploads/"), None);
        assert_eq!(upload_id("/uploads/7x"), None);
    }

    #[test]
    fn email_target() {
        let base = "https://f.example";
        let h = render(
            "![sunset](/uploads/3) [thread](/t/4)",
            Target::Email { base_url: base },
        );
        assert!(h.contains("href=\"https://f.example/uploads/3\""));
        assert!(h.contains("[sunset]"));
        assert!(h.contains("href=\"https://f.example/t/4\""));
        assert!(!h.contains("<img"));
        let unnamed = render("![](/uploads/3)", Target::Email { base_url: base });
        assert!(unnamed.contains("[image]"));
    }

    #[test]
    fn task_lists() {
        let h = web("- [x] done\n- [ ] todo");
        assert!(h.contains("checked"));
        assert!(h.contains("type=\"checkbox\""));
    }

    #[test]
    fn plain_text_and_excerpts() {
        assert_eq!(
            plain_text("# Title\n\nOne *two*\nthree.\n\n![x](/uploads/1)"),
            "Title One two three. [image] x"
        );
        let long = "word ".repeat(100);
        let e = excerpt(&long, 40);
        assert!(e.ends_with('…'));
        assert!(e.chars().count() <= 41);
        assert_eq!(excerpt("short", 40), "short");
    }

    #[test]
    fn quoting() {
        assert_eq!(
            quote("Anna", "first line\n\nsecond"),
            "> **Anna** wrote:\n>\n> first line\n>\n> second\n\n"
        );
        assert!(quote("A*n*na", "x").starts_with("> **Anna**"));
    }
}
