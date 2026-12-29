//! Validation and small text helpers for member input.

pub const MAX_TITLE: usize = 150;
pub const MAX_NAME: usize = 40;
pub const MAX_BIO: usize = 500;
pub const MAX_SIGNATURE: usize = 200;
pub const MAX_BODY: usize = 100_000;

/// One way of writing each letter. An "ä" pasted from a Mac or a PDF can be
/// an "a" and two dots, which looks the same and isn't found by a search.
pub fn composed(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.nfc().collect()
}

/// Every line's end as `\n`: a script can also send `\r` alone, which
/// Markdown takes for one and `str::lines` doesn't.
pub fn lines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// Characters nobody can see, which can make two names look the same or turn
/// the text after them around. The joiners stay: emoji and some scripts need
/// them.
fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{AD}' | '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' | '\u{FEFF}'
        )
        || matches!(
            c,
            '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'
        )
        || matches!(c, '\u{2060}'..='\u{2069}')
}

/// Collapses runs of whitespace in a one-line field, and drops what can't be
/// seen.
pub fn one_line(s: &str) -> String {
    let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let seen = words.replace(unseen, "");
    composed(&seen.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Whether there is anything to see: a joiner or an empty Braille cell alone
/// isn't.
fn visible(s: &str) -> bool {
    let empty = |c| {
        matches!(
            c,
            '\u{200C}' | '\u{200D}' | '\u{2800}' | '\u{FE00}'..='\u{FE0F}'
        )
    };
    !s.chars().all(|c| c.is_whitespace() || empty(c))
}

pub fn display_name(s: &str) -> Result<String, String> {
    let s = one_line(s);
    if !visible(&s) {
        return Err("Choose a display name.".into());
    }
    if chars(&s) > MAX_NAME {
        return Err(format!("Keep the name under {MAX_NAME} characters."));
    }
    Ok(s)
}

pub fn title(s: &str) -> Result<String, String> {
    let s = one_line(s);
    if !visible(&s) {
        return Err("The thread needs a title.".into());
    }
    if chars(&s) > MAX_TITLE {
        return Err(format!("Keep the title under {MAX_TITLE} characters."));
    }
    Ok(s)
}

pub fn bio(s: &str) -> Result<String, String> {
    let s = composed(&lines(s.trim()));
    if chars(&s) > MAX_BIO {
        return Err(format!("Keep the bio under {MAX_BIO} characters."));
    }
    Ok(s)
}

pub const MAX_NOTE: usize = 2000;

/// A thread note: Markdown, possibly empty (no note).
pub fn note(s: &str) -> Result<String, String> {
    let s = composed(&lines(s.trim()));
    if chars(&s) > MAX_NOTE {
        return Err(format!("Keep the note under {MAX_NOTE} characters."));
    }
    Ok(s)
}

/// A signature: short plain text, at most three lines.
pub fn signature(s: &str) -> Result<String, String> {
    let s = composed(&lines(s.trim()));
    if chars(&s) > MAX_SIGNATURE || s.lines().count() > 3 {
        return Err(format!(
            "Use at most {MAX_SIGNATURE} characters and 3 lines for your signature."
        ));
    }
    Ok(s)
}

/// A post body; `sending` also requires it to say something.
pub fn body(s: &str, sending: bool) -> Result<String, String> {
    let s = composed(lines(s).trim_end());
    if sending && s.trim().is_empty() {
        return Err("Write something before sending.".into());
    }
    if chars(&s) > MAX_BODY {
        return Err("That post is too long for one message. Split it in two?".into());
    }
    Ok(s)
}

/// Lower-cased, trimmed, and shaped like an address. Delivery is the real
/// test, so it must be one that mail is sent to just as it's written: not
/// `x<anna@example.org>`, which goes to Anna.
pub fn email(s: &str) -> Result<String, String> {
    let s = s.trim().to_lowercase();
    let ok = s.len() <= 254
        && !s.contains(char::is_whitespace)
        && s.split_once('@').is_some_and(|(l, d)| {
            !l.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.')
        })
        && s.parse::<lettre::message::Mailbox>()
            .is_ok_and(|m| m.name.is_none() && AsRef::<str>::as_ref(&m.email) == s);
    if ok {
        Ok(s)
    } else {
        Err("That doesn't look like an email address.".into())
    }
}

/// URL-safe board slug from a name: `"Ruoka & juoma"` → `"ruoka-juoma"`.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        let c = match c {
            'ä' | 'å' | 'á' | 'à' | 'â' => 'a',
            'ö' | 'ó' | 'ò' | 'ô' | 'ø' => 'o',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'ü' | 'ú' | 'ù' => 'u',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    out.chars()
        .take(40)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string()
}

/// "Anna", "Anna and Ville", "Anna, Ville and 3 others".
pub fn name_list(names: &[String]) -> String {
    name_list_in(crate::i18n::current(), names)
}

/// "Anna, Ben and 3 others" / "Anna, Ben ja 3 muuta".
pub fn name_list_in(lang: crate::i18n::Lang, names: &[String]) -> String {
    use crate::i18n::{tr, trf};
    let and = tr(lang, "and");
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} {and} {b}"),
        [a, b, c] => format!("{a}, {b} {and} {c}"),
        [a, b, rest @ ..] => format!("{a}, {b} {and} {}", trf(lang, "{} others", &[&rest.len()])),
    }
}

/// Initials for an avatar placeholder.
pub fn initials(name: &str) -> String {
    let mut it = name.split_whitespace().filter_map(|w| w.chars().next());
    let first = it
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    let last = it
        .next_back()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    format!("{first}{last}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_titles_bios() {
        assert_eq!(display_name("  Anna   Virtanen ").unwrap(), "Anna Virtanen");
        assert!(display_name(" ").is_err());
        assert!(display_name(&"x".repeat(41)).is_err());
        assert_eq!(title("A\n title").unwrap(), "A title");
        assert!(title("").is_err());
        assert!(title(&"ä".repeat(151)).is_err());
        assert_eq!(bio(" hi\r\nthere ").unwrap(), "hi\nthere");
        assert!(bio(&"x".repeat(501)).is_err());
        assert_eq!(signature("  hi\r\nthere ").unwrap(), "hi\nthere");
        assert!(signature(&"ä".repeat(200)).is_ok());
        assert!(signature(&"ä".repeat(201)).is_err());
        assert!(signature("1\n2\n3\n4").is_err());
    }

    #[test]
    fn bodies() {
        assert_eq!(body("a\r\nb  \n\n", true).unwrap(), "a\nb");
        assert!(body("   ", true).is_err());
        assert_eq!(body("   ", false).unwrap(), "");
        assert!(body(&"x".repeat(MAX_BODY + 1), false).is_err());
    }

    #[test]
    fn emails() {
        assert_eq!(email(" Anna@Example.ORG ").unwrap(), "anna@example.org");
        for bad in ["", "anna", "@x.org", "a@b", "a@.org", "a b@c.org", "a@org."] {
            assert!(email(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Ruoka & juoma"), "ruoka-juoma");
        assert_eq!(slugify("Pelit!"), "pelit");
        assert_eq!(slugify("Säätö"), "saato");
        assert_eq!(slugify("🎲"), "");
        assert_eq!(slugify(&"long ".repeat(20)).len(), 39);
    }

    #[test]
    fn lists_and_initials() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(name_list(&n(&[])), "");
        assert_eq!(name_list(&n(&["A"])), "A");
        assert_eq!(name_list(&n(&["A", "B"])), "A and B");
        assert_eq!(name_list(&n(&["A", "B", "C"])), "A, B and C");
        assert_eq!(
            name_list(&n(&["A", "B", "C", "D", "E"])),
            "A, B and 3 others"
        );
        assert_eq!(initials("anna maria virtanen"), "AV");
        assert_eq!(initials("Ö"), "Ö");
        assert_eq!(initials(""), "");
    }

    #[test]
    fn names_can_be_seen() {
        for name in [
            "\u{200b}",
            "\u{3164}",
            "\u{2800}",
            "\u{1}",
            "\u{202e} \u{200d}",
        ] {
            assert!(display_name(name).is_err(), "{name:?}");
            assert!(title(name).is_err(), "{name:?}");
        }
        for (typed, kept) in [
            ("\u{202e}nimdA", "nimdA"),
            ("Admin\u{200b}", "Admin"),
            ("An\u{ad}na \u{200b} V", "Anna V"),
            // These are written with joiners and selectors.
            ("👩\u{200d}🚀 Anna ❤\u{fe0f}", "👩\u{200d}🚀 Anna ❤\u{fe0f}"),
            ("می\u{200c}خواهم", "می\u{200c}خواهم"),
        ] {
            assert_eq!(display_name(typed).unwrap(), kept);
        }
    }

    #[test]
    fn an_address_is_mailed_as_written() {
        for a in [
            "x<anna@example.org>",
            "<anna@example.org>",
            "anna,b@example.org",
        ] {
            assert!(email(a).is_err(), "{a}");
        }
        for a in [
            "anna@example.org",
            "anna.b+forum@mail.example.org",
            "o'brien_1@example.org",
        ] {
            assert_eq!(email(a).unwrap(), a);
        }
    }
}
