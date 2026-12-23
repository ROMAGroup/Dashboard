use std::io::Read;
use std::net::SocketAddr;
use std::time::Duration;

use dashboard_server::config::Config;
use dashboard_server::{AppState, crypto, db, router};
use rusqlite::params;

const USAGE: &str = "dashboard-server: the ROMA Dashboard server

USAGE:
    dashboard-server [serve]          Run the web server (default)
    dashboard-server create-admin     Create an admin account. Reads ADMIN_EMAIL,
                                      ADMIN_NAME and the password from stdin.
    dashboard-server seed-demo        Fill an EMPTY database with fake sample data
    dashboard-server gen-key          Print a new random DASHBOARD_SECRET_KEY

Configuration is read from environment variables, then from dashboard.env next
to this program (or the file DASHBOARD_CONFIG names). See .env.example.";

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "dashboard_server=info,tower_http=warn".into()),
        )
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
        "serve" => serve(config).await,
        "create-admin" => create_admin(config),
        "seed-demo" => seed_demo(config),
        other => fail(&format!("unknown command {other:?}\n\n{USAGE}")),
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

async fn serve(config: Config) {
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
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tick.tick().await;
            let _ = db
                .call(move |c| {
                    let n = db::now();
                    c.execute("DELETE FROM sessions WHERE expires_at <= ?1", [&n])?;
                    c.execute("DELETE FROM known_places WHERE expires_at <= ?1", [&n])?;
                    c.execute(
                        "DELETE FROM invites WHERE used_at IS NULL AND expires_at <= ?1",
                        [&n],
                    )?;
                    dashboard_server::health::store::purge(c, retention, chrono::Utc::now())?;
                    Ok(())
                })
                .await;
        }
    });
    tokio::spawn(dashboard_server::google::background(state.clone()));

    let app = router(state);
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .unwrap_or_else(|e| fail(&format!("cannot bind {bind}: {e}")));
    tracing::info!("listening on http://{bind}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .unwrap_or_else(|e| fail(&format!("server error: {e}")));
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
