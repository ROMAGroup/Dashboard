use std::io::Read;
use std::time::Duration;

use dashboard_server::config::Config;
use dashboard_server::error::AppError;
use dashboard_server::{AppState, backup, crypto, db, router, serve};
use rusqlite::params;

const USAGE: &str = "dashboard-server: the ROMA Dashboard server

USAGE:
    dashboard-server [serve]          Run the web server (default)
    dashboard-server create-admin     Create an admin account. Reads ADMIN_EMAIL,
                                      ADMIN_NAME and the password from stdin.
    dashboard-server seed-demo        Fill an EMPTY database with fake sample data
    dashboard-server backup <to>      Copy the database into a new file, or into
                                      a folder under a dated name. Safe while
                                      the server runs.
    dashboard-server restore --check <file>
                                      Read all of a copy and say what it holds
    dashboard-server restore <file>   Put a copy in place. Needs the server
                                      stopped and the old database moved away.
    dashboard-server gen-key          Print a new random DASHBOARD_SECRET_KEY

Configuration is read from environment variables, then from dashboard.env next
to this program (or the file DASHBOARD_CONFIG names). See .env.example.";

const AFTER_RESTORE: &str = "\
Everyone is signed out. Invites, reset links, calendar links, badge keys and
the tokens that upload or read reports have ended: make new ones where they
are needed.

Accounts are as they were in this copy. Before you let others in again, sign
in and look through them: whoever was deactivated since is active again, and
roles and passwords that were changed since are the old ones. A Google
Calendar that was disconnected since is connected again.";

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "dashboard_server=info,tower_http=warn".into()),
        )
        // Nobody may read the log any more. To complain about that on a stderr
        // that is gone too is a panic, wherever something is logged.
        .log_internal_errors(false)
        .init();

    let cmd = std::env::args().nth(1).unwrap_or_else(|| "serve".into());
    if cmd == "gen-key" {
        println!("{}", hex::encode(rand_key()));
        return;
    }
    if matches!(cmd.as_str(), "-h" | "--help" | "help") {
        println!("{USAGE}");
        return;
    }
    let config = match Config::load() {
        Ok(c) => c,
        Err(e) => fail(&format!("configuration error: {e}")),
    };
    match cmd.as_str() {
        "serve" => run(config).await,
        "create-admin" => create_admin(config),
        "seed-demo" => seed_demo(config),
        "backup" | "restore" => {
            let args: Vec<String> = std::env::args().skip(2).collect();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            copies(&config, &cmd, &args);
        }
        other => fail(&format!("unknown command {other:?}\n\n{USAGE}")),
    }
}

fn copies(config: &Config, cmd: &str, args: &[&str]) {
    let done = match (cmd, args) {
        ("backup", [to]) => backup::backup(&config.database_path, to.as_ref())
            .map(|(file, r)| format!("Copied and read back: {}\n{r}", file.display())),
        ("restore", ["--check", file]) => {
            backup::check(file.as_ref()).map(|r| format!("This copy is whole.\n{r}"))
        }
        ("restore", [file]) if !file.starts_with('-') => {
            let to = &config.database_path;
            backup::restore(file.as_ref(), to)
                .map(|r| format!("Restored {}\n{r}\n{AFTER_RESTORE}", to.display()))
        }
        _ => fail(&format!("{cmd} needs one file\n\n{USAGE}")),
    };
    match done {
        Ok(text) => println!("{text}"),
        Err(AppError::Internal(e)) => fail(&e),
        Err(e) => fail(&format!("{e:?}")),
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(2);
}

fn rand_key() -> [u8; 32] {
    let mut k = [0u8; 32];
    dashboard_server::crypto::fill_random(&mut k);
    k
}

async fn run(config: Config) {
    if !config.cookie_secure {
        tracing::warn!(
            "DASHBOARD_COOKIE_SECURE is off. Only do this for local development over plain HTTP."
        );
    }
    if config.trust_proxy && !config.bind.ip().is_loopback() {
        tracing::warn!(
            "DASHBOARD_TRUST_PROXY is on and the app listens beyond this machine. Whoever reaches it without your proxy can make up their address and escape the limits."
        );
    }
    let bind = config.bind;
    let limits = serve::Limits::new(config.trust_proxy);
    let state = AppState::new(config).unwrap_or_else(|e| fail(&format!("startup failed: {e}")));
    if let Some(code) = state.current_setup_code() {
        tracing::warn!(
            "No accounts yet. Open the dashboard and enter this setup code to create the first admin: {code}"
        );
    }

    // Housekeeping: expired sessions, invites and OAuth states, and
    // software-health details past their retention.
    let db = state.db.clone();
    let retention = state.config.health.detail_retention_days;
    let keep = state.config.health.keep_days;
    let stopping = state.stopping.clone();
    let watch = state.watch.clone();
    let housekeeping = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tokio::select! {
                () = stopping.wait() => return,
                _ = tick.tick() => {}
            }
            let done = db
                .call(move |c| {
                    let n = db::now();
                    c.execute("DELETE FROM sessions WHERE expires_at <= ?1", [&n])?;
                    c.execute("DELETE FROM known_places WHERE expires_at <= ?1", [&n])?;
                    c.execute(
                        "DELETE FROM invites WHERE used_at IS NULL AND expires_at <= ?1",
                        [&n],
                    )?;
                    dashboard_server::health::store::purge(c, retention, chrono::Utc::now())?;
                    if let Some(days) = keep {
                        let now = chrono::Utc::now();
                        let n = dashboard_server::health::store::delete_old(c, days, now, 2000)?;
                        if n > 0 {
                            tracing::info!("deleted {n} reports older than {days} days");
                        }
                    }
                    Ok(())
                })
                .await;
            if let Err(e) = done {
                watch.worker_failed("housekeeping", e);
            }
        }
    });
    let answered = serve::Stopping::default();
    let access = dashboard_server::access_log::background(state.clone(), answered.clone());
    let access = tokio::spawn(access);
    let google = tokio::spawn(dashboard_server::google::background(state.clone()));

    let app = router(state.clone());
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .unwrap_or_else(|e| fail(&format!("cannot bind {bind}: {e}")));
    tracing::info!("listening on http://{bind}");
    let stopping = state.stopping.clone();
    let mut signals = serve::StopSignals::listen()
        .unwrap_or_else(|e| fail(&format!("cannot listen for the signal to stop: {e}")));
    tokio::spawn(async move {
        signals.next().await;
        tracing::info!("stopping: finishing what runs. Once more ends it at once.");
        stopping.start();
        signals.next().await;
        tracing::warn!("stopped at once; what ran was cut off");
        std::process::exit(1);
    });
    if !serve::run(listener, app, limits, state.stopping.clone()).await {
        tracing::warn!("some requests didn't finish in time and were cut off");
    }
    answered.start();
    let workers = async {
        let _ = tokio::join!(housekeeping, google, access, state.google.finish());
    };
    if tokio::time::timeout(std::time::Duration::from_secs(10), workers)
        .await
        .is_err()
    {
        tracing::warn!("background work didn't finish in time");
    }
    match state.db.checkpoint() {
        Ok(()) => tracing::info!("stopped"),
        Err(e) => tracing::warn!(?e, "stopped; the write-ahead log stays beside the database"),
    }
}

fn create_admin(config: Config) {
    let email = std::env::var("ADMIN_EMAIL").unwrap_or_else(|_| fail("set ADMIN_EMAIL"));
    let name = std::env::var("ADMIN_NAME").unwrap_or_else(|_| fail("set ADMIN_NAME"));
    let email = dashboard_server::routes::account::normalize_email(&email)
        .unwrap_or_else(|_| fail("ADMIN_EMAIL is not valid"));
    eprintln!(
        "Password (min {} characters), then Enter / Ctrl-D:",
        crypto::MIN_PASSWORD_LEN
    );
    let mut pw = String::new();
    std::io::stdin()
        .read_to_string(&mut pw)
        .unwrap_or_else(|e| fail(&e.to_string()));
    let pw = pw.trim_end_matches(['\r', '\n']).to_string();
    if crypto::validate_password(&pw).is_err() {
        fail(&format!(
            "password must be at least {} characters",
            crypto::MIN_PASSWORD_LEN
        ));
    }
    let db = db::Db::open(&config.database_path).unwrap_or_else(|e| fail(&format!("{e:?}")));
    let hash = crypto::hash_password(&pw).unwrap_or_else(|e| fail(&format!("{e:?}")));
    db.with(|c| {
        c.execute(
            "INSERT INTO users (email, name, role, password_hash, created_at) VALUES (?1, ?2, 'admin', ?3, ?4)",
            params![email, name, hash, db::now()],
        )?;
        Ok(())
    })
    .unwrap_or_else(|e| fail(&format!("could not create the account: {e:?}")));
    println!("Created admin {email}.");
}

fn seed_demo(config: Config) {
    let db = db::Db::open(&config.database_path).unwrap_or_else(|e| fail(&format!("{e:?}")));
    let users = db
        .with(dashboard_server::seed::seed_demo)
        .unwrap_or_else(|e| fail(&format!("seed failed: {e:?}")));
    println!("Fake demo data added. Sign in with any of these (passwords are random, shown once):");
    for u in users {
        println!("  {:<8} {:<24} {}", u.role, u.email, u.password);
    }
}
