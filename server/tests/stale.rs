//! Saving an old copy of something is refused, never quietly kept over the
//! newer one.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use dashboard_server::config::Config;
use dashboard_server::{AppState, router};
use http_body_util::BodyExt;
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

async fn studio() -> (AppState, Router, String) {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let mut cookie = String::new();
    let setup = json!({ "code": "test-setup-token-123456", "name": "Avery",
        "email": "avery@studio.example", "password": "a long enough password" });
    let (status, _) = send(&app, &mut cookie, &("POST", "/api/setup", setup)).await;
    assert_eq!(status, 200);
    (state, app, cookie)
}

/// The thing whose `key` is `id`, from a list, a page of lists or its own page.
fn pick(v: &Value, key: &str, id: &Value) -> Option<Value> {
    match v {
        Value::Array(all) => all.iter().find(|x| x[key] == *id).cloned(),
        one if one.get("version").is_some() => Some(one.clone()),
        Value::Object(lists) => lists.values().find_map(|l| pick(l, key, id)),
        _ => None,
    }
}

#[tokio::test]
async fn a_save_over_a_change_the_editor_never_saw_is_refused() {
    let (state, app, mut cookie) = studio().await;
    let person = "INSERT INTO users (email, name, role, password_hash, created_at)
                  VALUES ('kit@studio.example', 'Kit', 'member', 'x', '2026-01-01T00:00:00Z')";
    state.db.with(|c| Ok(c.execute(person, [])?)).unwrap();
    // Made at, saved at, read at, found by, and what it says.
    let things = [
        (
            "/api/teams",
            "/api/teams/1",
            "/api/teams",
            ("id", json!(1)),
            json!({ "name": "Art", "kind": "team", "description": "" }),
        ),
        (
            "/api/info-types",
            "/api/info-types/1",
            "/api/info-types",
            ("id", json!(1)),
            json!({ "name": "Tool", "description": "", "fields": [{ "key": "url", "label": "Link", "type": "url" }] }),
        ),
        (
            "/api/roles",
            "/api/roles/tester",
            "/api/roles",
            ("key", json!("tester")),
            json!({ "name": "Tester", "description": "", "permissions": [] }),
        ),
        (
            "/api/bodies",
            "/api/bodies/1",
            "/api/bodies",
            ("id", json!(1)),
            json!({ "name": "Board", "kind": "board", "description": "" }),
        ),
        (
            "/api/positions",
            "/api/positions/art-lead",
            "/api/positions",
            ("key", json!("art-lead")),
            json!({ "name": "Art lead", "description": "", "permissions": [] }),
        ),
        (
            "/api/projects",
            "/api/projects/engine",
            "/api/projects/engine/settings",
            ("id", json!(1)),
            json!({ "slug": "engine", "name": "Engine", "description": "", "visibility": "studio" }),
        ),
        (
            "",
            "/api/users/2",
            "/api/users",
            ("id", json!(2)),
            json!({ "name": "Kit", "title": "", "role": "member", "disabled": false }),
        ),
        (
            "/api/entries",
            "/api/entries/1",
            "/api/entries",
            ("id", json!(1)),
            json!({ "kind": "note", "title": "Plan", "body": "" }),
        ),
    ];
    for (made, saved, read, (key, id), thing) in things {
        if !made.is_empty() {
            let (status, v) = send(&app, &mut cookie, &("POST", made, thing.clone())).await;
            assert_eq!(status, 200, "{made}: {v}");
        }
        let text = ["description", "title", "body"]
            .into_iter()
            .rfind(|f| thing.get(f).is_some())
            .unwrap();
        let with = |words: &str, version: Option<&Value>| {
            let mut t = thing.clone();
            t[text] = json!(words);
            if let Some(v) = version {
                t["expected_version"] = v.clone();
            }
            t
        };
        let (_, before) = send(&app, &mut cookie, &("GET", read, json!({}))).await;
        let opened = pick(&before, key, &id).unwrap()["version"].clone();
        assert!(opened.is_i64(), "{read} has no version");

        // Two people opened it, within the same second. One saves.
        let first = ("PUT", saved, with("First", Some(&opened)));
        let (status, v) = send(&app, &mut cookie, &first).await;
        assert_eq!(status, 200, "{saved}: {v}");
        let second = ("PUT", saved, with("Second", Some(&opened)));
        let (status, v) = send(&app, &mut cookie, &second).await;
        assert_eq!(status, 409, "{saved}");
        assert!(
            v["error"].as_str().unwrap().contains("changed this while"),
            "{v}"
        );

        let (_, after) = send(&app, &mut cookie, &("GET", read, json!({}))).await;
        let now = pick(&after, key, &id).unwrap();
        assert_eq!(now[text], "First", "{saved}");
        // Having read the newer one, or never asked, the save goes through.
        let third = ("PUT", saved, with("Third", Some(&now["version"])));
        let (status, v) = send(&app, &mut cookie, &third).await;
        assert_eq!(status, 200, "{saved}: {v}");
        // Whoever saved can save again without reading it back.
        let again = ("PUT", saved, with("Again", Some(&v["version"])));
        assert_eq!(send(&app, &mut cookie, &again).await.0, 200, "{saved}");
        let old_script = ("PUT", saved, with("Script", None));
        assert_eq!(send(&app, &mut cookie, &old_script).await.0, 200, "{saved}");
    }
}

/// A tab opened before the update still sends the time it read.
#[tokio::test]
async fn an_older_tab_is_refused_within_the_same_second_too() {
    let (_, app, mut cookie) = studio().await;
    let note = json!({ "kind": "note", "title": "Plan" });
    let (_, e) = send(&app, &mut cookie, &("POST", "/api/entries", note)).await;
    let mut refused = 0;
    for i in 0..20 {
        let read = ("GET", "/api/entries/1", json!({}));
        let (_, v) = send(&app, &mut cookie, &read).await;
        let seen = v["entry"]["updated_at"].clone();
        for who in ["Jun", "Avery"] {
            let edit = json!({ "title": format!("{who} {i}"), "expected_updated_at": seen });
            let (status, _) = send(&app, &mut cookie, &("PUT", "/api/entries/1", edit)).await;
            assert!(who == "Avery" || status == 200);
            refused += i32::from(status == 409);
        }
    }
    assert_eq!(refused, 20, "{e}");
}

/// Whatever else happens to the entry, within one second: the time that tab
/// read doesn't come back.
#[tokio::test]
async fn an_entrys_time_of_change_never_repeats() {
    let (_, app, mut cookie) = studio().await;
    let note = json!({ "kind": "monitor", "title": "Players" });
    let (_, made) = send(&app, &mut cookie, &("POST", "/api/entries", note)).await;
    let mut times = vec![made["updated_at"].clone()];
    for _ in 0..2 {
        for (method, path, body) in [
            ("PUT", "/api/entries/1", json!({ "title": "Jun's" })),
            ("POST", "/api/entries/1/readings", json!({ "value": 5 })),
            ("DELETE", "/api/entries/1", json!({})),
            ("POST", "/api/entries/1/restore", json!({})),
        ] {
            let (status, e) = send(&app, &mut cookie, &(method, path, body)).await;
            assert_eq!(status, 200, "{method} {path}: {e}");
            times.push(e["updated_at"].clone());
        }
    }
    let rising = times.is_sorted_by(|a, b| a.as_str().unwrap() < b.as_str().unwrap());
    assert!(rising, "{times:?}");
    let old_tab = json!({ "title": "Over it", "expected_updated_at": times[0] });
    let (status, _) = send(&app, &mut cookie, &("PUT", "/api/entries/1", old_tab)).await;
    assert_eq!(status, 409);
}

/// Your own page writes the same name and title as Settings > People.
#[tokio::test]
async fn my_own_page_does_not_save_over_a_newer_name() {
    let (_, app, mut cookie) = studio().await;
    let me = ("GET", "/api/auth/me", json!({}));
    let opened = send(&app, &mut cookie, &me).await.1["version"].clone();
    let mine = |name: &str, version: &Value| {
        let me = json!({ "name": name, "title": "", "expected_version": version });
        ("PUT", "/api/me", me)
    };
    let admin = json!({ "name": "Avery Stone", "title": "Lead", "role": "admin", "disabled": false, "expected_version": opened });
    let admin = ("PUT", "/api/users/1", admin);
    assert_eq!(send(&app, &mut cookie, &admin).await.0, 200);
    let stale = send(&app, &mut cookie, &mine("Avery", &opened)).await;
    assert_eq!(stale.0, 409, "{}", stale.1);
    let (_, now) = send(&app, &mut cookie, &me).await;
    assert_eq!(now["name"], "Avery Stone");
    let (status, saved) = send(&app, &mut cookie, &mine("Avery", &now["version"])).await;
    assert_eq!(status, 200, "{saved}");
    let again = send(&app, &mut cookie, &mine("Avery S.", &saved["version"])).await;
    assert_eq!(again.0, 200);
    // A page from before the update sends none.
    let old_page = ("PUT", "/api/me", json!({ "name": "Avery", "title": "" }));
    assert_eq!(send(&app, &mut cookie, &old_page).await.0, 200);
}

/// Archiving, a vote that changes a rule, a sync from Google: whatever the
/// way in, a changed thing isn't the one the editor opened.
#[tokio::test]
async fn a_change_made_without_the_form_counts_too() {
    let (state, app, mut cookie) = studio().await;
    let make = |c: &mut rusqlite::Connection| {
        c.execute_batch(
            "INSERT INTO teams (name, kind, created_at) VALUES ('Art', 'team', '');
             INSERT INTO bodies (name, kind, created_at) VALUES ('Board', 'board', '');",
        )?;
        Ok(())
    };
    state.db.with(make).unwrap();
    let project = json!({ "slug": "engine", "name": "Engine", "visibility": "studio" });
    send(&app, &mut cookie, &("POST", "/api/projects", project)).await;
    for (table, change) in [
        ("teams", "followed_tags = '[\"art\"]'"),
        ("roles", "permissions = '[]'"),
        ("users", "role = 'admin'"),
        ("bodies", "archived = 1"),
        ("projects", "archived_at = 'x'"),
        ("projects", "policy = '{}'"),
    ] {
        let versions = |c: &mut rusqlite::Connection| {
            let all: Vec<i64> = c
                .prepare(&format!("SELECT version FROM {table} ORDER BY rowid"))?
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            Ok(all)
        };
        let before = state.db.with(versions).unwrap();
        assert!(!before.is_empty(), "{table}");
        let edit = format!("UPDATE {table} SET {change}");
        state.db.with(|c| Ok(c.execute(&edit, [])?)).unwrap();
        let after = state.db.with(versions).unwrap();
        let want: Vec<i64> = before.iter().map(|v| v + 1).collect();
        assert_eq!(after, want, "{table}: {change}");
    }
    // Signing in isn't an edit.
    let seen = "UPDATE users SET last_login_at = 'x'";
    let read = |c: &mut rusqlite::Connection| {
        let v: i64 = c.query_row("SELECT version FROM users WHERE id = 1", [], |r| r.get(0))?;
        Ok(v)
    };
    let before = state.db.with(read).unwrap();
    state.db.with(|c| Ok(c.execute(seen, [])?)).unwrap();
    assert_eq!(state.db.with(read).unwrap(), before);
}
