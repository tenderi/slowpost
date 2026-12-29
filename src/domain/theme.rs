//! Themes as data: a small `key = value` format that becomes a stylesheet.
//!
//! A theme can set only the keys below, each to a value of a known type: a
//! colour, a number in a range, or one of a few named options. The CSS is
//! built from those checked values and fixed snippets, so no text from a
//! theme ever reaches the stylesheet as written. That is what makes it safe
//! to show one member's theme to another: raw CSS could load remote images
//! (`url()`), hide or relabel parts of the page, or break the layout.
//!
//! ```text
//! # Comments go on their own line.
//! scheme = both          # not here: this would be part of the value
//! accent = #8a4b2a
//! radius = 4
//! buttons = outline
//!
//! [dark]
//! accent = #e0a37a
//! ```
//!
//! Colours before any section describe the theme's main look: light for
//! `scheme = light` or `both`, dark for `scheme = dark`. With `scheme = both`
//! a `[dark]` section gives the colours used when the device asks for dark
//! mode. Anything not set keeps the built-in value.

use std::fmt::Write;

/// The longest theme source accepted, in bytes.
pub const MAX_LEN: usize = 4000;

/// Changes whenever the generated CSS for the same source changes, so the
/// content-hashed stylesheet URLs move and browsers fetch the new version.
pub const GENERATOR: &str = "2";

/// Colour keys, in palette order. Each becomes the CSS variable `--key`.
pub const COLORS: [&str; 16] = [
    "bg",
    "surface",
    "text",
    "muted",
    "line",
    "accent",
    "accent-text",
    "ok",
    "ok-bg",
    "bad",
    "bad-bg",
    "waiting",
    "chip",
    "bar",
    "bar-text",
    "stripe",
];

/// An sRGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// `#rgb` or `#rrggbb`, any case.
    pub fn parse(s: &str) -> Option<Rgb> {
        let h = s.strip_prefix('#')?;
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |s: &str| u8::from_str_radix(s, 16).ok();
        match h.len() {
            3 => {
                let d: Vec<u8> = h
                    .chars()
                    .map(|c| byte(&format!("{c}{c}")))
                    .collect::<Option<_>>()?;
                Some(Rgb(d[0], d[1], d[2]))
            }
            6 => Some(Rgb(byte(&h[0..2])?, byte(&h[2..4])?, byte(&h[4..6])?)),
            _ => None,
        }
    }

    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// WCAG 2 relative luminance.
    fn luminance(self) -> f64 {
        let lin = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(self.0) + 0.7152 * lin(self.1) + 0.0722 * lin(self.2)
    }
}

/// WCAG 2 contrast ratio, from 1 to 21.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (x, y) = (a.luminance(), b.luminance());
    let (hi, lo) = if x > y { (x, y) } else { (y, x) };
    (hi + 0.05) / (lo + 0.05)
}

pub type Palette = [Rgb; 16];

const fn rgb(v: u32) -> Rgb {
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// The built-in light colours, the same as `static/app.css`.
pub const LIGHT: Palette = [
    rgb(0xf6f3ec),
    rgb(0xfffdf8),
    rgb(0x26231e),
    rgb(0x6a6352),
    rgb(0xe4ddcd),
    rgb(0x8a4b2a),
    rgb(0xfffdf8),
    rgb(0x2f6b3f),
    rgb(0xe7f0e4),
    rgb(0xa23a2a),
    rgb(0xf8e3dd),
    rgb(0xf3ead2),
    rgb(0xece5d5),
    rgb(0x394b46),
    rgb(0xfffdf8),
    rgb(0xefeadf),
];

/// The built-in dark colours, the same as `static/app.css`.
pub const DARK: Palette = [
    rgb(0x1b1916),
    rgb(0x23201c),
    rgb(0xebe5d8),
    rgb(0xa39b8a),
    rgb(0x38332c),
    rgb(0xe0a37a),
    rgb(0x1b1916),
    rgb(0x8fcf9c),
    rgb(0x1f2e22),
    rgb(0xf19a88),
    rgb(0x3a201b),
    rgb(0x322b1d),
    rgb(0x332e27),
    rgb(0x394b46),
    rgb(0xf4efe4),
    rgb(0x26231f),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Light,
    Dark,
    Both,
}

const FONT_STACKS: [(&str, &str); 6] = [
    (
        "sans",
        r#"system-ui, -apple-system, "Segoe UI", Roboto, sans-serif"#,
    ),
    (
        "serif",
        r#"Charter, "Bitstream Charter", "Iowan Old Style", Georgia, Cambria, serif"#,
    ),
    (
        "humanist",
        r#"Seravek, "Gill Sans Nova", Ubuntu, Calibri, "DejaVu Sans", source-sans-pro, sans-serif"#,
    ),
    (
        "rounded",
        r#"ui-rounded, "Hiragino Maru Gothic ProN", Quicksand, Comfortaa, Manjari, "Arial Rounded MT", sans-serif"#,
    ),
    (
        "oldstyle",
        r#""Iowan Old Style", "Palatino Linotype", "URW Palladio L", P052, serif"#,
    ),
    (
        "mono",
        r#"ui-monospace, "Cascadia Code", "Source Code Pro", Menlo, Consolas, "DejaVu Sans Mono", monospace"#,
    ),
];

/// Keys with named options. The first option is the default.
const CHOICES: [(&str, &[&str]); 8] = [
    ("scheme", &["both", "light", "dark"]),
    ("buttons", &["classic", "filled", "outline", "text"]),
    ("nav", &["plain", "underline", "pills"]),
    ("headings", &["plain", "bars"]),
    ("rows", &["plain", "stripes"]),
    ("density", &["normal", "compact", "roomy"]),
    (
        "ui-font",
        &["sans", "serif", "humanist", "rounded", "oldstyle", "mono"],
    ),
    (
        "post-font",
        &["serif", "sans", "humanist", "rounded", "oldstyle", "mono"],
    ),
];

/// Keys with a number of CSS pixels, and their range.
const SIZES: [(&str, u32, u32); 3] = [("radius", 0, 20), ("border", 0, 3), ("text-size", 15, 21)];

/// A parsed, valid theme.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub scheme: Scheme,
    pub light: Palette,
    pub dark: Palette,
    choices: [Option<&'static str>; CHOICES.len()],
    sizes: [Option<u32>; SIZES.len()],
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            scheme: Scheme::Both,
            light: LIGHT,
            dark: DARK,
            choices: [None; CHOICES.len()],
            sizes: [None; SIZES.len()],
        }
    }
}

impl Theme {
    /// The chosen option for `key`, or its default.
    pub fn choice(&self, key: &str) -> &'static str {
        let i = CHOICES
            .iter()
            .position(|(k, _)| *k == key)
            .expect("a known choice key");
        self.choices[i].unwrap_or(CHOICES[i].1[0])
    }

    fn set_choice(&self, key: &str) -> bool {
        let i = CHOICES
            .iter()
            .position(|(k, _)| *k == key)
            .expect("a known choice key");
        self.choices[i].is_some()
    }

    pub fn size(&self, key: &str) -> Option<u32> {
        let i = SIZES
            .iter()
            .position(|(k, ..)| *k == key)
            .expect("a known size key");
        self.sizes[i]
    }

    /// The palettes in use, with whether each is the dark one.
    pub fn palettes(&self) -> Vec<(bool, &Palette)> {
        match self.scheme {
            Scheme::Light => vec![(false, &self.light)],
            Scheme::Dark => vec![(true, &self.dark)],
            Scheme::Both => vec![(false, &self.light), (true, &self.dark)],
        }
    }
}

/// Something wrong with a theme's text, with the line it is on.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    TooLong,
    /// Not `key = value`, a comment, a section or blank.
    Syntax {
        line: usize,
    },
    UnknownKey {
        line: usize,
        key: String,
    },
    Twice {
        line: usize,
        key: String,
    },
    BadColour {
        line: usize,
        key: String,
        value: String,
    },
    OutOfRange {
        line: usize,
        key: &'static str,
        min: u32,
        max: u32,
    },
    BadChoice {
        line: usize,
        key: &'static str,
        options: &'static [&'static str],
    },
    UnknownSection {
        line: usize,
        name: String,
    },
    /// A `[dark]` section in a theme whose scheme isn't `both`.
    DarkNeedsBoth {
        line: usize,
    },
    /// Something other than a colour under `[dark]`.
    OnlyColours {
        line: usize,
        key: String,
    },
}

impl Problem {
    pub fn line(&self) -> usize {
        match self {
            Problem::TooLong => 0,
            Problem::Syntax { line }
            | Problem::UnknownKey { line, .. }
            | Problem::Twice { line, .. }
            | Problem::BadColour { line, .. }
            | Problem::OutOfRange { line, .. }
            | Problem::BadChoice { line, .. }
            | Problem::UnknownSection { line, .. }
            | Problem::DarkNeedsBoth { line }
            | Problem::OnlyColours { line, .. } => *line,
        }
    }
}

/// Echoed text in a problem stays short.
fn clip(s: &str) -> String {
    s.chars().take(40).collect()
}

/// Parses a theme. Every problem is reported, not only the first.
pub fn parse(src: &str) -> Result<Theme, Vec<Problem>> {
    if src.len() > MAX_LEN {
        return Err(vec![Problem::TooLong]);
    }
    let mut problems = Vec::new();
    let mut main: Vec<(usize, String, &str)> = Vec::new();
    let mut dark: Vec<(usize, String, &str)> = Vec::new();
    let mut dark_line = None;
    for (i, raw) in src.lines().enumerate() {
        let line = i + 1;
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some(name) = l.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            let name = name.trim();
            if name.eq_ignore_ascii_case("dark") {
                if dark_line.is_some() {
                    problems.push(Problem::Twice {
                        line,
                        key: "[dark]".into(),
                    });
                }
                dark_line = Some(line);
            } else {
                problems.push(Problem::UnknownSection {
                    line,
                    name: clip(name),
                });
            }
            continue;
        }
        let Some((k, v)) = l.split_once('=') else {
            problems.push(Problem::Syntax { line });
            continue;
        };
        let entry = (line, k.trim().to_ascii_lowercase(), v.trim());
        if dark_line.is_some() {
            dark.push(entry);
        } else {
            main.push(entry);
        }
    }

    let mut t = Theme::default();
    let mut main_colours: Vec<(usize, Rgb)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (line, key, value) in &main {
        let line = *line;
        if seen.contains(key) {
            problems.push(Problem::Twice {
                line,
                key: clip(key),
            });
            continue;
        }
        seen.push(key.clone());
        if let Some(i) = COLORS.iter().position(|c| c == key) {
            match Rgb::parse(value) {
                Some(c) => main_colours.push((i, c)),
                None => problems.push(Problem::BadColour {
                    line,
                    key: key.clone(),
                    value: clip(value),
                }),
            }
        } else if let Some(i) = SIZES.iter().position(|(k, ..)| k == key) {
            let (k, min, max) = SIZES[i];
            match value
                .strip_suffix("px")
                .unwrap_or(value)
                .trim()
                .parse::<u32>()
            {
                Ok(n) if (min..=max).contains(&n) => t.sizes[i] = Some(n),
                _ => problems.push(Problem::OutOfRange {
                    line,
                    key: k,
                    min,
                    max,
                }),
            }
        } else if let Some(i) = CHOICES.iter().position(|(k, _)| k == key) {
            let (k, options) = CHOICES[i];
            let v = value.to_ascii_lowercase();
            match options.iter().find(|o| **o == v) {
                Some(o) => t.choices[i] = Some(o),
                None => problems.push(Problem::BadChoice {
                    line,
                    key: k,
                    options,
                }),
            }
        } else {
            problems.push(Problem::UnknownKey {
                line,
                key: clip(key),
            });
        }
    }
    t.scheme = match t.choice("scheme") {
        "light" => Scheme::Light,
        "dark" => Scheme::Dark,
        _ => Scheme::Both,
    };
    if let (Some(line), false) = (dark_line, t.scheme == Scheme::Both) {
        problems.push(Problem::DarkNeedsBoth { line });
    }
    let main_palette = if t.scheme == Scheme::Dark {
        &mut t.dark
    } else {
        &mut t.light
    };
    for (i, c) in main_colours {
        main_palette[i] = c;
    }

    let mut seen_dark: Vec<String> = Vec::new();
    for (line, key, value) in &dark {
        let line = *line;
        if seen_dark.contains(key) {
            problems.push(Problem::Twice {
                line,
                key: clip(key),
            });
            continue;
        }
        seen_dark.push(key.clone());
        match COLORS.iter().position(|c| c == key) {
            Some(i) => match Rgb::parse(value) {
                Some(c) => t.dark[i] = c,
                None => problems.push(Problem::BadColour {
                    line,
                    key: key.clone(),
                    value: clip(value),
                }),
            },
            None if SIZES.iter().any(|(k, ..)| k == key)
                || CHOICES.iter().any(|(k, _)| k == key) =>
            {
                problems.push(Problem::OnlyColours {
                    line,
                    key: clip(key),
                })
            }
            None => problems.push(Problem::UnknownKey {
                line,
                key: clip(key),
            }),
        }
    }

    if problems.is_empty() {
        Ok(t)
    } else {
        problems.sort_by_key(Problem::line);
        Err(problems)
    }
}

/// A colour pair whose contrast is too low.
#[derive(Debug, Clone, PartialEq)]
pub struct LowContrast {
    pub dark: bool,
    pub fg: &'static str,
    pub bg: &'static str,
    pub ratio: f64,
    pub needed: f64,
    /// Text that would be hard to read blocks saving; faint borders only
    /// warrant a warning.
    pub blocking: bool,
}

/// Text below this contrast is refused (WCAG 2 AA for normal text).
pub const TEXT_CONTRAST: f64 = 4.5;
/// Borders below this get a warning.
pub const BORDER_CONTRAST: f64 = 1.15;

fn idx(key: &str) -> usize {
    COLORS
        .iter()
        .position(|c| *c == key)
        .expect("a known colour")
}

/// Pairs that weren't checked from the start. A theme that fails only these
/// may be in use already. It isn't taken from anyone, and can be renamed or
/// unshared, but its next change has to mend them.
pub const ADDED_PAIRS: [(&str, &str); 2] = [
    // Links in thread notes, in code and in "While you were away".
    ("accent", "chip"),
    // Links in error messages.
    ("accent", "bad-bg"),
];

/// Text and background pairs the pages actually use, for this theme.
fn text_pairs(t: &Theme) -> Vec<(&'static str, &'static str)> {
    let mut v = vec![
        ("text", "bg"),
        ("text", "surface"),
        ("text", "waiting"),
        ("text", "chip"),
        ("muted", "bg"),
        ("muted", "surface"),
        ("muted", "chip"),
        ("muted", "waiting"),
        ("accent", "bg"),
        ("accent", "surface"),
        ("accent-text", "accent"),
        ("ok", "ok-bg"),
        ("bad", "bad-bg"),
        ("bad", "surface"),
        ("bad", "bg"),
        // Links in a post waiting for its batch.
        ("accent", "waiting"),
    ];
    v.extend(ADDED_PAIRS);
    if t.choice("headings") == "bars" {
        v.push(("bar-text", "bar"));
    }
    if t.choice("rows") == "stripes" {
        v.extend([
            ("text", "stripe"),
            ("muted", "stripe"),
            ("accent", "stripe"),
        ]);
    }
    v
}

/// Every pair in the theme with too little contrast, blocking ones first.
pub fn contrast_problems(t: &Theme) -> Vec<LowContrast> {
    let mut out = Vec::new();
    for (dark, p) in t.palettes() {
        for (fg, bg) in text_pairs(t) {
            let ratio = contrast(p[idx(fg)], p[idx(bg)]);
            if ratio < TEXT_CONTRAST {
                out.push(LowContrast {
                    dark,
                    fg,
                    bg,
                    ratio,
                    needed: TEXT_CONTRAST,
                    blocking: true,
                });
            }
        }
        if t.size("border") != Some(0) {
            for bg in ["bg", "surface"] {
                let ratio = contrast(p[idx("line")], p[idx(bg)]);
                if ratio < BORDER_CONTRAST {
                    out.push(LowContrast {
                        dark,
                        fg: "line",
                        bg,
                        ratio,
                        needed: BORDER_CONTRAST,
                        blocking: false,
                    });
                }
            }
        }
    }
    out.sort_by_key(|c| !c.blocking);
    out
}

fn stack(name: &str) -> &'static str {
    FONT_STACKS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, s)| *s)
        .expect("a known font")
}

fn vars(p: &Palette) -> String {
    COLORS
        .iter()
        .zip(p)
        .map(|(k, c)| format!("--{k}:{};", c.hex()))
        .collect()
}

/// The stylesheet for a theme, linked after `app.css`. It always sets every
/// colour, so a theme never mixes with the built-in palette of the other
/// scheme.
pub fn css(t: &Theme) -> String {
    let mut root = String::new();
    if let Some(r) = t.size("radius") {
        let _ = write!(root, "--radius:{r}px;");
    }
    if let Some(b) = t.size("border") {
        let _ = write!(root, "--bw:{b}px;");
    }
    if let Some(px) = t.size("text-size") {
        let _ = write!(root, "font-size:{px}px;");
    }
    if t.set_choice("ui-font") {
        let _ = write!(root, "--sans:{};", stack(t.choice("ui-font")));
    }
    if t.set_choice("post-font") {
        let _ = write!(root, "--serif:{};", stack(t.choice("post-font")));
    }

    let mut s = String::new();
    match t.scheme {
        Scheme::Light => {
            let _ = writeln!(s, ":root{{color-scheme:light;{}{root}}}", vars(&t.light));
        }
        Scheme::Dark => {
            let _ = writeln!(s, ":root{{color-scheme:dark;{}{root}}}", vars(&t.dark));
        }
        Scheme::Both => {
            let _ = writeln!(
                s,
                ":root{{color-scheme:light dark;{}{root}}}",
                vars(&t.light)
            );
            let _ = writeln!(
                s,
                "@media (prefers-color-scheme: dark){{:root{{{}}}}}",
                vars(&t.dark)
            );
        }
    }

    if t.size("radius").is_some() {
        s.push_str(
            "button,.button,input,textarea,select,form.segmented{border-radius:var(--radius)}\n",
        );
    }
    s.push_str(match t.choice("buttons") {
        "filled" => "button,.button{background:var(--chip);border-color:var(--chip)}\nbutton:hover,.button:hover{border-color:var(--muted)}\n",
        "outline" => "button,.button{background:transparent;color:var(--accent);border-color:var(--accent)}\n",
        "text" => "button,.button{background:transparent;border-color:transparent;color:var(--accent);padding-inline:4px}\nbutton:hover,.button:hover{border-color:transparent;text-decoration:underline}\n",
        _ => "",
    });
    // A danger button keeps its `bad` text. Rather than sit on chip or on
    // whatever is behind a transparent button (a stripe, a waiting post),
    // it gets the opaque background that colour is checked against.
    if t.choice("buttons") != "classic" {
        s.push_str("button.danger{background:var(--bad-bg);border-color:var(--bad)}\n");
    }
    // The cards' menu is in `header.top`, the classic layout's in `nav.main`.
    s.push_str(match t.choice("nav") {
        "underline" => "header.top nav a,nav.main > a{padding:4px 0;border-bottom:2px solid transparent}\nheader.top nav a.on,nav.main > a.on{border-bottom-color:var(--accent)}\n",
        "pills" => "header.top nav a,nav.main > a{padding:3px 10px;border-radius:999px}\nheader.top nav a.on,header.top nav a:hover,nav.main > a.on,nav.main > a:hover{background:var(--chip);color:var(--text)}\nnav.tabs{border-bottom:none}\nnav.tabs a{padding:4px 12px;border-radius:999px}\nnav.tabs a.on{border-bottom:none;background:var(--chip)}\n",
        _ => "",
    });
    if t.choice("headings") == "bars" {
        s.push_str("main > h2{background:var(--bar);color:var(--bar-text);padding:6px 14px;border-radius:min(var(--radius),6px);font-family:var(--sans);font-size:1.05rem}\n.forum-index thead th{background:var(--bar);color:var(--bar-text)}\n");
    }
    if t.choice("rows") == "stripes" {
        s.push_str("ul.threads > li:nth-child(even),ul.queue > li:nth-child(even),ul.hits > li:nth-child(even),.forum-index tbody tr:nth-child(even){background:var(--stripe)}\n");
    }
    s.push_str(match t.choice("density") {
        "compact" => ".thread{--post-gap:8px}\nul.threads li,ul.queue li{padding:6px 0}\n.forum-index th,.forum-index td{padding:6px 12px}\n.post{padding:10px 14px 4px}\n",
        "roomy" => ".thread{--post-gap:22px}\nul.threads li,ul.queue li{padding:18px 0}\n.forum-index th,.forum-index td{padding:18px 20px}\n.post{padding:20px 24px 12px}\n",
        _ => "",
    });
    s
}

/// Every key and what it accepts, for the help next to the theme editor.
pub fn reference() -> Vec<(String, String)> {
    let mut v = vec![(COLORS.join(", "), "#rrggbb".to_string())];
    for (k, min, max) in SIZES {
        v.push((k.to_string(), format!("{min}–{max}")));
    }
    for (k, options) in CHOICES {
        v.push((k.to_string(), options.join(" | ")));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every background a danger button can have is checked against `bad`.
    #[test]
    fn danger_buttons_stay_readable_in_every_button_style() {
        // Passes every pair, yet bad on chip is 1:1: a filled button must
        // not put the danger text on chip.
        let src = "scheme = light\ntext = #000\nmuted = #000\nsurface = #fff\nbad-bg = #fff\nbad = #767676\nchip = #767676\n";
        for style in ["classic", "filled", "outline", "text"] {
            let t = parse(&format!("{src}buttons = {style}\n")).unwrap();
            let css = css(&t);
            assert_eq!(
                css.contains("button.danger{background:var(--bad-bg)"),
                style != "classic",
                "{style}: {css}"
            );
            // Whatever the style, contrast_problems decides on bad against
            // bg, surface and bad-bg, the backgrounds a danger button sits on.
            let low = contrast_problems(&t);
            assert!(
                low.iter().any(|c| c.fg == "bad" && c.bg == "bg"),
                "{style}: {low:?}"
            );
        }
        let bad_on_bg = parse(&format!("{src}bg = #fff\n")).unwrap();
        assert!(contrast_problems(&bad_on_bg).iter().all(|c| c.fg != "bad"));
    }

    /// Stripes behind a transparent button: the danger button brings its own
    /// background, so bad on stripe never shows.
    #[test]
    fn danger_buttons_on_striped_rows_have_their_own_background() {
        let src = "scheme = light\nrows = stripes\nbg = #fff\nsurface = #fff\nbad-bg = #fff\nbad = #767676\nstripe = #767676\ntext = #000\nmuted = #000\naccent = #000\n";
        for style in ["outline", "text"] {
            let t = parse(&format!("{src}buttons = {style}\n")).unwrap();
            let css = css(&t);
            let danger = css.find("button.danger{background:var(--bad-bg)");
            assert!(danger.is_some(), "{style}");
            // After the style's own button rule, so it wins.
            assert!(danger > css.find("button,.button{"), "{style}");
        }
    }

    #[test]
    fn links_in_waiting_posts_are_checked() {
        let t = parse("scheme = light\nbg = #fff\nsurface = #fff\naccent-text = #fff\ntext = #000\nmuted = #000\naccent = #767676\nwaiting = #767676\n").unwrap();
        let low = contrast_problems(&t);
        assert!(
            low.iter()
                .any(|c| c.fg == "accent" && c.bg == "waiting" && c.blocking),
            "{low:?}"
        );
    }

    #[test]
    fn colours_parse_and_print() {
        assert_eq!(Rgb::parse("#8A4B2A"), Some(Rgb(0x8a, 0x4b, 0x2a)));
        assert_eq!(Rgb::parse("#fff"), Some(Rgb(255, 255, 255)));
        assert_eq!(Rgb::parse("fff"), None);
        assert_eq!(Rgb::parse("#ffff"), None);
        assert_eq!(Rgb::parse("#ggg"), None);
        assert_eq!(Rgb(0x8a, 0x4b, 0x2a).hex(), "#8a4b2a");
        let r = contrast(rgb(0x6a6352), rgb(0xf6f3ec));
        assert!((r - 5.38).abs() < 0.01, "{r}");
        assert!((contrast(rgb(0), rgb(0xffffff)) - 21.0).abs() < 1e-9);
    }

    #[test]
    fn an_empty_theme_is_the_built_in_look() {
        let t = parse("# nothing\n\n").unwrap();
        assert_eq!(t, Theme::default());
        assert!(contrast_problems(&t).is_empty());
        assert_eq!(t.choice("buttons"), "classic");
        assert_eq!(t.choice("post-font"), "serif");
    }

    #[test]
    fn values_land_in_the_right_palette() {
        let t =
            parse("accent = #112233\nradius = 4px\nButtons = Outline\n[dark]\naccent = #ffeedd\n")
                .unwrap();
        assert_eq!(t.light[idx("accent")], rgb(0x112233));
        assert_eq!(t.dark[idx("accent")], rgb(0xffeedd));
        assert_eq!(t.size("radius"), Some(4));
        assert_eq!(t.choice("buttons"), "outline");

        let d = parse("scheme = dark\nbg = #000000").unwrap();
        assert_eq!(d.scheme, Scheme::Dark);
        assert_eq!(d.dark[idx("bg")], rgb(0));
        assert_eq!(d.light, LIGHT);
    }

    #[test]
    fn every_problem_is_reported_with_its_line() {
        let src = "accent\ncolour = #fff\naccent = red\nradius = 50\nbuttons = round\naccent = #fff\n[light]\n[dark]\nradius = 2\nfoo = 1\n";
        let p = parse(src).unwrap_err();
        assert_eq!(
            p,
            vec![
                Problem::Syntax { line: 1 },
                Problem::UnknownKey {
                    line: 2,
                    key: "colour".into()
                },
                Problem::BadColour {
                    line: 3,
                    key: "accent".into(),
                    value: "red".into()
                },
                Problem::OutOfRange {
                    line: 4,
                    key: "radius",
                    min: 0,
                    max: 20
                },
                Problem::BadChoice {
                    line: 5,
                    key: "buttons",
                    options: &["classic", "filled", "outline", "text"]
                },
                Problem::Twice {
                    line: 6,
                    key: "accent".into()
                },
                Problem::UnknownSection {
                    line: 7,
                    name: "light".into()
                },
                Problem::OnlyColours {
                    line: 9,
                    key: "radius".into()
                },
                Problem::UnknownKey {
                    line: 10,
                    key: "foo".into()
                },
            ]
        );
        assert_eq!(
            parse("scheme = light\n[dark]\nbg = #000").unwrap_err(),
            vec![Problem::DarkNeedsBoth { line: 2 }]
        );
        assert_eq!(
            parse(&"#".repeat(MAX_LEN + 1)).unwrap_err(),
            vec![Problem::TooLong]
        );
    }

    #[test]
    fn low_contrast_text_blocks_and_faint_borders_warn() {
        let t = parse("muted = #cccccc\nline = #fffdf8").unwrap();
        let p = contrast_problems(&t);
        assert!(
            p.iter()
                .any(|c| c.blocking && c.fg == "muted" && c.bg == "bg" && !c.dark)
        );
        assert!(
            p.iter()
                .any(|c| !c.blocking && c.fg == "line" && c.bg == "surface")
        );
        assert!(p.first().unwrap().blocking);
        // Bars and stripes are checked only when used.
        let bars = "bar = #ffffff\nbar-text = #eeeeee";
        assert!(contrast_problems(&parse(bars).unwrap()).is_empty());
        let used = format!("{bars}\nheadings = bars");
        assert!(
            contrast_problems(&parse(&used).unwrap())
                .iter()
                .any(|c| c.fg == "bar-text")
        );
        // The dark palette is checked only when the theme uses it.
        let light_only = "scheme = light\n[dark]\ntext = #222222";
        assert!(parse(light_only).is_err());
        let both = "[dark]\ntext = #222222";
        assert!(
            contrast_problems(&parse(both).unwrap())
                .iter()
                .any(|c| c.dark && c.fg == "text")
        );
    }

    #[test]
    fn css_is_built_only_from_checked_values() {
        let t = parse("scheme = light\naccent = #112233\nradius = 3\nui-font = mono\nbuttons = text\nnav = pills\nheadings = bars\nrows = stripes\ndensity = compact").unwrap();
        let css = css(&t);
        assert!(css.starts_with(":root{color-scheme:light;--bg:#f6f3ec;"));
        assert!(css.contains("--accent:#112233;"));
        assert!(css.contains("--radius:3px;"));
        assert!(css.contains("--sans:ui-monospace"));
        assert!(!css.contains("prefers-color-scheme"));
        for snippet in [
            "padding-inline:4px",
            "border-radius:999px",
            "main > h2",
            "nth-child(even)",
            "--post-gap:8px",
        ] {
            assert!(css.contains(snippet), "{snippet}");
        }
        let both = css_for("");
        assert!(both.contains("@media (prefers-color-scheme: dark){:root{--bg:#1b1916;"));
        // Every colour is set in every palette written.
        assert_eq!(both.matches("--stripe:").count(), 2);
    }

    #[test]
    fn menu_styles_reach_both_layouts() {
        for (style, on) in [
            ("underline", "{border-bottom-color:var(--accent)}"),
            ("pills", "{background:var(--chip);color:var(--text)}"),
        ] {
            let css = css_for(&format!("nav = {style}"));
            let rule = css.lines().find(|l| l.ends_with(on)).expect(style);
            assert!(rule.contains("header.top nav a.on"), "{rule}");
            assert!(rule.contains("nav.main > a.on"), "{rule}");
        }
    }

    /// A theme owns colour and a layout owns structure. A colour written into
    /// the classic layout's rules would stay when the theme changes, as its
    /// light row tint once did under a dark theme.
    #[test]
    fn the_classic_layout_has_no_colours_of_its_own() {
        let css = include_str!("../../static/app.css");
        let rules: Vec<&str> = css.lines().filter(|l| l.contains("body.classic")).collect();
        assert!(rules.len() > 20, "the classic rules moved");
        for rule in rules {
            let (_, body) = rule.split_once('{').expect(rule);
            assert!(!rule.contains("prefers-color-scheme"), "{rule}");
            assert!(!body.contains('#'), "a colour: {rule}");
            // `var(--x)` reads a variable; `--x:` would set one.
            let sets = body
                .split(['{', ';'])
                .any(|d| d.trim_start().starts_with("--"));
            assert!(!sets, "a variable: {rule}");
        }
    }

    fn css_for(src: &str) -> String {
        css(&parse(src).unwrap())
    }

    #[test]
    fn nothing_from_the_source_reaches_the_css() {
        let attempt = "accent = #fff;}body{display:none\nbuttons = text}\nradius = 3;x:url(//evil)";
        assert!(parse(attempt).is_err());
        let ok = css_for("accent = #ABC\nbuttons = TEXT");
        assert!(ok.contains("--accent:#aabbcc;"));
    }

    #[test]
    fn the_reference_lists_every_key() {
        let r = reference();
        assert_eq!(r.len(), 1 + SIZES.len() + CHOICES.len());
        assert!(r[0].0.contains("bar-text"));
    }
}
