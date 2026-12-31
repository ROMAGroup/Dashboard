//! A change and its line in the history are kept together or not at all.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use dashboard_server::config::Config;
use dashboard_server::{AppState, router};
use http_body_util::BodyExt;
use rusqlite::types::Value as Sql;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn send(app: &Router, cookie: &mut String, ask: &(&str, &str, Value)) -> (u16, Value) {
    let (method, path, body) = ask;
    let mut req = Request::builder()
        .method(*method)
        .uri(*path)
        .header("x-roma-request", "1")
        .header("content-type", "application/json")
        .header("cookie", cookie.as_str())
        .body(Body::from(body.to_string()))
        .unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 4000))));
    let res = app.clone().oneshot(req).await.unwrap();
    if let Some(set) = res.headers().get("set-cookie") {
        let set = set.to_str().unwrap();
        *cookie = set.split(';').next().unwrap().to_string();
    }
    let status = res.status().as_u16();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

/// Every row of every table.
fn all(state: &AppState) -> Vec<(String, Vec<Vec<Sql>>)> {
    let read = |c: &mut rusqlite::Connection| {
        let names = "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name";
        let mut stmt = c.prepare(names)?;
        let names: Vec<String> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut out = vec![];
        for name in names {
            let mut stmt = c.prepare(&format!("SELECT * FROM \"{name}\""))?;
            let n = stmt.column_count();
            let rows = stmt.query_map([], |r| (0..n).map(|i| r.get(i)).collect())?;
            out.push((name, rows.collect::<Result<_, _>>()?));
        }
        Ok(out)
    };
    state.db.with(read).unwrap()
}

/// Tries each change with a history that takes no more rows, when nothing of
/// it may stay, and then for real, when something must: one that only saves
/// what is already there would pass either way.
async fn try_all(state: &AppState, app: &Router, cookie: &mut String, changes: &[Change]) {
    let sql = |sql: &'static str| state.db.with(|c| Ok(c.execute_batch(sql)?)).unwrap();
    for change in changes {
        let name = format!("{} {}", change.0, change.1);
        sql(
            "CREATE TRIGGER no_log BEFORE INSERT ON activity BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        );
        let before = all(state);
        let (status, _) = send(app, cookie, change).await;
        assert!(status >= 400, "{name} said {status}");
        assert_eq!(all(state), before, "{name} was kept");
        sql("DROP TRIGGER no_log");
        let (status, answer) = send(app, cookie, change).await;
        assert_eq!(status, 200, "{name}: {answer}");
        // An export changes only the history, which is all it has to keep.
        let looked_at = |mut rows: Vec<(String, Vec<Vec<Sql>>)>| {
            rows.retain(|(table, _)| change.0 == "GET" || table != "activity");
            rows
        };
        assert_ne!(
            looked_at(all(state)),
            looked_at(before),
            "{name} changes nothing"
        );
    }
}

type Change = (&'static str, &'static str, Value);

#[tokio::test]
async fn a_change_whose_history_row_fails_is_not_kept() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let mut cookie = String::new();
    let pw = "a long enough password";
    let setup = json!({ "code": "test-setup-token-123456", "name": "Avery",
        "email": "avery@studio.example", "password": pw });
    let (status, _) = send(&app, &mut cookie, &("POST", "/api/setup", setup)).await;
    assert_eq!(status, 200);
    let small = include_str!("small_numbers.sql");
    state.db.with(|c| Ok(c.execute_batch(small)?)).unwrap();
    let person = "INSERT INTO users (email, name, role, password_hash, created_at)
                  VALUES ('kit@studio.example', 'Kit', 'member', 'x', '2026-01-01T00:00:00Z')";
    state.db.with(|c| Ok(c.execute(person, [])?)).unwrap();

    let team = json!({ "name": "Art", "kind": "team" });
    let info =
        json!({ "name": "Tool", "fields": [{ "key": "url", "label": "Link", "type": "url" }] });
    let project = json!({ "slug": "engine", "name": "Engine", "visibility": "studio" });
    let note = json!({ "kind": "note", "title": "Plan" });
    let role = json!({ "name": "Tester", "permissions": [] });
    let seat = json!({ "name": "Art lead", "permissions": [] });
    let body = json!({ "name": "Board", "kind": "board" });
    let member = json!({ "user_id": 2, "role": "lead" });
    let none = || json!({});
    // Each works on what the ones before it made.
    let changes = [
        ("POST", "/api/teams", team),
        (
            "PUT",
            "/api/teams/1",
            json!({ "name": "Art and sound", "kind": "team" }),
        ),
        ("PUT", "/api/teams/1/members", member),
        ("DELETE", "/api/teams/1/members/2", none()),
        ("DELETE", "/api/teams/1", none()),
        ("POST", "/api/info-types", info),
        (
            "PUT",
            "/api/info-types/1",
            json!({ "name": "Tools", "fields": [] }),
        ),
        ("DELETE", "/api/info-types/1", none()),
        ("POST", "/api/invites", json!({ "role": "member" })),
        ("DELETE", "/api/invites/1", none()),
        ("POST", "/api/users/2/reset-link", none()),
        (
            "PUT",
            "/api/users/2",
            json!({ "name": "Kit", "title": "", "role": "viewer", "disabled": false }),
        ),
        ("POST", "/api/roles", role),
        (
            "PUT",
            "/api/roles/tester",
            json!({ "name": "Player", "permissions": [] }),
        ),
        ("DELETE", "/api/roles/tester", none()),
        ("POST", "/api/bodies", body),
        (
            "PUT",
            "/api/bodies/1",
            json!({ "name": "Council", "kind": "board" }),
        ),
        ("POST", "/api/positions", seat),
        (
            "PUT",
            "/api/positions/art-lead",
            json!({ "name": "Head of art", "permissions": [] }),
        ),
        (
            "POST",
            "/api/positions/art-lead/terms",
            json!({ "user_id": 2 }),
        ),
        ("POST", "/api/positions/art-lead/terms/1/end", none()),
        ("POST", "/api/projects", project),
        (
            "PUT",
            "/api/projects/engine",
            json!({ "name": "Core", "visibility": "studio" }),
        ),
        (
            "POST",
            "/api/projects/engine/tokens",
            json!({ "name": "ci", "scope": "read" }),
        ),
        ("DELETE", "/api/projects/engine/tokens/1", none()),
        ("POST", "/api/projects/engine/badge-key", none()),
        ("DELETE", "/api/projects/engine/badge-key", none()),
    ];
    try_all(&state, &app, &mut cookie, &changes).await;
    // As the first report from its repository does.
    let linked = "UPDATE projects SET repo_id = 5";
    state.db.with(|c| Ok(c.execute(linked, [])?)).unwrap();
    let changes = [
        ("POST", "/api/projects/engine/relink", none()),
        ("DELETE", "/api/projects/engine", none()),
        ("POST", "/api/entries", note),
        ("PUT", "/api/entries/1", json!({ "title": "Plan B" })),
        ("POST", "/api/entries/1/comments", json!({ "body": "Yes" })),
        ("DELETE", "/api/comments/1", none()),
        ("DELETE", "/api/entries/1", none()),
        ("POST", "/api/entries/1/restore", none()),
        (
            "POST",
            "/api/entries",
            json!({ "kind": "monitor", "title": "Players" }),
        ),
        ("POST", "/api/entries/2/readings", json!({ "value": 5 })),
        ("DELETE", "/api/readings/1", none()),
        ("DELETE", "/api/entries/2", none()),
        ("POST", "/api/entries/2/purge", none()),
        (
            "POST",
            "/api/me/password",
            json!({ "current": pw, "new": "another long password" }),
        ),
        ("POST", "/api/me/calendar-feed", none()),
        ("DELETE", "/api/me/calendar-feed", none()),
        ("GET", "/api/admin/export", none()),
        (
            "POST",
            "/api/auth/login",
            json!({ "email": "avery@studio.example", "password": "another long password" }),
        ),
        ("POST", "/api/me/sign-out-everywhere", none()),
    ];
    try_all(&state, &app, &mut cookie, &changes).await;
}

/// The same for what bodies decide, for seats, and for joining.
#[tokio::test]
async fn votes_seats_and_joining_are_whole_too() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let mut cookie = String::new();
    let pw = "a long enough password";
    let setup = json!({ "code": "test-setup-token-123456", "name": "Avery",
        "email": "avery@studio.example", "password": pw });
    let mut done = vec![("POST", "/api/setup", setup)];
    let body = json!({ "name": "Board", "kind": "board" });
    let seat = json!({ "name": "Seat", "permissions": [], "body_id": 1 });
    let empty = json!({ "name": "Empty", "permissions": [] });
    let motion = |open: bool| json!({ "body_id": 1, "title": "Tea", "kind": "general", "visibility": "studio", "open": open });
    done.extend([
        ("POST", "/api/bodies", body),
        ("POST", "/api/positions", seat),
        ("POST", "/api/positions/seat/terms", json!({ "user_id": 1 })),
        ("POST", "/api/positions", empty),
        // A draft is nobody else's business yet: no history row.
        ("POST", "/api/motions", motion(false)),
    ]);
    for d in &done {
        let (status, answer) = send(&app, &mut cookie, d).await;
        assert_eq!(status, 200, "{}: {answer}", d.1);
    }
    let invite = ("POST", "/api/invites", json!({ "role": "member" }));
    let (_, invite) = send(&app, &mut cookie, &invite).await;
    let token = invite["url"].as_str().unwrap().rsplit('#').next().unwrap();
    let join =
        json!({ "token": token, "name": "Kit", "email": "kit@studio.example", "password": pw });
    let none = || json!({});
    let changes = [
        ("POST", "/api/motions", motion(true)),
        ("POST", "/api/motions/2/withdraw", none()),
        ("POST", "/api/motions/1/open", none()),
        // The only vote there is, so it also decides.
        ("POST", "/api/motions/1/vote", json!({ "choice": "yes" })),
        (
            "POST",
            "/api/positions/empty/archive",
            json!({ "archived": true }),
        ),
        (
            "POST",
            "/api/positions/empty/archive",
            json!({ "archived": false }),
        ),
        ("POST", "/api/invites/accept", join),
    ];
    try_all(&state, &app, &mut cookie, &changes).await;
}
