//! What a reader who opens nothing can see of posts with spoilers.

use slowpost::domain::markdown::{self, Hidden, Target, Words};
use slowpost::domain::spoiler::split;
use std::collections::BTreeSet;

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
    read: "Read",
    url: "https://forum.example.org/t/1",
};
const BASE: &str = "https://forum.example.org";

/// The page outside its spoilers, and inside them.
fn parts(md: &str) -> (String, String) {
    let html = markdown::render(md, WEB);
    let (mut out, mut inside) = (String::new(), String::new());
    let mut depth = 0;
    for tag in html.split_inclusive('>') {
        depth += usize::from(tag.contains("<details"));
        let part = if depth == 0 { &mut out } else { &mut inside };
        part.push_str(tag);
        depth -= usize::from(tag.contains("</details"));
    }
    (out, inside)
}

/// Everything about a post that shows without opening a spoiler.
fn seen(md: &str) -> String {
    let email = Target::Email {
        base_url: BASE,
        spoiler: HIDDEN,
        image: "image",
    };
    [
        parts(md).0,
        markdown::plain_text(md, WORDS),
        markdown::mail_text(md, BASE, HIDDEN),
        markdown::render(md, email),
    ]
    .join("\n----\n")
}

#[test]
fn a_spoiler_on_a_lists_line_in_a_spoiler_doesnt_end_the_outer_one() {
    for md in [
        ":::spoiler Outer\n- :::spoiler Inner\n  one\n  :::\n\nThe butler.\n:::\n\nAfter.",
        ":::spoiler Outer\n1. :::spoiler Inner\n   one\n   :::\n\nThe butler.\n:::\n\nAfter.",
        ":::spoiler Outer\n10. :::spoiler\n    one\n    :::\n\nThe butler.\n:::\n\nAfter.",
        ":::spoiler Outer\n- [ ] :::spoiler Inner\n  one\n  :::\n\nThe butler.\n:::\n\nAfter.",
        "- :::spoiler Outer\n  - :::spoiler Inner\n    one\n    :::\n\n  The butler.\n  :::\n\nAfter.",
        // One in a quotation ends with it, too.
        ":::spoiler Outer\n> :::spoiler Inner\n> one\n> :::\n\nThe butler.\n:::\n\nAfter.",
        ":::spoiler Outer\n> :::spoiler Inner\n> one\n\nThe butler.\n:::\n\nAfter.",
    ] {
        let seen = seen(md);
        assert!(!seen.contains("butler"), "{md}\n{seen}");
        assert_eq!(seen.matches("After.").count(), 4, "{md}\n{seen}");
        assert!(parts(md).1.contains("<li>") || md.contains('>'), "{md}");
    }
}

#[test]
fn a_spoiler_can_begin_on_the_line_of_a_task_or_a_footnote() {
    for md in [
        "- [ ] :::spoiler T\n  The butler.\n  :::\n\nAfter.",
        "- [x] Done\n- [ ] :::spoiler T\n  The butler.\n  :::\n\nAfter.",
        "x[^a]\n\n[^a]: :::spoiler T\n    The butler.\n    :::\n\nAfter.",
    ] {
        let seen = seen(md);
        assert!(!seen.contains("butler"), "{md}\n{seen}");
        assert!(parts(md).1.contains("The butler."), "{md}");
    }
}

#[test]
fn a_spoiler_in_a_note_that_only_a_spoiler_uses_stays_in_that_one() {
    for first in ["More:\n\n    :::spoiler", ":::spoiler"] {
        let md = format!(
            "Seen it?\n\n:::spoiler The end\nIt was him[^a].\n:::\n\n\
             [^a]: {first} The butler and his motive\n    Money.\n    :::\n"
        );
        let seen = seen(&md);
        assert!(
            !seen.contains("butler") && !seen.contains("Money"),
            "{seen}"
        );
        let html = markdown::render(&md, WEB);
        assert_eq!(html.matches("<details").count(), 1, "{html}");
        assert!(html.contains("The butler and his motive") && html.contains("Money."));
    }
    // One in a note that nothing refers to is left out with the note.
    let html = markdown::render(
        "Hello.\n\n[^a]: x\n\n    :::spoiler End\n    y\n    :::\n",
        WEB,
    );
    assert!(!html.contains("End"), "{html}");
}

#[test]
fn a_tab_after_a_lists_mark_keeps_the_hidden_text_as_typed() {
    for (md, want) in [
        (
            "-\t:::spoiler T\n\t- a\n\t\t- b\n\t:::\n",
            "<li>a\n<ul>\n<li>b",
        ),
        (
            "1.\t:::spoiler T\n    - a\n      - b\n    :::\n",
            "<li>a\n<ul>\n<li>b",
        ),
        (
            "-\t:::spoiler T\n    ```\n    if x:\n      y\n    ```\n    :::\n",
            "if x:\n  y\n",
        ),
    ] {
        let html = markdown::render(md, WEB);
        assert!(html.contains(want), "{md}\n{html}");
    }
}

#[test]
fn only_a_spoiler_that_begins_there_ends_a_quoted_one() {
    // After the quotation this would be a block of code.
    let md = "> :::spoiler T\n> one\n\t:::spoiler U\nThe butler.\n";
    assert!(!seen(md).contains("butler"), "{}", seen(md));
}

/// Posts built from the inside out, so that what is hidden is known.
struct Posts {
    state: u64,
    words: usize,
    hidden: BTreeSet<String>,
    open: BTreeSet<String>,
}

impl Posts {
    fn pick(&mut self, n: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state >> 11) as usize % n
    }

    fn word(&mut self, hidden: bool) -> String {
        self.words += 1;
        let word = format!("zq{:04}", self.words);
        let known = if hidden {
            &mut self.hidden
        } else {
            &mut self.open
        };
        known.insert(word.clone());
        word
    }

    fn blocks(&mut self, depth: usize, hidden: bool) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0..1 + self.pick(3) {
            if i > 0 {
                out.push(String::new());
            }
            match self.pick(if depth > 3 { 2 } else { 8 }) {
                0 => out.push(self.word(hidden)),
                1 => {
                    let fence = ["```", "~~~"][self.pick(2)];
                    let example = ["- :::spoiler x", ":::", ":::spoiler"][self.pick(3)];
                    out.extend([
                        fence.into(),
                        self.word(hidden),
                        example.into(),
                        fence.into(),
                    ]);
                }
                2 | 3 => {
                    let inner = self.blocks(depth + 1, hidden);
                    out.extend(
                        inner
                            .iter()
                            .map(|l| format!("> {l}").trim_end().to_string()),
                    );
                }
                4 | 5 => {
                    let mut mark = ["- ", "* ", "1. ", "10. ", "-   ", "- [ ] "][self.pick(6)];
                    let inner = self.blocks(depth + 1, hidden);
                    // A box is a task's only before text, and the task's next
                    // lines stand under it.
                    let text = inner[0].starts_with("zq") || inner[0].starts_with(":::");
                    if mark.contains('[') && !text {
                        mark = "- ";
                    }
                    let indent = " ".repeat(if mark.contains('[') { 2 } else { mark.len() });
                    out.extend(inner.iter().enumerate().map(|(i, l)| match i {
                        0 => format!("{mark}{l}"),
                        _ => format!("{indent}{l}").trim_end().to_string(),
                    }));
                }
                _ => {
                    out.push(":::spoiler Name".into());
                    out.extend(self.blocks(depth + 1, true));
                    out.push(":::".into());
                }
            }
        }
        out
    }
}

/// The text with the spaces and quote marks before each line's text written
/// with tabs, as far as they reach the same columns.
fn tabbed(md: &str) -> String {
    let mut out = String::new();
    for line in md.lines() {
        let text = line.trim_start_matches([' ', '>']);
        let before = &line[..line.len() - text.len()];
        let mut spaces = 0;
        for (column, c) in (1..).zip(before.chars()) {
            if c == '>' {
                out.push_str(&" ".repeat(spaces));
                out.push('>');
                spaces = 0;
            } else if column % 4 == 0 {
                out.push('\t');
                spaces = 0;
            } else {
                spaces += 1;
            }
        }
        out.push_str(&" ".repeat(spaces));
        out.push_str(text);
        out.push('\n');
    }
    out
}

#[test]
fn whatever_is_in_what_hidden_text_is_hidden_and_the_rest_is_not() {
    let mut posts = Posts {
        state: 0xabcd_ef12_3456_7890,
        words: 0,
        hidden: BTreeSet::new(),
        open: BTreeSet::new(),
    };
    let (mut nested, mut with_tabs) = (0, 0);
    for _ in 0..1000 {
        (posts.words, posts.hidden, posts.open) = Default::default();
        let md = posts.blocks(0, false).join("\n") + "\n";
        nested += usize::from(md.matches(":::spoiler Name").count() > 1);
        let (seen, page) = (seen(&md), parts(&md));
        for w in &posts.hidden {
            assert!(!seen.contains(w), "{w} shows\n{md}\n{seen}");
            assert!(page.1.contains(w), "{w} is lost\n{md}\n{}", page.1);
        }
        for w in &posts.open {
            assert!(page.0.contains(w), "{w} is hidden\n{md}\n{}", page.0);
        }
        // The same with tabs, which Markdown takes for that many spaces.
        let tabs = tabbed(&md);
        let page = parts(&tabs);
        for w in &posts.hidden {
            assert!(!page.0.contains(w), "{w} shows\n{tabs}\n{}", page.0);
            assert!(page.1.contains(w), "{w} is lost\n{tabs}\n{}", page.1);
        }
        for w in &posts.open {
            assert!(page.0.contains(w), "{w} is hidden\n{tabs}\n{}", page.0);
        }
        with_tabs += usize::from(tabs != md);
    }
    assert!(nested > 200, "{nested}");
    assert!(with_tabs > 200, "{with_tabs}");
}

/// A footnote's copy can't grow past its limit on the way there either: a
/// small server doesn't have the memory.
#[test]
fn a_spoiler_far_in_in_a_note_takes_little_memory() {
    let md = format!(
        "[^a]: text\n{}:::spoiler T\n{}:::\n",
        " ".repeat(40_000),
        "x\n".repeat(20_000)
    );
    let s = split(&md).expect("a spoiler");
    assert!(!s.outer.contains('x'), "it's hidden");
    // The most this process has ever held, in kB. Linux only.
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        let peak = status.lines().find_map(|l| l.strip_prefix("VmHWM:"));
        let peak = peak.unwrap().trim().trim_end_matches(" kB");
        let peak: u64 = peak.parse().unwrap();
        assert!(peak < 200_000, "{peak} kB");
    }
}

/// A tab may reach past the indent of the list it is in. What is left of it
/// can make a line code.
#[test]
fn a_tab_counts_by_its_columns() {
    let hidden = |md: &str| {
        let s = split(md).expect("a spoiler");
        assert!(!s.outer.contains("butler"), "{md:?}: {}", s.outer);
        s.spoilers[0].md.clone()
    };
    // The first ::: is in code: two columns of the tab, and two spaces.
    let md = hidden("- item\n  :::spoiler T\n\t  :::\n\t  The butler.\n  :::\nb\n");
    assert_eq!(md, "    :::\n    The butler.\n");
    let md = hidden("- item\n  :::spoiler T\n  \t  :::\n  \t  The butler.\n  :::\nb\n");
    assert_eq!(md, "    :::\n    The butler.\n");
    let md = hidden("> - :::spoiler T\n> \t\t:::\n> \t\tThe butler.\n>   :::\n\nb\n");
    assert!(md.contains("The butler."), "{md:?}");
    // One that only reaches the item's text, or little further, ends it.
    for md in [
        "- :::spoiler T\n\tThe butler.\n\t:::\nb\n",
        "- :::spoiler T\n  The butler.\n  \t:::\nb\n",
        "1. :::spoiler T\n\tThe butler.\n\t:::\nb\n",
        ">\t:::spoiler T\n>\tThe butler.\n>\t:::\nb\n",
        "> - :::spoiler T\n> \tThe butler.\n> \t:::\nb\n",
    ] {
        hidden(md);
        let s = split(md).unwrap();
        assert!(s.outer.ends_with("b\n"), "{md:?}: {:?}", s.outer);
    }
    // Tabs in code at the edge stay tabs.
    let md = hidden(":::spoiler\n```\n\tThe butler\n```\n:::\n");
    assert_eq!(md, "```\n\tThe butler\n```\n");
}

/// A quotation from a spoiler holds what was selected, examples of spoilers
/// too, wherever they stand.
#[test]
fn a_quoted_example_stays_an_example() {
    use slowpost::domain::markdown::hide;
    for line in [
        ":::spoiler X",
        "  :::",
        "- :::spoiler X",
        "1. :::spoiler X",
        "- [ ] :::spoiler X",
        "> :::spoiler X",
        "> - :::",
        "[^a]: :::spoiler X",
    ] {
        let md = hide("T", &format!("before\n\n{line}\nafter the butler\n"));
        let s = split(&md).expect("a spoiler");
        assert_eq!(s.spoilers.len(), 1, "{line}");
        assert!(!s.outer.contains("butler"), "{line}: {}", s.outer);
        let kept = s.spoilers[0].md.replace('\\', "");
        assert!(kept.contains(line.trim_start()), "{line}: {kept}");
        assert!(kept.contains("after the butler"), "{line}: {kept}");
    }
}
