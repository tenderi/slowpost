//! Every string the source marks for translation must be in the Finnish
//! table. Marked: the first string literal in `t(`, `tf(`, `tr(…, `,
//! `trf(…, `, and messages: `invalid(`, `forbidden(`, `Invalid(`,
//! `Forbidden(`, `Err(`, `go(…, Some(` and `go_error(…, `. In a `format!`
//! template, `{name}` counts as `{}`.

use std::path::Path;

const MARKERS: &[&str] = &[
    "t(\"",
    "tf(\"",
    "tr(lang, \"",
    "trf(lang, \"",
    "tr(l, \"",
    "trf(l, \"",
    "invalid(\"",
    "invalid(format!(\"",
    "forbidden(\"",
    "forbidden(format!(\"",
    "Invalid(\"",
    "Invalid(format!(\"",
    "Forbidden(\"",
    "Forbidden(format!(\"",
    "Err(\"",
    "Err(format!(\"",
    "ok_or(\"",
    "map_err(|_| \"",
    "map_err(|_| format!(\"",
];

/// Files whose errors go to the log or the terminal, not to a page.
const FOR_THE_LOG: &[&str] = &["domain/webauthn.rs", "src/main.rs"];

/// Literals that sit behind a marker but are not text for people.
const NOT_TEXT: &[&str] = &[
    "",
    "{} {}",
    "delivered",
    "noopener noreferrer nofollow",
    "batches",
    "instant",
];

/// Markers whose string may come after a line break (rustfmt's doing).
const LOOSE: &[&str] = &[
    "tf(",
    "Some(",
    "Some(&format!(",
    "invalid(",
    "invalid(format!(",
    "Invalid(",
    "Invalid(format!(",
    "forbidden(",
    "Forbidden(",
    "Err(format!(",
];

fn literal_at(s: &str) -> Option<String> {
    // `s` starts just after the opening quote.
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                '\n' => {
                    // line continuation: skip leading whitespace
                    let rest: String = chars.clone().collect();
                    let trimmed = rest.trim_start();
                    let skip = rest.len() - trimmed.len();
                    for _ in 0..rest[..skip].chars().count() {
                        chars.next();
                    }
                }
                other => {
                    out.push('\\');
                    out.push(other);
                }
            },
            c => out.push(c),
        }
    }
    None
}

/// `{name}` and `{name:?}` → `{}`; `{{`/`}}` stay as they are.
fn normalise(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(stripped) = after.strip_prefix('{') {
            out.push_str("{{");
            rest = stripped;
            continue;
        }
        match after.find('}') {
            Some(j) if !after[..j].contains(' ') && !after[..j].contains('"') => {
                out.push_str("{}");
                rest = &after[j + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn marked_strings(root: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "rs")
                || p.ends_with("fi.rs")
                || p.ends_with("coverage.rs")
                || FOR_THE_LOG.iter().any(|f| p.ends_with(f))
            {
                continue;
            }
            let src = std::fs::read_to_string(&p).unwrap();
            // Tests may say anything.
            let src = src.split("#[cfg(test)]").next().unwrap_or("");
            // Loose markers: the literal may follow whitespace and newlines.
            for m in LOOSE {
                let mut from = 0;
                while let Some(i) = src[from..].find(m) {
                    from += i + m.len();
                    let trimmed = src[from..].trim_start();
                    if let Some(body) = trimmed.strip_prefix('"')
                        && let Some(lit) = literal_at(body)
                    {
                        found.push((p.display().to_string(), normalise(&lit)));
                    }
                }
            }
            // go_error(path, "message"): the second argument.
            let mut from = 0;
            while let Some(i) = src[from..].find("go_error(") {
                from += i + "go_error(".len();
                let rest = &src[from..];
                // Skip the first argument up to its top-level comma.
                let mut depth = 0;
                let mut in_str = false;
                let mut cut = None;
                let mut prev = ' ';
                for (k, c) in rest.char_indices() {
                    match c {
                        '"' if prev != '\\' => in_str = !in_str,
                        '(' | '[' | '{' if !in_str => depth += 1,
                        ')' | ']' | '}' if !in_str => {
                            if depth == 0 {
                                break;
                            }
                            depth -= 1;
                        }
                        ',' if !in_str && depth == 0 => {
                            cut = Some(k + 1);
                            break;
                        }
                        _ => {}
                    }
                    prev = c;
                }
                if let Some(k) = cut
                    && let Some(body) = rest[k..].trim_start().strip_prefix('"')
                    && let Some(lit) = literal_at(body)
                {
                    found.push((p.display().to_string(), normalise(&lit)));
                }
            }
            for m in MARKERS {
                let mut from = 0;
                while let Some(i) = src[from..].find(m) {
                    let at = from + i;
                    from = at + m.len();
                    // `t("` must not be the end of another name (`init("`).
                    if *m == "t(\"" || *m == "tf(\"" {
                        let prev = src[..at].chars().next_back().unwrap_or(' ');
                        if prev.is_alphanumeric() || prev == '_' {
                            continue;
                        }
                    }
                    if let Some(lit) = literal_at(&src[from..]) {
                        found.push((p.display().to_string(), normalise(&lit)));
                    }
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_marked_string_has_a_finnish_translation() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let table: std::collections::HashSet<&str> =
            super::super::fi::TABLE.iter().map(|(en, _)| *en).collect();
        let mut missing: Vec<String> = marked_strings(&root)
            .into_iter()
            .filter(|(_, s)| !table.contains(s.as_str()) && !NOT_TEXT.contains(&s.as_str()))
            .map(|(f, s)| format!("{f}: {s:?}"))
            .collect();
        missing.sort();
        missing.dedup();
        assert!(
            missing.is_empty(),
            "{} untranslated:\n{}",
            missing.len(),
            missing.join("\n")
        );
    }

    #[test]
    fn translations_keep_their_placeholders() {
        for (en, fi) in super::super::fi::TABLE {
            let n = en.matches("{}").count();
            let m = fi.matches("{}").count()
                + (0..9).filter(|i| fi.contains(&format!("{{{i}}}"))).count();
            assert_eq!(n, m, "placeholders differ: {en:?} → {fi:?}");
        }
    }

    #[test]
    fn helpers() {
        assert_eq!(
            normalise("{label} must be {min} to {max}."),
            "{} must be {} to {}."
        );
        assert_eq!(literal_at("a \\\"b\\\" c\" rest"), Some("a \"b\" c".into()));
    }
}
