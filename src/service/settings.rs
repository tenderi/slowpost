//! Community settings, tuned by an admin on the settings page. Each has a
//! gentle default; the table holds only what an admin has changed. Keys under
//! `state.` are the scheduler's bookkeeping, not settings.

use super::{App, Result};
use crate::domain::schedule;
use chrono::{Duration, NaiveTime};
use std::collections::HashMap;

pub const DEFAULT_ABOUT: &str = "\
This is a small forum for friends, built for slow conversation.

- **No hurry.** There's no need to answer at once. Write when you have something to say.
- **Everyone here was invited by someone who knows them.** Invite only people you know.
- **Write in your own words.** Please don't post text written by AI. Nothing checks this; we trust each other.
- **No likes, no counts, no feed.** A reply is the only reaction.
";

pub const DEFAULT_ABOUT_FI: &str = "\
Tämä on pieni foorumi ystäville, tehty hitaalle keskustelulle.

- **Ei kiirettä.** Vastata ei tarvitse heti. Kirjoita, kun sinulla on sanottavaa.
- **Jokainen täällä on jonkun tuttunsa kutsuma.** Kutsu vain ihmisiä, jotka tunnet.
- **Kirjoita omin sanoin.** Älä julkaise tekoälyn kirjoittamaa tekstiä. Mikään ei valvo tätä; luotamme toisiimme.
- **Ei tykkäyksiä, ei laskureita, ei syötettä.** Vastaus on ainoa reaktio.
";

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub instance_name: String,
    /// The About text in each language; an empty one shows the other.
    pub about_fi: String,
    pub about_en: String,
    pub slots: Vec<NaiveTime>,
    /// Deliver posts in batches at `slots`; otherwise each appears at once.
    pub batched: bool,
    pub hold_minutes: i64,
    pub digest_time: NaiveTime,
    pub max_upload_mb: i64,
    pub max_full_quality_mb: i64,
    /// Per member; 0 means no quota.
    pub storage_quota_mb: i64,
    /// Per member per thread per local day; 0 means no limit.
    pub posts_per_thread_per_day: i64,
    /// Open invites per member; 0 means no limit. Admins are never limited.
    pub invite_quota: i64,
    /// The forum's language; members may choose their own.
    pub language: crate::i18n::Lang,
    /// The board new members are invited to introduce themselves in, if any.
    /// It may name a board that has since been deleted: see `intro_board`.
    pub intro_board: Option<i64>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            instance_name: "Slowpost".into(),
            about_fi: DEFAULT_ABOUT_FI.trim().into(),
            about_en: DEFAULT_ABOUT.trim().into(),
            slots: schedule::parse_slots("07:00, 18:00").expect("valid default"),
            batched: false,
            hold_minutes: 30,
            digest_time: schedule::parse_time("07:00").expect("valid default"),
            max_upload_mb: 20,
            max_full_quality_mb: 50,
            storage_quota_mb: 0,
            posts_per_thread_per_day: 0,
            invite_quota: 0,
            language: crate::i18n::Lang::Fi,
            intro_board: None,
        }
    }
}

impl Settings {
    pub fn hold(&self) -> Duration {
        Duration::minutes(self.hold_minutes)
    }

    /// Every setting as text, under the names the admin form uses.
    pub fn to_pairs(&self) -> Vec<(&'static str, String)> {
        vec![
            ("instance_name", self.instance_name.clone()),
            ("about_fi", self.about_fi.clone()),
            ("about_en", self.about_en.clone()),
            ("delivery_slots", schedule::format_slots(&self.slots)),
            ("hold_minutes", self.hold_minutes.to_string()),
            (
                "delivery",
                if self.batched { "batches" } else { "instant" }.to_string(),
            ),
            ("digest_time", self.digest_time.format("%H:%M").to_string()),
            ("max_upload_mb", self.max_upload_mb.to_string()),
            ("max_full_quality_mb", self.max_full_quality_mb.to_string()),
            ("storage_quota_mb", self.storage_quota_mb.to_string()),
            (
                "posts_per_thread_per_day",
                self.posts_per_thread_per_day.to_string(),
            ),
            ("invite_quota", self.invite_quota.to_string()),
            ("language", self.language.code().to_string()),
            (
                "intro_board",
                self.intro_board
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
            ),
        ]
    }

    /// The About text in `lang`, or in the other language if that is empty,
    /// with the language it is in.
    pub fn about(&self, lang: crate::i18n::Lang) -> (crate::i18n::Lang, &str) {
        use crate::i18n::Lang;
        let (mine, other, other_lang) = match lang {
            Lang::Fi => (&self.about_fi, &self.about_en, Lang::En),
            Lang::En => (&self.about_en, &self.about_fi, Lang::Fi),
        };
        if mine.is_empty() {
            (other_lang, other)
        } else {
            (lang, mine)
        }
    }

    /// Builds settings from key/value text (the table, or the admin form).
    /// Missing keys keep their defaults; bad values are errors.
    pub fn from_map(m: &HashMap<String, String>) -> Result<Settings, String> {
        let d = Settings::default();
        let get = |k: &str| m.get(k).map(|s| s.trim()).filter(|s| !s.is_empty());
        let num = |k: &str, label: &str, default: i64, min: i64, max: i64| -> Result<i64, String> {
            match get(k) {
                None => Ok(default),
                Some(v) => match v.parse::<i64>() {
                    Ok(n) if (min..=max).contains(&n) => Ok(n),
                    _ => Err(format!(
                        "{label} must be a whole number from {min} to {max}."
                    )),
                },
            }
        };
        let name = match get("instance_name") {
            None => d.instance_name,
            Some(v) => crate::domain::text::one_line(v).chars().take(60).collect(),
        };
        Ok(Settings {
            instance_name: name,
            // A missing key keeps the default; an emptied one stays empty.
            about_fi: m
                .get("about_fi")
                .map(|s| s.replace("\r\n", "\n").trim().to_string())
                .unwrap_or(d.about_fi),
            about_en: m
                .get("about_en")
                .map(|s| s.replace("\r\n", "\n").trim().to_string())
                .unwrap_or(d.about_en),
            batched: match get("delivery") {
                None => d.batched,
                Some("batches") => true,
                Some("instant") => false,
                Some(_) => return Err("Choose instant or batched delivery.".into()),
            },
            slots: match get("delivery_slots") {
                None => d.slots,
                Some(v) => schedule::parse_slots(v)?,
            },
            hold_minutes: num(
                "hold_minutes",
                "The minimum hold",
                d.hold_minutes,
                0,
                24 * 60,
            )?,
            digest_time: match get("digest_time") {
                None => d.digest_time,
                Some(v) => schedule::parse_time(v)?,
            },
            max_upload_mb: num("max_upload_mb", "The upload limit", d.max_upload_mb, 1, 90)?,
            max_full_quality_mb: num(
                "max_full_quality_mb",
                "The full-quality limit",
                d.max_full_quality_mb,
                1,
                90,
            )?,
            storage_quota_mb: num("storage_quota_mb", "The storage quota", 0, 0, 1_000_000)?,
            posts_per_thread_per_day: num(
                "posts_per_thread_per_day",
                "The posts-per-day limit",
                0,
                0,
                100,
            )?,
            invite_quota: num("invite_quota", "The invite quota", 0, 0, 100)?,
            language: match get("language") {
                None => d.language,
                Some(v) => crate::i18n::Lang::parse(v).ok_or("Unknown language.")?,
            },
            intro_board: match get("intro_board") {
                None => None,
                Some(v) => Some(v.parse::<i64>().map_err(|_| "Unknown board.")?),
            },
        })
    }
}

pub async fn load(app: &App) -> Result<Settings> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM settings WHERE key NOT LIKE 'state.%'")
            .fetch_all(&app.db)
            .await?;
    let map: HashMap<String, String> = rows.into_iter().collect();
    Ok(Settings::from_map(&map).unwrap_or_else(|e| {
        tracing::error!("a stored setting is invalid ({e}); using defaults");
        Settings::default()
    }))
}

pub async fn save(app: &App, s: &Settings) -> Result<()> {
    let mut tx = crate::db::begin(&app.db).await?;
    for (k, v) in s.to_pairs() {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )
        .bind(k)
        .bind(v)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The introductions board, if one is chosen and still exists.
pub async fn intro_board(app: &App, s: &Settings) -> Result<Option<super::boards::Board>> {
    let Some(id) = s.intro_board else {
        return Ok(None);
    };
    match super::boards::get(app, id).await {
        Ok(b) => Ok(Some(b)),
        Err(super::AppError::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

pub async fn get_state(app: &App, key: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(format!("state.{key}"))
            .fetch_optional(&app.db)
            .await?,
    )
}

pub async fn set_state(app: &App, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
    )
    .bind(format!("state.{key}"))
    .bind(value)
    .execute(&app.db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn defaults_and_round_trip() {
        let d = Settings::from_map(&HashMap::new()).unwrap();
        assert_eq!(d, Settings::default());
        assert_eq!(d.hold(), Duration::minutes(30));
        let pairs: HashMap<String, String> = d
            .to_pairs()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        assert_eq!(Settings::from_map(&pairs).unwrap(), d);
    }

    #[test]
    fn form_values() {
        let s = Settings::from_map(&map(&[
            ("instance_name", "  Our   place "),
            ("delivery_slots", "20:00"),
            ("hold_minutes", "60"),
            ("posts_per_thread_per_day", "1"),
            ("about_en", "\r\n"),
        ]))
        .unwrap();
        assert_eq!(s.instance_name, "Our place");
        assert_eq!(schedule::format_slots(&s.slots), "20:00");
        assert_eq!(s.hold_minutes, 60);
        assert_eq!(s.posts_per_thread_per_day, 1);
        assert_eq!(s.about_en, "");
        use crate::i18n::Lang;
        assert_eq!(s.about(Lang::En), (Lang::Fi, DEFAULT_ABOUT_FI.trim()));
        assert_eq!(s.about(Lang::Fi), (Lang::Fi, DEFAULT_ABOUT_FI.trim()));
        let d = Settings::default();
        assert_eq!(d.about(Lang::En), (Lang::En, DEFAULT_ABOUT.trim()));
        assert!(Settings::from_map(&map(&[("hold_minutes", "-1")])).is_err());
        assert!(Settings::from_map(&map(&[("max_upload_mb", "lots")])).is_err());
        assert!(Settings::from_map(&map(&[("delivery_slots", "nope")])).is_err());
        assert!(Settings::from_map(&map(&[("digest_time", "7")])).is_err());
        assert_eq!(s.intro_board, None);
        let s = Settings::from_map(&map(&[("intro_board", "3")])).unwrap();
        assert_eq!(s.intro_board, Some(3));
        assert!(Settings::from_map(&map(&[("intro_board", "x")])).is_err());
    }
}
