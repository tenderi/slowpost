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
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use unicase::UniCase;

/// Marks a spoiler's place in the text around it. A Unicode noncharacter:
/// it can't be typed, and `split` drops it from the text it is given.
const MARK: char = '\u{FDD0}';

/// Past this many in one post, the last one runs to the end. Each spoiler is
/// parsed on its own with the post's footnotes, so the number has to stop
/// somewhere.
const MAX: usize = 100;

/// Judging a marker takes a look at the text around it. After this many
/// bytes in all, nothing ends a spoiler and everything that looks like one
/// begins one. Enough for 80 markers in the longest post, and for more than
/// `MAX` spoilers in most.
const MAX_LOOKS: usize = 8_000_000;

const MAX_TITLE: usize = 100;

/// How much text the copies of a post's footnotes and link addresses may add
/// up to, over all its spoilers. Past it none is copied: the spoilers show
/// their references as typed, and the notes stay hidden.
const MAX_COPIED: usize = 100_000;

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

/// A part of the visible text as the parser gives it.
pub enum Piece<'a> {
    Text(&'a str),
    /// The place of this spoiler.
    Spoiler(usize),
}

/// Whether the place of spoiler `i` is in `md`. A footnote that only another
/// spoiler uses, or nothing, takes the ones in it along.
pub fn has_place(md: &str, i: usize) -> bool {
    md.contains(&placeholder(i))
}

/// `text` around the placeholders in it; None if it has none. One usually
/// stands alone in an HTML block, but Markdown takes a line right after a
/// tag, quote marks and all, for a part of that block.
pub fn pieces(text: &str) -> Option<Vec<Piece<'_>>> {
    if !text.contains(MARK) {
        return None;
    }
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(&format!("<!--{MARK}"))
        && let Some((i, after)) = after.split_once("-->")
        && let Ok(i) = i.parse()
    {
        out.extend([Piece::Text(before), Piece::Spoiler(i)]);
        rest = after;
    }
    out.push(Piece::Text(rest));
    out.retain(|p| !matches!(p, Piece::Text(t) if t.trim().is_empty()));
    Some(out)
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

/// Goes through what stands before a line's text, column by column. A tab
/// goes on to the next fourth one, and may do so past what is taken off.
#[derive(Clone, Copy)]
struct Cursor<'a> {
    rest: &'a str,
    column: usize,
    /// Columns left of a tab that was begun.
    pad: usize,
}

impl<'a> Cursor<'a> {
    fn new(rest: &'a str) -> Self {
        Self {
            rest,
            column: 0,
            pad: 0,
        }
    }

    /// Takes up to `max` columns of space; how many there were.
    fn spaces(&mut self, max: usize) -> usize {
        let mut n = 0;
        while n < max {
            if self.pad > 0 {
                self.pad -= 1;
            } else if let Some(rest) = self.rest.strip_prefix(' ') {
                self.rest = rest;
            } else if let Some(rest) = self.rest.strip_prefix('\t') {
                self.rest = rest;
                self.pad = 3 - self.column % 4;
            } else {
                break;
            }
            self.column += 1;
            n += 1;
        }
        n
    }

    /// Takes up to `max` quote marks off; how many there were. One may have
    /// three spaces before it, and one in a list also the spaces that put it
    /// there: `margins` has them, by the number of the mark.
    fn quotes(&mut self, max: usize, margins: &[usize]) -> usize {
        for n in 0..max {
            let before = *self;
            let most = margins.get(n).copied().unwrap_or(0) + 3;
            if self.spaces(most + 1) > most || !self.rest.starts_with('>') {
                *self = before;
                return n;
            }
            self.rest = &self.rest[1..];
            self.column += 1;
            self.spaces(1);
        }
        max
    }

    /// What is left, as a line of its own. A tab in front that would be
    /// wider or narrower there becomes spaces.
    fn line(mut self) -> Rest<'a> {
        let space = self.rest.len() - self.rest.trim_start_matches([' ', '\t']).len();
        let moved = !self.column.is_multiple_of(4) && self.rest[..space].contains('\t');
        let pad = match self.pad > 0 || moved {
            true => self.spaces(usize::MAX),
            false => 0,
        };
        Rest {
            pad,
            text: self.rest,
        }
    }
}

/// A line without what puts it in its place: `pad` spaces, then `text`.
#[derive(Clone, Copy)]
struct Rest<'a> {
    pad: usize,
    text: &'a str,
}

impl<'a> Rest<'a> {
    fn padded(self) -> Cow<'a, str> {
        match self.pad {
            0 => self.text.into(),
            n => (" ".repeat(n) + self.text).into(),
        }
    }
}

/// Where a line's text stands: in how many quotations, and how far in.
#[derive(Default)]
struct Place {
    /// The columns before each quote mark, since the one before it.
    margins: Vec<usize>,
    /// The columns after the last quote mark.
    indent: usize,
}

impl Place {
    /// A line without what puts it here, and whether it was in the quotation.
    fn inside<'a>(&self, line: &'a str) -> (bool, Rest<'a>) {
        let mut line = Cursor::new(line);
        let quotes = line.quotes(self.margins.len(), &self.margins);
        line.spaces(self.indent);
        (quotes == self.margins.len(), line.line())
    }

    /// What a later line begins with to stand here too.
    fn before(&self) -> String {
        let quotes = self.margins.iter().map(|n| " ".repeat(*n) + "> ");
        quotes.collect::<String>() + &" ".repeat(self.indent)
    }
}

/// What puts a line where it is: its quote marks, list markers and spaces.
#[derive(Default)]
struct Lead {
    place: Place,
    /// All of it, in bytes, and up to the last quote mark.
    len: usize,
    quoted: usize,
    /// Whether an item or a footnote begins on the line. It needs something
    /// on its first line for the next ones to belong to it.
    begins: bool,
}

fn lead(line: &str) -> Lead {
    let mut lead = Lead::default();
    let mut column = 0;
    let mut item = false; // since the last quote mark
    let mut taken = 0; // of the next tab's columns, by the quote mark
    loop {
        let rest = &line[lead.len..];
        let next = rest.bytes().next();
        let space = |at: usize| matches!(rest.as_bytes().get(at), Some(b' ' | b'\t'));
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let marker = match rest.as_bytes().get(digits) {
            Some(b'-' | b'*' | b'+') if digits == 0 => 1,
            Some(b'.' | b')') if (1..=9).contains(&digits) => digits + 1,
            _ => 0,
        };
        let (len, columns) = if space(0) {
            let columns = if next == Some(b'\t') {
                4 - column % 4
            } else {
                1
            };
            lead.place.indent += columns - std::mem::take(&mut taken);
            (1, columns)
        } else if next == Some(b'>') {
            let indent = std::mem::take(&mut lead.place.indent);
            lead.place.margins.push(indent);
            lead.quoted = lead.len + 1;
            item = false;
            taken = usize::from(rest[1..].starts_with('\t'));
            let len = 1 + usize::from(rest[1..].starts_with(' '));
            (len, len)
        } else if marker > 0 && space(marker) {
            lead.place.indent += marker;
            (item, lead.begins) = (true, true);
            (marker, marker)
        } else if item && space(3) && ["[ ]", "[x]", "[X]"].iter().any(|b| rest.starts_with(b)) {
            // A task's box. The item's next lines stand under the box.
            item = false;
            (4, 4)
        } else if let Some(len) = note_label(rest) {
            // A footnote's next lines stand four columns in.
            lead.place.indent += 4;
            lead.begins = true;
            (len, len)
        } else {
            return lead;
        };
        lead.len += len;
        column += columns;
    }
}

/// The length of the `[^label]:` that begins a footnote, with the spaces
/// after it.
fn note_label(line: &str) -> Option<usize> {
    let (label, text) = line.strip_prefix("[^")?.split_once("]:")?;
    let odd = |c: char| c.is_whitespace() || "[]".contains(c);
    let spaces = text.len() - text.trim_start_matches([' ', '\t']).len();
    (!label.is_empty() && !label.contains(odd))
        .then_some("[^".len() + label.len() + "]:".len() + spaces)
}

/// `line` with a marker in it escaped, so that it's only text. One further in
/// than the text around it moves out: in code the backslash would show.
pub(super) fn escaped(line: &str) -> Cow<'_, str> {
    let (before, rest) = line.split_at(lead(line).len);
    if !rest.starts_with(":::") {
        return line.into();
    }
    match before.trim() {
        "" => format!("\\{rest}"),
        _ => format!("{before}\\{rest}"),
    }
    .into()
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

/// Whether the byte at `at` of `md` is in code, where a marker is only an
/// example. `span` counts code within a paragraph too, not only blocks.
fn in_code(md: &str, at: usize, span: bool) -> bool {
    Parser::new_ext(md, options())
        .into_offset_iter()
        .any(|(e, r)| {
            r.contains(&at)
                && match e {
                    Event::Start(Tag::CodeBlock(_)) => true,
                    Event::Code(_) => span,
                    _ => false,
                }
        })
}

/// Where a line of a text that is parsed on its own came from in the post.
struct Line {
    at: usize,
    from: usize,
    len: usize,
}

/// A text as it is parsed, and where its lines came from.
pub(super) struct Source {
    pub text: String,
    lines: Vec<Line>,
}

impl Source {
    /// Where the byte at `at` of the text is in the post. None for what
    /// `split` added.
    pub fn origin(&self, at: usize) -> Option<usize> {
        let next = self.lines.partition_point(|l| l.at <= at);
        let l = &self.lines[next.checked_sub(1)?];
        (at < l.at + l.len).then(|| l.from + at - l.at)
    }
}

struct Open {
    title: String,
    md: String,
    lines: Vec<Line>,
    place: Place,
    /// Where the spoilers begun inside this one stand in the hidden text, but
    /// for those that have ended. They hide with it.
    inner: Vec<Place>,
}

impl Open {
    /// Adds a line of the post, whose text begins there at `from`.
    fn push(&mut self, line: Rest, from: usize) {
        if line.pad > 0 {
            self.push_own(&" ".repeat(line.pad));
        }
        self.push_part(line.text, from);
        self.md.push('\n');
    }

    fn push_part(&mut self, part: &str, from: usize) {
        self.lines.push(Line {
            at: self.md.len(),
            from,
            len: part.len(),
        });
        self.md.push_str(part);
    }

    /// Adds text that isn't in the post at this place.
    fn push_own(&mut self, text: &str) {
        self.push_part("", 0);
        self.md.push_str(text);
    }

    /// A spoiler that begins inside this one: its title alone in its place.
    /// `line` is `rest`, padded, and its text begins in the post at `from`.
    fn push_inner(
        &mut self,
        line: &str,
        rest: Rest,
        from: usize,
        lead: Lead,
        title: (&str, usize),
    ) {
        let quotes = &line[..lead.quoted];
        self.push_own(quotes);
        self.push_own("\n");
        self.push_own(&line[..rest.pad]);
        self.push_part(&line[rest.pad..lead.len], from);
        if title.0.is_empty() && lead.begins {
            self.push_own("\u{a0}");
        }
        self.push_part(title.0, title.1);
        self.push_own("\n");
        self.push_own(quotes);
        self.push_own("\n");
        self.inner.push(lead.place);
    }

    /// Whether byte `at` of `line`, the next one of the hidden text, is in
    /// code. Code in a paragraph may end further on in the paragraph, so
    /// this looks at the lines that follow, up to an empty one.
    fn code_at(&self, line: &str, at: usize, after: &str, looks: &mut usize) -> bool {
        if *looks > MAX_LOOKS {
            return true;
        }
        let mut md = format!("{}{line}\n", self.md);
        for l in after.lines() {
            let l = self.place.inside(l).1;
            if l.text.trim().is_empty() {
                break;
            }
            md.push_str(&l.padded());
            md.push('\n');
        }
        *looks += md.len();
        in_code(&md, self.md.len() + at, true)
    }
}

/// The post's spoilers and the text around them; None if it has none.
pub fn split(md: &str) -> Option<Split> {
    let (mut split, _) = cut(md)?;
    move_definitions(&mut split);
    Some(split)
}

/// The texts `md` is parsed as: what is around the spoilers, with every
/// definition still in it, and each spoiler. `md` must be `unmarked`.
pub(super) fn sources(md: &str) -> Vec<Source> {
    let Some((mut split, lines)) = cut(md) else {
        let whole = Line {
            at: 0,
            from: 0,
            len: md.len(),
        };
        return vec![Source {
            text: md.to_string(),
            lines: vec![whole],
        }];
    };
    let outer = split.outer.clone();
    move_definitions(&mut split);
    std::iter::once(outer)
        .chain(split.spoilers.into_iter().map(|s| s.md))
        .zip(lines)
        .map(|(text, lines)| Source { text, lines })
        .collect()
}

/// `md` without the character that `split` keeps for itself, and with every
/// line's end written so that Rust sees it: Markdown also ends a line at a
/// carriage return alone. A browser never sends one, but a script can.
pub(super) fn unmarked(md: &str) -> Cow<'_, str> {
    if md.contains([MARK, '\r']) {
        super::text::lines(&md.replace(MARK, "")).into()
    } else {
        md.into()
    }
}

/// `split` before the definitions are moved, and where the lines of the text
/// around the spoilers and of each spoiler came from.
fn cut(md: &str) -> Option<(Split, Vec<Vec<Line>>)> {
    if !md.contains(":::") {
        return None;
    }
    let md = unmarked(md);
    let mut outer = String::with_capacity(md.len());
    let mut spoilers: Vec<Spoiler> = Vec::new();
    let mut open: Option<Open> = None;
    let mut lines = vec![Vec::new()];
    // Where a part of `md` is in it. An empty one may be from elsewhere.
    let origin = |part: &str| match part {
        "" => 0,
        _ => part.as_ptr() as usize - md.as_ptr() as usize,
    };
    let mut looks = 0;
    let mut at = 0;
    for full in md.split_inclusive('\n') {
        let start = at;
        at += full.len();
        let line = full.trim_end_matches(['\n', '\r']);

        if let Some(o) = open.as_mut() {
            if spoilers.len() + 1 >= MAX {
                o.push(Rest { pad: 0, text: line }, start);
                continue;
            }
            let (inside, left) = o.place.inside(line);
            let from = origin(left.text);
            let rest = &*left.padded();
            // Whether something is a marker is judged in the hidden text, as
            // that is rendered: what comes before the spoiler doesn't matter.
            let begins = lead(rest);
            let title = match marker(&rest[begins.len..]) {
                Some(Marker::Open(title))
                    if !o.code_at(rest, begins.len, &md[at..], &mut looks) =>
                {
                    Some(title)
                }
                _ => None,
            };
            // Without its quote marks, a line can still belong to the
            // quotation's last paragraph. Only an empty line surely ends
            // the quotation, or another spoiler beginning outside it.
            let over = |place: &Place| {
                let (inside, rest) = place.inside(rest);
                !inside && (title.is_some() || rest.text.trim().is_empty())
            };
            while o.inner.last().is_some_and(over) {
                o.inner.pop();
            }
            // An end stands where the last spoiler began, or further out.
            let near = match o.inner.last() {
                Some(place) => place.inside(rest).1,
                None => Rest { pad: 0, text: rest },
            };
            let end = near.text.trim_start_matches(' ');
            let closes = near.pad + near.text.len() - end.len() <= 3
                && matches!(marker(end), Some(Marker::Close))
                && !o.code_at(rest, rest.len() - end.len(), &md[at..], &mut looks);
            let ends = if closes {
                o.inner.is_empty()
            } else if title.is_some() && !inside {
                // It must begin there too, and not be code in that text.
                looks += outer.len();
                looks <= MAX_LOOKS
                    && !in_code(
                        &format!("{outer}{line}\n"),
                        outer.len() + lead(line).len,
                        false,
                    )
            } else {
                !inside && rest.trim().is_empty()
            };
            if !ends {
                if let Some(title) = title {
                    let at = match title {
                        "" => 0,
                        _ => from + (title.as_ptr() as usize - rest.as_ptr() as usize) - left.pad,
                    };
                    o.push_inner(rest, left, from, begins, (title, at));
                } else if closes {
                    o.inner.pop();
                } else {
                    o.push(left, from);
                }
                continue;
            }
            let o = open.take().expect("a spoiler is open");
            lines.push(o.lines);
            spoilers.push(Spoiler {
                title: o.title,
                md: o.md,
            });
            if closes {
                continue;
            }
        }

        let Lead {
            place, len: before, ..
        } = lead(line);
        // Judged in the visible text. Only a block of code makes this an
        // example: two stray backticks, one before the spoiler and one in
        // it, must not open it.
        if let Some(Marker::Open(title)) = marker(&line[before..])
            && {
                looks += outer.len();
                looks > MAX_LOOKS
                    || !in_code(&format!("{outer}{line}\n"), outer.len() + before, false)
            }
        {
            // The line up to the marker keeps the place in quotes and lists.
            lines[0].push(Line {
                at: outer.len(),
                from: start,
                len: before,
            });
            outer.push_str(&line[..before]);
            outer.push_str(&placeholder(spoilers.len()));
            outer.push('\n');
            open = Some(Open {
                title: title.chars().take(MAX_TITLE).collect(),
                md: String::new(),
                lines: Vec::new(),
                place,
                inner: Vec::new(),
            });
        } else {
            lines[0].push(Line {
                at: outer.len(),
                from: start,
                len: full.len(),
            });
            outer.push_str(full);
        }
    }
    if let Some(o) = open {
        lines.push(o.lines);
        spoilers.push(Spoiler {
            title: o.title,
            md: o.md,
        });
    }
    if spoilers.is_empty() {
        return None;
    }
    Some((Split { outer, spoilers }, lines))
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
    let mut nested = 0; // definitions inside that one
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
            Event::Start(Tag::FootnoteDefinition(_)) => nested += 1,
            Event::End(TagEnd::FootnoteDefinition) if nested > 0 => nested -= 1,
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
    let mut by_label: HashMap<&UniCase<String>, &Note> = HashMap::new();
    for n in &notes {
        by_label.entry(&n.label).or_insert(n);
    }
    let shown: HashSet<UniCase<String>> = crate::domain::markdown::reachable(refs, |l| {
        by_label.get(l).map(|n| n.refs.clone()).unwrap_or_default()
    })
    .into_iter()
    .collect();
    for n in notes.iter().filter(|n| shown.contains(&n.label)) {
        used.extend(n.links.iter().cloned());
    }
    let used: HashSet<UniCase<String>> = used.into_iter().collect();

    let mut all = String::new();
    let room = MAX_COPIED / split.spoilers.len();
    let mut drop: Vec<Range<usize>> = Vec::new();
    for (range, keep) in notes
        .iter()
        .map(|n| (&n.range, shown.contains(&n.label)))
        .chain(links.iter().map(|(l, r)| (r, used.contains(l))))
    {
        // In a quotation, its later lines carry quote marks.
        let line = outer[..range.start].rfind('\n').map_or(0, |i| i + 1);
        let quotes = Cursor::new(&outer[line..range.start]).quotes(usize::MAX, &[]);
        all.push_str("\n\n");
        for (i, l) in outer[range.clone()].lines().enumerate() {
            if all.len() > room {
                break;
            }
            let mut l = Cursor::new(l);
            if i > 0 {
                l.quotes(quotes, &[]);
            }
            let l = &*l.line().padded();
            match pieces(l).as_deref() {
                // A spoiler in it hides with the one that the copy is in.
                Some([.., Piece::Spoiler(i)]) if let Some(s) = split.spoilers.get(*i) => {
                    let first = lead(l);
                    // It's put before every line, and may be a long one.
                    let before = first.place.before();
                    all.push_str(&l[..first.len]);
                    all.push_str(if s.title.is_empty() {
                        "\u{a0}"
                    } else {
                        &s.title
                    });
                    all.push_str(&format!("\n{}\n", before.trim_end()));
                    for l in s.md.lines() {
                        if all.len() > room {
                            break;
                        }
                        let before = if l.is_empty() {
                            before.trim_end()
                        } else {
                            &before
                        };
                        all.push_str(before);
                        all.push_str(l);
                        all.push('\n');
                    }
                }
                _ => all.push_str(l),
            }
            all.push('\n');
        }
        if !keep {
            drop.push(range.clone());
        }
    }
    if all.len() <= room {
        for s in &mut split.spoilers {
            s.md.push_str(&all);
        }
    }
    // A link's address inside a footnote goes with the footnote.
    drop.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut left = String::with_capacity(split.outer.len());
    let mut at = 0;
    for r in drop {
        if r.start >= at {
            left.push_str(&split.outer[at..r.start]);
            // What stands before it, a list's number say, keeps its line. An
            // empty line after that is what ends a quotation.
            if !left.is_empty() && !left.ends_with('\n') && split.outer[r.clone()].ends_with('\n') {
                left.push('\n');
            }
        }
        at = at.max(r.end);
    }
    left.push_str(&split.outer[at..]);
    split.outer = left;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copies_of_notes_have_a_limit() {
        // A few spoilers share a note, as they should.
        let few = ":::spoiler\nx[^a]\n:::\n".repeat(3) + "\n[^a]: The butler.\n";
        let s = split(&few).unwrap();
        assert!(s.spoilers.iter().all(|s| s.md.contains("The butler.")));
        // Many with a long one would grow the page a thousandfold.
        let note = "[^a]".repeat(20_000);
        let many = ":::spoiler\nx[^a]\n:::\n".repeat(99) + "\n[^a]: " + &note + "\n";
        let s = split(&many).unwrap();
        let total: usize = s.spoilers.iter().map(|s| s.md.len()).sum();
        assert!(total <= MAX_COPIED + many.len(), "{total}");
        // It's still not shown to someone who opened nothing.
        assert!(!s.outer.contains("[^a]"), "{}", s.outer);
    }

    fn shown(md: &str) -> (String, Vec<Spoiler>) {
        let s = split(md).expect("a spoiler");
        (s.visible(|t| format!("[{t}]")), s.spoilers)
    }

    #[test]
    fn every_line_knows_where_it_came_from() {
        for md in [
            "a[^1]\nb",
            "a\n:::spoiler\nX\n:::spoiler\n:::\n:::\n",
            "a\n:::spoiler T\nX\n:::spoiler deep\n  Y\n:::\n:::\nb[^1]\n:::spoiler\nZ\n\n[^1]: n",
            "> :::spoiler\n> X\n> > y\n\nb\n1. :::spoiler\n   é\n:::spoiler\nZ\n:::\n[^a]: b\r\n",
        ] {
            let mut seen = vec![0; md.len()];
            for s in sources(md) {
                for (at, byte) in s.text.bytes().enumerate() {
                    if let Some(from) = s.origin(at) {
                        assert_eq!(md.as_bytes()[from], byte, "{md:?} {:?} {at}", s.text);
                        seen[from] += 1;
                    }
                }
            }
            // Nothing is there twice, and only markers and marks are missing.
            let left: String = (md.char_indices().filter(|(i, _)| seen[*i] == 0))
                .map(|(_, c)| c)
                .collect();
            assert!(seen.iter().all(|n| *n <= 1), "{md:?}");
            let left = left.replace(":::spoiler", "").replace(":::", "");
            assert!(left.chars().all(|c| " >\n\rT".contains(c)), "{left:?}");
        }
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
    fn a_line_without_its_quote_mark_stays_hidden() {
        let (text, sp) = shown("> :::spoiler E\n> The killer was\nthe butler.\n> :::\n> b\n");
        assert_eq!(text, "> [E]\n> b\n");
        assert_eq!(sp[0].md, "The killer was\nthe butler.\n");
        // Another one right after the quotation is its own.
        let (text, sp) = shown("> :::spoiler A\n> X\n:::spoiler B\n\nY\n:::\nout\n");
        assert_eq!(text, "> [A]\n[B]\nout\n");
        assert_eq!(sp[1].md, "\nY\n");
    }

    /// The visible text and each hidden one are rendered on their own, so
    /// neither may change what counts as code in the other.
    #[test]
    fn code_is_judged_where_it_is_shown() {
        let code = [
            "```\n:::\nX\n```\n",
            "- ```\n  :::\n  X\n  ```\n",
            "`a\n:::\nX`\n",
        ];
        for body in code {
            let (text, sp) = shown(&format!("<div>\n:::spoiler E\n{body}:::\nout\n"));
            assert_eq!(text, "<div>\n[E]\nout\n", "{body}");
            assert_eq!(sp[0].md, body);
        }
        // Read as one text, the fence here would hold the second spoiler.
        let (text, sp) = shown("a\n:::spoiler A\n<span>\n```\n:::\n:::spoiler B\nX\n:::\nout\n");
        assert_eq!(text, "a\n[A]\n[B]\nout\n");
        assert_eq!(sp[1].md, "X\n");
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
        assert!((MAX / 2..=MAX).contains(&s.spoilers.len()));
        assert!(!s.outer.contains('X'));
        // Markers that end nothing are counted too.
        let md = format!(":::spoiler\n```\n{}", ":::\nX\n".repeat(9000));
        assert_eq!(split(&md).unwrap().outer.matches('X').count(), 0);
        // The same when quotations end them.
        let md = "> :::spoiler\n> X[^1]\n\n".repeat(4000) + "[^1]: note\n";
        let s = split(&md).unwrap();
        assert!((MAX / 2..=MAX).contains(&s.spoilers.len()));
        assert!(!s.outer.contains('X'));
    }
}
