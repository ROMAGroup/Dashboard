//! What looks like reading, but has something to write first: a session that
//! is extended, a token's last use, a vote that has ended. And what a busy
//! database says to someone who is signed in.

use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use dashboard_server::config::Config;
use dashboard_server::db::{Db, Queue};
use dashboard_server::{AppState, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

struct Studio {
    app: Router,
    state: AppState,
    /// Sent with every request: a session, or a token.
    who: (&'static str, String),
}

impl Studio {
    async fn new() -> Self {
        Self::with(AppState::new(Config::for_tests()).unwrap()).await
    }

    async fn with(state: AppState) -> Self {
        let mut s = Studio {
            app: router(state.clone()),
            state,
            who: ("cookie", String::new()),
        };
        let account = json!({ "code": "test-setup-token-123456", "name": "Avery",
            "email": "avery@studio.example", "password": "a long enough password" });
        let (_, _, cookie) = s.send("POST", "/api/setup", account).await;
        s.who.1 = cookie;
        s
    }

    async fn send(&self, method: &str, path: &str, body: Value) -> (u16, Value, String) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-roma-request", "1")
            .header("content-type", "application/json")
            .header(self.who.0, &self.who.1)
            .body(Body::from(body.to_string()))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 4000))));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let set = res.headers().get("set-cookie").map(|c| c.to_str().unwrap());
        let set = set.map_or("", |c| c.split(';').next().unwrap()).to_string();
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or_default(),
            set,
        )
    }

    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v, _) = self.send(method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn get(&self, path: &str) -> (u16, Value) {
        let (status, v, _) = self.send("GET", path, json!({})).await;
        (status, v)
    }

    fn sql(&self, sql: &str) {
        self.state.db.with(|c| Ok(c.execute_batch(sql)?)).unwrap();
    }

    fn one(&self, sql: &str) -> Option<String> {
        self.state
            .db
            .with(|c| Ok(c.query_row(sql, [], |r| r.get(0))?))
            .unwrap()
    }
}

#[tokio::test]
async fn a_session_in_use_is_extended_and_works_when_it_cannot_be() {
    let s = Studio::new().await;
    let ends = "SELECT expires_at FROM sessions";
    let first = s.one(ends).unwrap();
    s.get("/api/auth/me").await;
    assert_eq!(s.one(ends).unwrap(), first, "too early to write");
    let in_days = |d| {
        let t = chrono::Utc::now() + chrono::Duration::days(d);
        t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };
    let soon = in_days(3);
    s.sql(&format!(
        "UPDATE sessions SET expires_at = '{soon}';
         CREATE TRIGGER full BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT, 'disk full'); END"
    ));
    assert_eq!(s.get("/api/auth/me").await.0, 200);
    assert_eq!(s.one(ends).unwrap(), soon);
    s.sql("DROP TRIGGER full");
    assert_eq!(s.get("/api/auth/me").await.0, 200);
    assert!(s.one(ends).unwrap() > in_days(13));
}

#[tokio::test]
async fn a_read_tokens_last_use_is_noted() {
    let mut s = Studio::new().await;
    let project = json!({ "slug": "engine", "name": "Engine", "visibility": "studio" });
    s.ok("POST", "/api/projects", project).await;
    let token = json!({ "name": "board", "scope": "read" });
    let token = s.ok("POST", "/api/projects/engine/tokens", token).await;
    let token = token["token"].as_str().unwrap();
    s.who = ("authorization", format!("Bearer {token}"));
    let used = "SELECT last_used_at FROM project_tokens";
    assert_eq!(s.one(used), None);
    s.sql("CREATE TRIGGER full BEFORE UPDATE ON project_tokens BEGIN SELECT RAISE(ABORT, 'full'); END");
    assert_eq!(s.get("/v1/projects/engine/status").await.0, 200);
    s.sql("DROP TRIGGER full");
    assert_eq!(s.get("/v1/projects/engine/status").await.0, 200);
    let first = s.one(used).expect("not noted");
    s.sql("UPDATE project_tokens SET last_used_at = '2026-01-01T00:00:00Z'");
    s.get("/v1/projects/engine/status").await;
    assert!(s.one(used).unwrap() >= first);
}

/// "Busy" must not read as "you are signed out", which would show a member
/// what strangers get, or as "no such project".
#[tokio::test]
async fn a_busy_database_says_so() {
    let dir = std::env::temp_dir().join(format!("dash-busy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut state = AppState::new(Config::for_tests()).unwrap();
    let queue = Queue {
        waiting: 100,
        wait: Duration::from_millis(100),
    };
    state.db = Db::open_with(&dir.join("t.sqlite3"), queue).unwrap();
    let mut s = Studio::with(state).await;
    let project = json!({ "slug": "engine", "name": "Engine", "visibility": "public" });
    s.ok("POST", "/api/projects", project).await;
    let cookie = std::mem::take(&mut s.who.1);
    // Kept from now on, so that it takes no database to answer a stranger.
    assert_eq!(s.get("/v1/projects").await.0, 200);
    let (let_go, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
    for _ in 0..4 {
        let (db, wait) = (s.state.db.clone(), wait.clone());
        tokio::spawn(async move {
            db.read(move |_| {
                let _ = wait.lock().unwrap().recv();
                Ok(())
            })
            .await
        });
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(s.get("/v1/projects").await.0, 200);
    assert_eq!(s.get("/status/engine.svg").await.0, 503);
    s.who.1 = cookie;
    for path in ["/v1/projects", "/api/auth/me", "/api/entries"] {
        assert_eq!(s.get(path).await.0, 503, "{path}");
    }
    drop(let_go);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Nothing runs at a vote's end. Whoever looks first settles it, in every
/// place that shows what came of it.
#[tokio::test]
async fn a_vote_that_has_ended_is_settled_before_it_is_shown() {
    for path in ["/api/motions", "/api/motions/waiting", "/api/regulations"] {
        let s = Studio::new().await;
        let body = json!({ "name": "Board", "kind": "board" });
        s.ok("POST", "/api/bodies", body).await;
        let seat = json!({ "name": "Seat", "permissions": [], "body_id": 1 });
        s.ok("POST", "/api/positions", seat).await;
        let term = json!({ "user_id": 1 });
        s.ok("POST", "/api/positions/seat/terms", term).await;
        let motion = json!({ "body_id": 1, "title": "Tea", "kind": "general", "visibility": "studio", "open": true });
        s.ok("POST", "/api/motions", motion).await;
        let status = "SELECT status FROM motions";
        assert_eq!(s.get(path).await.0, 200);
        assert_eq!(s.one(status).unwrap(), "open");
        s.sql("UPDATE motions SET closes_at = '2026-01-01T00:00:00Z'");
        let (_, answer) = s.get(path).await;
        assert_ne!(s.one(status).unwrap(), "open", "{path}");
        if path == "/api/motions" {
            assert_ne!(answer["motions"][0]["status"], "open");
        }
    }
}
