//! Member posts are CommonMark. Raw HTML in a post is shown as text, never
//! interpreted; the result is sanitised again with ammonia as a second lock.
//! Images may only point at this forum's own uploads: a post can't make a
//! reader's browser fetch anything from elsewhere.

use super::spoiler::{self, Piece};
use pulldown_cmark::{
    Alignment, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd, html,
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

/// A footnote label. The parser matches references to definitions with
/// Unicode case folding, so `[^Cold]` finds `[^cold]:`; so must we.
type Label = unicase::UniCase<String>;

/// Where the HTML will be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<'a> {
    /// A forum page: images show as thumbnails linking to the full image.
    /// `spoiler` is the word on a closed spoiler, and `image` the one for an
    /// image that isn't shown.
    Web { spoiler: &'a str, image: &'a str },
    /// An email: links become absolute, and images become links (a mail
    /// client can't pass the login check to load them). Spoilers are left
    /// out: nothing in an email can be opened later.
    Email {
        base_url: &'a str,
        spoiler: Hidden<'a>,
        image: &'a str,
    },
}

/// The words for what an excerpt doesn't show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Words<'a> {
    pub spoiler: &'a str,
    pub image: &'a str,
}

/// What an email says in place of a spoiler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hidden<'a> {
    /// The word "Spoiler".
    pub label: &'a str,
    /// "Read it on the forum".
    pub read: &'a str,
    /// Where it can be read.
    pub url: &'a str,
}

/// "Spoiler: The ending", or the word alone.
fn spoiler_label(word: &str, title: &str) -> String {
    if title.is_empty() {
        word.to_string()
    } else {
        format!("{word}: {title}")
    }
}

pub(super) fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
}

/// Footnote ids must be unique on a page that shows many posts. A post is
/// rendered with its own scope (`p` and its id); text without one, such as
/// a preview, uses `h` and a hash of the text.
fn hash_scope(md: &str) -> String {
    // FNV-1a: stable across builds and platforms, unlike std's hasher.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in md.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("h{:08x}", h as u32)
}

/// A scope is a letter and up to 19 digits or hex digits.
fn is_scope(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some('a'..='z'))
        && (2..=20).contains(&s.len())
        && c.all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// `fn-p12-3` or `fnref-p12-3`: the only ids a post may carry.
fn is_footnote_id(v: &str) -> bool {
    let Some(rest) = v.strip_prefix("fn-").or_else(|| v.strip_prefix("fnref-")) else {
        return false;
    };
    let Some((scope, n)) = rest.rsplit_once('-') else {
        return false;
    };
    is_scope(scope) && !n.is_empty() && n.len() <= 4 && n.bytes().all(|b| b.is_ascii_digit())
}

/// A list item's number. The parser takes nine digits at most.
fn is_number(v: &str) -> bool {
    (1..=9).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit())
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

/// The footnotes a text shows, in number order: those its body refers to,
/// in order of first use, then those their notes refer to, each once. A
/// note nothing reaches is left out, with whatever only it refers to.
pub(super) fn reachable(
    from_body: Vec<Label>,
    refs_in_note: impl Fn(&Label) -> Vec<Label>,
) -> Vec<Label> {
    let mut numbers: Vec<Label> = Vec::new();
    let mut seen: HashSet<Label> = HashSet::new();
    let mut add = |numbers: &mut Vec<Label>, labels: Vec<Label>| {
        for l in labels {
            if seen.insert(l.clone()) {
                numbers.push(l);
            }
        }
    };
    add(&mut numbers, from_body);
    let mut i = 0;
    while i < numbers.len() {
        let more = refs_in_note(&numbers[i]);
        add(&mut numbers, more);
        i += 1;
    }
    numbers
}

/// The number each item of a numbered list shows, by where the item begins in
/// `md`, and whether that breaks the count, so that it has to be written out.
///
/// Markdown counts on from a list's first number, whatever the others say.
/// But a Finnish date or ordinal at the start of a line is written like a
/// list item ("24. joulukuuta"), and must stay as it is. So the typed numbers
/// count, unless they are all the same: that is how one writes a list for
/// Markdown to number.
fn item_numbers(md: &str) -> HashMap<usize, (u64, bool)> {
    let mut numbers = HashMap::new();
    let numbered = |w: &[u8]| matches!(w, [d, b'.' | b')'] if d.is_ascii_digit());
    if !md.as_bytes().windows(2).any(numbered) {
        return numbers;
    }
    // The items of each open list, unless it has bullets.
    let mut lists: Vec<Option<Vec<(usize, u64)>>> = Vec::new();
    for (ev, at) in Parser::new_ext(md, options()).into_offset_iter() {
        match ev {
            Event::Start(Tag::List(first)) => lists.push(first.map(|_| Vec::new())),
            Event::Start(Tag::Item) => {
                let text = md[at.start..].trim_start();
                let digits = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
                if let Some(Some(items)) = lists.last_mut()
                    && let Ok(n) = text[..digits].parse()
                {
                    items.push((at.start, n));
                }
            }
            Event::End(TagEnd::List(_)) => {
                let items = lists.pop().flatten().unwrap_or_default();
                let Some(&(_, first)) = items.first() else {
                    continue;
                };
                let same = items.len() > 1 && items.iter().all(|(_, n)| *n == first);
                let mut next = first;
                for (at, typed) in items {
                    let n = if same { next } else { typed };
                    numbers.insert(at, (n, n != next));
                    next = n + 1;
                }
            }
            _ => {}
        }
    }
    numbers
}

/// Rewrites the event stream: raw HTML becomes text, images become our own
/// markup (or text, if they point anywhere but an upload), nesting stops at
/// `MAX_NESTING`, and footnotes are numbered and gathered at the end. Where
/// `md` has a spoiler's placeholder, its HTML from `spoilers` goes in.
fn transform<'a>(
    md: &'a str,
    target: Target<'_>,
    scope: &str,
    spoilers: &[String],
) -> Vec<Event<'a>> {
    let numbers = item_numbers(md);
    let mut main = Vec::new();
    // Each definition's events by label, references inside them untouched.
    // Labels match without regard to case, as the parser matches them.
    let mut defs: HashMap<Label, Vec<Event<'a>>> = HashMap::new();
    let mut in_def: Option<(Label, Vec<Event<'a>>)> = None;
    let mut nested = 0; // definitions inside that one
    let mut placed: HashSet<usize> = HashSet::new();
    let mut depth = 0; // open quotes and lists, flattened ones included
    let mut image: Option<(String, String)> = None; // (dest, alt so far)
    let mut linked = false; // inside a link
    let mut columns = Vec::new(); // the open table's, by alignment
    let (mut column, mut cell) = (0, "td");
    for (ev, at) in Parser::new_ext(md, options()).into_offset_iter() {
        let out = match in_def.as_mut() {
            Some((_, events)) => events,
            None => &mut main,
        };
        if let Some((_, alt)) = image.as_mut() {
            match ev {
                Event::End(TagEnd::Image) => {
                    let (dest, alt) = image.take().expect("inside an image");
                    out.push(image_html(&dest, &alt, target, linked));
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
        match &ev {
            Event::Start(Tag::Link { .. }) => linked = true,
            Event::End(TagEnd::Link) => linked = false,
            _ => {}
        }
        if let Event::Html(t) | Event::InlineHtml(t) | Event::Text(t) | Event::Code(t) = &ev
            && let Some(pieces) = spoiler::pieces(t)
        {
            out.extend(pieces.into_iter().filter_map(|p| match p {
                Piece::Text(t) => Some(Event::Text(t.to_string().into())),
                Piece::Spoiler(i) => {
                    placed.insert(i);
                    spoilers.get(i).map(|s| Event::Html(s.clone().into()))
                }
            }));
            continue;
        }
        match ev {
            Event::Start(Tag::Image { dest_url, .. }) => {
                image = Some((dest_url.to_string(), String::new()));
            }
            Event::Html(h) | Event::InlineHtml(h) => out.push(Event::Text(h)),
            Event::Start(Tag::Item) => out.push(match numbers.get(&at.start) {
                Some((n, true)) => Event::Html(CowStr::from(format!("<li value=\"{n}\">"))),
                _ => ev,
            }),
            Event::Start(Tag::Table(alignments)) => {
                columns.clone_from(&alignments);
                out.push(Event::Start(Tag::Table(alignments)));
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                column = 0;
                cell = match ev {
                    Event::Start(Tag::TableHead) => "th",
                    _ => "td",
                };
                out.push(ev);
            }
            // An attribute, since the cleaner drops styles.
            Event::Start(Tag::TableCell) => {
                let align = match columns.get(column) {
                    Some(Alignment::Left) => "left",
                    Some(Alignment::Center) => "center",
                    Some(Alignment::Right) => "right",
                    Some(Alignment::None) | None => "",
                };
                column += 1;
                out.push(match align {
                    "" => ev,
                    a => Event::Html(CowStr::from(format!("<{cell} align=\"{a}\">"))),
                });
            }
            // The cleaner drops form fields from emails.
            Event::TaskListMarker(done) if matches!(target, Target::Email { .. }) => {
                out.push(Event::Text(if done { "☑ " } else { "☐ " }.into()));
            }
            Event::Start(Tag::FootnoteDefinition(label)) => {
                // A definition inside another is kept where it is.
                if in_def.is_none() {
                    in_def = Some((Label::new(label.to_string()), Vec::new()));
                } else {
                    nested += 1;
                }
            }
            Event::End(TagEnd::FootnoteDefinition) if nested > 0 => nested -= 1,
            Event::End(TagEnd::FootnoteDefinition) => {
                if let Some((label, events)) = in_def.take() {
                    defs.entry(label).or_insert(events);
                }
            }
            other => out.push(other),
        }
    }
    if let Some((label, events)) = in_def.take() {
        defs.entry(label).or_insert(events);
    }
    // One whose place Markdown made nothing of, such as in an image's
    // description, comes last. It must not be lost.
    let lost = spoilers.iter().enumerate();
    let lost = lost.filter(|(i, _)| !placed.contains(i) && spoiler::has_place(md, *i));
    main.extend(lost.map(|(_, s)| Event::Html(s.clone().into())));

    // Number the footnotes the text refers to, in order of first use, then
    // those their notes refer to, each once. A note nothing reaches is
    // dropped, along with whatever it refers to.
    let refs = |events: &[Event<'_>]| -> Vec<Label> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::FootnoteReference(l) => Some(Label::new(l.to_string())),
                _ => None,
            })
            .collect()
    };
    let numbers = reachable(refs(&main), |label| {
        defs.get(label)
            .map(|events| refs(events))
            .unwrap_or_default()
    });
    let number: HashMap<&Label, usize> = numbers.iter().zip(1..).collect();

    // References become numbered links; only a footnote's first reference
    // carries the id its backlink leads to.
    let mut linked: HashSet<usize> = HashSet::new();
    let mut render_refs = |events: Vec<Event<'a>>| -> Vec<Event<'a>> {
        events
            .into_iter()
            .map(|e| match e {
                Event::FootnoteReference(l) => {
                    let l = Label::new(l.to_string());
                    let n = number.get(&l).copied().unwrap_or(0);
                    Event::InlineHtml(CowStr::from(match target {
                        Target::Web { .. } if linked.insert(n) => format!(
                            "<sup class=\"fn-ref\"><a href=\"#fn-{scope}-{n}\" id=\"fnref-{scope}-{n}\">{n}</a></sup>"
                        ),
                        Target::Web { .. } => format!(
                            "<sup class=\"fn-ref\"><a href=\"#fn-{scope}-{n}\">{n}</a></sup>"
                        ),
                        Target::Email { .. } => format!("<sup>[{n}]</sup>"),
                    }))
                }
                other => other,
            })
            .collect()
    };
    let mut main = render_refs(main);
    if !numbers.is_empty() {
        main.push(Event::Html(CowStr::from("<div class=\"footnotes\"><ol>\n")));
        for (i, label) in numbers.iter().enumerate() {
            let n = i + 1;
            let events = defs.remove(label).unwrap_or_default();
            main.push(Event::Html(CowStr::from(match target {
                Target::Web { .. } => format!("<li id=\"fn-{scope}-{n}\">"),
                Target::Email { .. } => "<li>".to_string(),
            })));
            main.extend(render_refs(events));
            if matches!(target, Target::Web { .. }) {
                main.push(Event::Html(CowStr::from(format!(
                    "<a href=\"#fnref-{scope}-{n}\" class=\"fn-back\" aria-label=\"↩\">↩</a>"
                ))));
            }
            main.push(Event::Html(CowStr::from("</li>\n")));
        }
        main.push(Event::Html(CowStr::from("</ol></div>\n")));
    }
    main
}

/// An image that opens in full, except inside a link (`linked`): links
/// can't nest, and that one is the writer's.
fn image_html<'a>(dest: &str, alt: &str, target: Target<'_>, linked: bool) -> Event<'a> {
    let alt_e = escape(alt);
    let (Target::Web { image: word, .. } | Target::Email { image: word, .. }) = target;
    let html = match (upload_id(dest), target) {
        (Some(id), Target::Web { .. }) => {
            let img = format!("<img src=\"/uploads/{id}/thumb\" alt=\"{alt_e}\" loading=\"lazy\">");
            if linked {
                img
            } else {
                format!("<a class=\"img\" href=\"/uploads/{id}\">{img}</a>")
            }
        }
        (Some(id), Target::Email { base_url, .. }) => {
            let label = if alt.trim().is_empty() {
                escape(word)
            } else {
                alt_e
            };
            if linked {
                format!("[{label}]")
            } else {
                format!(
                    "<a href=\"{}/uploads/{id}\">[{label}]</a>",
                    escape(base_url)
                )
            }
        }
        (None, _) => format!(
            "[{}: {}]",
            escape(word),
            escape(if alt.is_empty() { dest } else { alt })
        ),
    };
    Event::Html(CowStr::from(html))
}

static WEB_CLEANER: LazyLock<ammonia::Builder<'static>> = LazyLock::new(|| {
    let mut b = ammonia::Builder::default();
    b.link_rel(Some("noopener noreferrer nofollow"))
        .add_tag_attributes("a", &["class", "id"])
        .add_tag_attributes("li", &["id", "value"])
        .add_tag_attributes("sup", &["class"])
        .add_tag_attributes("div", &["class"])
        .add_tag_attributes("img", &["loading"])
        .add_tag_attributes("details", &["class"])
        .add_tag_attributes("input", &["type", "checked", "disabled"])
        .add_tags(&["input"])
        .attribute_filter(|el, attr, value| {
            let refused = (el == "img" && attr == "src" && !value.starts_with("/uploads/"))
                || (el == "a" && attr == "class" && value != "img" && value != "fn-back")
                || (attr == "id" && !is_footnote_id(value))
                || (el == "li" && attr == "value" && !is_number(value))
                || (el == "sup" && attr == "class" && value != "fn-ref")
                || (el == "div" && attr == "class" && value != "footnotes")
                || (el == "details" && attr == "class" && value != "spoiler");
            if refused { None } else { Some(value.into()) }
        });
    b
});

/// HTML that still has to go through a sanitiser.
fn unsafe_html(md: &str, target: Target<'_>, scope: &str, spoilers: &[String]) -> String {
    let mut raw = String::with_capacity(md.len() * 3 / 2);
    html::push_html(&mut raw, transform(md, target, scope, spoilers).into_iter());
    raw
}

/// A spoiler as `<details>`, which opens without a script; in an email, a
/// link to the post instead. `scope` keeps its footnotes apart from the
/// post's own: they stay inside, since they may give it away.
fn spoiler_html(s: &spoiler::Spoiler, target: Target<'_>, scope: &str) -> String {
    match target {
        Target::Web { spoiler, .. } => {
            // `app.js` reads the title from the <b> when it quotes a part.
            let title = match s.title.as_str() {
                "" => String::new(),
                title => format!(": <b>{}</b>", escape(title)),
            };
            format!(
                "<details class=\"spoiler\"><summary>{}{title}</summary>\n{}</details>\n",
                escape(spoiler),
                unsafe_html(&s.md, target, scope, &[])
            )
        }
        Target::Email { spoiler, .. } => format!(
            "<p>[{}. <a href=\"{}\">{}</a>]</p>\n",
            escape(&spoiler_label(spoiler.label, &s.title)),
            escape(spoiler.url),
            escape(spoiler.read)
        ),
    }
}

/// `md` with the forum's address in front of links and images that lead to
/// the forum itself, for reading elsewhere.
fn full_addresses(md: &str, base_url: &str) -> String {
    let local = |dest: &str| dest.starts_with('/') && !dest.starts_with("//");
    relink(md, |dest, typed| {
        local(dest).then(|| format!("{base_url}{typed}"))
    })
}

/// `md` with another address in the links and images `to` gives one for, from
/// the address and the way it's typed. The rest of the text stays as typed:
/// titles, link texts and examples in code too.
fn relink(md: &str, to: impl Fn(&str, &str) -> Option<String>) -> String {
    with_places(md, address_places(md, to))
}

/// The addresses in `md` that `to` gives another for, and those.
fn address_places(
    md: &str,
    to: impl Fn(&str, &str) -> Option<String>,
) -> Vec<(Range<usize>, String)> {
    let mut places = Vec::new();
    // The address of a link that leads to `dest` is the next thing in `md`
    // after `from`.
    let mut place = |from: usize, dest: &str| {
        if let Some(at) = address_after(md, from)
            && let typed = &md[at.clone()]
            && (typed == dest || typed.contains(['\\', '&']))
            && let Some(new) = to(dest, typed)
        {
            places.push((at, new));
        }
    };
    let parser = Parser::new_ext(md, options());
    for (_, def) in parser.reference_definitions().iter() {
        // `[label]: address "title"`
        if let Some(i) = unescaped(&md[def.span.clone()], ']') {
            place(def.span.start + i + "]:".len(), &def.dest);
        }
    }
    // The links and images around the current place, each with where its text
    // ends as far as is known: `[text](address "title")`.
    let mut open: Vec<(LinkType, String, usize)> = Vec::new();
    for (ev, at) in parser.into_offset_iter() {
        let link = match &ev {
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => Some((*link_type, dest_url, at.start + "[".len())),
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                ..
            }) => Some((*link_type, dest_url, at.start + "![".len())),
            _ => None,
        };
        if let Some((kind, dest, text)) = link {
            open.push((kind, dest.to_string(), text));
            continue;
        }
        if matches!(ev, Event::End(TagEnd::Link | TagEnd::Image))
            && let Some((LinkType::Inline, dest, text)) = open.pop()
            && let Some(i) = md[text..at.end].find("](")
        {
            place(text + i + "](".len(), &dest);
        }
        if let Some((_, _, text)) = open.last_mut() {
            *text = at.end.max(*text);
        }
    }
    places
}

/// `md` with other text at those places.
fn with_places(md: &str, mut places: Vec<(Range<usize>, String)>) -> String {
    places.sort_unstable_by_key(|(at, _)| at.start);
    let mut out = String::with_capacity(md.len() + places.len() * 40);
    let mut done = 0;
    for (at, new) in places {
        // They don't overlap. If they ever did, better a link as typed than
        // a crash.
        if at.start < done {
            continue;
        }
        out.push_str(&md[done..at.start]);
        out.push_str(&new);
        done = at.end;
    }
    out + &md[done..]
}

/// Where the first `end` without a backslash before it is.
fn unescaped(s: &str, end: char) -> Option<usize> {
    let mut escaped = false;
    s.char_indices().find_map(|(i, c)| {
        let found = c == end && !escaped;
        escaped = c == '\\' && !escaped;
        found.then_some(i)
    })
}

/// The address that a link or a definition has after `from`, without the
/// `<>` that may be around it.
fn address_after(md: &str, from: usize) -> Option<Range<usize>> {
    // Spaces may come first, and a new line, which in a quote starts with `>`.
    let mut new_line = false;
    let (i, first) = md[from..].char_indices().find(|&(_, c)| {
        new_line |= c == '\n' || c == '\r';
        !(c.is_ascii_whitespace() || c == '\x0b' || (c == '>' && new_line))
    })?;
    let start = from + i;
    if first == '<' {
        let start = start + 1;
        return Some(start..start + unescaped(&md[start..], '>')?);
    }
    let (mut depth, mut escaped) = (0, false);
    let len = md[start..].char_indices().find_map(|(i, c)| {
        let ends =
            c.is_ascii_whitespace() || c.is_ascii_control() || (c == ')' && !escaped && depth == 0);
        match c {
            '(' if !escaped => depth += 1,
            ')' if !escaped => depth -= 1,
            _ => {}
        }
        escaped = c == '\\' && !escaped;
        ends.then_some(i)
    });
    Some(start..len.map_or(md.len(), |len| start + len))
}

/// `md` with its images, and links to them, pointing at the files `file`
/// knows of.
pub fn with_image_files(md: &str, file: impl Fn(i64) -> Option<String>) -> String {
    let md = spoiler::unmarked(md);
    // A spoiler's text is parsed on its own, as when it's shown: in the whole
    // post it could be part of the HTML before it.
    let mut places = Vec::new();
    for source in spoiler::sources(&md) {
        let found = address_places(&source.text, |dest, _| file(upload_id(dest)?));
        places.extend(found.into_iter().filter_map(|(at, new)| {
            let start = source.origin(at.start)?;
            Some((start..start + at.len(), new))
        }));
    }
    with_places(&md, places)
}

/// A post's Markdown for the text part of an email, without its spoilers.
pub fn mail_text(md: &str, base_url: &str, spoiler: Hidden<'_>) -> String {
    let visible = spoiler::split(md).map(|split| {
        split.visible(|title| {
            format!(
                "[{}. {}: {}]",
                spoiler_label(spoiler.label, title),
                spoiler.read,
                spoiler.url
            )
        })
    });
    full_addresses(visible.as_deref().unwrap_or(md).trim(), base_url)
}

/// The Markdown anyone may see at a glance: each spoiler is only its name.
/// None if there are no spoilers, and so nothing to hide.
pub fn without_spoilers(md: &str, word: &str) -> Option<String> {
    spoiler::split(md).map(|s| s.visible(|title| format!("[{}]", spoiler_label(word, title))))
}

/// How many words there are to read, spoilers included.
pub fn word_count(md: &str) -> usize {
    let count = |md: &str| parsed_text(md, &[], "image").split_whitespace().count();
    match spoiler::split(md) {
        None => count(md),
        Some(split) => {
            count(&split.outer) + split.spoilers.iter().map(|s| count(&s.md)).sum::<usize>()
        }
    }
}

/// Renders text to safe HTML. Footnote ids are scoped by a hash of the
/// text; use `render_in` for posts, which have a scope of their own.
pub fn render(md: &str, target: Target<'_>) -> String {
    render_in(md, target, &hash_scope(md))
}

/// Renders a post body to safe HTML, with footnote ids scoped by `scope`
/// (a letter and digits, such as `p12`), unique on the page.
pub fn render_in(md: &str, target: Target<'_>, scope: &str) -> String {
    let scope = if is_scope(scope) {
        scope.to_string()
    } else {
        hash_scope(md)
    };
    let raw = match spoiler::split(md) {
        None => unsafe_html(md, target, &scope, &[]),
        Some(split) => {
            let hidden: Vec<String> = split
                .spoilers
                .iter()
                .enumerate()
                .map(|(i, s)| spoiler_html(s, target, &format!("{scope}a{i}")))
                .collect();
            unsafe_html(&split.outer, target, &scope, &hidden)
        }
    };
    match target {
        Target::Web { .. } => WEB_CLEANER.clean(&raw).to_string(),
        Target::Email { base_url, .. } => {
            let base = url::Url::parse(&format!("{base_url}/")).ok();
            let mut b = ammonia::Builder::default();
            b.link_rel(Some("noopener noreferrer nofollow"));
            if let Some(base) = base {
                b.url_relative(ammonia::UrlRelative::RewriteWithBase(base));
            }
            b.rm_tags(&["img"])
                .add_tag_attributes("li", &["value"])
                .attribute_filter(|el, attr, value| {
                    let refused = el == "li" && attr == "value" && !is_number(value);
                    (!refused).then(|| value.into())
                });
            b.clean(&raw).to_string()
        }
    }
}

/// Plain text of a post, for excerpts. A spoiler is only its name in
/// brackets, after the word for one.
pub fn plain_text(md: &str, words: Words<'_>) -> String {
    match spoiler::split(md) {
        None => parsed_text(md, &[], words.image),
        Some(split) => {
            let names: Vec<String> = split
                .spoilers
                .iter()
                .map(|s| format!("[{}] ", spoiler_label(words.spoiler, &s.title)))
                .collect();
            parsed_text(&split.outer, &names, words.image)
        }
    }
}

/// The plain text of `md`, with `names` for its spoilers' placeholders and
/// `image` for its images.
fn parsed_text(md: &str, names: &[String], image: &str) -> String {
    let numbers = item_numbers(md);
    // The body's text, then each note's, with the references in each, so
    // that only the notes the page would show are kept.
    let mut body = (String::new(), Vec::new());
    let mut notes: Vec<(Label, (String, Vec<Label>))> = Vec::new();
    let mut in_note: Option<(Label, (String, Vec<Label>))> = None;
    let mut nested = 0; // definitions inside that one
    for (ev, at) in Parser::new_ext(md, options()).into_offset_iter() {
        if let Event::Start(Tag::FootnoteDefinition(label)) = &ev {
            if in_note.is_none() {
                in_note = Some((Label::new(label.to_string()), (String::new(), Vec::new())));
            } else {
                nested += 1;
            }
            continue;
        }
        if let Event::End(TagEnd::FootnoteDefinition) = &ev {
            if nested > 0 {
                nested -= 1;
            } else if let Some(n) = in_note.take() {
                notes.push(n);
            }
            continue;
        }
        let (out, refs) = match in_note.as_mut() {
            Some((_, n)) => (&mut n.0, &mut n.1),
            None => (&mut body.0, &mut body.1),
        };
        match ev {
            Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => {
                match spoiler::pieces(&t) {
                    None => out.push_str(&t),
                    Some(pieces) => pieces.iter().for_each(|p| match p {
                        Piece::Text(t) => out.push_str(t),
                        Piece::Spoiler(i) => out.push_str(names.get(*i).map_or("", |n| n)),
                    }),
                }
            }
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            // An item's own text ends where a list inside it begins.
            Event::Start(Tag::List(_))
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::TableCell,
            ) => out.push(' '),
            Event::Start(Tag::Image { .. }) => {
                out.push_str(&format!("[{image}] "));
            }
            Event::Start(Tag::Item) => {
                if let Some((n, _)) = numbers.get(&at.start) {
                    out.push_str(&format!("{n}. "));
                }
            }
            Event::FootnoteReference(label) => {
                out.push('[');
                out.push_str(typed_label(&label));
                out.push(']');
                refs.push(Label::new(label.to_string()));
            }
            _ => {}
        }
    }
    if let Some(n) = in_note.take() {
        notes.push(n);
    }
    let (mut out, body_refs) = body;
    let shown = reachable(body_refs, |label| {
        notes
            .iter()
            .find(|(l, _)| l == label)
            .map(|(_, n)| n.1.clone())
            .unwrap_or_default()
    });
    for label in &shown {
        if let Some((_, (text, _))) = notes.iter().find(|(l, _)| l == label) {
            out.push(' ');
            out.push_str(text);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first `max` characters of a post's plain text, cut at a word.
pub fn excerpt(md: &str, max: usize, words: Words<'_>) -> String {
    let text = plain_text(md, words);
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

/// `md` with `of` before each footnote's label: `[^1]` becomes `[^p12-1]`.
/// Two notes with one label are the same note to Markdown, so a reply with a
/// note of its own would show the quoted one instead.
fn own_labels(md: &str, of: &str) -> String {
    let md = spoiler::unmarked(md);
    // What is a label, and what only looks like one, depends on where the
    // text is parsed, so these are the texts that are when it's shown.
    let mut labels: Vec<usize> = Vec::new();
    for source in spoiler::sources(&md) {
        for (ev, at) in Parser::new_ext(&source.text, options()).into_offset_iter() {
            if let Event::FootnoteReference(_) | Event::Start(Tag::FootnoteDefinition(_)) = ev
                && let Some(open) = source.text[at.start..].find("[^")
            {
                // `[^ 1]` is the same label as `[^1]`.
                let label = &source.text[at.start + open + 2..];
                let typed = source.text.len() - label.trim_start().len();
                labels.extend(source.origin(typed));
            }
        }
    }
    labels.sort_unstable();
    labels.dedup();
    let mut out = String::with_capacity(md.len() + labels.len() * (of.len() + 1));
    let mut done = 0;
    for at in labels {
        out.push_str(&md[done..at]);
        out.push_str(of);
        out.push('-');
        done = at;
    }
    out + &md[done..]
}

/// A footnote's label as its writer typed it, before any `own_labels`.
fn typed_label(label: &str) -> &str {
    let mut label = label;
    while let Some((of, rest)) = label.split_once('-')
        && let Some(id) = of.strip_prefix('p')
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
    {
        label = rest;
    }
    label
}

/// A quotation of `text` (the whole of `post`, or the part a reader selected)
/// for the start of a reply. `wrote` introduces it, with `{}` for the author:
/// "{} wrote:" in the language the forum's posts are in.
pub fn quote(author: &str, wrote: &str, text: &str, post: i64) -> String {
    let text = own_labels(text, &format!("p{post}"));
    let author = format!("**{}**", author.replace(['*', '\n'], ""));
    let mut out = format!("> {}\n>\n", wrote.replacen("{}", &author, 1));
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

/// `text` as a spoiler. A line of it that looks like a marker (selected from
/// an example in code, say) is escaped, or it would end the spoiler early.
pub fn hide(title: &str, text: &str) -> String {
    let title = super::text::one_line(title);
    let mut out = format!(":::spoiler {title}\n");
    for line in super::text::lines(text.trim()).lines() {
        out.push_str(&super::spoiler::escaped(line));
        out.push('\n');
    }
    out + ":::\n"
}

/// What goes between a reply begun earlier and a quotation added after it,
/// so the quotation starts a paragraph of its own. The reply itself is never
/// changed, not even spaces at its end. `app.js` (`addQuote`) does the same.
pub fn quote_gap(reply: &str) -> &'static str {
    if reply.is_empty() || reply.ends_with("\n\n") {
        ""
    } else if reply.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEB: Target<'static> = Target::Web {
        spoiler: "Spoiler",
        image: "image",
    };
    const WORDS: Words<'static> = Words {
        spoiler: "Spoiler",
        image: "image",
    };
    const HIDDEN: Hidden<'static> = Hidden {
        label: "Spoiler",
        read: "Read it on the forum",
        url: "https://forum.test/t/1#p-2",
    };

    fn email(base_url: &str) -> Target<'_> {
        Target::Email {
            base_url,
            spoiler: HIDDEN,
            image: "image",
        }
    }

    #[test]
    fn spoilers_open_on_the_web_and_stay_out_of_everything_else() {
        let md = "Seen it?[^o]\n\n:::spoiler The <end>\nThe **butler**[^s] ![x](/uploads/3).\n:::\n\nBye.\n\n[^o]: Open.\n[^s]: Colonel.\n";
        let secrets = ["butler", "Colonel", "/uploads/3"];
        let h = render_in(md, WEB, "p7");
        let from = h
            .find("<details class=\"spoiler\"><summary>Spoiler: <b>The &lt;end&gt;</b></summary>")
            .expect(&h);
        let to = h.find("</details>").unwrap();
        for s in secrets {
            assert!(h[from..to].contains(s), "{s}: {h}");
            assert!(!h[..from].contains(s) && !h[to..].contains(s), "{s}: {h}");
        }
        assert!(h[to..].contains("Open."), "{h}");
        // Its footnotes link within it.
        assert!(h[from..to].contains("href=\"#fn-p7a0-1\""), "{h}");
        assert!(h[from..to].contains("id=\"fn-p7a0-1\""), "{h}");
        // A post can't write the element itself.
        assert!(!web("<details class=\"spoiler\">x</details>").contains("<details"));

        let mail = render(md, email("https://forum.test"));
        assert!(mail.contains("Spoiler: The &lt;end&gt;"), "{mail}");
        assert!(
            mail.contains("href=\"https://forum.test/t/1#p-2\""),
            "{mail}"
        );
        let text = mail_text(md, "https://forum.test", HIDDEN);
        assert!(
            text.contains("[Spoiler: The <end>. Read it on the forum: https://forum.test/t/1#p-2]"),
            "{text}"
        );
        let plain = plain_text(md, WORDS);
        assert_eq!(plain, "Seen it?[o] [Spoiler: The <end>] Bye. Open.");
        for (what, out) in [
            ("email", mail),
            ("email text", text),
            ("plain", plain),
            ("excerpt", excerpt(md, 200, WORDS)),
            ("search", without_spoilers(md, "Spoiler").unwrap()),
        ] {
            for s in secrets {
                assert!(!out.contains(s), "{what}: {out}");
            }
        }
        assert_eq!(word_count("One two.\n:::spoiler\nThree four.\n:::\n"), 4);
    }

    /// Each list item's number as a reader sees it.
    fn shown_numbers(html: &str) -> Vec<u64> {
        let mut lists: Vec<Option<u64>> = Vec::new();
        let mut seen = Vec::new();
        let value = |tag: &str| tag.split('"').nth(1).map(|v| v.parse().unwrap());
        for tag in html.split('<').filter_map(|t| t.split('>').next()) {
            match tag.split(' ').next().unwrap() {
                "ol" => lists.push(Some(value(tag).unwrap_or(1))),
                "ul" => lists.push(None),
                "/ol" | "/ul" => {
                    lists.pop();
                }
                "li" => {
                    if let Some(Some(next)) = lists.last_mut() {
                        let n = value(tag).unwrap_or(*next);
                        seen.push(n);
                        *next = n + 1;
                    }
                }
                _ => {}
            }
        }
        seen
    }

    #[test]
    fn numbers_at_the_start_of_lines_stay_as_typed() {
        for (md, numbers) in [
            ("24. joulukuuta\n26. joulukuuta\n", vec![24, 26]),
            (
                "24. joulukuuta\n\n26. joulukuuta\n\n1. tammikuuta",
                vec![24, 26, 1],
            ),
            ("> 6. tammikuuta\n> 28. helmikuuta\n", vec![6, 28]),
            ("- a\n\n   3. b\n   5. c\n- d", vec![3, 5]),
            ("  2) a\n  4) b", vec![2, 4]),
            ("1. a\n\n   7. b\n   9. c\n2. d\n4. e", vec![1, 7, 9, 2, 4]),
            // Markdown's own way to have a list numbered.
            ("1. a\n1. b\n1. c", vec![1, 2, 3]),
            ("3. a\n3. b", vec![3, 4]),
            ("1. a\n2. b\n3. c", vec![1, 2, 3]),
            ("007. a\n9. b", vec![7, 9]),
        ] {
            for html in [web(md), render(md, email("https://forum.test"))] {
                assert_eq!(shown_numbers(&html), numbers, "{md:?}: {html}");
            }
        }
        // Nothing is written out that a browser counts by itself.
        assert!(!web("1. a\n2. b\n\ntext\n\n5. c\n6. d").contains("value"));
        // In a footnote, which is drawn apart from the text.
        let h = web("a[^1]\n\n[^1]: Dates\n\n    3. b\n    8. c\n");
        assert!(h.contains("<li value=\"8\">"), "{h}");
        // A post can't write the attribute itself.
        assert!(!web("<li value=\"8\">x</li>").contains("<li"));

        for (md, text) in [
            (
                "24. joulukuuta nähdään klo 12!",
                "24. joulukuuta nähdään klo 12!",
            ),
            (
                "24. joulukuuta\n26. joulukuuta",
                "24. joulukuuta 26. joulukuuta",
            ),
            ("1. a\n1. b\n- c", "1. a 2. b c"),
        ] {
            assert_eq!(excerpt(md, 160, WORDS), text);
        }
    }

    #[test]
    fn a_reply_and_what_it_quotes_keep_their_own_footnotes() {
        let quoted = |md: &str, post| quote("Anna", "{} wrote:", md, post);
        let q = quoted(
            "Sauna[^1], `[^1]` and[^Hot].\n\n[^1]: Warm.\n[^hot]: Hot.\n",
            12,
        );
        assert!(q.contains("> Sauna[^p12-1], `[^1]` and[^p12-Hot]."), "{q}");
        let reply = format!("{q}Lake[^1].\n\n[^1]: Four degrees.\n");
        let h = web(&reply);
        for note in ["Warm.", "Hot.", "Four degrees."] {
            assert_eq!(h.matches(note).count(), 1, "{note} {h}");
        }
        // Quoted again, by another post with a note of its own.
        let h = web(&format!("{}Ice[^1].\n\n[^1]: Zero.\n", quoted(&reply, 15)));
        for note in ["Warm.", "Hot.", "Four degrees.", "Zero."] {
            assert_eq!(h.matches(note).count(), 1, "{note} {h}");
        }
        // Excerpts show the label its writer gave.
        assert_eq!(
            plain_text(&reply, WORDS),
            "Anna wrote: Sauna[1], [^1] and[Hot]. Lake[1]. Warm. Hot. Four degrees."
        );
        assert_eq!(typed_label("p-1"), "p-1");
        assert_eq!(typed_label("p12-p7-a-b"), "a-b");
        // A note without a reference, and a reference without a note.
        assert!(quoted("[^x]: Alone.", 3).contains("> [^p3-x]: Alone."));
        assert!(quoted("No note[^x].", 3).contains("> No note[^x]."));

        // Spaces before a label don't count.
        let q = quoted("Text[^ x].\n\n[^x]: Note.", 3);
        assert!(
            web(&q).contains("Note.</p>") && q.contains("[^ p3-x]"),
            "{q}"
        );
        // Without a note that is shown, it's only text.
        let code = "Text[^x].\n\n```\n[^x]: Example.\n```\n";
        assert!(quoted(code, 3).contains("> Text[^x]."));
        // Stray backticks on both sides of a spoiler's edge aren't code, and
        // neither is what is between them; code in a spoiler is.
        for md in [
            "Before `\n:::spoiler\nX[^1]`\n:::\n\n[^1]: Note.",
            "> Before `\n> :::spoiler\n> X[^1]`\n\n[^1]: Note.",
            // Indented like the marker, so not a block of code.
            "Before\n\n  :::spoiler\n    X[^1]\n  :::\n\n[^1]: Note.",
            "```\nx\n```\n:::spoiler T `\n`[^1]` X[^1]\n```\n[^1]\n```\n:::\nY ` y\n\n[^1]: Note.",
        ] {
            let q = quoted(md, 5);
            assert!(
                q.contains("X[^p5-1]") && q.contains("[^p5-1]: Note."),
                "{q}"
            );
            assert_eq!(q.matches("[^p5-1]").count(), 2, "{q}");
            assert!(web(&q).contains("Note.</p>"), "{q}");
        }

        // The note of a quoted spoiler stays in it.
        let post = ":::spoiler The end\nThe killer[^1] is found.\n:::\n\n[^1]: Butler.\n";
        let reply = format!("{}Good book[^1]!\n\n[^1]: In Finnish.\n", quoted(post, 4));
        assert!(!plain_text(&reply, WORDS).contains("Butler"), "{reply}");
        let h = web(&reply);
        assert!(
            h[..h.find("</details>").unwrap()].contains("Butler."),
            "{h}"
        );
        assert!(
            !h[h.find("</details>").unwrap()..].contains("Butler."),
            "{h}"
        );
        assert!(h.contains("In Finnish."), "{h}");
    }

    #[test]
    fn a_marker_in_hidden_text_does_not_end_it() {
        let q = quote("Anna", "{} wrote:", &hide("T", "a\n  :::\nThe butler"), 1);
        assert!(!plain_text(&q, WORDS).contains("butler"), "{q}");
        let h = web(&q);
        assert!(h.contains(":::\nThe butler"), "{h}");
        assert_eq!(h.matches("<details").count(), 1);
    }

    #[test]
    fn a_quoted_spoiler_stays_one() {
        let q = quote(
            "Anna",
            "{} wrote:",
            "See:\n:::spoiler\nThe butler.\n:::\n",
            1,
        );
        let h = web(&q);
        assert!(h.contains("<blockquote>"), "{h}");
        assert!(
            h.find("<details").unwrap() < h.find("butler").unwrap(),
            "{h}"
        );
        assert!(!plain_text(&q, WORDS).contains("butler"));
    }

    fn web(md: &str) -> String {
        render(md, WEB)
    }

    #[test]
    fn footnotes_are_numbered_and_linked_within_their_post() {
        let md = "Sauna[^heat] then lake[^cold], then sauna again[^heat].\n\n[^cold]: About 4 °C.\n[^heat]: Hot, **very**.\n[^unused]: Never shown.\n";
        let h = web(md);
        let key = hash_scope(md);
        // Numbered by first use, whatever the labels or definition order.
        assert!(
            h.contains(&format!(
                "<sup class=\"fn-ref\"><a href=\"#fn-{key}-1\" id=\"fnref-{key}-1\""
            )),
            "{h}"
        );
        assert!(h.contains(&format!("href=\"#fn-{key}-2\"")), "{h}");
        assert_eq!(
            h.matches(&format!("href=\"#fn-{key}-1\"")).count(),
            2,
            "{h}"
        );
        let list = &h[h.find("<div class=\"footnotes\">").expect("a list")..];
        let hot = list.find("Hot, <strong>very</strong>.").unwrap();
        let cold = list.find("About 4 °C.").unwrap();
        assert!(hot < cold, "{list}");
        assert!(list.contains(&format!("<li id=\"fn-{key}-1\">")));
        assert!(list.contains(&format!("href=\"#fnref-{key}-2\"")), "{list}");
        assert!(!h.contains("Never shown"));
        assert!(!h.contains("[^"), "{h}");
        // Another post's footnote 1 has another id.
        let other = web("Elsewhere[^a].\n\n[^a]: Note.\n");
        assert!(!other.contains(&format!("fn-{key}-1")));
        assert!(other.contains("id=\"fnref-"));
    }

    #[test]
    fn footnotes_in_email_and_text_have_no_page_links() {
        let md = "Lake[^c].\n\n[^c]: Cold.\n";
        let mail = render(md, email("https://forum.test"));
        assert!(mail.contains("<sup>[1]</sup>"), "{mail}");
        assert!(mail.contains("<li>"), "{mail}");
        assert!(mail.contains("Cold."));
        assert!(!mail.contains("#fn"), "{mail}");
        assert!(!mail.contains("id="), "{mail}");
        assert_eq!(plain_text(md, WORDS), "Lake[c]. Cold.");
    }

    #[test]
    fn identical_posts_on_one_page_keep_their_footnotes_apart() {
        let md = "Sauna[^h] and again[^h].\n\n[^h]: Hot.\n";
        let (one, two) = (render_in(md, WEB, "p1"), render_in(md, WEB, "p2"));
        let page = format!("{one}{two}");
        for (scope, own) in [("p1", &one), ("p2", &two)] {
            for id in [format!("fn-{scope}-1"), format!("fnref-{scope}-1")] {
                // Each target exists exactly once on the page, in its own post.
                assert_eq!(
                    page.matches(&format!("id=\"{id}\"")).count(),
                    1,
                    "{id}: {page}"
                );
                assert!(own.contains(&format!("id=\"{id}\"")));
                assert!(own.contains(&format!("href=\"#{id}\"")));
            }
            // Both references link to the note; only the first is a target.
            assert_eq!(
                own.matches(&format!("href=\"#fn-{scope}-1\"")).count(),
                2,
                "{own}"
            );
        }
        // A scope that isn't one falls back to the text's hash.
        assert!(render_in(md, WEB, "x\"y").contains(&format!("fn-{}-1", hash_scope(md))));
    }

    #[test]
    fn notes_reached_only_from_unused_notes_stay_hidden() {
        let md = "Text[^a]\n\n[^a]: Visible\n[^unused]: Hidden[^b]\n[^b]: Should stay hidden\n";
        let mail = render(md, email("https://forum.test"));
        for h in [web(md), mail] {
            assert!(h.contains("Visible"), "{h}");
            assert!(!h.contains("Hidden"), "{h}");
            assert!(!h.contains("Should stay hidden"), "{h}");
            assert_eq!(h.matches("<li").count(), 1, "{h}");
        }
        // A note a used note refers to is shown, numbered after it, once.
        let chain = "One[^a].\n\n[^a]: See also[^b].\n[^b]: Deeper[^a].\n";
        let h = web(chain);
        assert_eq!(h.matches("<li").count(), 2, "{h}");
        assert!(h.find("See also").unwrap() < h.find("Deeper").unwrap());
    }

    #[test]
    fn footnote_labels_match_regardless_of_case() {
        for md in [
            "Lake[^Cold] and again[^cold].\n\n[^cold]: Four degrees.\n",
            "Lake[^Cold].\n\n[^cold]: Four degrees.\n",
            "Lake[^ÄÄ].\n\n[^ää]: Four degrees.\n",
        ] {
            let mail = render(md, email("https://forum.test"));
            for h in [web(md), mail] {
                assert_eq!(h.matches("<li").count(), 1, "{md}: {h}");
                assert!(h.contains("Four degrees."), "{md}: {h}");
                assert!(!h.contains("-2\"") && !h.contains("[2]"), "{md}: {h}");
            }
        }
    }

    #[test]
    fn excerpts_leave_out_notes_the_post_does_not_show() {
        let md = "Hello.\n\n[^unused]: Hidden[^also].\n[^also]: Also hidden.\n";
        assert_eq!(plain_text(md, WORDS), "Hello.");
        assert_eq!(excerpt(md, 100, WORDS), "Hello.");
        // A note the text refers to is kept once, after the text, even when
        // referred to twice and defined first.
        let md = "[^n]: The note.\n\nOne[^n] two[^n].\n";
        assert_eq!(plain_text(md, WORDS), "One[n] two[n]. The note.");
        assert_eq!(excerpt(md, 100, WORDS), "One[n] two[n]. The note.");
    }

    #[test]
    fn a_post_cannot_make_its_own_ids_or_classes() {
        // Raw HTML is text already; the sanitiser refuses anything that
        // isn't footnote markup even if it got through.
        for (el, attr, value) in [
            ("a", "id", "login"),
            ("li", "id", "fn-zzzzzzzz-1"),
            ("li", "id", "fn-p12-1x"),
            ("li", "id", "fn-P12-1"),
            ("li", "id", "fn--1"),
            ("sup", "class", "danger"),
            ("div", "class", "caught-up"),
            ("a", "class", "button"),
            ("p", "id", "fn-p1-1"),
        ] {
            let raw = format!("<{el} {attr}=\"{value}\">x</{el}>");
            let clean = WEB_CLEANER.clean(&raw).to_string();
            assert!(!clean.contains(value), "{raw} → {clean}");
        }
        for good in ["fn-p12-3", "fnref-h1a2b3c4d-12", "fn-n7-1"] {
            let ok = WEB_CLEANER
                .clean(&format!("<li id=\"{good}\">x</li>"))
                .to_string();
            assert!(ok.contains(&format!("id=\"{good}\"")), "{ok}");
        }
        // An undefined reference stays as typed.
        assert!(web("See[^nope].").contains("[^nope]"));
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
        let h = render("![sunset](/uploads/3) [thread](/t/4)", email(base));
        assert!(h.contains("href=\"https://f.example/uploads/3\""));
        assert!(h.contains("[sunset]"));
        assert!(h.contains("href=\"https://f.example/t/4\""));
        assert!(!h.contains("<img"));
        let unnamed = render("![](/uploads/3)", email(base));
        assert!(unnamed.contains("[image]"));
    }

    #[test]
    fn a_linked_image_keeps_its_link() {
        let md = "[![map](/uploads/12)](https://example.org/map) ![cat](/uploads/13)";
        let h = web(md);
        assert!(!h.contains("href=\"/uploads/12\""), "{h}");
        let link = &h[h.find("href=\"https://example.org/map\"").unwrap()..];
        assert!(link.find("/uploads/12/thumb").unwrap() < link.find("</a>").unwrap());
        assert!(h.contains("href=\"/uploads/13\""), "{h}");
        let h = render(md, email("https://forum.test"));
        assert!(
            h.contains(">[map]</a>") && !h.contains("/uploads/12"),
            "{h}"
        );
    }

    #[test]
    fn plain_text_keeps_words_apart() {
        let md = "- Shopping\n  - milk\n  - bread\n- Clean\n\n| Name | Points |\n| --- | --- |\n| Anna | 5 |\n| Bo | 7 |\n";
        let want = "Shopping milk bread Clean Name Points Anna 5 Bo 7";
        assert_eq!(plain_text(md, WORDS), want);
        assert_eq!(word_count(md), 10);
    }

    #[test]
    fn task_lists() {
        let h = web("- [x] done\n- [ ] todo");
        assert!(h.contains("checked"));
        assert!(h.contains("type=\"checkbox\""));
        // Emails have no form fields.
        let h = render("- [x] done\n- [ ] todo", email("https://forum.test"));
        assert!(h.contains("☑ done") && h.contains("☐ todo"), "{h}");
    }

    #[test]
    fn links_in_the_text_of_an_email_have_full_addresses() {
        for (md, want) in [
            ("[a](/t/4) ![](/uploads/3)", "[a](B/t/4) ![](B/uploads/3)"),
            ("[/t/4](/t/4#p-1 \"x\")", "[/t/4](B/t/4#p-1 \"x\")"),
            ("[![](/uploads/3)](</t/4>)", "[![](B/uploads/3)](<B/t/4>)"),
            ("[a][1]\n\n[1]: /t/4", "[a][1]\n\n[1]: B/t/4"),
            ("[a](//example.org/t/4) /t/4", "[a](//example.org/t/4) /t/4"),
            (
                "`[a](/t/4)` [b](https://x.test/t/4)",
                "`[a](/t/4)` [b](https://x.test/t/4)",
            ),
            (
                "Ä [ö](/t/4)\n\n:::spoiler x\n[c](/t/5)\n:::",
                "Ä [ö](B/t/4)\n\n[Spoiler: x. Read it on the forum: https://forum.test/t/1#p-2]",
            ),
        ] {
            let base = "https://forum.test";
            assert_eq!(mail_text(md, base, HIDDEN), want.replace('B', base));
        }
    }

    #[test]
    fn plain_text_and_excerpts() {
        assert_eq!(
            plain_text("# Title\n\nOne *two*\nthree.\n\n![x](/uploads/1)", WORDS),
            "Title One two three. [image] x"
        );
        let long = "word ".repeat(100);
        let e = excerpt(&long, 40, WORDS);
        assert!(e.ends_with('…'));
        assert!(e.chars().count() <= 41);
        assert_eq!(excerpt("short", 40, WORDS), "short");
    }

    #[test]
    fn quoting() {
        assert_eq!(
            quote("Anna", "{} wrote:", "first line\n\nsecond", 1),
            "> **Anna** wrote:\n>\n> first line\n>\n> second\n\n"
        );
        assert!(quote("A*n*na", "{} wrote:", "x", 1).starts_with("> **Anna** wrote:"));
        // A name is never taken for the placeholder.
        assert!(quote("{}", "{} wrote:", "x", 1).starts_with("> **{}** wrote:"));
    }

    #[test]
    fn a_quote_starts_its_own_paragraph() {
        for (reply, gap) in [
            ("", ""),
            ("Hi", "\n\n"),
            ("Hi  ", "\n\n"),
            ("Hi\n", "\n"),
            ("Hi\n\n", ""),
        ] {
            assert_eq!(quote_gap(reply), gap, "{reply:?}");
        }
    }

    /// Where a spoiler can stand. What it hides says "butler".
    const PLACES: &[&str] = &[
        "10. Ten\n    :::spoiler End\n    The butler.\n    :::\n\nAfter.",
        "- Show\n  - Episode\n    :::spoiler End\n    The butler.\n    :::\n\nAfter.",
        "- Show\n\t- Episode\n\t\t:::spoiler End\n\t\tThe butler.\n\t\t:::\n\nAfter.",
        "- :::spoiler End\n  The butler.\n  :::\n\nAfter.",
        "1) :::spoiler End\n   The butler.\n   :::\n\nAfter.",
        "- - :::spoiler End\n    The butler.\n    :::\n\nAfter.",
        "> - :::spoiler End\n>   The butler.\n>   :::\n\nAfter.",
        "- > :::spoiler End\n  > The butler.\n  > :::\n\nAfter.",
        "10. Ten\n\n    > :::spoiler End\n    > The butler.\n    > :::\n\nAfter.",
        "Text\n      :::spoiler End\nThe butler.\n:::\n\nAfter.",
        "Text[^a]\n\n[^a]: Note\n\n    :::spoiler End\n    The butler.\n    :::\n\nAfter.",
        // Right after a tag, and in what Markdown takes for something else.
        "<sigh>\n:::spoiler End\nThe butler.\n:::\n\nAfter.",
        "<sigh>\n> :::spoiler End\n> The butler.\n> :::\n\nAfter.",
        "<sigh>\n- :::spoiler End\n  The butler.\n  :::\n\nAfter.",
        "![a\n      :::spoiler End\nThe butler.\n:::\nb](/uploads/1)\n\nAfter.",
        "`a\n      :::spoiler End\nThe butler.\n:::\nb`\n\nAfter.",
    ];

    #[test]
    fn a_spoiler_is_one_wherever_it_stands() {
        for md in PLACES {
            let html = web(md);
            let (open, close) = (html.find("<details"), html.find("</details>"));
            let butler = html.find("The butler.");
            assert!(
                open.is_some() && open < butler && butler < close,
                "{md}\n{html}"
            );
            assert_eq!(html.matches("butler").count(), 1, "{md}\n{html}");
            assert!(
                html.rfind("After.") > close || md.starts_with(['!', '`', 'T']),
                "{md}\n{html}"
            );
            assert!(!html.contains("&lt;!--"), "{md}\n{html}");
            let plain = plain_text(md, WORDS);
            assert!(
                !plain.contains("butler") && plain.contains("After."),
                "{md}\n{plain}"
            );
            assert!(
                plain.contains("[Spoiler: End]") || md.starts_with('!'),
                "{md}\n{plain}"
            );
            let mail = mail_text(md, "https://forum.test", HIDDEN);
            assert!(
                !mail.contains("butler") && mail.contains("After."),
                "{md}\n{mail}"
            );
        }
        // Examples in code still are.
        for md in [
            "a\n\n    :::spoiler x\n    y\n    :::",
            "- a\n\n      :::spoiler x\n",
        ] {
            assert!(!web(md).contains("<details"), "{md}");
        }
    }

    #[test]
    fn a_note_in_a_note_ends_only_itself() {
        let md = "> :::spoiler The end\n> See[^a].\n>\n> [^a]: > [^b]: a note in a quotation\n>\n> The butler.\n> :::\n";
        let html = web(md);
        assert!(html.find("The butler.") < html.find("</details>"), "{html}");
        // What only the spoiler refers to, after the inner note.
        let md = "Open.\n\n:::spoiler T\nx[^a]\n:::\n\n[^a]: > [^b]: y\n\n    more[^s]\n\n[^s]: The butler.\n";
        assert!(!without_spoilers(md, "Spoiler").unwrap().contains("butler"));
        assert!(!plain_text(md, WORDS).contains("butler"));
        // Taken out of a list, it leaves the end of the quotation.
        let md = "> :::spoiler T\n> x\n> :::\n> y\n> 1. [^a]: z\n\nMine.";
        let html = web(md);
        assert!(html.ends_with("</blockquote>\n<p>Mine.</p>\n"), "{html}");
    }

    #[test]
    fn a_quotation_holds_every_line() {
        let text = "What do you think?\r\rI resign.\r\n\rRegards";
        let html = web(&(quote("Anna", "{} wrote:", text, 7) + "Really?"));
        let after = html.rsplit("</blockquote>").next().unwrap();
        assert!(
            !after.contains("resign") && !after.contains("Regards"),
            "{html}"
        );
        assert!(after.contains("Really?"));
        assert_eq!(hide("T", "a\r:::\rb"), ":::spoiler T\na\n\\:::\nb\n:::\n");
        let sneaky = ":::spoiler T\rThe butler.\r:::\rAfter.";
        assert_eq!(plain_text(sneaky, WORDS), "[Spoiler: T] After.");
    }

    #[test]
    fn images_can_point_at_files() {
        let file = |id| (id == 1 || id == 12).then(|| format!("../{id}.jpg"));
        for (md, out) in [
            ("a ![](/uploads/1) b", "a ![](../1.jpg) b"),
            (
                "![x](/uploads/12)![](/uploads/1)",
                "![x](../12.jpg)![](../1.jpg)",
            ),
            (
                "![](/uploads/1 \"The /uploads/1\")",
                "![](../1.jpg \"The /uploads/1\")",
            ),
            (
                "[![a](/uploads/1)](/uploads/1)",
                "[![a](../1.jpg)](../1.jpg)",
            ),
            ("![c][k]\n\n[k]: /uploads/1\n", "![c][k]\n\n[k]: ../1.jpg\n"),
            ("![](</uploads/1>)", "![](<../1.jpg>)"),
            (
                "a\n:::spoiler ä\n![](/uploads/1)\n:::\n![](/uploads/1)",
                "a\n:::spoiler ä\n![](../1.jpg)\n:::\n![](../1.jpg)",
            ),
            // In the whole text the image would be part of the HTML.
            (
                "> <sigh>\n> :::spoiler End\n> ![](/uploads/1)\n> :::",
                "> <sigh>\n> :::spoiler End\n> ![](../1.jpg)\n> :::",
            ),
            (
                "- :::spoiler\n\n  ![][k]\n\n  [k]: /uploads/1\n  :::\n\n![][l]\n\n[l]: /uploads/1",
                "- :::spoiler\n\n  ![][k]\n\n  [k]: ../1.jpg\n  :::\n\n![][l]\n\n[l]: ../1.jpg",
            ),
            // Not in the export, no image, or an example.
            (
                "![](/uploads/2) (/uploads/1)",
                "![](/uploads/2) (/uploads/1)",
            ),
            (
                "`![](/uploads/1)` (/uploads/ä) ä",
                "`![](/uploads/1)` (/uploads/ä) ä",
            ),
        ] {
            assert_eq!(with_image_files(md, file), out);
        }
    }

    #[test]
    fn only_addresses_change_however_a_link_is_written() {
        // What the parser sees must be the same but for the addresses.
        fn seen(md: &str, to: impl Fn(&str) -> String) -> Vec<String> {
            Parser::new_ext(md, options())
                .map(|ev| match ev {
                    Event::Start(Tag::Link {
                        dest_url, title, ..
                    }) => format!("link {} {title}", to(&dest_url)),
                    Event::Start(Tag::Image {
                        dest_url, title, ..
                    }) => format!("image {} {title}", to(&dest_url)),
                    ev => format!("{ev:?}"),
                })
                .collect()
        }
        let texts = [
            "",
            "x",
            " ä ",
            "(/uploads/1)",
            "`](/uploads/1)`",
            "a\\](/uploads/1",
            "**b** <i>",
            "![i](/uploads/1 \"](/uploads/1)\")",
            // An address that begins with the one around it.
            "![i](/uploads/12)",
            "![i](/t/4#p-12)",
        ];
        let addresses = [
            "/uploads/1",
            "</uploads/1>",
            " /uploads/1 ",
            "\t</uploads/1>",
            "\n/uploads/1",
            "/uploads/2",
            "/",
            "/t/4#p-1",
            "/t/(4)",
            "/t/\\(4",
            "/t/4?a&amp;b",
            "//x.test/uploads/1",
            "https://x.test/uploads/1",
            "",
        ];
        let titles = [
            "",
            " \"/uploads/1\"",
            " 'See (/uploads/1) and ](/uploads/1)'",
            "\n(ä </uploads/1>)",
        ];
        let base = "https://forum.test";
        let full = |dest: &str| match dest.starts_with('/') && !dest.starts_with("//") {
            true => format!("{base}{dest}"),
            false => dest.to_string(),
        };
        let file = |dest: &str| match dest {
            "/uploads/1" => "../1.jpg".to_string(),
            _ => dest.to_string(),
        };
        let (mut links, mut changed) = (0, 0);
        for text in texts {
            for address in addresses {
                for title in titles {
                    let link = format!("({address}{title})");
                    let def = format!("{address}{title}");
                    for md in [
                        format!("ö [{text}]{link} (/uploads/1) ![{text}]{link}"),
                        format!("- a\n- [{text}]{link}\n\n| a |\n|---|\n| [{text}]{link} |"),
                        format!("> ä [{text}]{link}").replace('\n', "\n> "),
                        format!("[{text}][k] ![k] [k][]\n\n[k]: {def}\n"),
                        format!("> [{text}][k\\]]\n>\n> [k\\]]: {def}\n").replace('\n', "\n> "),
                        format!("[{text}][k]\r\n\r\n[k]:{def}\r\n[l]: /uploads/1 '/uploads/1'"),
                    ] {
                        let there = seen(&md, |dest| dest.to_string());
                        links += there.iter().filter(|e| e.starts_with("link ")).count();
                        let mail = full_addresses(&md, base);
                        assert_eq!(seen(&mail, |d| d.into()), seen(&md, full), "{md}\n{mail}");
                        let export =
                            with_image_files(&md, |id| (id == 1).then(|| "../1.jpg".into()));
                        assert_eq!(
                            seen(&export, |d| d.into()),
                            seen(&md, file),
                            "{md}\n{export}"
                        );
                        changed += usize::from(mail != md) + usize::from(export != md);
                    }
                }
            }
        }
        assert!(links > 1000 && changed > 1000, "{links} {changed}");
    }


    #[test]
    fn table_columns_keep_their_alignment() {
        let md = "| a | b | c | d |\n|:--|:-:|--:|---|\n| 1 | 2 | 3 | 4 |\n\n| x |\n|---|\n| y |";
        for h in [render(md, WEB), render(md, email("https://forum.test"))] {
            for want in [
                "<th align=\"left\">a</th>",
                "<th align=\"center\">b</th>",
                "<th align=\"right\">c</th>",
                "<th>d</th>",
                "<td align=\"left\">1</td>",
                "<td align=\"center\">2</td>",
                "<td align=\"right\">3</td>",
                "<td>4</td>",
                "<th>x</th>",
                "<td>y</td>",
            ] {
                assert!(h.contains(want), "{want}: {h}");
            }
        }
    }

    #[test]
    fn an_image_that_isnt_shown_is_named_in_the_readers_words() {
        let md = "![](/uploads/3) ![x](https://x.test/a.png)";
        let words = Words {
            spoiler: "Spoileri",
            image: "kuva",
        };
        assert_eq!(plain_text(md, words), "[kuva] [kuva] x");
        let mail = Target::Email {
            base_url: "https://forum.test",
            spoiler: HIDDEN,
            image: "kuva",
        };
        let h = render(md, mail);
        assert!(h.contains(">[kuva]</a>") && h.contains("[kuva: x]"), "{h}");
    }
}
