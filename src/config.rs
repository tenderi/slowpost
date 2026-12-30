//! The instance's config file (`config.toml`). It holds what the machine needs
//! to know: where to listen, the public address, the time zone and the mail
//! relay. Everything a community might want to tune lives in the admin
//! settings page instead (see `service::settings`).

use anyhow::{Context, bail};
use chrono_tz::Tz;
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Config {
    /// Public address without a trailing slash, e.g. `https://forum.example.org`.
    pub base_url: String,
    /// `127.0.0.1:8080`, or `unix:/run/slowpost/web.sock`.
    pub listen: String,
    /// Delivery slots and digest times are in this zone.
    pub tz: Tz,
    /// Holds `forum.db` and `uploads/`.
    pub data_dir: PathBuf,
    /// No mail section: links are written to the log instead of sent.
    pub mail: Option<MailConfig>,
    /// Where `deploy/backup-status.sh` writes how old the backups are.
    pub backup_status: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailConfig {
    pub from: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_username: String,
    pub smtp_password: String,
    pub security: Security,
    /// Replies by email, read from an IMAP mailbox. None: email replies off.
    pub incoming: Option<IncomingConfig>,
    /// Amazon SES reports bounces to `/hooks/ses/<this>`. None: it can't.
    pub bounce_secret: Option<String>,
}

/// The mailbox that receives replies. Its address must accept plus
/// addressing: mail to `forum+anything@example.org` lands in `forum@`.
#[derive(Debug, Clone, PartialEq)]
pub struct IncomingConfig {
    pub address: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub username: String,
    pub password: String,
    pub mailbox: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// Implicit TLS, usually port 465.
    Tls,
    /// STARTTLS, usually port 587.
    Starttls,
    /// Plain text. Only for a relay on the same machine.
    None,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    base_url: String,
    #[serde(default = "default_listen")]
    listen: String,
    #[serde(default = "default_tz")]
    timezone: String,
    data_dir: Option<PathBuf>,
    mail: Option<MailFile>,
    #[serde(default = "default_backup_status")]
    backup_status: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MailFile {
    from: String,
    smtp_host: String,
    smtp_port: Option<u16>,
    #[serde(default)]
    smtp_username: String,
    #[serde(default)]
    smtp_password: String,
    #[serde(default = "default_security")]
    security: Security,
    incoming: Option<IncomingFile>,
    #[serde(default)]
    bounce_secret: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IncomingFile {
    address: String,
    imap_host: String,
    #[serde(default = "default_imap_port")]
    imap_port: u16,
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default = "default_mailbox")]
    mailbox: String,
}

fn default_imap_port() -> u16 {
    993
}
fn default_mailbox() -> String {
    "INBOX".into()
}

fn default_backup_status() -> PathBuf {
    "/var/lib/slowpost-status/backups".into()
}

fn default_listen() -> String {
    "127.0.0.1:8080".into()
}
fn default_tz() -> String {
    "UTC".into()
}
fn default_security() -> Security {
    Security::Starttls
}

/// It is part of an address, and all that keeps strangers from stopping
/// members' mail, so it has to be long and plain.
fn bounce_secret(s: String) -> anyhow::Result<Option<String>> {
    if s.is_empty() {
        return Ok(None);
    }
    if s.len() < 32 || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
        bail!("mail.bounce_secret needs at least 32 letters and digits: openssl rand -hex 32");
    }
    Ok(Some(s))
}

impl Config {
    /// Reads `path`. A relative `data_dir` is taken from the file's folder, and
    /// so is the default (the folder itself). `SLOWPOST_SMTP_PASSWORD`, when
    /// set, overrides the password in the file.
    pub fn load(path: &Path) -> anyhow::Result<Config> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let base = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut cfg = Self::parse(&text, base, std::env::var("SLOWPOST_SMTP_PASSWORD").ok())
            .with_context(|| format!("in {}", path.display()))?;
        if let (Some(m), Ok(s)) = (&mut cfg.mail, std::env::var("SLOWPOST_BOUNCE_SECRET"))
            && !s.is_empty()
        {
            m.bounce_secret = bounce_secret(s)?;
        }
        Ok(cfg)
    }

    pub fn parse(text: &str, base: &Path, password_env: Option<String>) -> anyhow::Result<Config> {
        Self::parse_with(
            text,
            base,
            password_env,
            std::env::var("SLOWPOST_IMAP_PASSWORD").ok(),
        )
    }

    pub fn parse_with(
        text: &str,
        base: &Path,
        password_env: Option<String>,
        imap_password_env: Option<String>,
    ) -> anyhow::Result<Config> {
        let f: File = toml::from_str(text)?;
        let base_url = f.base_url.trim_end_matches('/').to_string();
        if !(base_url.starts_with("https://") || base_url.starts_with("http://")) {
            bail!("base_url must start with https:// (or http:// for testing)");
        }
        let url = url::Url::parse(&base_url).context("base_url")?;
        if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
            bail!(
                "base_url must be only the address of a host, like https://forum.example.org: the forum can't be in a folder of a site"
            );
        }
        let tz: Tz = f
            .timezone
            .parse()
            .map_err(|_| anyhow::anyhow!("unknown timezone '{}'", f.timezone))?;
        let data_dir = match f.data_dir {
            Some(d) if d.is_absolute() => d,
            Some(d) => base.join(d),
            None => base.to_path_buf(),
        };
        let mail = match f.mail {
            None => None,
            Some(m) if m.smtp_host.trim().is_empty() => None,
            Some(m) => {
                if !m.from.contains('@') {
                    bail!("mail.from needs an address, e.g. \"Forum <forum@example.org>\"");
                }
                let incoming = match m.incoming {
                    None => None,
                    Some(i) => {
                        let ok = i.address.split_once('@').is_some_and(|(l, d)| {
                            !l.is_empty() && !l.contains('+') && d.contains('.')
                        });
                        if !ok {
                            bail!(
                                "mail.incoming.address must be a plain address like forum@example.org"
                            );
                        }
                        Some(IncomingConfig {
                            address: i.address.to_lowercase(),
                            imap_host: i.imap_host,
                            imap_port: i.imap_port,
                            username: i.username,
                            password: imap_password_env
                                .filter(|p| !p.is_empty())
                                .unwrap_or(i.password),
                            mailbox: i.mailbox,
                        })
                    }
                };
                Some(MailConfig {
                    incoming,
                    bounce_secret: bounce_secret(m.bounce_secret)?,
                    smtp_port: m.smtp_port.unwrap_or(match m.security {
                        Security::Tls => 465,
                        Security::Starttls => 587,
                        Security::None => 25,
                    }),
                    from: m.from,
                    smtp_host: m.smtp_host,
                    smtp_username: m.smtp_username,
                    smtp_password: password_env
                        .filter(|p| !p.is_empty())
                        .unwrap_or(m.smtp_password),
                    security: m.security,
                })
            }
        };
        Ok(Config {
            base_url,
            listen: f.listen,
            tz,
            data_dir,
            mail,
            backup_status: f.backup_status,
        })
    }

    pub fn for_tests(data_dir: PathBuf) -> Config {
        Config {
            base_url: "http://forum.test".into(),
            listen: "127.0.0.1:0".into(),
            tz: chrono_tz::Europe::Helsinki,
            backup_status: data_dir.join("backup-status"),
            data_dir,
            mail: None,
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("forum.db")
    }

    pub fn uploads_dir(&self) -> PathBuf {
        self.data_dir.join("uploads")
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    /// The page origin browsers report, e.g. `https://forum.example.org`.
    pub fn origin(&self) -> String {
        match url::Url::parse(&self.base_url) {
            Ok(u) => u.origin().ascii_serialization(),
            Err(_) => self.base_url.clone(),
        }
    }

    /// The WebAuthn relying-party id: the host name, without the port.
    pub fn rp_id(&self) -> String {
        url::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default()
    }

    /// Browsers allow passkeys only on a named host over HTTPS (or localhost).
    pub fn passkeys_possible(&self) -> bool {
        let rp = self.rp_id();
        let named =
            !rp.is_empty() && rp.parse::<std::net::IpAddr>().is_err() && !rp.starts_with('[');
        named && (self.https() || rp == "localhost" || rp.ends_with(".localhost"))
    }

    pub fn https(&self) -> bool {
        self.base_url.starts_with("https://")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_file() {
        let c = Config::parse(
            "base_url = \"https://f.example/\"",
            Path::new("/srv/f"),
            None,
        )
        .unwrap();
        assert_eq!(c.base_url, "https://f.example");
        assert_eq!(c.listen, "127.0.0.1:8080");
        assert_eq!(c.tz, chrono_tz::UTC);
        assert_eq!(c.data_dir, PathBuf::from("/srv/f"));
        assert_eq!(c.db_path(), PathBuf::from("/srv/f/forum.db"));
        assert!(c.mail.is_none());
        assert!(c.https());
        assert_eq!(c.url("/t/1"), "https://f.example/t/1");
    }

    #[test]
    fn the_forum_has_a_host_to_itself() {
        let ok =
            |u: &str| Config::parse(&format!("base_url = \"{u}\""), Path::new("/x"), None).is_ok();
        assert!(ok("https://forum.example.org") && ok("https://forum.example.org:8443/"));
        assert!(ok("http://127.0.0.1:8765") && ok("http://[::1]:8080"));
        assert!(!ok("https://forum.example.org/foorumi/"));
        assert!(!ok("https://forum.example.org/?x=1") && !ok("https://forum.example.org#x"));
        assert!(!ok("https://") && !ok("forum.example.org"));
    }

    #[test]
    fn passkey_hosts() {
        let c =
            |u: &str| Config::parse(&format!("base_url = \"{u}\""), Path::new("/x"), None).unwrap();
        assert!(c("https://forum.example.org").passkeys_possible());
        assert_eq!(
            c("https://forum.example.org:8443/").rp_id(),
            "forum.example.org"
        );
        assert_eq!(
            c("https://forum.example.org:8443/").origin(),
            "https://forum.example.org:8443"
        );
        assert!(c("http://localhost:8080").passkeys_possible());
        assert!(!c("http://forum.example.org").passkeys_possible());
        assert!(!c("https://10.0.0.1").passkeys_possible());
        assert!(!c("http://127.0.0.1:8765").passkeys_possible());
    }

    #[test]
    fn incoming_mail() {
        let base = "base_url = \"https://f.example\"\n[mail]\nfrom = \"f@example.org\"\nsmtp_host = \"s\"\n";
        let ok = format!(
            "{base}[mail.incoming]\naddress = \"Forum@Example.org\"\nimap_host = \"imap.example.org\"\nusername = \"u\"\npassword = \"file\"\n"
        );
        let c = Config::parse_with(&ok, Path::new("/x"), None, Some("env".into())).unwrap();
        let i = c.mail.unwrap().incoming.unwrap();
        assert_eq!(i.address, "forum@example.org");
        assert_eq!(i.imap_port, 993);
        assert_eq!(i.mailbox, "INBOX");
        assert_eq!(i.password, "env");
        let plus = ok.replace("Forum@", "forum+x@");
        assert!(Config::parse_with(&plus, Path::new("/x"), None, None).is_err());
        let c = Config::parse_with(base, Path::new("/x"), None, None).unwrap();
        assert!(c.mail.unwrap().incoming.is_none());
    }

    #[test]
    fn bounce_secrets_are_long_and_plain() {
        let secret = |s: &str| {
            let text = format!(
                "base_url = \"https://f.example\"\n[mail]\nfrom = \"f@example.org\"\nsmtp_host = \"s\"\nbounce_secret = \"{s}\"\n"
            );
            Config::parse(&text, Path::new("/x"), None).map(|c| c.mail.unwrap().bounce_secret)
        };
        let good = "0123456789abcdef0123456789abcdef";
        assert_eq!(secret(good).unwrap().as_deref(), Some(good));
        assert_eq!(secret("").unwrap(), None);
        assert!(secret("short").is_err());
        assert!(secret(&good.replace('0', "/")).is_err());
    }

    #[test]
    fn full_file_and_env_password() {
        let text = r#"
            base_url = "http://localhost:8080"
            listen = "unix:/run/slowpost/web.sock"
            timezone = "Europe/Helsinki"
            data_dir = "data"
            [mail]
            from = "Forum <forum@example.org>"
            smtp_host = "smtp.example.org"
            smtp_username = "forum"
            smtp_password = "from-file"
            security = "tls"
        "#;
        let c = Config::parse(text, Path::new("/etc/slowpost"), Some("from-env".into())).unwrap();
        assert_eq!(c.tz, chrono_tz::Europe::Helsinki);
        assert_eq!(c.data_dir, PathBuf::from("/etc/slowpost/data"));
        let m = c.mail.unwrap();
        assert_eq!(m.smtp_port, 465);
        assert_eq!(m.smtp_password, "from-env");
        assert_eq!(m.security, Security::Tls);
        assert!(!Config::for_tests(PathBuf::new()).https());
    }

    #[test]
    fn rejects_bad_values() {
        let base = Path::new(".");
        assert!(Config::parse("base_url = \"forum.example\"", base, None).is_err());
        assert!(
            Config::parse(
                "base_url = \"https://a\"\ntimezone = \"Mars/Olympus\"",
                base,
                None
            )
            .is_err()
        );
        assert!(Config::parse("base_url = \"https://a\"\nport = 1", base, None).is_err());
        let no_addr = "base_url = \"https://a\"\n[mail]\nfrom = \"Forum\"\nsmtp_host = \"h\"";
        assert!(Config::parse(no_addr, base, None).is_err());
        let empty_host = "base_url = \"https://a\"\n[mail]\nfrom = \"x\"\nsmtp_host = \"\"";
        assert!(
            Config::parse(empty_host, base, None)
                .unwrap()
                .mail
                .is_none()
        );
    }
}
