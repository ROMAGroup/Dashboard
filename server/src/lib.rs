//! ROMA Dashboard server: JSON API under `/api`, a private calendar feed under
//! `/feed`, and the built web app for everything else.

pub mod access_log;
pub mod activity;
pub mod agents;
pub mod auth;
pub mod backup;
pub mod config;
pub mod crypto;
pub mod db;
pub mod error;
pub mod google;
pub mod google_queue;
pub mod health;
pub mod ics;
pub mod model;
pub mod passwords;
pub mod routes;
pub mod security;
pub mod seed;
pub mod serve;
pub mod sourcecontrol;
pub mod watch;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderValue, header};
use axum::middleware;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::timeout::TimeoutLayer;

use crate::auth::LoginLimiter;
use crate::config::Config;
use crate::db::Db;

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub config: Arc<Config>,
    pub limiter: Arc<LoginLimiter>,
    pub passwords: Arc<passwords::PasswordWork>,
    pub wrong_passwords: Arc<access_log::WrongPasswords>,
    /// First-run setup code; `None` once any account exists.
    pub setup_code: Arc<Mutex<Option<String>>>,
    pub http: reqwest::Client,
    pub oidc: Arc<health::oidc::OidcVerifier>,
    pub ingest_limiter: Arc<health::routes::RateLimiter>,
    pub strangers: Arc<health::public::Strangers>,
    pub google: Arc<google::Turns>,
    pub crowd: Arc<serve::Crowd>,
    pub stopping: serve::Stopping,
    pub watch: Arc<watch::Watch>,
}

impl AppState {
    pub fn new(config: Config) -> Result<Self, String> {
        let db = Db::open(&config.database_path).map_err(|e| format!("{e:?}"))?;
        let has_users: bool = db
            .with(|c| Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM users)", [], |r| r.get(0))?))
            .map_err(|e| format!("{e:?}"))?;
        let tokens: Vec<String> = db
            .with(|c| {
                let mut stmt = c.prepare("SELECT token_hash FROM project_tokens")?;
                let hashes = stmt.query_map([], |r| r.get(0))?;
                Ok(hashes.collect::<Result<_, _>>()?)
            })
            .map_err(|e| format!("{e:?}"))?;
        let strangers = health::public::Strangers::default();
        strangers.has_tokens(tokens);
        let setup_code = if has_users {
            None
        } else {
            Some(
                config
                    .setup_token
                    .clone()
                    .unwrap_or_else(crypto::setup_code),
            )
        };
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("roma-dashboard")
            .build()
            .map_err(|e| e.to_string())?;
        let oidc = health::oidc::OidcVerifier::new(
            &config.health.oidc_issuer,
            &config.health.oidc_audience,
            &config.health.oidc_jwks_url,
        );
        Ok(AppState {
            db,
            oidc: Arc::new(oidc),
            ingest_limiter: Arc::new(health::routes::RateLimiter::default()),
            config: Arc::new(config),
            limiter: Arc::new(LoginLimiter::default()),
            passwords: Arc::default(),
            wrong_passwords: Arc::default(),
            setup_code: Arc::new(Mutex::new(setup_code)),
            http,
            strangers: Arc::new(strangers),
            google: Arc::default(),
            crowd: Arc::default(),
            stopping: Default::default(),
            watch: Arc::default(),
        })
    }

    pub fn current_setup_code(&self) -> Option<String> {
        self.setup_code
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

pub fn router(state: AppState) -> Router {
    let mut app = Router::new()
        .nest("/api", routes::api())
        .nest(
            "/v1",
            health::routes::v1()
                .merge(agents::v1())
                .merge(sourcecontrol::v1()),
        )
        .merge(health::routes::badges())
        .route("/feed/{token}", axum::routing::get(routes::calendar::feed));

    if let Some(dir) = &state.config.web_dir {
        let index = dir.join("index.html");
        // Hashed build assets never change, so cache them hard.
        let assets = Router::new()
            .fallback_service(ServeDir::new(dir.join("assets")))
            .layer(SetResponseHeaderLayer::overriding(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            ));
        app = app
            .nest("/assets", assets)
            .fallback_service(ServeDir::new(dir).fallback(ServeFile::new(index)));
    }

    app.layer(middleware::from_fn_with_state(
        state.clone(),
        security::csrf_guard,
    ))
    .layer(middleware::from_fn_with_state(state.clone(), serve::share))
    .layer(middleware::from_fn_with_state(
        state.clone(),
        security::hsts,
    ))
    .layer(middleware::from_fn(security::security_headers))
    .layer(RequestBodyLimitLayer::new(1024 * 1024))
    .layer(TimeoutLayer::with_status_code(
        axum::http::StatusCode::REQUEST_TIMEOUT,
        Duration::from_secs(30),
    ))
    .layer(middleware::from_fn_with_state(state.clone(), watch::count))
    .with_state(state)
}
