//! Signing in under pressure: many guesses at once, from many places, and
//! what everyone else notices of it.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use dashboard_server::config::Config;
use dashboard_server::passwords::PasswordWork;
use dashboard_server::{AppState, router};
use serde_json::{Value, json};
use tower::ServiceExt;

const PW: &str = "a long enough password";
const OWNER: &str = "avery@studio.example";
const KIT: &str = "kit@studio.example";

fn state() -> AppState {
    let mut cfg = Config::for_tests();
    cfg.trust_proxy = true;
    AppState::new(cfg).unwrap()
}

/// Sends as the client at `from`, which our proxy reports.
async fn send(app: &Router, path: &str, from: &str, cookie: &str, body: Option<Value>) -> Response {
    let mut req = Request::builder()
        .method(if body.is_some() { "POST" } else { "GET" })
        .uri(path)
        .header("x-roma-request", "1")
        .header("x-forwarded-for", from)
        .header("content-type", "application/json")
        .header("cookie", cookie)
        .body(body.map_or(Body::empty(), |b| Body::from(b.to_string())))
        .unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 4000))));
    app.clone().oneshot(req).await.unwrap()
}

/// The cookies an answer sets, as the browser sends them back.
fn cookies(res: &Response) -> String {
    let set = res.headers().get_all("set-cookie").iter();
    let pairs = set.map(|c| c.to_str().unwrap().split(';').next().unwrap());
    pairs.collect::<Vec<_>>().join("; ")
}

/// Only the one that marks the browser, as after the session's end.
fn device(res: &Response) -> String {
    let all = cookies(res);
    let device = all.split("; ").find(|c| c.starts_with("roma_device="));
    device.expect("no device cookie").to_string()
}

async fn set_up(app: &Router) -> String {
    let body = json!({ "code": "test-setup-token-123456", "name": "Avery", "email": OWNER, "password": PW });
    let res = send(app, "/api/setup", "192.0.2.1", "", Some(body)).await;
    assert_eq!(res.status(), StatusCode::OK);
    cookies(&res)
}

async fn sign_in_with(app: &Router, from: &str, cookie: &str, password: &str) -> Response {
    let body = json!({ "email": OWNER, "password": password });
    send(app, "/api/auth/login", from, cookie, Some(body)).await
}

async fn sign_in(app: &Router, from: &str, password: &str) -> StatusCode {
    sign_in_with(app, from, "", password).await.status()
}

/// Uses up the account's tries from everywhere: 13 strangers.
async fn strangers(app: &Router) {
    for i in 0..13 * 8 {
        sign_in(
            app,
            &format!("198.51.100.{}", i / 8),
            &format!("wrong {i:03}"),
        )
        .await;
    }
    assert_eq!(sign_in(app, "203.0.113.77", PW).await, 429, "a new place");
}

/// A colleague, user 2, with the owner's password.
fn add_kit(state: &AppState) {
    let sql = "INSERT INTO users (email, name, role, password_hash, created_at)
               SELECT ?1, 'Kit', 'member', password_hash, created_at FROM users";
    state.db.with(|c| Ok(c.execute(sql, [KIT])?)).unwrap();
}

fn count(state: &AppState, sql: &str) -> i64 {
    let n = state.db.with(|c| Ok(c.query_row(sql, [], |r| r.get(0))?));
    n.unwrap()
}

async fn until_one_waits(work: &PasswordWork) {
    while work.waiting() == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn guesses_sent_at_once_get_no_more_tries_than_one_by_one() {
    let mut state = state();
    // Room for all, so only the count can stop them.
    state.passwords = Arc::new(PasswordWork::new(4, 1000, Duration::from_secs(60)));
    let app = router(state);
    set_up(&app).await;
    let guesses: Vec<_> = (0..60)
        .map(|i| {
            let app = app.clone();
            tokio::spawn(async move {
                sign_in(&app, "203.0.113.9", &format!("guess number {i:04}")).await
            })
        })
        .collect();
    let mut checked = 0;
    for g in guesses {
        match g.await.unwrap() {
            StatusCode::BAD_REQUEST => checked += 1,
            s => assert_eq!(s, StatusCode::TOO_MANY_REQUESTS),
        }
    }
    assert_eq!(checked, 8);
    // The guesser stays out, right password or not. The owner doesn't.
    assert_eq!(sign_in(&app, "203.0.113.9", PW).await, 429);
    assert_eq!(sign_in(&app, "192.0.2.55:41234", PW).await, 200);
}

#[tokio::test]
async fn while_passwords_are_checked_everyone_else_carries_on() {
    let mut state = state();
    let app = router(state.clone());
    let owner = set_up(&app).await;
    // No slot ever comes free.
    let work = Arc::new(PasswordWork::new(0, 8, Duration::from_millis(300)));
    state.passwords = work.clone();
    let app = router(state);
    let waiting = {
        let app = app.clone();
        tokio::spawn(async move {
            let body = json!({ "email": OWNER, "password": PW });
            send(&app, "/api/auth/login", "203.0.113.9", "", Some(body)).await
        })
    };
    until_one_waits(&work).await;
    let me = send(&app, "/api/auth/me", "192.0.2.1", &owner, None).await;
    assert_eq!(me.status(), StatusCode::OK);
    assert_eq!(work.waiting(), 1, "it waited for the password check");
    let res = waiting.await.unwrap();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(res.headers()["retry-after"], "2");
    // A password nobody looked at isn't a wrong one.
    for _ in 0..12 {
        assert_eq!(sign_in(&app, "203.0.113.9", PW).await, 503);
    }
}

#[tokio::test]
async fn a_stolen_session_is_no_way_to_guess_the_password() {
    let app = router(state());
    let owner = set_up(&app).await;
    let change = async |from: &str, current: &str| {
        let body = json!({ "current": current, "new": "another long password" });
        send(&app, "/api/me/password", from, &owner, Some(body))
            .await
            .status()
    };
    for i in 0..8 {
        // Moving to another address doesn't help.
        let from = format!("198.51.100.{i}");
        assert_eq!(change(&from, "not the password").await, 400);
    }
    assert_eq!(change("192.0.2.1", PW).await, 429);
    assert_eq!(sign_in(&app, "192.0.2.1", PW).await, 200);
}

/// The password that was checked is the one that counts, not one that was
/// replaced, or an account that was closed, while the check ran.
#[tokio::test]
async fn a_change_during_the_check_wins() {
    for sql in [
        "UPDATE users SET password_hash = 'x'",
        "UPDATE users SET disabled = 1",
    ] {
        let mut state = state();
        let app = router(state.clone());
        set_up(&app).await;
        let work = Arc::new(PasswordWork::new(1, 8, Duration::from_secs(20)));
        state.passwords = work.clone();
        let app = router(state.clone());
        let busy = work.slots.clone().acquire_owned().await.unwrap();
        let login = tokio::spawn(async move { sign_in(&app, "192.0.2.1", PW).await });
        until_one_waits(&work).await; // it has read the old password by now
        state.db.with(|c| Ok(c.execute(sql, [])?)).unwrap();
        drop(busy);
        assert_eq!(login.await.unwrap(), StatusCode::BAD_REQUEST, "{sql}");
    }
}

/// A new password doesn't replace one that was set while it was checked.
#[tokio::test]
async fn a_newer_password_is_not_replaced() {
    let mut state = state();
    let owner = set_up(&router(state.clone())).await;
    let work = Arc::new(PasswordWork::new(1, 8, Duration::from_secs(20)));
    state.passwords = work.clone();
    let app = router(state.clone());
    let busy = work.slots.clone().acquire_owned().await.unwrap();
    let change = tokio::spawn(async move {
        let body = json!({ "current": PW, "new": "another long password" });
        send(&app, "/api/me/password", "192.0.2.1", &owner, Some(body))
            .await
            .status()
    });
    until_one_waits(&work).await;
    let sql = "UPDATE users SET password_hash = 'newer'";
    state.db.with(|c| Ok(c.execute(sql, [])?)).unwrap();
    drop(busy);
    assert_eq!(change.await.unwrap(), StatusCode::BAD_REQUEST);
    let kept: String = state
        .db
        .with(|c| Ok(c.query_row("SELECT password_hash FROM users", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(kept, "newer");
}

#[tokio::test]
async fn right_passwords_are_not_counted() {
    let mut state = state();
    let app = router(state.clone());
    let mut owner = set_up(&app).await;
    for i in 0..12 {
        assert_eq!(sign_in(&app, "203.0.113.9", PW).await, 200, "{i}");
    }
    // Being told "busy" isn't a wrong password either.
    state.passwords = Arc::new(PasswordWork::new(0, 8, Duration::from_millis(5)));
    let busy = router(state.clone());
    for (app, expected, times) in [(&busy, 503, 12), (&app, 200, 12)] {
        for i in 0..times {
            let body = json!({ "current": PW, "new": PW });
            let res = send(app, "/api/me/password", "192.0.2.1", &owner, Some(body)).await;
            assert_eq!(res.status(), expected, "{i}");
            if expected == 200 {
                owner = cookies(&res);
            }
        }
    }
}

/// Strangers can use up an account's tries. Not where its owner signed in,
/// by any of the ways in, also after a restart.
#[tokio::test]
async fn the_owner_gets_in_whatever_strangers_do() {
    let dir = std::env::temp_dir().join(format!("dash-known-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::for_tests();
    cfg.trust_proxy = true;
    cfg.database_path = dir.join("t.sqlite3");
    let start = || {
        let state = AppState::new(cfg.clone()).unwrap();
        (router(state.clone()), state)
    };
    let (app, state) = start();
    let made = json!({ "code": "test-setup-token-123456", "name": "Avery", "email": OWNER, "password": PW });
    let res = send(&app, "/api/setup", "192.0.2.1", "", Some(made)).await;
    let laptop = device(&res);
    strangers(&app).await;
    // Setting the account up made both known.
    assert_eq!(sign_in(&app, "192.0.2.1", PW).await, 200, "its network");
    let away = sign_in_with(&app, "203.0.113.50", &laptop, PW).await;
    assert_eq!(away.status(), 200, "its browser, elsewhere");
    assert_eq!(device(&away), laptop, "the same cookie, for longer");
    drop((app, state));

    let (app, state) = start(); // as with every update
    strangers(&app).await;
    assert_eq!(sign_in(&app, "192.0.2.1", PW).await, 200);
    assert_eq!(
        sign_in(&app, "203.0.113.50", PW).await,
        200,
        "signed in there"
    );
    let away = sign_in_with(&app, "203.0.113.51", &laptop, PW).await;
    assert_eq!(away.status(), 200);
    // The browser has its own count: strict, and nobody else's.
    for _ in 0..8 {
        let res = sign_in_with(&app, "203.0.113.51", &laptop, "wrong").await;
        assert_eq!(res.status(), 400);
    }
    let res = sign_in_with(&app, "203.0.113.51", &laptop, PW).await;
    assert_eq!(res.status(), 429);
    // The database holds neither the cookie nor the address.
    let places: Vec<String> = state
        .db
        .with(|c| {
            let mut stmt = c.prepare("SELECT place FROM known_places")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .unwrap();
    assert_eq!(places.len(), 7, "four browsers, three networks");
    assert!(places.iter().all(|p| p.len() == 64), "{places:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Known is for a while, and ends with everything else when the account is
/// taken back: a new password, a reset, signing out everywhere.
#[tokio::test]
async fn known_places_are_forgotten() {
    let state = state();
    let app = router(state.clone());
    let home = "192.0.2.1";
    let sql = |sql: &str| state.db.with(|c| Ok(c.execute_batch(sql)?)).unwrap();
    let owner = set_up(&app).await;
    let laptop = owner.split("; ").last().unwrap().to_string();
    let new = json!({ "current": PW, "new": PW });
    let res = send(&app, "/api/me/password", home, &owner, Some(new)).await;
    let (owner, replaced) = (cookies(&res), device(&res));
    assert_ne!(laptop, replaced);
    strangers(&app).await;
    // Each time from another network, since getting in makes one known.
    let next = std::cell::Cell::new(100);
    let known = async |cookie: &str| {
        next.set(next.get() + 1);
        let from = format!("203.0.113.{}", next.get());
        sign_in_with(&app, &from, cookie, PW).await.status()
    };
    assert_eq!(known(&laptop).await, 429, "from before the new password");
    assert_eq!(known(&replaced).await, 200);

    let res = send(
        &app,
        "/api/users/1/reset-link",
        home,
        &owner,
        Some(json!({})),
    )
    .await;
    assert_eq!(res.status(), 200);
    let bytes = http_body_util::BodyExt::collect(res.into_body()).await;
    let link: Value = serde_json::from_slice(&bytes.unwrap().to_bytes()).unwrap();
    let token = link["url"].as_str().unwrap().rsplit(['/', '#', '=']).next();
    let accept = json!({ "token": token, "password": PW });
    let res = send(&app, "/api/invites/accept", home, "", Some(accept)).await;
    assert_eq!(res.status(), 200);
    let (owner, after_reset) = (cookies(&res), device(&res));
    assert_eq!(known(&replaced).await, 429, "from before the reset");
    assert_eq!(known(&after_reset).await, 200);

    sql("UPDATE known_places SET expires_at = '2026-01-01T00:00:00Z'");
    assert_eq!(known(&after_reset).await, 429, "out of date");
    assert_eq!(sign_in(&app, home, PW).await, 429, "out of date");
    sql("UPDATE known_places SET expires_at = '2999-01-01T00:00:00Z'");
    assert_eq!(sign_in(&app, home, PW).await, 200);
    let res = send(
        &app,
        "/api/me/sign-out-everywhere",
        home,
        &owner,
        Some(json!({})),
    )
    .await;
    assert_eq!(res.status(), 200);
    assert!(cookies(&res).contains("roma_device="), "taken back");
    assert_eq!(known(&after_reset).await, 429);
    assert_eq!(sign_in(&app, home, PW).await, 429);
}

/// A stranger's flood can't keep the places where hashes wait.
#[tokio::test]
async fn a_known_browser_finds_room_when_strangers_fill_the_queue() {
    let mut state = state();
    let owner = set_up(&router(state.clone())).await;
    let work = Arc::new(PasswordWork::new(1, 4, Duration::from_secs(20)));
    state.passwords = work.clone();
    let app = router(state);
    let busy = work.slots.clone().acquire_owned().await.unwrap();
    let ask = |from: String, cookie: String, password: &'static str| {
        let app = app.clone();
        tokio::spawn(async move { sign_in_with(&app, &from, &cookie, password).await.status() })
    };
    let flood: Vec<_> = (0..4)
        .map(|i| ask(format!("198.51.100.{i}"), String::new(), "wrong"))
        .collect();
    while work.waiting() < 4 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // Asking while it is full counts for the network, so it ends.
    let mut answers = vec![];
    for _ in 0..30 {
        answers.push(sign_in(&app, "198.51.100.9", "wrong").await);
    }
    assert_eq!(answers.iter().filter(|s| **s == 503).count(), 20);
    assert_eq!(answers.last().unwrap(), &StatusCode::TOO_MANY_REQUESTS);
    let known = ask("203.0.113.1".into(), owner, PW);
    while work.waiting() < 5 {
        assert!(!known.is_finished(), "{:?}", known.await);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    drop(busy);
    assert_eq!(known.await.unwrap(), StatusCode::OK);
    for f in flood {
        assert_eq!(f.await.unwrap(), StatusCode::BAD_REQUEST);
    }
}

/// Everyone's browser is known for its own account only. For a colleague's it
/// is one more stranger, or each one held would be eight more guesses.
#[tokio::test]
async fn a_colleagues_browser_gets_no_count_of_its_own() {
    let state = state();
    let app = router(state.clone());
    set_up(&app).await;
    add_kit(&state);
    let mut own = vec![];
    for i in 0..30 {
        let body = json!({ "email": KIT, "password": PW });
        let from = format!("198.51.100.{i}");
        let res = send(&app, "/api/auth/login", &from, "", Some(body)).await;
        assert_eq!(res.status(), 200);
        own.push(device(&res));
    }
    let mut checked = 0;
    for browser in &own {
        for _ in 0..8 {
            let res = sign_in_with(&app, "203.0.113.9", browser, "wrong").await;
            checked += u32::from(res.status() == 400);
        }
    }
    assert_eq!(checked, 8, "one stranger's share");
}

/// A new password waits its turn to be hashed. An account that was closed, or
/// signed out everywhere, in the meantime stays that way.
#[tokio::test]
async fn closing_an_account_wins_over_a_password_change() {
    for sql in [
        "UPDATE users SET disabled = 1",
        "DELETE FROM sessions; DELETE FROM known_places",
    ] {
        let mut state = state();
        let owner = set_up(&router(state.clone())).await;
        let work = Arc::new(PasswordWork::new(1, 8, Duration::from_secs(20)));
        state.passwords = work.clone();
        let app = router(state.clone());
        let busy = work.slots.clone().acquire_owned().await.unwrap();
        let change = tokio::spawn(async move {
            let body = json!({ "current": PW, "new": "another long password" });
            send(&app, "/api/me/password", "192.0.2.1", &owner, Some(body)).await
        });
        until_one_waits(&work).await;
        let before = "CREATE TABLE before AS SELECT password_hash FROM users";
        state
            .db
            .with(|c| Ok(c.execute_batch(&format!("{before}; {sql}"))?))
            .unwrap();
        drop(busy);
        let res = change.await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{sql}");
        assert_eq!(cookies(&res), "", "{sql}");
        let same = "SELECT COUNT(*) FROM users JOIN before USING (password_hash)";
        assert_eq!(count(&state, same), 1, "the old password stays: {sql}");
        let new = "SELECT COUNT(*) FROM activity WHERE action = 'account.password'";
        assert_eq!(count(&state, new), 0, "{sql}");
    }
}

/// The same for a reset link that was opened just before.
#[tokio::test]
async fn closing_an_account_wins_over_a_reset() {
    let mut state = state();
    let owner = set_up(&router(state.clone())).await;
    add_kit(&state);
    let work = Arc::new(PasswordWork::new(1, 8, Duration::from_secs(20)));
    state.passwords = work.clone();
    let app = router(state.clone());
    let path = "/api/users/2/reset-link";
    let res = send(&app, path, "192.0.2.1", &owner, Some(json!({}))).await;
    assert_eq!(res.status(), 200);
    let bytes = http_body_util::BodyExt::collect(res.into_body()).await;
    let link: Value = serde_json::from_slice(&bytes.unwrap().to_bytes()).unwrap();
    let token = link["url"].as_str().unwrap().rsplit(['/', '#', '=']).next();
    let accept = json!({ "token": token, "password": "another long password" });
    let busy = work.slots.clone().acquire_owned().await.unwrap();
    let reset = tokio::spawn(async move {
        send(&app, "/api/invites/accept", "192.0.2.7", "", Some(accept)).await
    });
    until_one_waits(&work).await;
    let sql = "UPDATE users SET disabled = 1 WHERE id = 2";
    state.db.with(|c| Ok(c.execute(sql, [])?)).unwrap();
    drop(busy);
    let res = reset.await.unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let left = "SELECT (SELECT COUNT(*) FROM sessions WHERE user_id = 2)
                     + (SELECT COUNT(*) FROM known_places WHERE user_id = 2)";
    assert_eq!(count(&state, left), 0);
}

/// Someone who left and comes back starts as a stranger everywhere.
#[tokio::test]
async fn deactivating_forgets_places() {
    let state = state();
    let app = router(state.clone());
    let owner = set_up(&app).await;
    add_kit(&state);
    let body = json!({ "email": KIT, "password": PW });
    let res = send(&app, "/api/auth/login", "198.51.100.1", "", Some(body)).await;
    assert_eq!(res.status(), 200);
    let places = "SELECT COUNT(*) FROM known_places WHERE user_id = 2";
    assert_eq!(count(&state, places), 2, "a browser and a network");
    let put = Request::put("/api/users/2")
        .header("x-roma-request", "1")
        .header("content-type", "application/json")
        .header("cookie", &owner)
        .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 4000))))
        .body(Body::from(
            json!({ "name": "Kit", "role": "member", "disabled": true }).to_string(),
        ))
        .unwrap();
    let res = app.clone().oneshot(put).await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(count(&state, places), 0);
    let owners = "SELECT COUNT(*) FROM known_places WHERE user_id = 1";
    assert_eq!(count(&state, owners), 2, "nobody else's");
}
