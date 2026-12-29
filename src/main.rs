//! slowpost: serve | invite [--admin] | test-email <address> | check-config | migrate | --version

use anyhow::Context;
use slowpost::config::Config;
use slowpost::service::mail::{LogMailer, SmtpMailer};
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

    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut config = std::env::var("SLOWPOST_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| "config.toml".into());
    if let Some(i) = args.iter().position(|a| a == "--config") {
        let path = args.get(i + 1).context("--config needs a file")?.clone();
        config = PathBuf::from(path);
        args.drain(i..=i + 1);
    }
    let cmd = args.first().map(String::as_str).unwrap_or("serve");
    match cmd {
        "--version" | "version" => {
            println!("slowpost {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        "serve" => serve(&config).await,
        "migrate" => {
            let (_, app) = open(&config).await?;
            println!("database at {} is up to date", app.cfg.db_path().display());
            Ok(())
        }
        "check-config" => {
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
            Ok(())
        }
        "invite" => {
            let role = if args.iter().any(|a| a == "--admin") {
                "admin"
            } else {
                "member"
            };
            let (_, app) = open(&config).await?;
            let (inv, raw) = auth::create_invite(&app, None, role, app.now()).await?;
            println!("{}", auth::invite_url(&app, &raw));
            eprintln!(
                "single-use {} invite, valid until {}",
                inv.role, inv.expires_at
            );
            Ok(())
        }
        "test-email" => {
            let to = args.get(1).context("test-email needs an address")?;
            let (_, app) = open(&config).await?;
            let s = settings::load(&app).await?;
            app.send_mail(Email {
                to: to.clone(),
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
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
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
    let outbox = app.outbox.clone();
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
        until_stopped(listener, router, outbox.clone()).await?;
    } else {
        let listener = tokio::net::TcpListener::bind(&cfg.listen)
            .await
            .with_context(|| format!("binding {}", cfg.listen))?;
        tracing::info!(
            "slowpost {} on http://{}",
            env!("CARGO_PKG_VERSION"),
            listener.local_addr()?
        );
        until_stopped(listener, router, outbox.clone()).await?;
    }
    let _ = tokio::time::timeout(LAST_EMAILS, outbox.empty()).await;
    // Work that nobody waits for any more, such as an image whose sender has
    // left, would hold up the exit. The database is safe at any moment.
    std::process::exit(0)
}

/// How long requests on their way may go on after the signal to stop. The
/// forum answers nobody meanwhile, and every deploy goes through this.
const LAST_REQUESTS: std::time::Duration = std::time::Duration::from_secs(10);
/// And how long emails may, after that. An answered request can leave one: a
/// sign-in link is sent after the page has said so.
const LAST_EMAILS: std::time::Duration = std::time::Duration::from_secs(5);

/// Serves until the process is told to stop.
async fn until_stopped<L>(
    listener: L,
    router: axum::Router,
    outbox: slowpost::service::outbox::Outbox,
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
    let served = axum::serve(listener, router).with_graceful_shutdown(signal);
    tokio::select! {
        r = std::future::IntoFuture::into_future(served) => r?,
        () = too_late => tracing::warn!("stopped with requests still on their way"),
    }
    Ok(())
}
