//! Languages. The source is written in English; `t()` looks a string up in
//! the current request's language and falls back to the English text. Text
//! with values in it uses `{}` placeholders, filled by `tf()`. Messages that
//! arrive already formatted (service errors, notices in URLs) are matched
//! against the templates by `msg()`.
//!
//! The language of a web request is set once by middleware (`scope`), so
//! templates can call `t()` without passing it around. Emails use the
//! recipient's language explicitly through `tr()`/`trf()`.

#[cfg(test)]
mod coverage;
mod fi;

use chrono::{DateTime, Datelike, Utc};
use chrono_tz::Tz;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    En,
    #[default]
    Fi,
}

impl Lang {
    pub fn parse(s: &str) -> Option<Lang> {
        match s {
            "en" => Some(Lang::En),
            "fi" => Some(Lang::Fi),
            _ => None,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Fi => "fi",
        }
    }
    /// The language's name in itself.
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Fi => "Suomi",
        }
    }
    pub const ALL: [Lang; 2] = [Lang::En, Lang::Fi];
}

static FI: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| fi::TABLE.iter().copied().collect());

/// Templates (with `{}`) split at their placeholders, for matching
/// already-formatted messages.
static FI_TEMPLATES: LazyLock<Vec<(Vec<&'static str>, &'static str)>> = LazyLock::new(|| {
    fi::TABLE
        .iter()
        .filter(|(en, _)| en.contains("{}"))
        .map(|(en, fi)| (en.split("{}").collect(), *fi))
        .collect()
});

tokio::task_local! {
    /// (the reader's language, the language posts are written in)
    static CURRENT: (Lang, Lang);
}

/// Runs `f` with `lang` as the current language, for a forum whose posts
/// are mostly written in `content`.
pub async fn scope<F: std::future::Future>(lang: Lang, content: Lang, f: F) -> F::Output {
    CURRENT.scope((lang, content), f).await
}

/// The current request's language (English, the source's, outside one).
pub fn current() -> Lang {
    CURRENT.try_with(|l| l.0).unwrap_or(Lang::En)
}

/// The language posts are mostly written in: the forum's language. Marked
/// on post text and the writing box, for hyphenation and spellchecking.
pub fn content() -> Lang {
    CURRENT.try_with(|l| l.1).unwrap_or(Lang::En)
}

/// `en` in `lang`.
pub fn tr(lang: Lang, en: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::Fi => FI.get(en).copied().unwrap_or(en),
    }
}

/// `en` in the current language.
pub fn t(en: &'static str) -> &'static str {
    tr(current(), en)
}

/// Fills `{}` placeholders in order. A translation may use `{0}`, `{1}`… to
/// put them in another order.
pub fn fill(template: &str, args: &[&(dyn std::fmt::Display + Sync)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut next = 0;
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('}') {
            Some(j) if after[..j].chars().all(|c| c.is_ascii_digit()) => {
                let idx = if j == 0 {
                    next += 1;
                    next - 1
                } else {
                    after[..j].parse().unwrap_or(usize::MAX)
                };
                if let Some(a) = args.get(idx) {
                    out.push_str(&a.to_string());
                }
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

pub fn trf(lang: Lang, en: &'static str, args: &[&(dyn std::fmt::Display + Sync)]) -> String {
    fill(tr(lang, en), args)
}

pub fn tf(en: &'static str, args: &[&(dyn std::fmt::Display + Sync)]) -> String {
    trf(current(), en, args)
}

/// A message that was formatted in English somewhere else (an error from the
/// service layer, a notice carried in a URL), in `lang` if we know it.
pub fn msgl(lang: Lang, s: &str) -> String {
    if lang == Lang::En {
        return s.to_string();
    }
    if let Some(f) = FI.get(s) {
        return (*f).to_string();
    }
    for (parts, fi) in FI_TEMPLATES.iter() {
        if let Some(args) = match_template(parts, s) {
            // A message inside a message ("{} Your draft is saved.") is translated too.
            let args: Vec<String> = args
                .into_iter()
                .map(|a| FI.get(a.as_str()).map_or(a, |f| (*f).to_string()))
                .collect();
            let args: Vec<&(dyn std::fmt::Display + Sync)> = args
                .iter()
                .map(|a| a as &(dyn std::fmt::Display + Sync))
                .collect();
            return fill(fi, &args);
        }
    }
    s.to_string()
}

pub fn msg(s: &str) -> String {
    msgl(current(), s)
}

/// The values a formatted string put into a template, if it fits.
fn match_template(parts: &[&str], s: &str) -> Option<Vec<String>> {
    let first = parts.first()?;
    let mut rest = s.strip_prefix(first)?;
    let mut args = Vec::new();
    for (i, part) in parts.iter().enumerate().skip(1) {
        let last = i == parts.len() - 1;
        let at = if last {
            if part.is_empty() {
                Some(rest.len())
            } else {
                rest.strip_suffix(part).map(str::len)
            }
        } else if part.is_empty() {
            return None; // two placeholders in a row are ambiguous
        } else {
            rest.find(part)
        }?;
        args.push(rest[..at].to_string());
        rest = &rest[at + part.len()..];
    }
    rest.is_empty().then_some(args)
}

// ---------------------------------------------------------------- dates

const FI_DAYS: [&str; 7] = ["ma", "ti", "ke", "to", "pe", "la", "su"];
const EN_DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// "Sat 19 Dec, 18:00" / "la 19.12. klo 18.00", with the year when it
/// isn't this year's.
pub fn when(lang: Lang, t: DateTime<Utc>, now: DateTime<Utc>, tz: Tz) -> String {
    let l = t.with_timezone(&tz);
    let this_year = l.year() == now.with_timezone(&tz).year();
    match lang {
        Lang::En if this_year => l.format("%a %-d %b, %H:%M").to_string(),
        Lang::En => l.format("%a %-d %b %Y, %H:%M").to_string(),
        Lang::Fi => {
            let day = FI_DAYS[l.weekday().num_days_from_monday() as usize];
            let date = if this_year {
                l.format("%-d.%-m.").to_string()
            } else {
                l.format("%-d.%-m.%Y").to_string()
            };
            format!("{day} {date} klo {}", l.format("%H.%M"))
        }
    }
}

/// When the next delivery is: "18:00 today", "07:00 tomorrow" or a date.
pub fn slot(lang: Lang, t: DateTime<Utc>, now: DateTime<Utc>, tz: Tz) -> String {
    let (l, n) = (t.with_timezone(&tz), now.with_timezone(&tz));
    let today = l.date_naive() == n.date_naive();
    let tomorrow = Some(l.date_naive()) == n.date_naive().succ_opt();
    match lang {
        Lang::En => {
            let hm = l.format("%H:%M");
            if today {
                format!("{hm} today")
            } else if tomorrow {
                format!("{hm} tomorrow")
            } else {
                format!(
                    "{hm} on {} {}",
                    EN_DAYS[l.weekday().num_days_from_monday() as usize],
                    l.format("%-d %b")
                )
            }
        }
        Lang::Fi => {
            let hm = l.format("%H.%M");
            if today {
                format!("tänään klo {hm}")
            } else if tomorrow {
                format!("huomenna klo {hm}")
            } else {
                format!(
                    "{} {} klo {hm}",
                    FI_DAYS[l.weekday().num_days_from_monday() as usize],
                    l.format("%-d.%-m.")
                )
            }
        }
    }
}

/// A day: "Sat 2 Jan" / "la 2.1.", with the year when it isn't this year.
pub fn day(lang: Lang, d: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    let this_year = d.year() == today.year();
    let wd = d.weekday().num_days_from_monday() as usize;
    match lang {
        Lang::En if this_year => format!("{} {}", EN_DAYS[wd], d.format("%-d %b")),
        Lang::En => format!("{} {}", EN_DAYS[wd], d.format("%-d %b %Y")),
        Lang::Fi if this_year => format!("{} {}", FI_DAYS[wd], d.format("%-d.%-m.")),
        Lang::Fi => format!("{} {}", FI_DAYS[wd], d.format("%-d.%-m.%Y")),
    }
}

/// "December 2026" / "joulukuu 2026".
pub fn month_year(lang: Lang, t: DateTime<Utc>, tz: Tz) -> String {
    const FI_MONTHS: [&str; 12] = [
        "tammikuu",
        "helmikuu",
        "maaliskuu",
        "huhtikuu",
        "toukokuu",
        "kesäkuu",
        "heinäkuu",
        "elokuu",
        "syyskuu",
        "lokakuu",
        "marraskuu",
        "joulukuu",
    ];
    let l = t.with_timezone(&tz);
    match lang {
        Lang::En => l.format("%B %Y").to_string(),
        Lang::Fi => format!("{} {}", FI_MONTHS[l.month0() as usize], l.year()),
    }
}

/// A clock time: "07:00" / "7.00".
pub fn clock(lang: Lang, t: chrono::NaiveTime) -> String {
    match lang {
        Lang::En => t.format("%H:%M").to_string(),
        Lang::Fi => t.format("%-H.%M").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookups_and_templates() {
        assert_eq!(tr(Lang::Fi, "Boards"), "Keskustelualueet");
        assert_eq!(tr(Lang::En, "Boards"), "Boards");
        assert_eq!(tr(Lang::Fi, "No such text here"), "No such text here");
        assert_eq!(fill("{} and {}", &[&1, &"b"]), "1 and b");
        assert_eq!(fill("{1} then {0}", &[&1, &2]), "2 then 1");
        assert_eq!(fill("braces {x} stay", &[]), "braces {x} stay");
        assert_eq!(
            match_template(
                &["Hello ", ", you have ", " posts"],
                "Hello Anna, you have 3 posts"
            ),
            Some(vec!["Anna".into(), "3".into()])
        );
        assert_eq!(
            match_template(&["Hello ", ""], "Hello Anna"),
            Some(vec!["Anna".into()])
        );
        assert_eq!(match_template(&["Hello ", "!"], "Bye Anna!"), None);
        assert_eq!(msgl(Lang::Fi, "Saved."), "Tallennettu.");
        assert_eq!(msgl(Lang::En, "Saved."), "Saved.");
    }

    #[test]
    fn dates() {
        use chrono::TimeZone;
        let tz = chrono_tz::Europe::Helsinki;
        let now = tz
            .with_ymd_and_hms(2026, 12, 19, 12, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        let at = tz
            .with_ymd_and_hms(2026, 12, 19, 18, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(when(Lang::En, at, now, tz), "Sat 19 Dec, 18:00");
        assert_eq!(when(Lang::Fi, at, now, tz), "la 19.12. klo 18.00");
        assert_eq!(slot(Lang::En, at, now, tz), "18:00 today");
        assert_eq!(slot(Lang::Fi, at, now, tz), "tänään klo 18.00");
        let later = at + chrono::Duration::days(3);
        assert_eq!(slot(Lang::Fi, later, now, tz), "ti 22.12. klo 18.00");
        let old = tz
            .with_ymd_and_hms(2025, 1, 5, 7, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(when(Lang::Fi, old, now, tz), "su 5.1.2025 klo 07.00");
    }

    #[tokio::test]
    async fn scoped_language() {
        assert_eq!(current(), Lang::En);
        let inside = scope(Lang::Fi, Lang::En, async { (t("Boards"), content()) }).await;
        assert_eq!(inside, ("Keskustelualueet", Lang::En));
    }
}
