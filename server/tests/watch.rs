//! Ready means it works, and the counts count.

use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use dashboard_server::config::Config;
use dashboard_server::{AppState, auth, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn get(app: &Router, path: &str, cookie: &str) -> (u16, Value) {
    let mut req = Request::builder()
        .uri(path)
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 4000))));
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

fn fresh() -> (AppState, Router) {
    let state = AppState::new(Config::for_tests()).unwrap();
    (state.clone(), router(state))
}

fn sql(state: &AppState, sql: &str) {
    state.db.with(|c| Ok(c.execute_batch(sql)?)).unwrap();
}

#[tokio::test]
async fn ready_only_while_it_can_read_and_write() {
    let good = (200, json!({ "ok": true }));
    let bad = (503, json!({ "ok": false }));
    let (_, app) = fresh();
    assert_eq!(get(&app, "/api/ready", "").await, good);
    for broken in [
        "ALTER TABLE entries RENAME TO gone",
        "CREATE TRIGGER full BEFORE INSERT ON probe BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    ] {
        let (state, app) = fresh();
        sql(&state, broken);
        assert_eq!(get(&app, "/api/ready", "").await, bad, "{broken}");
        // Alive all the same: starting it again wouldn't help.
        assert_eq!(get(&app, "/api/health", "").await, good, "{broken}");
    }
    let (state, app) = fresh();
    state.stopping.start();
    assert_eq!(get(&app, "/api/ready", "").await, bad);
}

#[tokio::test]
async fn asking_often_does_the_work_once() {
    let (state, app) = fresh();
    let before = state.db.version();
    for _ in 0..50 {
        assert_eq!(get(&app, "/api/ready", "").await.0, 200);
    }
    assert_eq!(state.db.version() - before, 1);
}

#[tokio::test]
async fn admins_see_what_was_refused_and_what_failed() {
    let (state, app) = fresh();
    sql(
        &state,
        "INSERT INTO users (id, email, name, role, password_hash, created_at) VALUES
            (1, 'avery@studio.example', 'Avery', 'admin', 'x', 'x'),
            (2, 'kit@studio.example', 'Kit', 'member', 'x', 'x')",
    );
    let cookie = |user| {
        let token = state
            .db
            .with(|c| auth::create_session(c, user, ""))
            .unwrap();
        format!("roma_session={token}")
    };
    let (avery, kit) = (cookie(1), cookie(2));
    assert_eq!(get(&app, "/api/admin/server", &kit).await.0, 403);
    let (_, was) = get(&app, "/api/admin/server", &avery).await;
    let grew = |now: &Value, key: &str| {
        let n = |v: &Value| v.pointer(key).unwrap().as_f64().unwrap();
        n(now) - n(&was)
    };

    while get(&app, "/v1/projects", "").await.0 != 429 {}
    sql(&state, "ALTER TABLE entry_tags RENAME TO gone");
    assert_eq!(get(&app, "/api/tags", &kit).await.0, 500);
    assert_eq!(get(&app, "/api/google", &kit).await.0, 200);
    state.watch.worker_failed("a test", "on purpose");
    let slow = state.db.call(|_| {
        std::thread::sleep(Duration::from_millis(40));
        Ok(())
    });
    let next = state.db.call(|_| Ok(()));
    let (a, b) = tokio::join!(slow, next);
    a.and(b).unwrap();

    let (_, now) = get(&app, "/api/admin/server", &avery).await;
    assert_eq!(grew(&now, "/refused_over_limit"), 1.0, "{now}");
    assert_eq!(grew(&now, "/errors"), 1.0, "{now}");
    assert_eq!(grew(&now, "/worker_errors"), 1.0, "{now}");
    assert_eq!(grew(&now, "/refused_busy"), 0.0, "{now}");
    assert!(grew(&now, "/requests") > 240.0, "{now}");
    let longest = |key: &str| now.pointer(key).unwrap().as_f64().unwrap();
    assert!(longest("/database/write/longest_run_ms") >= 40.0, "{now}");
    assert!(longest("/database/write/longest_wait_ms") >= 30.0, "{now}");
    assert_eq!(now.pointer("/database/write/waiting").unwrap(), 0, "{now}");
}
