//! slowpost: serve | invite [--admin] | test-email <address> | check-config | migrate | --version

use anyhow::Context;
use slowpost::config::Config;
use slowpost::service::mail::{LogMailer, SmtpMailer};
use slowpost::service::outbox::Outbox;
use slowpost::service::{App, Email, Mailer, auth, settings};
use std::path::PathBuf;
use std::sync::Arc;

const USAGE: &str = "usage: slowpost [--config <file>] <command>

commands:
  serve                 run the forum (the default)
  invite [--admin]      print a single-use invite link; use --admin for the first member
  test-email <address>  send a test message through the configured mail relay
  check-config          read the config file and print what it says
  migrate               create or update the database, then exit
  --version             print the version

The config file is ./config.toml unless --config or SLOWPOST_CONFIG says otherwise.";

// Several threads also on a server with one CPU: a page that takes long to
// draw must not hold up everyone else's.
#[tokio::main(worker_threads = 4)]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sqlx=warn,hyper=warn".into()),
        )
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let (config, cmd) = parse_args(&args).unwrap_or_else(|e| {
        eprintln!("{e}\n\n{USAGE}");
        std::process::exit(2);
    });
    let config = config
        .or_else(|| std::env::var_os("SLOWPOST_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| "config.toml".into());
    match cmd {
        Command::Version => {
            println!("slowpost {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Command::Serve => serve(&config).await,
        Command::Migrate => {
            let (_, app) = open(&config).await?;
            println!("database at {} is up to date", app.cfg.db_path().display());
            Ok(())
        }
        Command::CheckConfig => {
            let cfg = Config::load(&config)?;
            println!("base_url  {}", cfg.base_url);
            println!("listen    {}", cfg.listen);
            println!("timezone  {}", cfg.tz.name());
            println!("data      {}", cfg.data_dir.display());
            match &cfg.mail {
                Some(m) => println!(
                    "mail      {}:{} ({:?}) from {}",
                    m.smtp_host, m.smtp_port, m.security, m.from
                ),
                None => println!("mail      none: emails are written to the log"),
            }
            // As `serve` would, so that a mistake in it shows here.
            cfg.mail.as_ref().map(SmtpMailer::new).transpose()?;
            match cfg.mail.as_ref().and_then(|m| m.incoming.as_ref()) {
                Some(i) => println!(
                    "replies   to {}, read from {}:{}",
                    i.address, i.imap_host, i.imap_port
                ),
                None => println!("replies   by email are off"),
            }
            Ok(())
        }
        Command::Invite { admin } => {
            let role = if admin { "admin" } else { "member" };
            let (_, app) = open(&config).await?;
            let (inv, raw) = auth::create_invite(&app, None, role, app.now()).await?;
            println!("{}", auth::invite_url(&app, &raw));
            eprintln!(
                "single-use {} invite, valid until {}",
                inv.role, inv.expires_at
            );
            Ok(())
        }
        Command::TestEmail(to) => {
            let (_, app) = open(&config).await?;
            let s = settings::load(&app).await?;
            app.send_mail(Email {
                to,
                subject: format!("Test message from {}", s.instance_name),
                text: format!(
                    "If you can read this, {} can send email.\n",
                    app.cfg.base_url
                ),
                ..Default::default()
            })
            .await?;
            println!("sent (or logged, without a [mail] section)");
            Ok(())
        }
    }
}

#[derive(Debug, PartialEq)]
enum Command {
    Serve,
    Invite { admin: bool },
    TestEmail(String),
    CheckConfig,
    Migrate,
    Version,
    Help,
}

/// The config file, if one is named, and the command. Anything unknown is an
/// error: a mistyped `--admin` must not make another kind of invite.
fn parse_args(args: &[String]) -> Result<(Option<PathBuf>, Command), String> {
    let mut config = None;
    let mut rest = Vec::new();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let path = match arg {
            "--config" => args.next().unwrap_or(""),
            "--help" | "-h" => return Ok((None, Command::Help)),
            _ => match arg.strip_prefix("--config=") {
                Some(path) => path,
                None => {
                    rest.push(arg);
                    continue;
                }
            },
        };
        if path.is_empty() {
            return Err("--config needs a file".into());
        }
        config = Some(PathBuf::from(path));
    }
    let cmd = match rest[..] {
        [] | ["serve"] => Command::Serve,
        ["invite"] => Command::Invite { admin: false },
        ["invite", "--admin"] => Command::Invite { admin: true },
        ["test-email", to] if to.contains('@') => Command::TestEmail(to.into()),
        ["test-email"] => return Err("test-email needs an address".into()),
        ["check-config"] => Command::CheckConfig,
        ["migrate"] => Command::Migrate,
        ["--version" | "version"] => Command::Version,
        ["help"] => Command::Help,
        _ => return Err(format!("not a command: slowpost {}", rest.join(" "))),
    };
    Ok((config, cmd))
}

async fn open(config: &std::path::Path) -> anyhow::Result<(Config, App)> {
    let cfg = Config::load(config)?;
    std::fs::create_dir_all(&cfg.data_dir)
        .with_context(|| format!("creating {}", cfg.data_dir.display()))?;
    std::fs::create_dir_all(cfg.uploads_dir())?;
    let pool = slowpost::db::open(&cfg.db_path()).await?;
    let mailer: Arc<dyn Mailer> = match &cfg.mail {
        Some(m) => Arc::new(SmtpMailer::new(m)?),
        None => Arc::new(LogMailer),
    };
    Ok((cfg.clone(), App::new(pool, cfg, mailer)))
}

async fn serve(config: &std::path::Path) -> anyhow::Result<()> {
    let (cfg, app) = open(config).await?;
    // Exports that were being made when the program last stopped.
    let _ = std::fs::remove_dir_all(slowpost::service::export::dir(&app));
    if cfg.mail.is_none() {
        tracing::warn!("no [mail] section in the config: sign-in links and digests go to this log");
    }
    tokio::spawn(slowpost::scheduler::run(
        app.clone(),
        slowpost::scheduler::TICK,
    ));
    tokio::spawn(slowpost::service::inbound::run(app.clone()));
    let (outbox, changes) = (app.outbox.clone(), app.changes.clone());
    let router = slowpost::web::router(app);
    if let Some(path) = cfg.listen.strip_prefix("unix:") {
        let _ = std::fs::remove_file(path);
        let listener =
            tokio::net::UnixListener::bind(path).with_context(|| format!("binding {path}"))?;
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
        }
        tracing::info!("slowpost {} on unix:{path}", env!("CARGO_PKG_VERSION"));
        until_stopped(listener, router, outbox.clone(), changes).await?;
    } else {
        let listener = tokio::net::TcpListener::bind(&cfg.listen)
            .await
            .with_context(|| format!("binding {}", cfg.listen))?;
        tracing::info!(
            "slowpost {} on http://{}",
            env!("CARGO_PKG_VERSION"),
            listener.local_addr()?
        );
        until_stopped(listener, router, outbox.clone(), changes).await?;
    }
    let _ = tokio::time::timeout(LAST_EMAILS, outbox.empty()).await;
    // Work that takes longer still, such as a big image, would hold up the
    // exit. The database is safe at any moment.
    std::process::exit(0)
}

/// How long requests on their way may go on after the signal to stop. The
/// forum answers nobody meanwhile, and every deploy goes through this.
const LAST_REQUESTS: std::time::Duration = std::time::Duration::from_secs(10);
/// And how long emails may, after that. An answered request can leave one: a
/// sign-in link is sent after the page has said so.
const LAST_EMAILS: std::time::Duration = std::time::Duration::from_secs(5);

/// Serves until the process is told to stop, and finishes what was begun.
async fn until_stopped<L>(
    listener: L,
    router: axum::Router,
    outbox: Outbox,
    changes: Outbox,
) -> anyhow::Result<()>
where
    L: axum::serve::Listener,
    L::Addr: std::fmt::Debug,
{
    let (told, mut stop) = tokio::sync::watch::channel(false);
    let signal = async move {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        outbox.stop();
        let _ = told.send(true);
    };
    let too_late = async move {
        let _ = stop.wait_for(|s| *s).await;
        tokio::time::sleep(LAST_REQUESTS).await;
    };
    let served = async {
        axum::serve(listener, router)
            .with_graceful_shutdown(signal)
            .await?;
        // Also what somebody began and then left.
        changes.empty().await;
        std::io::Result::Ok(())
    };
    tokio::select! {
        r = served => r?,
        () = too_late => tracing::warn!("stopped with requests still on their way"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<(Option<PathBuf>, Command), String> {
        parse_args(
            &line
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn commands() {
        let admin = Command::Invite { admin: true };
        for (line, want) in [
            ("", Command::Serve),
            ("serve", Command::Serve),
            ("invite", Command::Invite { admin: false }),
            ("invite --admin", admin),
            (
                "test-email a@example.org",
                Command::TestEmail("a@example.org".into()),
            ),
            ("check-config", Command::CheckConfig),
            ("migrate", Command::Migrate),
            ("--version", Command::Version),
            ("invite --help", Command::Help),
            ("-h", Command::Help),
        ] {
            assert_eq!(parse(line), Ok((None, want)), "{line}");
        }
    }

    #[test]
    fn the_config_file_can_be_named_both_ways() {
        for line in [
            "--config x.toml serve",
            "serve --config x.toml",
            "--config=x.toml",
        ] {
            let want = (Some("x.toml".into()), Command::Serve);
            assert_eq!(parse(line), Ok(want), "{line}");
        }
    }

    #[test]
    fn a_mistake_is_refused() {
        for line in [
            "invite --admim",
            "invite admin",
            "serve --port 80",
            "test-email",
            "test-email anna",
            "--config",
            "--config= serve",
            "--confg x.toml",
            "migrate now",
            "invites",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
    }
}
