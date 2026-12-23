//! Spoilers: parts of a post that stay hidden until a reader opens them.
//!
//! ```text
//! :::spoiler The ending
//! The butler did it.
//! :::
//! ```
//!
//! They're taken out of the text before it is parsed as Markdown, and what is
//! inside is a text of its own. Everything that shows a post's text without
//! its page (excerpts, emails, search results) starts from `split`, so that
//! none of them can show the hidden part by accident.
//!
//! When in doubt, text stays hidden: a spoiler nobody closed runs to the end
//! of the post, or of the quotation it is in.

use crate::domain::markdown::options;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::borrow::Cow;
use std::ops::Range;
use unicase::UniCase;

/// Marks a spoiler's place in the text around it. A Unicode noncharacter:
/// it can't be typed, and `split` drops it from the text it is given.
const MARK: char = '\u{FDD0}';

/// Past this many in one post, the last one runs to the end. Each spoiler is
/// parsed on its own with the post's footnotes, so the number has to stop
/// somewhere.
const MAX: usize = 100;

const MAX_TITLE: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spoiler {
    /// What the author calls it, shown while it's closed; may be empty.
    pub title: String,
    /// The hidden Markdown, with the footnotes and link addresses it uses.
    pub md: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    /// The visible Markdown, with a placeholder where each spoiler was.
    pub outer: String,
    pub spoilers: Vec<Spoiler>,
}

fn placeholder(i: usize) -> String {
    format!("<!--{MARK}{i}-->")
}

/// The spoiler that an HTML block of `outer` stands for.
pub fn placeholder_index(html: &str) -> Option<usize> {
    html.trim()
        .strip_prefix("<!--")?
        .strip_prefix(MARK)?
        .strip_suffix("-->")?
        .parse()
        .ok()
}

impl Split {
    /// The visible text with each spoiler's place taken by `with(title)`.
    pub fn visible(&self, with: impl Fn(&str) -> String) -> String {
        let mut out = self.outer.clone();
        for (i, s) in self.spoilers.iter().enumerate() {
            out = out.replacen(&placeholder(i), &with(&s.title), 1);
        }
        out
    }
}

/// Takes up to `max` quote marks off a line: how many there were, the rest.
fn unquote(line: &str, max: usize) -> (usize, &str) {
    let mut rest = line;
    let mut n = 0;
    while n < max {
        let t = rest.trim_start_matches(' ');
        if rest.len() - t.len() > 3 {
            break;
        }
        let Some(t) = t.strip_prefix('>') else { break };
        rest = t.strip_prefix(' ').unwrap_or(t);
        n += 1;
    }
    (n, rest)
}

/// The line without up to `max` spaces at its start, and how many there were.
fn unindent(line: &str, max: usize) -> (usize, &str) {
    let n = line.bytes().take(max).take_while(|b| *b == b' ').count();
    (n, &line[n..])
}

enum Marker<'a> {
    Open(&'a str),
    Close,
}

/// `:::spoiler`, with an optional title, or `:::` alone.
fn marker(line: &str) -> Option<Marker<'_>> {
    let rest = line.trim_start_matches(':');
    if line.len() - rest.len() < 3 {
        return None;
    }
    let rest = rest.trim();
    if rest.is_empty() {
        return Some(Marker::Close);
    }
    let (word, title) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    ["spoiler", "spoileri"]
        .iter()
        .any(|w| word.eq_ignore_ascii_case(w))
        .then_some(Marker::Open(title.trim()))
}

/// The byte ranges of `md` that are code, where a marker is only an example,
/// and whether each is a block of code rather than a part of a paragraph.
fn code_ranges(md: &str) -> Vec<(Range<usize>, bool)> {
    Parser::new_ext(md, options())
        .into_offset_iter()
        .filter_map(|(e, r)| match e {
            Event::Start(Tag::CodeBlock(_)) => Some((r, true)),
            Event::Code(_) => Some((r, false)),
            _ => None,
        })
        .collect()
}

struct Open {
    title: String,
    md: String,
    quotes: usize,
    indent: usize,
    /// Spoilers begun inside this one. They hide with it.
    inner: usize,
}

/// The post's spoilers and the text around them; None if it has none.
pub fn split(md: &str) -> Option<Split> {
    if !md.contains(":::") {
        return None;
    }
    let md: Cow<'_, str> = if md.contains(MARK) {
        md.replace(MARK, "").into()
    } else {
        md.into()
    };
    let code = code_ranges(&md);
    let mut code = code.iter().peekable();
    let mut outer = String::with_capacity(md.len());
    let mut spoilers: Vec<Spoiler> = Vec::new();
    let mut open: Option<Open> = None;
    let mut at = 0;
    for full in md.split_inclusive('\n') {
        let start = at;
        at += full.len();
        while code.next_if(|(r, _)| r.end <= start).is_some() {}
        let line = full.trim_end_matches(['\n', '\r']);
        // Whether `rest`, the end of this line, begins inside code.
        let code_at = |rest: &str, block_only: bool| {
            let at = start + line.len() - rest.len();
            code.clone()
                .take_while(|(r, _)| r.start <= at)
                .any(|(r, block)| r.contains(&at) && (*block || !block_only))
        };

        if let Some(o) = open.as_mut() {
            let (quotes, rest) = unquote(line, o.quotes);
            if quotes == o.quotes {
                let (_, rest) = unindent(rest, o.indent);
                let from = unindent(rest, 3).1;
                match marker(from).filter(|_| !code_at(from, false)) {
                    Some(Marker::Close) if o.inner > 0 => o.inner -= 1,
                    Some(Marker::Close) if spoilers.len() + 1 < MAX => {
                        let o = open.take().expect("a spoiler is open");
                        spoilers.push(Spoiler {
                            title: o.title,
                            md: o.md,
                        });
                    }
                    Some(Marker::Close) => {}
                    Some(Marker::Open(title)) => {
                        o.inner += 1;
                        o.md.push('\n');
                        o.md.push_str(title);
                        o.md.push_str("\n\n");
                    }
                    None => {
                        o.md.push_str(rest);
                        o.md.push('\n');
                    }
                }
                continue;
            }
            if spoilers.len() + 1 >= MAX {
                o.quotes = 0;
                o.md.push_str(line);
                o.md.push('\n');
                continue;
            }
            // The quotation ended, and the spoiler in it.
            let o = open.take().expect("a spoiler is open");
            spoilers.push(Spoiler {
                title: o.title,
                md: o.md,
            });
        }

        let (quotes, rest) = unquote(line, usize::MAX);
        let (indent, rest) = unindent(rest, 3);
        // Only a block of code makes this an example: two stray backticks,
        // one before the spoiler and one in it, must not open it.
        if let Some(Marker::Open(title)) = marker(rest)
            && !code_at(rest, true)
        {
            // The line up to the marker keeps the place in quotes and lists.
            outer.push_str(&line[..line.len() - rest.len()]);
            outer.push_str(&placeholder(spoilers.len()));
            outer.push('\n');
            open = Some(Open {
                title: title.chars().take(MAX_TITLE).collect(),
                md: String::new(),
                quotes,
                indent,
                inner: 0,
            });
        } else {
            outer.push_str(full);
        }
    }
    if let Some(o) = open {
        spoilers.push(Spoiler {
            title: o.title,
            md: o.md,
        });
    }
    if spoilers.is_empty() {
        return None;
    }
    let mut split = Split { outer, spoilers };
    move_definitions(&mut split);
    Some(split)
}

/// A footnote or a link's address is usually written at the end of the post,
/// away from the spoiler that uses it, and may give it away. Every spoiler
/// gets a copy of them all (the renderer leaves out what isn't used), and
/// those the visible text doesn't use are taken out of it.
fn move_definitions(split: &mut Split) {
    struct Note {
        label: UniCase<String>,
        range: Range<usize>,
        refs: Vec<UniCase<String>>,
        links: Vec<UniCase<String>>,
    }
    let label = |s: &str| UniCase::new(s.to_string());
    let outer = &split.outer;
    let parser = Parser::new_ext(outer, options());
    let links: Vec<(UniCase<String>, Range<usize>)> = parser
        .reference_definitions()
        .iter()
        .map(|(l, d)| (label(l), d.span.clone()))
        .collect();
    let mut notes: Vec<Note> = Vec::new();
    let mut in_note = false;
    let (mut refs, mut used) = (Vec::new(), Vec::new());
    for (ev, range) in parser.into_offset_iter() {
        let (refs, used) = match notes.last_mut() {
            Some(n) if in_note => (&mut n.refs, &mut n.links),
            _ => (&mut refs, &mut used),
        };
        match ev {
            Event::Start(Tag::FootnoteDefinition(l)) if !in_note => {
                in_note = true;
                notes.push(Note {
                    label: label(&l),
                    range,
                    refs: Vec::new(),
                    links: Vec::new(),
                });
            }
            Event::End(TagEnd::FootnoteDefinition) => in_note = false,
            Event::FootnoteReference(l) => refs.push(label(&l)),
            Event::Start(Tag::Link { id, .. } | Tag::Image { id, .. }) if !id.is_empty() => {
                used.push(label(&id));
            }
            _ => {}
        }
    }
    if notes.is_empty() && links.is_empty() {
        return;
    }
    let shown = crate::domain::markdown::reachable(refs, |l| {
        notes
            .iter()
            .find(|n| n.label == *l)
            .map(|n| n.refs.clone())
            .unwrap_or_default()
    });
    for n in notes.iter().filter(|n| shown.contains(&n.label)) {
        used.extend(n.links.iter().cloned());
    }

    let mut all = String::new();
    let mut drop: Vec<Range<usize>> = Vec::new();
    for (range, keep) in notes
        .iter()
        .map(|n| (&n.range, shown.contains(&n.label)))
        .chain(links.iter().map(|(l, r)| (r, used.contains(l))))
    {
        // In a quotation, its later lines carry quote marks.
        let line = outer[..range.start].rfind('\n').map_or(0, |i| i + 1);
        let (quotes, _) = unquote(&outer[line..range.start], usize::MAX);
        all.push_str("\n\n");
        for (i, l) in outer[range.clone()].lines().enumerate() {
            all.push_str(if i == 0 { l } else { unquote(l, quotes).1 });
            all.push('\n');
        }
        if !keep {
            drop.push(range.clone());
        }
    }
    for s in &mut split.spoilers {
        s.md.push_str(&all);
    }
    // From the end, so that the earlier ranges stay true. A link's address
    // inside a footnote goes with the footnote.
    drop.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut kept_to = 0;
    drop.retain(|r| {
        let separate = r.start >= kept_to;
        kept_to = kept_to.max(r.end);
        separate
    });
    for r in drop.into_iter().rev() {
        split.outer.replace_range(r, "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(md: &str) -> (String, Vec<Spoiler>) {
        let s = split(md).expect("a spoiler");
        (s.visible(|t| format!("[{t}]")), s.spoilers)
    }

    #[test]
    fn markers() {
        let (text, sp) = shown("Seen it?\n\n:::spoiler The end\nThe **butler**.\n:::\nBye.\n");
        assert_eq!(text, "Seen it?\n\n[The end]\nBye.\n");
        assert_eq!(sp[0].title, "The end");
        assert_eq!(sp[0].md, "The **butler**.\n");
        for open in ["::: spoiler", ":::Spoiler", "::::spoileri", "  :::spoiler"] {
            let (text, sp) = shown(&format!("a\n{open}\nX\n:::\nb\n"));
            assert!(!text.contains('X'), "{open}: {text}");
            assert!(text.ends_with("b\n"));
            assert_eq!(sp[0].title, "");
        }
        for plain in [
            "no colons",
            "a ::: b",
            ":::",
            ":::note\nX\n:::",
            ":::spoilers",
        ] {
            assert_eq!(split(plain), None, "{plain}");
        }
    }

    #[test]
    fn what_is_unclosed_stays_hidden() {
        let (text, sp) = shown("a\n:::spoiler\nX\n\nY");
        assert_eq!(text, "a\n[]\n");
        assert_eq!(sp[0].md, "X\n\nY\n");
        // One begun inside another needs its own end.
        let (text, sp) = shown(":::spoiler\nX\n:::spoiler deep\nY\n:::\nZ\n:::\nout\n");
        assert_eq!(text, "[]\nout\n");
        assert_eq!(sp.len(), 1);
        assert!(["X", "deep", "Y", "Z"].iter().all(|w| sp[0].md.contains(w)));
        // Code left open inside takes the end marker with it.
        let (text, _) = shown(":::spoiler\n```\nX\n:::\nY\n");
        assert_eq!(text, "[]\n");
    }

    #[test]
    fn markers_in_code_are_examples() {
        for md in [
            "```\n:::spoiler\nX\n:::\n```\n",
            "> ```\n> :::spoiler\n> X\n> ```\n",
            "- ```\n  :::spoiler\n  ```\n",
            "a\n\n    :::spoiler\n    X\n",
        ] {
            assert_eq!(split(md), None, "{md}");
        }
        // A closed block of code before or inside a spoiler changes nothing.
        let (text, sp) = shown("- ```\n  a\n  ```\n\n:::spoiler\n```\n:::\n```\nX\n:::\nout\n");
        assert!(text.ends_with("[]\nout\n"), "{text}");
        assert_eq!(sp[0].md, "```\n:::\n```\nX\n");
    }

    #[test]
    fn backticks_never_show_what_is_hidden() {
        // The end marker in a code span is an example.
        let (text, sp) = shown(":::spoiler E\n`literal\n:::\nX\n`\n:::\nout\n");
        assert_eq!(text, "[E]\nout\n");
        assert!(sp[0].md.contains('X'));
        // A backtick on each side of the beginning doesn't undo it.
        let (text, _) = shown("It`s\n:::spoiler\nHe`s X\n:::\n");
        assert!(!text.contains('X'), "{text}");
        // Nor does code in the title.
        let (text, sp) = shown(":::spoiler `a`\nX\n:::\nout\n");
        assert_eq!(text, "[`a`]\nout\n");
        assert_eq!(sp[0].md, "X\n");
    }

    #[test]
    fn in_quotes_and_lists() {
        let (text, sp) = shown("> A:\n> :::spoiler T\n> X\n>\n> Y\n> :::\n> b\n\nc\n");
        assert_eq!(text, "> A:\n> [T]\n> b\n\nc\n");
        assert_eq!(sp[0].md, "X\n\nY\n");
        // It ends with its quotation.
        let (text, _) = shown("> :::spoiler\n> X\n\nout\n");
        assert_eq!(text, "> []\n\nout\n");
        let (text, sp) = shown("- a\n  :::spoiler\n  X\n  :::\n- b\n");
        assert_eq!(text, "- a\n  []\n- b\n");
        assert_eq!(sp[0].md, "X\n");
    }

    #[test]
    fn definitions_only_a_spoiler_uses_move_into_it() {
        let md = "Open[^a] [site][s].\n\n:::spoiler\nX[^b] [who][w].\n:::\n\n\
                  [^a]: Fine.\n\n[^b]: The butler,\n    twice[^c].\n\n[^c]: Really.\n\n\
                  [s]: https://example.org/s\n[w]: https://example.org/butler\n";
        for quoted in [false, true] {
            let md = if quoted {
                md.lines().map(|l| format!("> {l}\n")).collect()
            } else {
                md.to_string()
            };
            let (text, sp) = shown(&md);
            assert!(text.contains("Fine.") && text.contains("example.org/s"));
            for secret in ["The butler", "twice", "Really", "example.org/butler"] {
                assert!(!text.contains(secret), "{secret}: {text}");
                assert!(sp[0].md.contains(secret), "{secret}: {}", sp[0].md);
            }
        }
    }

    #[test]
    fn a_typed_placeholder_is_not_one() {
        let (_, sp) = shown("<!--\u{FDD0}0-->\n:::spoiler\nX\n:::\n");
        assert_eq!(sp.len(), 1);
        let s = split("<!--\u{FDD0}0-->\n:::spoiler\nX\n:::\n").unwrap();
        assert_eq!(s.outer.matches(MARK).count(), 1);
    }

    #[test]
    fn a_great_many_spoilers_stay_hidden_and_quick() {
        let md = ":::spoiler\nX[^1]\n:::\n".repeat(4000) + "[^1]: note\n";
        let s = split(&md).unwrap();
        assert_eq!(s.spoilers.len(), MAX);
        assert!(!s.outer.contains('X'));
        // The same when quotations end them.
        let md = "> :::spoiler\n> X[^1]\n\n".repeat(4000) + "[^1]: note\n";
        let s = split(&md).unwrap();
        assert_eq!(s.spoilers.len(), MAX);
        assert!(!s.outer.contains('X'));
    }
}
