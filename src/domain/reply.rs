//! Cleaning up an emailed reply: keep what the person wrote, drop the
//! quoted message below it and their signature.

/// The new text of an emailed reply.
pub fn extract(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.lines().collect();
    let mut end = lines.len();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        let next = lines.get(i + 1).map(|l| l.trim()).unwrap_or("");
        let attribution = |s: &str| {
            let s = s.trim_end();
            s.ends_with("wrote:") || s.ends_with("kirjoitti:") || s.ends_with("skrev:")
        };
        let starts_quote = t == "-- "
            || line.trim_end_matches(' ') == "--" && line.starts_with("--")
            || t.starts_with("-----Original Message-----")
            || t.starts_with("-----Alkuperäinen viesti-----")
            || t.chars().count() >= 20 && t.chars().all(|c| c == '_')
            || (t.starts_with("On ") || t.starts_with("Am ") || t.contains(" klo "))
                && (attribution(t) || attribution(&format!("{t} {next}")))
            || attribution(t) && next.starts_with('>')
            || t.starts_with("From: ")
                && i > 0
                && lines[..i].iter().rev().take(2).any(|l| l.trim().is_empty())
            || t == "Sent from my iPhone"
            || t == "Lähetetty iPhonesta";
        if starts_quote {
            end = i;
            break;
        }
    }
    // A trailing block of quoted lines (bottom-posting leftovers).
    let mut kept: Vec<&str> = lines[..end].to_vec();
    while kept
        .last()
        .is_some_and(|l| l.trim().is_empty() || l.trim_start().starts_with('>'))
    {
        kept.pop();
    }
    kept.join("\n").trim().to_string()
}

/// A thread title from an email subject: without "Re:", "Fwd:" and friends.
pub fn clean_subject(s: &str) -> String {
    let mut s = s.trim();
    loop {
        let lower = s.to_lowercase();
        let cut = ["re:", "fwd:", "fw:", "vs:", "sv:", "aw:", "vl:"]
            .iter()
            .find(|p| lower.starts_with(*p))
            .map(|p| p.len());
        match cut {
            Some(n) => s = s[n..].trim_start(),
            None => break,
        }
    }
    crate::domain::text::one_line(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gmail_style() {
        let t = "Sounds good to me.\n\nSee you there!\n\nOn Sat, 19 Dec 2026 at 18:00, Forum <f@x.org> wrote:\n> New in threads\n> you follow";
        assert_eq!(extract(t), "Sounds good to me.\n\nSee you there!");
    }

    #[test]
    fn wrapped_attribution() {
        let t =
            "Yes.\n\nOn Sat, 19 Dec 2026 at 18:00, Slowpost <forum@example.org>\nwrote:\n\n> text";
        assert_eq!(extract(t), "Yes.");
    }

    #[test]
    fn finnish_outlook_and_signatures() {
        assert_eq!(
            extract("Kyllä!\n\nla 19.12.2026 klo 18.00 Foorumi kirjoitti:\n> x"),
            "Kyllä!"
        );
        assert_eq!(
            extract("Agreed.\n\n-----Original Message-----\nFrom: x"),
            "Agreed."
        );
        assert_eq!(
            extract("Agreed.\n________________________________\nFrom: x"),
            "Agreed."
        );
        assert_eq!(extract("Hi all\n-- \nAnna\n+358 40 123"), "Hi all");
        assert_eq!(extract("Short.\n\nSent from my iPhone"), "Short.");
        assert_eq!(extract("Mine\n\nFrom: Forum <f@x>\nSent: today"), "Mine");
    }

    #[test]
    fn keeps_inline_quotes_with_answers() {
        let t =
            "> Which shore?\nThe north one.\n\n> And when?\nSaturday.\n\n> old quoted tail\n> more";
        assert_eq!(
            extract(t),
            "> Which shore?\nThe north one.\n\n> And when?\nSaturday."
        );
    }

    #[test]
    fn subjects() {
        assert_eq!(clean_subject("Re: RE: Fwd:  Soup  night"), "Soup night");
        assert_eq!(clean_subject("VS: Sauna"), "Sauna");
        assert_eq!(clean_subject("Recipes"), "Recipes");
        assert_eq!(clean_subject("  "), "");
    }
}
