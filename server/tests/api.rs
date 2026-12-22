//! End-to-end tests of the HTTP API against an in-memory database.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use dashboard_server::config::Config;
use dashboard_server::{AppState, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const SETUP: &str = "test-setup-token-123456";
const PW: &str = "a long enough password";

struct Res {
    status: StatusCode,
    body: Value,
    text: String,
    headers: axum::http::HeaderMap,
}

#[derive(Clone)]
struct Client {
    app: Router,
    cookie: Option<String>,
}

impl Client {
    fn new(app: &Router) -> Self {
        Client {
            app: app.clone(),
            cookie: None,
        }
    }

    async fn send(
        &mut self,
        method: &str,
        path: &str,
        body: Option<Value>,
        csrf: bool,
        origin: Option<&str>,
    ) -> Res {
        let mut b = Request::builder().method(method).uri(path);
        if csrf {
            b = b.header("x-roma-request", "1");
        }
        if let Some(o) = origin {
            b = b.header("origin", o);
        }
        if let Some(c) = &self.cookie {
            b = b.header("cookie", c);
        }
        let mut req = match body {
            Some(v) => b
                .header("content-type", "application/json")
                .body(Body::from(v.to_string()))
                .unwrap(),
            None => b.body(Body::empty()).unwrap(),
        };
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 9], 4000))));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        if let Some(sc) = headers.get("set-cookie").and_then(|v| v.to_str().ok()) {
            let pair = sc.split(';').next().unwrap().to_string();
            self.cookie = if pair.ends_with('=') {
                None
            } else {
                Some(pair)
            };
        }
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8_lossy(&bytes).to_string();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Res {
            status,
            body,
            text,
            headers,
        }
    }

    async fn get(&mut self, path: &str) -> Res {
        self.send("GET", path, None, false, None).await
    }
    async fn post(&mut self, path: &str, body: Value) -> Res {
        self.send("POST", path, Some(body), true, None).await
    }
    async fn put(&mut self, path: &str, body: Value) -> Res {
        self.send("PUT", path, Some(body), true, None).await
    }
    async fn delete(&mut self, path: &str) -> Res {
        self.send("DELETE", path, None, true, None).await
    }
}

fn app() -> Router {
    router(AppState::new(Config::for_tests()).unwrap())
}

async fn admin(app: &Router) -> Client {
    let mut c = Client::new(app);
    let r = c
        .post("/api/setup", json!({ "code": SETUP, "name": "Avery", "email": "avery@studio.example", "password": PW }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    c
}

async fn invite(admin: &mut Client, role: &str, name: &str, email: &str) -> Client {
    let r = admin
        .post("/api/invites", json!({ "role": role, "email": email }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let url = r.body["url"].as_str().unwrap();
    let token = url.split('#').nth(1).unwrap();
    let mut c = Client::new(&admin.app);
    let r = c
        .post(
            "/api/invites/accept",
            json!({ "token": token, "name": name, "password": PW }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    c
}

async fn me(c: &mut Client) -> Value {
    c.get("/api/auth/me").await.body
}

#[tokio::test]
async fn first_run_setup_needs_the_code_and_only_works_once() {
    let app = app();
    let mut c = Client::new(&app);
    assert_eq!(c.get("/api/meta").await.body["needs_setup"], true);
    let r = c
        .post("/api/setup", json!({ "code": "wrong-code-wrong", "name": "X", "email": "x@studio.example", "password": PW }))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = c
        .post(
            "/api/setup",
            json!({ "code": SETUP, "name": "X", "email": "x@studio.example", "password": "short" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let mut a = admin(&app).await;
    assert_eq!(me(&mut a).await["role"], "admin");
    assert_eq!(c.get("/api/meta").await.body["needs_setup"], false);
    let r = Client::new(&app)
        .post(
            "/api/setup",
            json!({ "code": SETUP, "name": "Y", "email": "y@studio.example", "password": PW }),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn everything_needs_a_session() {
    let app = app();
    let mut c = Client::new(&app);
    for path in [
        "/api/entries",
        "/api/users",
        "/api/teams",
        "/api/activity",
        "/api/auth/me",
        "/api/admin/export",
    ] {
        assert_eq!(c.get(path).await.status, StatusCode::UNAUTHORIZED, "{path}");
    }
}

#[tokio::test]
async fn writes_need_the_csrf_header_and_same_origin() {
    let app = app();
    let mut a = admin(&app).await;
    let body = json!({ "kind": "note", "title": "Hello" });
    let r = a
        .send("POST", "/api/entries", Some(body.clone()), false, None)
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = a
        .send(
            "POST",
            "/api/entries",
            Some(body.clone()),
            true,
            Some("https://evil.example"),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = a
        .send(
            "POST",
            "/api/entries",
            Some(body),
            true,
            Some("http://localhost:8080"),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

#[tokio::test]
async fn responses_carry_security_headers_and_cookie_flags() {
    let app = app();
    let mut c = Client::new(&app);
    let r = c
        .post(
            "/api/setup",
            json!({ "code": SETUP, "name": "A", "email": "a@studio.example", "password": PW }),
        )
        .await;
    let cookie = r.headers.get("set-cookie").unwrap().to_str().unwrap();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
    let r = c.get("/api/auth/me").await;
    let csp = r
        .headers
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("frame-ancestors 'none'") && csp.contains("script-src 'self'"));
    assert_eq!(r.headers.get("x-frame-options").unwrap(), "DENY");
    assert_eq!(r.headers.get("cache-control").unwrap(), "no-store");
}

#[tokio::test]
async fn login_logout_and_rate_limit() {
    let app = app();
    let mut a = admin(&app).await;
    a.post("/api/auth/logout", json!({})).await;
    assert_eq!(a.get("/api/auth/me").await.status, StatusCode::UNAUTHORIZED);

    let mut c = Client::new(&app);
    for _ in 0..8 {
        let r = c
            .post(
                "/api/auth/login",
                json!({ "email": "avery@studio.example", "password": "wrong password!!" }),
            )
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    let r = c
        .post(
            "/api/auth/login",
            json!({ "email": "avery@studio.example", "password": PW }),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::TOO_MANY_REQUESTS,
        "locked even with the right password"
    );

    let r = c
        .post(
            "/api/auth/login",
            json!({ "email": "nobody@studio.example", "password": PW }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn roles_limit_what_people_can_do() {
    let app = app();
    let mut a = admin(&app).await;
    let mut m = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let mut v = invite(&mut a, "viewer", "Remy", "remy@studio.example").await;

    let r = m
        .post(
            "/api/entries",
            json!({ "kind": "note", "title": "Member note" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let id = r.body["id"].as_i64().unwrap();
    assert_eq!(r.body["can_edit"], true);

    assert_eq!(
        v.post("/api/entries", json!({ "kind": "note", "title": "Nope" }))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let r = v.get(&format!("/api/entries/{id}")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["entry"]["can_edit"], false);
    assert_eq!(
        v.post(
            &format!("/api/entries/{id}/comments"),
            json!({ "body": "hi" })
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );

    // Admin-only endpoints.
    for (method, path) in [
        ("POST", "/api/invites"),
        ("POST", "/api/teams"),
        ("GET", "/api/admin/export"),
        ("POST", "/api/info-types"),
    ] {
        let r = m
            .send(
                method,
                path,
                Some(json!({ "role": "member", "name": "x", "kind": "team", "fields": [] })),
                true,
                None,
            )
            .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
}

#[tokio::test]
async fn team_only_entries_stay_inside_the_team() {
    let app = app();
    let mut a = admin(&app).await;
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let mut sol = invite(&mut a, "member", "Sol", "sol@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();

    let team = a
        .post(
            "/api/teams",
            json!({ "name": "Engine", "kind": "team", "followed_tags": ["engine"] }),
        )
        .await
        .body["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        a.put(
            &format!("/api/teams/{team}/members"),
            json!({ "user_id": jun_id, "role": "member" })
        )
        .await
        .status,
        StatusCode::OK
    );

    // Sol is not in the team and cannot make entries private to it.
    let r = sol
        .post(
            "/api/entries",
            json!({ "kind": "note", "title": "x", "visibility": "team", "team_id": team }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let r = jun
        .post("/api/entries", json!({ "kind": "note", "title": "Secret frame budget", "body": "budget", "visibility": "team", "team_id": team }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let secret = r.body["id"].as_i64().unwrap();
    let public = jun
        .post(
            "/api/entries",
            json!({ "kind": "note", "title": "Public engine note", "tags": ["engine"] }),
        )
        .await
        .body["id"]
        .as_i64()
        .unwrap();

    // Sol sees the public note, not the private one: not in lists, search, detail, history or feed.
    let list = sol.get("/api/entries").await.body;
    let ids: Vec<i64> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_i64().unwrap())
        .collect();
    assert!(ids.contains(&public) && !ids.contains(&secret));
    assert_eq!(
        sol.get("/api/entries?q=budget")
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        sol.get(&format!("/api/entries/{secret}")).await.status,
        StatusCode::NOT_FOUND
    );
    let hist = sol.get("/api/activity").await.text;
    assert!(!hist.contains("Secret frame budget"));
    assert_eq!(
        sol.put(
            &format!("/api/entries/{secret}"),
            json!({ "title": "pwned" })
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    // Team lens: assigned entries plus followed tags.
    let lens = jun.get(&format!("/api/entries?team={team}")).await.body;
    assert_eq!(lens.as_array().unwrap().len(), 2);

    // Jun and the admin can see it.
    assert_eq!(
        jun.get(&format!("/api/entries/{secret}")).await.status,
        StatusCode::OK
    );
    assert_eq!(
        a.get(&format!("/api/entries/{secret}")).await.status,
        StatusCode::OK
    );

    // Making a studio entry team-only hides its earlier history from outsiders.
    let r = jun.get(&format!("/api/entries/{public}")).await.body["entry"].clone();
    let mut upd = r.clone();
    upd["visibility"] = json!("team");
    upd["team_id"] = json!(team);
    assert_eq!(
        jun.put(&format!("/api/entries/{public}"), upd).await.status,
        StatusCode::OK
    );
    assert!(
        !sol.get("/api/activity")
            .await
            .text
            .contains("Public engine note")
    );

    // Deleting the team keeps its entries private (admins only).
    assert_eq!(
        a.delete(&format!("/api/teams/{team}")).await.status,
        StatusCode::OK
    );
    assert_eq!(
        jun.get(&format!("/api/entries/{secret}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        a.get(&format!("/api/entries/{secret}")).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn validation_rejects_unsafe_or_broken_input() {
    let app = app();
    let mut a = admin(&app).await;
    let r = a
        .post("/api/entries", json!({ "kind": "meeting", "title": "Sync", "date_start": "2026-03-14T18:00:00Z", "data": { "link": "javascript:alert(1)" } }))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        a.post(
            "/api/entries",
            json!({ "kind": "meeting", "title": "No date" })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.post("/api/entries", json!({ "kind": "nope", "title": "x" }))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.post("/api/entries", json!({ "kind": "note", "title": "  " }))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let r = a
        .post("/api/entries", json!({ "kind": "event", "title": "Backwards", "all_day": true, "date_start": "2026-03-14", "date_end": "2026-03-10" }))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // Unknown data keys are dropped; goal progress follows key results.
    let r = a
        .post("/api/entries", json!({
            "kind": "goal", "title": "Prototype", "status": "on_track", "progress": 99,
            "data": { "evil": "<script>", "key_results": [{ "text": "a", "done": true }, { "text": "b", "done": false }, { "text": "", "done": true }] }
        }))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["progress"], 50);
    assert!(r.body["data"].get("evil").is_none());
    assert_eq!(r.body["data"]["key_results"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_goal_cannot_be_part_of_itself() {
    let app = app();
    let mut a = admin(&app).await;
    let mut ids = Vec::new();
    for parent in [None, Some(0), Some(1)] {
        let parent = parent.map(|i: usize| ids[i]);
        let r = a
            .post(
                "/api/entries",
                json!({ "kind": "goal", "title": "G", "status": "on_track", "parent_id": parent }),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        ids.push(id_of(&r));
    }
    let mut put = async |id: i64, parent: Option<i64>| {
        let body =
            json!({ "kind": "goal", "title": "G", "status": "on_track", "parent_id": parent });
        a.put(&format!("/api/entries/{id}"), body).await.status
    };
    // Under itself, its part, or a part of its part.
    for parent in &ids {
        assert_eq!(put(ids[0], Some(*parent)).await, StatusCode::BAD_REQUEST);
    }
    // Anywhere else is fine, and so is saving one that stays where it is.
    assert_eq!(put(ids[2], Some(ids[0])).await, StatusCode::OK);
    assert_eq!(put(ids[2], Some(ids[0])).await, StatusCode::OK);
    assert_eq!(put(ids[1], Some(ids[2])).await, StatusCode::OK);
    assert_eq!(put(ids[1], None).await, StatusCode::OK);
}

#[tokio::test]
async fn goals_already_in_a_circle_can_be_edited() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let mut a = admin(&router(state.clone())).await;
    let goal = |parent: Option<i64>, status: &str| json!({ "kind": "goal", "title": "G", "status": status, "parent_id": parent });
    let one = id_of(&a.post("/api/entries", goal(None, "on_track")).await);
    let two = id_of(&a.post("/api/entries", goal(Some(one), "on_track")).await);
    let close = "UPDATE entries SET parent_id = ?1 WHERE id = ?2";
    state
        .db
        .call(move |c| Ok(c.execute(close, [two, one])?))
        .await
        .unwrap();
    let path = format!("/api/entries/{one}");
    let done = a.put(&path, goal(Some(two), "done")).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.text);
    let out = a.put(&path, goal(None, "done")).await;
    assert_eq!(out.status, StatusCode::OK, "{}", out.text);
}

#[tokio::test]
async fn concurrent_edits_are_detected() {
    let app = app();
    let mut a = admin(&app).await;
    let mut m = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let e = a
        .post("/api/entries", json!({ "kind": "note", "title": "Draft" }))
        .await
        .body;
    let id = e["id"].as_i64().unwrap();
    let stale = e["updated_at"].clone();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let r = m
        .put(
            &format!("/api/entries/{id}"),
            json!({ "title": "Jun's edit", "expected_updated_at": stale }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = a
        .put(
            &format!("/api/entries/{id}"),
            json!({ "title": "Avery's edit", "expected_updated_at": stale }),
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.body["error"].as_str().unwrap().contains("Jun"));
}

#[tokio::test]
async fn monitors_goals_comments_and_history() {
    let app = app();
    let mut a = admin(&app).await;
    let m = a
        .post("/api/entries", json!({ "kind": "monitor", "title": "Build size", "data": { "unit": "MB", "warn_above": 250 } }))
        .await
        .body;
    let id = m["id"].as_i64().unwrap();
    assert_eq!(m["status"], "no_data");
    let r = a
        .post(
            &format!("/api/entries/{id}/readings"),
            json!({ "value": 200 }),
        )
        .await;
    assert_eq!(r.body["status"], "ok");
    let r = a
        .post(
            &format!("/api/entries/{id}/readings"),
            json!({ "value": 260 }),
        )
        .await;
    assert_eq!(r.body["status"], "warn");
    assert_eq!(r.body["readings"].as_array().unwrap().len(), 2);

    assert_eq!(
        a.post(
            &format!("/api/entries/{id}/comments"),
            json!({ "body": "Too big" })
        )
        .await
        .status,
        StatusCode::OK
    );
    let d = a.get(&format!("/api/entries/{id}")).await.body;
    assert_eq!(d["comments"].as_array().unwrap().len(), 1);
    let actions: Vec<&str> = d["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        vec![
            "entry.commented",
            "entry.reading",
            "entry.reading",
            "entry.created"
        ]
    );

    // Archive, restore, and purge with redacted history.
    assert_eq!(
        a.delete(&format!("/api/entries/{id}")).await.status,
        StatusCode::OK
    );
    assert_eq!(
        a.get("/api/entries?kind=monitor")
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        a.post(&format!("/api/entries/{id}/restore"), json!({}))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        a.post(&format!("/api/entries/{id}/purge"), json!({}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    a.delete(&format!("/api/entries/{id}")).await;
    assert_eq!(
        a.post(&format!("/api/entries/{id}/purge"), json!({}))
            .await
            .status,
        StatusCode::OK
    );
    assert!(!a.get("/api/activity").await.text.contains("Build size"));
}

#[tokio::test]
async fn info_types_validate_their_fields() {
    let app = app();
    let mut a = admin(&app).await;
    let r = a
        .post("/api/info-types", json!({ "name": "Tools", "fields": [
            { "label": "Plan", "type": "select", "options": ["Free", "Paid"], "required": true },
            { "label": "Link", "type": "url" },
            { "label": "Seats", "type": "number" }
        ]}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let t = r.body["id"].as_i64().unwrap();
    let mk = |values: Value| json!({ "kind": "info", "title": "Editor", "info_type_id": t, "data": { "values": values } });
    assert_eq!(
        a.post("/api/entries", mk(json!({ "plan": "Gold" })))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.post("/api/entries", mk(json!({ "link": "https://x.example" })))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.post(
            "/api/entries",
            mk(json!({ "plan": "Free", "link": "javascript:x" }))
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    let r = a
        .post(
            "/api/entries",
            mk(json!({ "plan": "Paid", "seats": "3", "junk": 1 })),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(
        r.body["data"]["values"],
        json!({ "plan": "Paid", "seats": 3.0 })
    );
    assert_eq!(
        a.delete(&format!("/api/info-types/{t}")).await.status,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn admins_cannot_lock_the_studio_out() {
    let app = app();
    let mut a = admin(&app).await;
    let my_id = me(&mut a).await["id"].as_i64().unwrap();
    let r = a
        .put(
            &format!("/api/users/{my_id}"),
            json!({ "name": "Avery", "role": "member", "disabled": false }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let mut m = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut m).await["id"].as_i64().unwrap();
    let r = a
        .put(
            &format!("/api/users/{jun_id}"),
            json!({ "name": "Jun", "role": "member", "disabled": true }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        m.get("/api/auth/me").await.status,
        StatusCode::UNAUTHORIZED,
        "disabling ends sessions"
    );
}

#[tokio::test]
async fn invites_and_reset_links_are_single_use() {
    let app = app();
    let mut a = admin(&app).await;
    let url = a
        .post("/api/invites", json!({ "role": "member" }))
        .await
        .body["url"]
        .as_str()
        .unwrap()
        .to_string();
    let token = url.split('#').nth(1).unwrap().to_string();
    let mut c = Client::new(&app);
    assert_eq!(
        c.post("/api/invites/lookup", json!({ "token": token }))
            .await
            .body["valid"],
        true
    );
    let r = c
        .post(
            "/api/invites/accept",
            json!({ "token": token, "name": "Kit", "email": "kit@studio.example", "password": PW }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = Client::new(&app)
        .post("/api/invites/accept", json!({ "token": token, "name": "Kit2", "email": "kit2@studio.example", "password": PW }))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let kit_id = me(&mut c).await["id"].as_i64().unwrap();
    let url = a
        .post(&format!("/api/users/{kit_id}/reset-link"), json!({}))
        .await
        .body["url"]
        .as_str()
        .unwrap()
        .to_string();
    let token = url.split('#').nth(1).unwrap().to_string();
    let mut fresh = Client::new(&app);
    let r = fresh
        .post(
            "/api/invites/accept",
            json!({ "token": token, "password": "a brand new password" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(
        c.get("/api/auth/me").await.status,
        StatusCode::UNAUTHORIZED,
        "reset ends old sessions"
    );
    assert_eq!(me(&mut fresh).await["email"], "kit@studio.example");
}

#[tokio::test]
async fn calendar_feed_is_private_and_revocable() {
    let app = app();
    let mut a = admin(&app).await;
    a.post("/api/entries", json!({ "kind": "event", "title": "Game jam, weekend", "all_day": true, "date_start": chrono_today() })).await;
    let url = a.post("/api/me/calendar-feed", json!({})).await.body["url"]
        .as_str()
        .unwrap()
        .to_string();
    let path = url.trim_start_matches("http://localhost:8080");
    let mut anon = Client::new(&app);
    let r = anon.get(path).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text.contains("BEGIN:VCALENDAR") && r.text.contains("SUMMARY:Game jam\\, weekend"));
    a.delete("/api/me/calendar-feed").await;
    assert_eq!(anon.get(path).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn one_entry_downloads_as_ics_with_the_same_access_rules() {
    let app = app();
    let mut a = admin(&app).await;
    let mut sol = invite(&mut a, "member", "Sol", "sol@studio.example").await;
    let team = a
        .post("/api/teams", json!({ "name": "Art", "kind": "team" }))
        .await
        .body["id"]
        .as_i64()
        .unwrap();
    let dated = a
        .post("/api/entries", json!({ "kind": "meeting", "title": "Art review", "date_start": "2026-03-14T14:30:00Z", "date_end": "2026-03-14T15:00:00Z" }))
        .await
        .body["id"]
        .as_i64()
        .unwrap();
    let undated = a
        .post(
            "/api/entries",
            json!({ "kind": "note", "title": "No date" }),
        )
        .await
        .body["id"]
        .as_i64()
        .unwrap();
    let hidden = a
        .post("/api/entries", json!({ "kind": "event", "title": "Team only", "all_day": true, "date_start": "2026-03-20", "visibility": "team", "team_id": team }))
        .await;
    assert_eq!(hidden.status, StatusCode::OK, "{}", hidden.text);
    let hidden = hidden.body["id"].as_i64().unwrap();

    let r = sol.get(&format!("/api/entries/{dated}/calendar.ics")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text.contains("SUMMARY:Art review") && r.text.contains("DTSTART:20260314T143000Z"));
    assert!(
        r.headers["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(
        sol.get(&format!("/api/entries/{undated}/calendar.ics"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // Not in the team: same answer as a missing entry.
    assert_eq!(
        sol.get(&format!("/api/entries/{hidden}/calendar.ics"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        a.get(&format!("/api/entries/{hidden}/calendar.ics"))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        Client::new(&app)
            .get(&format!("/api/entries/{dated}/calendar.ics"))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn export_leaves_out_secrets() {
    let app = app();
    let mut a = admin(&app).await;
    let r = a.get("/api/admin/export").await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.text.contains("password_hash") && !r.text.contains("argon2"));
    assert!(r.text.contains("avery@studio.example"));
}

fn chrono_today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

#[tokio::test]
async fn custom_roles_grant_exactly_their_permissions() {
    let app = app();
    let mut a = admin(&app).await;

    // A producer runs teams and sees every team's private entries, but can't add entries.
    let r = a
        .post(
            "/api/roles",
            json!({ "name": "Producer", "description": "Runs the schedule",
                    "permissions": ["teams.manage", "entries.view_all", "comments.add", "not.a.permission"] }),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "unknown permissions are rejected"
    );
    let r = a
        .post(
            "/api/roles",
            json!({ "name": "Producer", "permissions": ["teams.manage", "entries.view_all", "comments.add"] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["key"], "producer");

    let mut p = invite(&mut a, "producer", "Kit", "kit@studio.example").await;
    let who = me(&mut p).await;
    assert_eq!(who["role"], "producer");
    assert_eq!(who["role_name"], "Producer");

    // Team-only entry in a team the producer isn't in.
    let t = a
        .post("/api/teams", json!({ "name": "Art", "kind": "team" }))
        .await
        .body["id"]
        .as_i64()
        .unwrap();
    let id = a
        .post("/api/entries", json!({ "kind": "note", "title": "Private art note", "visibility": "team", "team_id": t }))
        .await
        .body["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        p.get(&format!("/api/entries/{id}")).await.status,
        StatusCode::OK
    );
    assert_eq!(
        p.post("/api/teams", json!({ "name": "Audio", "kind": "team" }))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        p.post("/api/entries", json!({ "kind": "note", "title": "Nope" }))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        p.get("/api/admin/export").await.status,
        StatusCode::FORBIDDEN
    );
    // Seeing every team's entries doesn't include admin-only history
    // (accounts, invites, settings); managing people does.
    let hist = p.get("/api/activity").await.text;
    assert!(hist.contains("Private art note"), "{hist}");
    assert!(!hist.contains("account.joined"), "{hist}");
    assert!(a.get("/api/activity").await.text.contains("account.joined"));

    // A people manager can't escalate: no admin role, no permissions they lack.
    a.post(
        "/api/roles",
        json!({ "name": "Recruiter", "permissions": ["people.manage"] }),
    )
    .await;
    let mut h = invite(&mut a, "recruiter", "Sol", "sol@studio.example").await;
    assert!(h.get("/api/activity").await.text.contains("account.joined"));
    let r = h.post("/api/invites", json!({ "role": "admin" })).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = h.post("/api/invites", json!({ "role": "viewer" })).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = h
        .post(
            "/api/roles",
            json!({ "name": "Super", "permissions": ["data.export"] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    let r = h
        .post(&format!("/api/users/{admin_id}/reset-link"), json!({}))
        .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "can't take over an admin account"
    );
    let r = h
        .put(
            &format!("/api/users/{admin_id}"),
            json!({ "name": "Avery", "title": "", "role": "viewer", "disabled": false }),
        )
        .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "can't demote someone more powerful"
    );

    // The admin role is fixed; built-ins can't be deleted; roles in use can't be deleted.
    assert_eq!(
        a.put(
            "/api/roles/admin",
            json!({ "name": "Admin", "permissions": [] })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.delete("/api/roles/member").await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        a.delete("/api/roles/producer").await.status,
        StatusCode::BAD_REQUEST
    );

    // Editing a role changes what its holders can do on their next request.
    let r = a
        .put(
            "/api/roles/producer",
            json!({ "name": "Producer", "permissions": ["teams.manage", "entries.create"] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(
        p.get(&format!("/api/entries/{id}")).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        p.post(
            "/api/entries",
            json!({ "kind": "note", "title": "Now allowed" })
        )
        .await
        .status,
        StatusCode::OK
    );

    let list = a.get("/api/roles").await.body;
    assert!(list["permissions"].as_array().unwrap().len() >= 10);
    let keys: Vec<&str> = list["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["key"].as_str().unwrap())
        .collect();
    assert_eq!(&keys[..3], &["admin", "member", "viewer"]);
}

#[tokio::test]
async fn lists_show_each_monitors_newest_readings_oldest_first() {
    let app = app();
    let mut a = admin(&app).await;
    let mut ids = vec![];
    for title in ["Build size", "Load time"] {
        let m = a
            .post(
                "/api/entries",
                json!({ "kind": "monitor", "title": title, "data": { "warn_above": 60 } }),
            )
            .await
            .body;
        ids.push(m["id"].as_i64().unwrap());
    }
    // More readings than a list shows (60), logged in the same second, so
    // the order also rests on the tie-break.
    for v in 0..65 {
        a.post(
            &format!("/api/entries/{}/readings", ids[0]),
            json!({ "value": v }),
        )
        .await;
    }
    a.post(
        &format!("/api/entries/{}/readings", ids[1]),
        json!({ "value": 1 }),
    )
    .await;
    let list = a.get("/api/entries?kind=monitor&sort=title").await.body;
    let by_id = |id: i64| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == id)
            .unwrap()
            .clone()
    };
    let big = by_id(ids[0]);
    let values: Vec<f64> = big["readings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["value"].as_f64().unwrap())
        .collect();
    assert_eq!(values.len(), 60);
    assert_eq!(values[0], 5.0);
    assert_eq!(values[59], 64.0);
    assert_eq!(
        big["status"], "warn",
        "status comes from the newest reading"
    );
    let small = by_id(ids[1]);
    assert_eq!(small["readings"].as_array().unwrap().len(), 1);
    assert_eq!(small["status"], "ok");
}

#[tokio::test]
async fn positions_add_permissions_while_held_and_keep_every_term() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let mut a = admin(&app).await;
    let mut m = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun = me(&mut m).await["id"].as_i64().unwrap();

    // Everyone sees the positions; the studio lead is the first one.
    let r = m.get("/api/positions").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["positions"][0]["key"], "studio-lead");

    // Only people who manage governance create positions.
    let art = json!({ "name": "Art director", "seats": 1,
                      "permissions": ["entries.view_all", "teams.manage"], "term_days": 365 });
    assert_eq!(
        m.post("/api/positions", art.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    let r = a.post("/api/positions", art).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["key"], "art-director");

    // Appointing needs governance.appoint.
    assert_eq!(
        m.post(
            "/api/positions/art-director/terms",
            json!({ "user_id": jun })
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    let r = a
        .post(
            "/api/positions/art-director/terms",
            json!({ "user_id": jun }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let term = r.body["id"].as_i64().unwrap();

    // While held, the seat's permissions add to the member role's.
    let who = me(&mut m).await;
    let perms: Vec<&str> = who["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert!(perms.contains(&"entries.view_all") && perms.contains(&"teams.manage"));
    assert!(perms.contains(&"entries.create"), "the role's stay");
    assert_eq!(who["positions"][0]["name"], "Art director");
    assert_eq!(
        m.post("/api/teams", json!({ "name": "Art", "kind": "team" }))
            .await
            .status,
        StatusCode::OK
    );
    let users = m.get("/api/users").await.body;
    let row = users
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["id"] == jun)
        .unwrap();
    assert_eq!(row["positions"][0]["key"], "art-director");

    // One seat: a second person, or the same one again, is refused.
    let mut v = invite(&mut a, "viewer", "Remy", "remy@studio.example").await;
    let remy = me(&mut v).await["id"].as_i64().unwrap();
    for uid in [jun, remy] {
        assert_eq!(
            a.post(
                "/api/positions/art-director/terms",
                json!({ "user_id": uid })
            )
            .await
            .status,
            StatusCode::BAD_REQUEST
        );
    }

    // Ending the term takes the permissions away and keeps the record.
    let r = a
        .post(
            &format!("/api/positions/art-director/terms/{term}/end"),
            json!({ "reason": "Moved to design" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let who = me(&mut m).await;
    assert!(
        !who["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "teams.manage")
    );
    let list = m.get("/api/positions").await.body;
    let art = list["positions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "art-director")
        .unwrap()
        .clone();
    assert_eq!(art["holders"].as_array().unwrap().len(), 0);
    assert_eq!(art["past"][0]["end_reason"], "Moved to design");
    // Ending it again is refused; history shows every step to everyone.
    assert_eq!(
        a.post(
            &format!("/api/positions/art-director/terms/{term}/end"),
            json!({})
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    let hist = v.get("/api/activity").await.body.to_string();
    for action in ["position.created", "position.appointed", "position.ended"] {
        assert!(hist.contains(action), "{action} in history");
    }

    // A term that runs out ends by itself.
    let r = a
        .post(
            "/api/positions/art-director/terms",
            json!({ "user_id": remy }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(
        me(&mut v).await["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p == "teams.manage")
    );
    state
        .db
        .call(|c| {
            c.execute(
                "UPDATE position_terms SET ends_at = '2000-01-01T00:00:00Z' WHERE ended_at IS NULL",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        me(&mut v).await["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p != "teams.manage")
    );
    // ...and frees the seat.
    assert_eq!(
        a.post(
            "/api/positions/art-director/terms",
            json!({ "user_id": jun })
        )
        .await
        .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn nobody_grants_through_a_position_what_they_lack() {
    let app = app();
    let mut a = admin(&app).await;
    // A clerk manages and fills positions but doesn't manage people.
    let r = a
        .post(
            "/api/roles",
            json!({ "name": "Clerk",
                    "permissions": ["governance.manage", "governance.appoint", "comments.add"] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let mut c = invite(&mut a, "clerk", "Kit", "kit@studio.example").await;
    let kit = me(&mut c).await["id"].as_i64().unwrap();

    // Can't make a position that grants more than the clerk has...
    assert_eq!(
        c.post(
            "/api/positions",
            json!({ "name": "Chief", "permissions": ["people.manage"] })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // ...nor appoint anyone, themselves included, to one an admin made.
    let r = a
        .post(
            "/api/positions",
            json!({ "name": "Chief", "permissions": ["people.manage"] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(
        c.post("/api/positions/chief/terms", json!({ "user_id": kit }))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    // ...nor edit or archive it.
    assert_eq!(
        c.put(
            "/api/positions/chief",
            json!({ "name": "Chief", "permissions": [] })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.post("/api/positions/chief/archive", json!({ "archived": true }))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    // A position within the clerk's own permissions is fine.
    let r = c
        .post(
            "/api/positions",
            json!({ "name": "Note taker", "permissions": ["comments.add"], "seats": 2 }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(
        c.post("/api/positions/note-taker/terms", json!({ "user_id": kit }))
            .await
            .status,
        StatusCode::OK
    );
    // Seats can't drop below the people holding them; a held position
    // can't be archived.
    let mut j = invite(&mut a, "viewer", "Jun", "jun@studio.example").await;
    let jun = me(&mut j).await["id"].as_i64().unwrap();
    assert_eq!(
        c.post("/api/positions/note-taker/terms", json!({ "user_id": jun }))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        c.put(
            "/api/positions/note-taker",
            json!({ "name": "Note taker", "permissions": ["comments.add"], "seats": 1 })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        c.post(
            "/api/positions/note-taker/archive",
            json!({ "archived": true })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // Bad input.
    for bad in [
        json!({ "name": "" }),
        json!({ "name": "X", "seats": 0 }),
        json!({ "name": "X", "term_days": 0 }),
        json!({ "name": "X", "permissions": ["not.real"] }),
    ] {
        assert_eq!(
            a.post("/api/positions", bad.clone()).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    // Deactivating someone frees their seats and keeps the terms.
    let r = a
        .put(
            &format!("/api/users/{jun}"),
            json!({ "name": "Jun", "role": "viewer", "disabled": true }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let list = a.get("/api/positions").await.body;
    let nt = list["positions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "note-taker")
        .unwrap()
        .clone();
    assert_eq!(nt["holders"].as_array().unwrap().len(), 1);
    assert_eq!(nt["past"][0]["end_reason"], "Account deactivated");
    // Deactivated people can't be appointed.
    let r = a.post("/api/positions", json!({ "name": "Spare" })).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        a.post("/api/positions/spare/terms", json!({ "user_id": jun }))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

fn id_of(r: &Res) -> i64 {
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    r.body["id"].as_i64().unwrap()
}

async fn motion(c: &mut Client, id: i64) -> Option<Value> {
    let list = c.get("/api/motions").await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.text);
    list.body["motions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id)
        .cloned()
}

async fn vote(c: &mut Client, id: i64, choice: &str) -> StatusCode {
    c.post(
        &format!("/api/motions/{id}/vote"),
        json!({ "choice": choice }),
    )
    .await
    .status
}

#[tokio::test]
async fn bodies_vote_on_motions_that_change_their_own_seats() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let mut a = admin(&app).await;
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    let mut kit = invite(&mut a, "member", "Kit", "kit@studio.example").await;
    let kit_id = me(&mut kit).await["id"].as_i64().unwrap();
    let mut out = invite(&mut a, "member", "Remy", "remy@studio.example").await;

    // Only governance.manage creates bodies; bad rules are refused.
    let board = json!({ "name": "Board", "kind": "board" });
    assert_eq!(
        jun.post("/api/bodies", board.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    for bad in [
        json!({ "name": "B", "kind": "club" }),
        json!({ "name": "B", "kind": "board", "threshold_pct": 40 }),
        json!({ "name": "B", "kind": "board", "quorum_pct": 0 }),
        json!({ "name": "B", "kind": "board", "window_days": 0 }),
    ] {
        assert_eq!(
            a.post("/api/bodies", bad.clone()).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    let body = id_of(&a.post("/api/bodies", board).await);
    let r = a
        .post(
            "/api/positions",
            json!({ "name": "Board member", "seats": 3, "body_id": body }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // Founding members are appointed directly.
    for uid in [jun_id, kit_id] {
        let r = a
            .post(
                "/api/positions/board-member/terms",
                json!({ "user_id": uid }),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    }

    // Outsiders without governance.propose can't propose.
    let general = json!({ "body_id": body, "title": "Adopt a crunch limit", "kind": "general" });
    assert_eq!(
        out.post("/api/motions", general.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    // Regulations come later.
    assert_eq!(
        jun.post(
            "/api/motions",
            json!({ "body_id": body, "title": "R", "kind": "adopt" })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );

    // A draft is its proposer's alone.
    let m1 = id_of(&jun.post("/api/motions", general).await);
    assert!(motion(&mut jun, m1).await.is_some());
    assert!(motion(&mut kit, m1).await.is_none());
    assert_eq!(
        kit.post(&format!("/api/motions/{m1}/open"), json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(vote(&mut jun, m1, "yes").await, StatusCode::BAD_REQUEST);

    // Opening copies the rule and the members who may vote.
    let r = jun
        .post(&format!("/api/motions/{m1}/open"), json!({}))
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let m = motion(&mut out, m1).await.expect("studio-wide once open");
    assert_eq!(m["status"], "open");
    assert_eq!(m["threshold_pct"], 50);
    assert_eq!(m["electorate"], json!([jun_id, kit_id]));
    assert_eq!(m["can_vote"], false);
    assert_eq!(vote(&mut out, m1, "yes").await, StatusCode::FORBIDDEN);
    assert_eq!(vote(&mut jun, m1, "maybe").await, StatusCode::BAD_REQUEST);
    let w = kit.get("/api/motions/waiting").await.body;
    assert_eq!(w["ids"], json!([m1]));

    // Once the body has started voting, seats change by motion only.
    let r = a
        .post(
            "/api/positions/board-member/terms",
            json!({ "user_id": admin_id }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);

    // Open ballot; a vote can change; when everyone has voted it closes.
    assert_eq!(vote(&mut jun, m1, "no").await, StatusCode::OK);
    assert_eq!(vote(&mut jun, m1, "yes").await, StatusCode::OK);
    let m = motion(&mut out, m1).await.unwrap();
    assert_eq!(
        (m["yes"].as_i64(), m["status"].as_str()),
        (Some(1), Some("open"))
    );
    assert_eq!(m["votes"][0]["user_id"], jun_id);
    assert_eq!(vote(&mut kit, m1, "no").await, StatusCode::OK);
    let m = motion(&mut out, m1).await.unwrap();
    assert_eq!(m["status"], "failed", "{m}");
    assert!(m["outcome"].as_str().unwrap().starts_with("Tied"), "{m}");
    assert_eq!(vote(&mut kit, m1, "yes").await, StatusCode::BAD_REQUEST);
    assert!(
        kit.get("/api/motions/waiting").await.body["ids"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // governance.propose proposes anywhere; an appointment motion fills the
    // seat by itself when it passes.
    let r = a
        .post(
            "/api/positions/studio-lead/terms",
            json!({ "user_id": admin_id }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let m2 = id_of(
        &a.post(
            "/api/motions",
            json!({ "body_id": body, "title": "Seat the studio lead", "kind": "appoint",
                    "position_key": "board-member", "user_id": admin_id, "open": true }),
        )
        .await,
    );
    assert_eq!(
        vote(&mut a, m2, "yes").await,
        StatusCode::FORBIDDEN,
        "not a member yet"
    );
    assert_eq!(vote(&mut jun, m2, "yes").await, StatusCode::OK);
    assert_eq!(vote(&mut kit, m2, "yes").await, StatusCode::OK);
    assert_eq!(motion(&mut a, m2).await.unwrap()["status"], "passed");
    let pos = a.get("/api/positions").await.body;
    let bm = pos["positions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "board-member")
        .unwrap()
        .clone();
    let held: Vec<&Value> = bm["holders"].as_array().unwrap().iter().collect();
    assert_eq!(held.len(), 3);
    assert!(
        held.iter()
            .any(|t| t["user_id"] == admin_id && t["how"] == "motion")
    );
    // Only the body's own seats.
    assert_eq!(
        jun.post(
            "/api/motions",
            json!({ "body_id": body, "title": "X", "kind": "appoint",
                    "position_key": "studio-lead", "user_id": jun_id })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );

    // A tie under a simple majority goes the studio lead's way.
    let m3 = id_of(
        &jun.post(
            "/api/motions",
            json!({ "body_id": body, "title": "Ship the demo", "kind": "general", "open": true }),
        )
        .await,
    );
    assert_eq!(vote(&mut a, m3, "yes").await, StatusCode::OK);
    assert_eq!(vote(&mut jun, m3, "no").await, StatusCode::OK);
    assert_eq!(vote(&mut kit, m3, "abstain").await, StatusCode::OK);
    let m = motion(&mut out, m3).await.unwrap();
    assert_eq!(m["status"], "passed", "{m}");
    assert!(m["outcome"].as_str().unwrap().contains("casting vote"));

    // Removal needs two thirds, whatever the body's rule, and ends the term.
    let kit_term = held.iter().find(|t| t["user_id"] == kit_id).unwrap()["id"]
        .as_i64()
        .unwrap();
    let m4 = id_of(
        &jun.post(
            "/api/motions",
            json!({ "body_id": body, "title": "Remove Kit", "kind": "remove",
                    "term_id": kit_term, "open": true }),
        )
        .await,
    );
    assert_eq!(motion(&mut jun, m4).await.unwrap()["threshold_pct"], 67);
    assert_eq!(vote(&mut a, m4, "yes").await, StatusCode::OK);
    assert_eq!(vote(&mut jun, m4, "yes").await, StatusCode::OK);
    assert_eq!(vote(&mut kit, m4, "no").await, StatusCode::OK);
    assert_eq!(motion(&mut jun, m4).await.unwrap()["status"], "passed");
    let pos = a.get("/api/positions").await.body;
    let bm = pos["positions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "board-member")
        .unwrap()
        .clone();
    assert_eq!(bm["holders"].as_array().unwrap().len(), 2);
    assert_eq!(bm["past"][0]["end_reason"], "Removed by motion: Remove Kit");
    // Kit lost the vote along with the seat.
    assert!(motion(&mut kit, m4).await.unwrap()["can_vote"] == false);

    // A members-only motion stays inside the body, history included.
    let m5 = id_of(
        &jun.post(
            "/api/motions",
            json!({ "body_id": body, "title": "Secret budget talk", "kind": "general",
                    "visibility": "body", "open": true }),
        )
        .await,
    );
    assert!(motion(&mut a, m5).await.is_some());
    assert!(motion(&mut out, m5).await.is_none());
    assert!(motion(&mut kit, m5).await.is_none(), "no longer a member");
    assert_eq!(vote(&mut out, m5, "yes").await, StatusCode::NOT_FOUND);
    assert_eq!(vote(&mut a, m5, "yes").await, StatusCode::OK);
    let hist = out.get("/api/activity").await.text;
    assert!(!hist.contains("Secret budget"), "{hist}");
    assert!(hist.contains("A members-only motion"));

    // When the window ends without enough votes, it fails for no quorum.
    // (m5 has one vote of two: 50% meets the default quorum, so use a fresh one.)
    let m6 = id_of(
        &jun.post(
            "/api/motions",
            json!({ "body_id": body, "title": "Quiet one", "kind": "general", "open": true }),
        )
        .await,
    );
    state
        .db
        .call(move |c| {
            c.execute(
                "UPDATE motions SET closes_at = '2000-01-01T00:00:00Z' WHERE id = ?1",
                [m6],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(vote(&mut jun, m6, "yes").await, StatusCode::BAD_REQUEST);
    let m = motion(&mut jun, m6).await.unwrap();
    assert_eq!(m["status"], "failed");
    assert!(
        m["outcome"].as_str().unwrap().starts_with("No quorum"),
        "{m}"
    );

    // Only the proposer withdraws, and only while undecided.
    assert_eq!(
        a.post(&format!("/api/motions/{m5}/withdraw"), json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        jun.post(&format!("/api/motions/{m5}/withdraw"), json!({}))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(motion(&mut jun, m5).await.unwrap()["status"], "withdrawn");
    assert_eq!(
        jun.post(&format!("/api/motions/{m3}/withdraw"), json!({}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );

    // Anyone may step down from their own seat, even on a voting body.
    let jun_term = bm["holders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["user_id"] == jun_id)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    // Ending someone else's seat on it directly is refused...
    assert_eq!(
        a.post(
            &format!("/api/positions/board-member/terms/{jun_term}/end"),
            json!({})
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // ...but anyone may step down from their own.
    let r = jun
        .post(
            &format!("/api/positions/board-member/terms/{jun_term}/end"),
            json!({ "reason": "Stepping down" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

#[tokio::test]
async fn regulations_change_only_by_passed_motions_and_keep_every_version() {
    let app = app();
    let mut a = admin(&app).await;
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    let mut kit = invite(&mut a, "member", "Kit", "kit@studio.example").await;
    let kit_id = me(&mut kit).await["id"].as_i64().unwrap();
    let mut remy = invite(&mut a, "viewer", "Remy", "remy@studio.example").await;
    let body = id_of(
        &a.post("/api/bodies", json!({ "name": "Board", "kind": "board" }))
            .await,
    );
    let r = a
        .post(
            "/api/positions",
            json!({ "name": "Board member", "seats": 3, "body_id": body }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    for uid in [admin_id, jun_id, kit_id] {
        let r = a
            .post(
                "/api/positions/board-member/terms",
                json!({ "user_id": uid }),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    }
    let regs = |r: &Res| r.body["regulations"].as_array().unwrap().clone();

    // Bad adoption motions are refused; members-only ones too.
    for bad in [
        json!({ "body_id": body, "title": "Adopt", "kind": "adopt", "reg_title": "Crunch limit" }),
        json!({ "body_id": body, "title": "Adopt", "kind": "adopt", "reg_text": "No crunch." }),
        json!({ "body_id": body, "title": "Adopt", "kind": "adopt", "reg_title": "C",
                "reg_text": "x", "visibility": "body" }),
        json!({ "body_id": body, "title": "Amend", "kind": "amend", "regulation_id": 99,
                "reg_text": "x" }),
    ] {
        assert_eq!(
            jun.post("/api/motions", bad.clone()).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }

    // Adopting needs two thirds: 1 yes, 1 no, 1 abstain fails.
    let adopt = json!({ "body_id": body, "title": "Adopt a crunch limit", "kind": "adopt",
        "reg_title": "Crunch limit", "reg_text": "Nobody works more than 45 hours a week.",
        "open": true });
    let m1 = id_of(&jun.post("/api/motions", adopt.clone()).await);
    assert_eq!(motion(&mut jun, m1).await.unwrap()["threshold_pct"], 67);
    assert_eq!(vote(&mut a, m1, "yes").await, StatusCode::OK);
    assert_eq!(vote(&mut jun, m1, "no").await, StatusCode::OK);
    assert_eq!(vote(&mut kit, m1, "abstain").await, StatusCode::OK);
    assert_eq!(motion(&mut jun, m1).await.unwrap()["status"], "failed");
    assert!(regs(&remy.get("/api/regulations").await).is_empty());

    // 2 yes, 1 no passes and adopts R-1, version 1.
    let m2 = id_of(&jun.post("/api/motions", adopt).await);
    assert_eq!(vote(&mut a, m2, "yes").await, StatusCode::OK);
    assert_eq!(vote(&mut jun, m2, "yes").await, StatusCode::OK);
    assert_eq!(vote(&mut kit, m2, "no").await, StatusCode::OK);
    assert_eq!(motion(&mut jun, m2).await.unwrap()["status"], "passed");
    let r = remy.get("/api/regulations").await;
    assert_eq!(r.status, StatusCode::OK, "everyone reads them");
    let list = regs(&r);
    assert_eq!(list.len(), 1);
    let r1 = list[0]["id"].as_i64().unwrap();
    assert_eq!(list[0]["number"], 1);
    assert_eq!(list[0]["status"], "in_force");
    assert_eq!(list[0]["versions"][0]["version"], 1);
    assert_eq!(list[0]["versions"][0]["motion_id"], m2);

    // Nothing edits a regulation directly.
    assert_eq!(
        a.put(&format!("/api/regulations/{r1}"), json!({ "text": "x" }))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        a.put("/api/regulations", json!({ "text": "x" }))
            .await
            .status,
        StatusCode::METHOD_NOT_ALLOWED
    );

    // Two amendments written against version 1: the first to pass wins, the
    // second can't overwrite it.
    let amend = |text: &str| {
        json!({ "body_id": body, "title": format!("Amend R-1: {text}"), "kind": "amend",
                "regulation_id": r1, "reg_text": text, "open": true })
    };
    let m3 = id_of(&jun.post("/api/motions", amend("At most 40 hours.")).await);
    let m4 = id_of(&kit.post("/api/motions", amend("At most 50 hours.")).await);
    assert_eq!(motion(&mut jun, m3).await.unwrap()["reg_base_version"], 1);
    for c in [&mut a, &mut jun, &mut kit] {
        assert_eq!(vote(c, m3, "yes").await, StatusCode::OK);
    }
    for c in [&mut a, &mut jun, &mut kit] {
        assert_eq!(vote(c, m4, "yes").await, StatusCode::OK);
    }
    let m = motion(&mut jun, m4).await.unwrap();
    assert_eq!(m["status"], "failed", "{m}");
    assert!(m["outcome"].as_str().unwrap().contains("version 2"), "{m}");
    let list = regs(&remy.get("/api/regulations").await);
    assert_eq!(list[0]["versions"].as_array().unwrap().len(), 2);
    assert_eq!(list[0]["versions"][0]["text"], "At most 40 hours.");
    assert_eq!(
        list[0]["versions"][1]["text"],
        "Nobody works more than 45 hours a week."
    );

    // Repeal keeps the rule and its versions, marked repealed.
    let m5 = id_of(
        &jun.post(
            "/api/motions",
            json!({ "body_id": body, "title": "Repeal R-1", "kind": "repeal",
                    "regulation_id": r1, "open": true }),
        )
        .await,
    );
    for c in [&mut a, &mut jun, &mut kit] {
        assert_eq!(vote(c, m5, "yes").await, StatusCode::OK);
    }
    let list = regs(&remy.get("/api/regulations").await);
    assert_eq!(list[0]["status"], "repealed");
    assert_eq!(list[0]["repealed_by"], m5);
    assert_eq!(list[0]["versions"].as_array().unwrap().len(), 2);
    // A repealed rule can't be amended; a new one gets the next number.
    assert_eq!(
        jun.post("/api/motions", amend("Back again.")).await.status,
        StatusCode::BAD_REQUEST
    );
    let hist = remy.get("/api/activity").await.text;
    assert!(hist.contains("regulation.adopted") && hist.contains("R-1 Crunch limit"));
    assert!(hist.contains("regulation.repealed"));
}

#[tokio::test]
async fn lower_bodies_follow_regulations_from_above_and_cannot_change_them() {
    let app = app();
    let mut a = admin(&app).await;
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    let mut sol = invite(&mut a, "member", "Sol", "sol@studio.example").await;
    let sol_id = me(&mut sol).await["id"].as_i64().unwrap();

    // The Board on top, an art council under it with its own rule for
    // regulations (a simple majority).
    let board = id_of(
        &a.post("/api/bodies", json!({ "name": "Board", "kind": "board" }))
            .await,
    );
    let council = id_of(
        &a.post(
            "/api/bodies",
            json!({ "name": "Art council", "kind": "council", "parent_id": board,
                    "reg_threshold_pct": 50 }),
        )
        .await,
    );
    // No loops, no missing parents, no bad rules.
    for bad in [
        json!({ "name": "Board", "kind": "board", "parent_id": council }),
        json!({ "name": "Board", "kind": "board", "parent_id": board }),
    ] {
        assert_eq!(
            a.put(&format!("/api/bodies/{board}"), bad.clone())
                .await
                .status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    for bad in [
        json!({ "name": "X", "kind": "committee", "parent_id": 999 }),
        json!({ "name": "X", "kind": "committee", "reg_threshold_pct": 40 }),
    ] {
        assert_eq!(
            a.post("/api/bodies", bad.clone()).await.status,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    let bodies = a.get("/api/bodies").await.body;
    let c = bodies["bodies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == council)
        .unwrap()
        .clone();
    assert_eq!(
        (c["parent_id"].as_i64(), c["reg_threshold_pct"].as_i64()),
        (Some(board), Some(50))
    );

    for (name, body, uid) in [
        ("Board seat", board, admin_id),
        ("Council seat", council, sol_id),
    ] {
        let r = a
            .post("/api/positions", json!({ "name": name, "body_id": body }))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        let key = r.body["key"].as_str().unwrap().to_string();
        let r = a
            .post(
                &format!("/api/positions/{key}/terms"),
                json!({ "user_id": uid }),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    }
    let adopt = |body: i64, title: &str| {
        json!({ "body_id": body, "title": format!("Adopt {title}"), "kind": "adopt",
                "reg_title": title, "reg_text": format!("{title}."), "open": true })
    };
    let regs = |r: &Res| r.body["regulations"].as_array().unwrap().clone();

    // Each body adopts by its own rule: the council's motion needs 50%.
    let m1 = id_of(&sol.post("/api/motions", adopt(council, "Art review")).await);
    assert_eq!(motion(&mut sol, m1).await.unwrap()["threshold_pct"], 50);
    assert_eq!(vote(&mut sol, m1, "yes").await, StatusCode::OK);
    let m2 = id_of(&a.post("/api/motions", adopt(board, "Studio hours")).await);
    assert_eq!(motion(&mut a, m2).await.unwrap()["threshold_pct"], 67);
    assert_eq!(vote(&mut a, m2, "yes").await, StatusCode::OK);
    let list = regs(&sol.get("/api/regulations").await);
    let art = list.iter().find(|r| r["title"] == "Art review").unwrap();
    let hours = list.iter().find(|r| r["title"] == "Studio hours").unwrap();
    assert_eq!(art["body_id"], council);
    assert_eq!(hours["body_id"], board);
    let (art_id, hours_id) = (art["id"].as_i64().unwrap(), hours["id"].as_i64().unwrap());

    // The council can't change the Board's regulation...
    for kind in ["amend", "repeal"] {
        let r = sol
            .post(
                "/api/motions",
                json!({ "body_id": council, "title": "Change it", "kind": kind,
                        "regulation_id": hours_id, "reg_text": "Fewer hours." }),
            )
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{kind}: {}", r.text);
    }
    // ...but the Board can change the council's.
    let m3 = id_of(
        &a.post(
            "/api/motions",
            json!({ "body_id": board, "title": "Tighten art review", "kind": "amend",
                    "regulation_id": art_id, "reg_text": "Art review, twice.", "open": true }),
        )
        .await,
    );
    assert_eq!(vote(&mut a, m3, "yes").await, StatusCode::OK);
    let list = regs(&sol.get("/api/regulations").await);
    let art = list.iter().find(|r| r["id"] == art_id).unwrap();
    assert_eq!(art["versions"][0]["text"], "Art review, twice.");
    assert_eq!(art["body_id"], council, "it still belongs to the council");

    // If the Board lets the council go mid-vote, its open change to the
    // council's regulation can no longer take effect. Both have voted, so
    // the council can't be moved directly.
    let m4 = id_of(
        &a.post(
            "/api/motions",
            json!({ "body_id": board, "title": "Repeal art review", "kind": "repeal",
                    "regulation_id": art_id, "open": true }),
        )
        .await,
    );
    let r = a
        .put(
            &format!("/api/bodies/{council}"),
            json!({ "name": "Art council", "kind": "council", "reg_threshold_pct": 50 }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let m5 = id_of(
        &a.post(
            "/api/motions",
            json!({ "body_id": board, "title": "Let the council go", "kind": "move",
                    "target_body_id": council, "open": true }),
        )
        .await,
    );
    assert_eq!(vote(&mut a, m5, "yes").await, StatusCode::OK);
    assert_eq!(motion(&mut a, m5).await.unwrap()["status"], "passed");
    assert_eq!(vote(&mut a, m4, "yes").await, StatusCode::OK);
    let m = motion(&mut a, m4).await.unwrap();
    assert_eq!(m["status"], "failed", "{m}");
    assert!(
        m["outcome"].as_str().unwrap().contains("no longer above"),
        "{m}"
    );
}

#[tokio::test]
async fn a_voting_bodys_seats_cant_change_by_moving_positions() {
    let app = app();
    let mut a = admin(&app).await;
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    let mut kit = invite(&mut a, "member", "Kit", "kit@studio.example").await;
    let kit_id = me(&mut kit).await["id"].as_i64().unwrap();
    let body = id_of(
        &a.post("/api/bodies", json!({ "name": "Board", "kind": "board" }))
            .await,
    );
    let seat = json!({ "name": "Board member", "seats": 3, "body_id": body });
    assert_eq!(a.post("/api/positions", seat).await.status, StatusCode::OK);
    let r = a
        .post(
            "/api/positions/board-member/terms",
            json!({ "user_id": jun_id }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let jun_term = r.body["id"].as_i64().unwrap();
    // The body starts voting: from now on its seats change by motion only.
    let r = jun
        .post(
            "/api/motions",
            json!({ "body_id": body, "title": "Begin", "kind": "general", "open": true }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    // Filling a position outside the body, then moving it in, would seat
    // Kit without a motion.
    assert_eq!(
        a.post("/api/positions", json!({ "name": "Extra seat" }))
            .await
            .status,
        StatusCode::OK
    );
    let r = a
        .post(
            "/api/positions/extra-seat/terms",
            json!({ "user_id": kit_id }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = a
        .put(
            "/api/positions/extra-seat",
            json!({ "name": "Extra seat", "body_id": body }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let bodies = a.get("/api/bodies").await.body;
    assert_eq!(bodies["bodies"][0]["members"], json!([jun_id]));

    // Moving a held seat out of the body, to end its term directly, is
    // refused too.
    let r = a
        .put(
            "/api/positions/board-member",
            json!({ "name": "Board member", "seats": 3 }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    assert_eq!(
        a.post(
            &format!("/api/positions/board-member/terms/{jun_term}/end"),
            json!({})
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // Editing a held seat without moving it still works.
    let r = a
        .put(
            "/api/positions/board-member",
            json!({ "name": "Board member", "seats": 4, "body_id": body }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

/// A held seat may move while no body involved has voted. A removal drafted
/// before the move, opened after it, must not end a term on a body that
/// didn't vote on it.
#[tokio::test]
async fn a_drafted_removal_cant_empty_a_seat_that_moved_to_another_body() {
    let app = app();
    let mut a = admin(&app).await;
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    let mut kit = invite(&mut a, "member", "Kit", "kit@studio.example").await;
    let kit_id = me(&mut kit).await["id"].as_i64().unwrap();
    let mut bodies = vec![];
    for name in ["Club", "Council"] {
        let b = json!({ "name": name, "kind": "committee" });
        bodies.push(id_of(&a.post("/api/bodies", b).await));
    }
    let (club, council) = (bodies[0], bodies[1]);
    let mut terms = vec![];
    for (name, key, uid) in [
        ("Club head", "club-head", jun_id),
        ("Club seat", "club-seat", kit_id),
    ] {
        let seat = json!({ "name": name, "body_id": club });
        assert_eq!(a.post("/api/positions", seat).await.status, StatusCode::OK);
        let r = a
            .post(
                &format!("/api/positions/{key}/terms"),
                json!({ "user_id": uid }),
            )
            .await;
        terms.push(id_of(&r));
    }
    let m = id_of(
        &jun.post(
            "/api/motions",
            json!({ "body_id": club, "title": "Out", "kind": "remove", "term_id": terms[1] }),
        )
        .await,
    );
    let r = a
        .put(
            "/api/positions/club-seat",
            json!({ "name": "Club seat", "body_id": council }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // The council starts voting: from now on only its motions end its terms.
    let begin = json!({ "body_id": council, "title": "Begin", "kind": "general", "open": true });
    id_of(&kit.post("/api/motions", begin).await);

    let r = jun.post(&format!("/api/motions/{m}/open"), json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // Jun and only Jun sits on the club now, so this vote decides it.
    assert_eq!(vote(&mut jun, m, "yes").await, StatusCode::OK);
    let m = motion(&mut jun, m).await.unwrap();
    let list = a.get("/api/bodies").await.body;
    let c = list["bodies"].as_array().unwrap();
    let c = c.iter().find(|b| b["id"] == council).unwrap();
    assert_eq!(c["members"], json!([kit_id]), "{m}");
    assert_eq!(m["status"], "failed", "{m}");
    let why = m["outcome"].as_str().unwrap();
    assert!(why.contains("the seat moved to another body"), "{m}");
}

/// The same when the seat was taken off every body: a seat on no body isn't
/// the old body's to empty either.
#[tokio::test]
async fn a_drafted_removal_cant_empty_a_seat_that_left_every_body() {
    let app = app();
    let mut a = admin(&app).await;
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    let mut kit = invite(&mut a, "member", "Kit", "kit@studio.example").await;
    let kit_id = me(&mut kit).await["id"].as_i64().unwrap();
    let club = json!({ "name": "Club", "kind": "committee" });
    let club = id_of(&a.post("/api/bodies", club).await);
    let mut term = 0;
    for (name, key, uid) in [
        ("Club head", "club-head", jun_id),
        ("Club seat", "club-seat", kit_id),
    ] {
        let seat = json!({ "name": name, "body_id": club });
        assert_eq!(a.post("/api/positions", seat).await.status, StatusCode::OK);
        let url = format!("/api/positions/{key}/terms");
        term = id_of(&a.post(&url, json!({ "user_id": uid })).await);
    }
    let out = json!({ "body_id": club, "title": "Out", "kind": "remove", "term_id": term });
    let m = id_of(&jun.post("/api/motions", out).await);
    let off = json!({ "name": "Club seat", "body_id": null });
    let r = a.put("/api/positions/club-seat", off).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);

    let r = jun.post(&format!("/api/motions/{m}/open"), json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(vote(&mut jun, m, "yes").await, StatusCode::OK);
    let m = motion(&mut jun, m).await.unwrap();
    assert_eq!(m["status"], "failed", "{m}");
    let list = a.get("/api/positions").await.body;
    let seats = list["positions"].as_array().unwrap();
    let seat = seats.iter().find(|p| p["key"] == "club-seat").unwrap();
    assert_eq!(seat["holders"][0]["user_id"], kit_id, "{seat}");
}

#[tokio::test]
async fn only_someone_who_may_propose_there_opens_a_draft() {
    let app = app();
    let mut a = admin(&app).await;
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    let mut kit = invite(&mut a, "member", "Kit", "kit@studio.example").await;
    let kit_id = me(&mut kit).await["id"].as_i64().unwrap();
    let body = id_of(
        &a.post("/api/bodies", json!({ "name": "Board", "kind": "board" }))
            .await,
    );
    let seat = json!({ "name": "Board member", "seats": 3, "body_id": body });
    assert_eq!(a.post("/api/positions", seat).await.status, StatusCode::OK);
    let mut terms = vec![];
    for uid in [jun_id, kit_id] {
        let r = a
            .post(
                "/api/positions/board-member/terms",
                json!({ "user_id": uid }),
            )
            .await;
        terms.push(id_of(&r));
    }
    // Jun drafts a motion while on the board, then steps down.
    let draft = id_of(
        &jun.post(
            "/api/motions",
            json!({ "body_id": body, "title": "Later", "kind": "general" }),
        )
        .await,
    );
    let r = jun
        .post(
            &format!("/api/positions/board-member/terms/{}/end", terms[0]),
            json!({}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // No longer a member, and without governance.propose, Jun can't put
    // it to the board's vote.
    assert_eq!(
        jun.post(&format!("/api/motions/{draft}/open"), json!({}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(motion(&mut jun, draft).await.unwrap()["status"], "draft");
}

#[tokio::test]
async fn an_amendment_written_against_an_old_version_is_refused() {
    let app = app();
    let mut a = admin(&app).await;
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    let body = id_of(
        &a.post("/api/bodies", json!({ "name": "Board", "kind": "board" }))
            .await,
    );
    let r = a
        .post(
            "/api/positions",
            json!({ "name": "Board member", "body_id": body }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = a
        .post(
            "/api/positions/board-member/terms",
            json!({ "user_id": admin_id }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let pass = async |a: &mut Client, m: Value| {
        let id = id_of(&a.post("/api/motions", m).await);
        assert_eq!(vote(a, id, "yes").await, StatusCode::OK);
        assert_eq!(motion(a, id).await.unwrap()["status"], "passed");
    };
    pass(
        &mut a,
        json!({ "body_id": body, "title": "Adopt", "kind": "adopt", "reg_title": "Hours",
                "reg_text": "At most 45 hours.", "open": true }),
    )
    .await;
    let r1 = a.get("/api/regulations").await.body["regulations"][0]["id"]
        .as_i64()
        .unwrap();
    // Someone opens the form on version 1; meanwhile version 2 passes.
    pass(
        &mut a,
        json!({ "body_id": body, "title": "Add overtime pay", "kind": "amend",
                "regulation_id": r1, "reg_text": "At most 45 hours. Overtime is paid.",
                "reg_base_version": 1, "open": true }),
    )
    .await;
    // Their text, written against version 1, would silently drop version 2's
    // change, so it is refused rather than recorded against version 2.
    for kind in ["amend", "repeal"] {
        let r = a
            .post(
                "/api/motions",
                json!({ "body_id": body, "title": "Fewer hours", "kind": kind,
                        "regulation_id": r1, "reg_text": "At most 40 hours.",
                        "reg_base_version": 1, "open": true }),
            )
            .await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{kind}: {}", r.text);
    }
    let reg = &a.get("/api/regulations").await.body["regulations"][0];
    assert_eq!(
        reg["versions"][0]["text"],
        "At most 45 hours. Overtime is paid."
    );
    assert_eq!(reg["status"], "in_force");
}

/// Issue #44: `governance.manage` could put a voting body under a new body
/// directly, with no motion, and then rule over it from a body the same
/// person seated themselves in. Once a body has opened a motion, its parent
/// changes by motion only.
#[tokio::test]
async fn issue_44_a_voting_body_cant_be_put_under_a_new_body_directly() {
    let app = app();
    let mut a = admin(&app).await;
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    let board = id_of(
        &a.post("/api/bodies", json!({ "name": "Board", "kind": "board" }))
            .await,
    );
    let r = a
        .post(
            "/api/positions",
            json!({ "name": "Board seat", "body_id": board }),
        )
        .await;
    let key = r.body["key"].as_str().unwrap().to_string();
    a.post(
        &format!("/api/positions/{key}/terms"),
        json!({ "user_id": admin_id }),
    )
    .await;
    // The Board has voted: it is a working body.
    let r = a
        .post(
            "/api/motions",
            json!({ "body_id": board, "title": "Begin", "kind": "general", "open": true }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // A new body that has never voted, so its seats can still be filled
    // directly: the admin seats themselves.
    let shadow = id_of(
        &a.post(
            "/api/bodies",
            json!({ "name": "Shadow", "kind": "council" }),
        )
        .await,
    );
    let r = a
        .post(
            "/api/positions",
            json!({ "name": "Shadow seat", "body_id": shadow }),
        )
        .await;
    let key = r.body["key"].as_str().unwrap().to_string();
    let r = a
        .post(
            &format!("/api/positions/{key}/terms"),
            json!({ "user_id": admin_id }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // Then the Board goes under it, with no motion.
    let r = a
        .put(
            &format!("/api/bodies/{board}"),
            json!({ "name": "Board", "kind": "board", "parent_id": shadow }),
        )
        .await;
    assert_ne!(
        r.status,
        StatusCode::OK,
        "a voting Board was put under a one-person body directly: {}",
        r.text
    );
}

#[tokio::test]
async fn powers_held_through_a_seat_can_be_used_but_not_passed_on() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let mut a = admin(&app).await;
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    let mut remy = invite(&mut a, "viewer", "Remy", "remy@studio.example").await;
    let remy_id = me(&mut remy).await["id"].as_i64().unwrap();
    let mut kit = invite(&mut a, "viewer", "Kit", "kit@studio.example").await;
    let kit_id = me(&mut kit).await["id"].as_i64().unwrap();
    let ok = |r: Res| assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let refused = |r: Res| {
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
        assert!(
            r.text.contains("your role") || r.text.contains("your own role"),
            "refused for another reason: {}",
            r.text
        );
    };
    let powers = json!(["people.manage", "governance.manage", "governance.appoint"]);

    // The admin sets up: a one-year chair, a deputy seat, an HR role, and a
    // council that hasn't voted yet, one of whose seats grants something.
    ok(a.post(
        "/api/positions",
        json!({ "name": "Chair", "term_days": 365, "permissions": powers }),
    )
    .await);
    ok(a.post(
        "/api/positions",
        json!({ "name": "Deputy", "permissions": ["governance.appoint"], "seats": 2 }),
    )
    .await);
    ok(a.post(
        "/api/roles",
        json!({ "name": "HR", "permissions": ["people.manage"] }),
    )
    .await);
    let council = id_of(
        &a.post(
            "/api/bodies",
            json!({ "name": "Council", "kind": "council" }),
        )
        .await,
    );
    ok(a.post(
        "/api/positions",
        json!({ "name": "Council chair", "body_id": council, "permissions": ["governance.manage"] }),
    )
    .await);
    ok(a.post(
        "/api/positions",
        json!({ "name": "Council member", "body_id": council, "seats": 3 }),
    )
    .await);
    let deputy_term = id_of(
        &a.post("/api/positions/deputy/terms", json!({ "user_id": kit_id }))
            .await,
    );
    ok(
        a.post("/api/positions/chair/terms", json!({ "user_id": jun_id }))
            .await,
    );

    // The API tells the app which powers can be passed on: the role's.
    let who = me(&mut jun).await;
    let has = |list: &str, p: &str| who[list].as_array().unwrap().iter().any(|x| x == p);
    assert!(has("permissions", "governance.manage"));
    assert!(!has("role_permissions", "governance.manage"));
    assert!(has("role_permissions", "entries.create"));

    // Positions: not a new one...
    refused(
        jun.post(
            "/api/positions",
            json!({ "name": "Shadow chair", "permissions": powers }),
        )
        .await,
    );
    // ...not an old one made stronger, though anything the role has is fine...
    ok(jun
        .post(
            "/api/positions",
            json!({ "name": "Helper", "seats": 3, "permissions": ["entries.create"] }),
        )
        .await);
    refused(
        jun.put(
            "/api/positions/helper",
            json!({ "name": "Helper", "seats": 3, "permissions": ["entries.create", "governance.manage"] }),
        )
        .await,
    );
    // ...not the chair's own seat with its term limit taken off...
    refused(
        jun.put(
            "/api/positions/chair",
            json!({ "name": "Chair", "seats": 2, "permissions": powers }),
        )
        .await,
    );
    // ...and not by putting someone in a seat the admin made.
    refused(
        jun.post("/api/positions/deputy/terms", json!({ "user_id": remy_id }))
            .await,
    );
    ok(jun
        .post("/api/positions/helper/terms", json!({ "user_id": jun_id }))
        .await);

    // Bodies: a member could vote anyone into the council's chair, so Jun
    // can't put anyone on it, directly or by moving a held seat there.
    refused(
        jun.post(
            "/api/positions/council-member/terms",
            json!({ "user_id": jun_id }),
        )
        .await,
    );
    refused(
        jun.put(
            "/api/positions/helper",
            json!({ "name": "Helper", "seats": 3, "permissions": ["entries.create"], "body_id": council }),
        )
        .await,
    );
    ok(a.post(
        "/api/positions/council-member/terms",
        json!({ "user_id": jun_id }),
    )
    .await);
    let club = id_of(
        &jun.post(
            "/api/bodies",
            json!({ "name": "Film club", "kind": "committee" }),
        )
        .await,
    );
    ok(jun
        .put(
            "/api/positions/helper",
            json!({ "name": "Helper", "seats": 3, "permissions": ["entries.create"], "body_id": club }),
        )
        .await);
    ok(jun
        .post("/api/positions/helper/terms", json!({ "user_id": remy_id }))
        .await);

    // Roles: not a new one, a stronger old one, or a change to or removal
    // of one that has the power.
    refused(
        jun.post(
            "/api/roles",
            json!({ "name": "Shadow", "permissions": ["people.manage"] }),
        )
        .await,
    );
    ok(jun
        .post(
            "/api/roles",
            json!({ "name": "Writer", "permissions": ["entries.create"] }),
        )
        .await);
    refused(
        jun.put(
            "/api/roles/writer",
            json!({ "name": "Writer", "permissions": ["entries.create", "people.manage"] }),
        )
        .await,
    );
    refused(
        jun.put("/api/roles/hr", json!({ "name": "HR", "permissions": [] }))
            .await,
    );
    refused(jun.delete("/api/roles/hr").await);

    // People: not by giving the role (to themselves or in an invite), by
    // taking it away, or by getting into an account that has the power by
    // role or by seat.
    refused(
        jun.put(
            &format!("/api/users/{jun_id}"),
            json!({ "name": "Jun", "role": "hr", "disabled": false }),
        )
        .await,
    );
    refused(jun.post("/api/invites", json!({ "role": "hr" })).await);
    refused(
        jun.post(&format!("/api/users/{kit_id}/reset-link"), json!({}))
            .await,
    );
    ok(jun
        .post(&format!("/api/users/{remy_id}/reset-link"), json!({}))
        .await);
    ok(jun
        .put(
            &format!("/api/users/{remy_id}"),
            json!({ "name": "Remy", "role": "writer", "disabled": false }),
        )
        .await);
    ok(a.put(
        &format!("/api/users/{remy_id}"),
        json!({ "name": "Remy", "role": "hr", "disabled": false }),
    )
    .await);
    refused(
        jun.put(
            &format!("/api/users/{remy_id}"),
            json!({ "name": "Remy", "role": "viewer", "disabled": false }),
        )
        .await,
    );
    refused(
        jun.post(&format!("/api/users/{remy_id}/reset-link"), json!({}))
            .await,
    );

    // Using the powers still works, also on seats that grant them.
    ok(jun
        .post(
            &format!("/api/positions/deputy/terms/{deputy_term}/end"),
            json!({ "reason": "Done" }),
        )
        .await);
    ok(jun
        .post("/api/positions/deputy/archive", json!({ "archived": true }))
        .await);

    // When the term runs out, nothing of the chair's is left with Jun.
    state
        .db
        .call(|c| {
            c.execute(
                "UPDATE position_terms SET ends_at = '2000-01-01T00:00:00Z' WHERE position_key = 'chair'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let left = me(&mut jun).await["permissions"].to_string();
    for p in powers.as_array().unwrap() {
        assert!(!left.contains(p.as_str().unwrap()), "{p} in {left}");
    }

    // That can't lock the studio out: there is always an active admin,
    // whose role can pass on everything.
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    assert_eq!(
        a.put(
            &format!("/api/users/{admin_id}"),
            json!({ "name": "Avery", "role": "member", "disabled": false }),
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    ok(
        a.post("/api/positions/chair/terms", json!({ "user_id": kit_id }))
            .await,
    );
}

/// Jun is a member whose one-year Chair seat manages people and positions.
/// She must not turn that into a lasting seat on the council, which grants
/// more, by getting its voters' votes, taking them off, or bending its rule.
#[tokio::test]
async fn a_seats_powers_cant_capture_a_body_that_grants_more() {
    let mut kept = vec![];
    for route in [
        "reset link",
        "earlier reset link",
        "end term",
        "move seat off",
        "deactivate",
        "voting rule",
        "casting vote",
    ] {
        let state = AppState::new(Config::for_tests()).unwrap();
        let app = router(state.clone());
        let mut a = admin(&app).await;
        let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
        let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
        let mut remy = invite(&mut a, "viewer", "Remy", "remy@studio.example").await;
        let remy_id = me(&mut remy).await["id"].as_i64().unwrap();
        let powers = json!(["people.manage", "governance.manage", "governance.appoint"]);
        a.post(
            "/api/positions",
            json!({ "name": "Chair", "term_days": 365, "permissions": powers }),
        )
        .await;
        let b = id_of(
            &a.post(
                "/api/bodies",
                json!({ "name": "Council", "kind": "council" }),
            )
            .await,
        );
        a.post(
            "/api/positions",
            json!({ "name": "Council chair", "body_id": b, "permissions": ["governance.manage"] }),
        )
        .await;
        for name in ["Council member", "Council guest"] {
            a.post(
                "/api/positions",
                json!({ "name": name, "body_id": b, "seats": 3 }),
            )
            .await;
        }
        a.post("/api/positions/chair/terms", json!({ "user_id": jun_id }))
            .await;
        let reset = format!("/api/users/{remy_id}/reset-link");
        let early = if route == "earlier reset link" {
            jun.post(&reset, json!({})).await.body["url"].clone()
        } else {
            Value::Null
        };
        let seat = "/api/positions/council-guest/terms";
        let term = id_of(&a.post(seat, json!({ "user_id": remy_id })).await);
        if !route.contains("reset link") {
            a.post(
                "/api/positions/council-member/terms",
                json!({ "user_id": jun_id }),
            )
            .await;
        }

        // Jun, by her seat only, tries to take the council over...
        let council = |quorum: i64, days: i64| json!({ "name": "Council", "kind": "council", "quorum_pct": quorum, "window_days": days });
        let mut voter = Client::new(&app);
        let r = match route {
            "reset link" => jun.post(&reset, json!({})).await,
            "earlier reset link" => {
                let token = early.as_str().unwrap().split('#').nth(1).unwrap();
                voter
                    .post(
                        "/api/invites/accept",
                        json!({ "token": token, "password": PW }),
                    )
                    .await
            }
            "end term" => jun.post(&format!("{seat}/{term}/end"), json!({})).await,
            "move seat off" => {
                jun.put(
                    "/api/positions/council-guest",
                    json!({ "name": "Council guest", "seats": 3 }),
                )
                .await
            }
            "deactivate" => {
                jun.put(
                    &format!("/api/users/{remy_id}"),
                    json!({ "name": "Remy", "role": "viewer", "disabled": true }),
                )
                .await
            }
            "voting rule" => jun.put(&format!("/api/bodies/{b}"), council(1, 1)).await,
            _ => {
                jun.post(
                    "/api/positions/studio-lead/terms",
                    json!({ "user_id": jun_id }),
                )
                .await
            }
        };
        if r.status != StatusCode::OK {
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{route}: {}", r.text);
            // Whoever uses a link isn't told whose seats stopped it.
            let why = if route == "earlier reset link" {
                "This link no longer works"
            } else {
                "Seats on Council come with permissions your role"
            };
            assert!(
                r.text.contains(why),
                "{route} refused for another reason: {}",
                r.text
            );
            continue;
        }

        // ...and elects herself to its open-ended chair.
        if route == "reset link" {
            let token = r.body["url"].as_str().unwrap().split('#').nth(1).unwrap();
            voter
                .post(
                    "/api/invites/accept",
                    json!({ "token": token, "password": PW }),
                )
                .await;
        }
        let c = if route.contains("reset link") {
            &mut voter
        } else {
            &mut jun
        };
        let m = c
            .post(
                "/api/motions",
                json!({ "body_id": b, "title": "Chair", "kind": "appoint", "position_key": "council-chair", "user_id": jun_id, "open": true }),
            )
            .await;
        let vote = format!("/api/motions/{}/vote", id_of(&m));
        c.post(&vote, json!({ "choice": "yes" })).await;
        if route == "casting vote" {
            remy.post(&vote, json!({ "choice": "no" })).await;
        }
        state
            .db
            .call(|c| {
                c.execute("UPDATE motions SET closes_at = '2000-01-01T00:00:00Z'", [])?;
                c.execute(
                    "UPDATE position_terms SET ends_at = '2000-01-01T00:00:00Z' WHERE position_key = 'chair'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        jun.get("/api/motions").await; // settles
        assert!(
            me(&mut jun).await["permissions"]
                .to_string()
                .contains("governance.manage"),
            "{route} got through, but this test's capture no longer works"
        );
        kept.push(route);
    }
    assert!(
        kept.is_empty(),
        "kept governance.manage past the term by: {kept:?}"
    );
}

/// What the rule above must leave alone.
#[tokio::test]
async fn guarding_a_body_leaves_ordinary_changes_alone() {
    let app = app();
    let mut a = admin(&app).await;
    let ok = |r: Res| assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    let mut remy = invite(&mut a, "viewer", "Remy", "remy@studio.example").await;
    let remy_id = me(&mut remy).await["id"].as_i64().unwrap();
    let mut kit = invite(&mut a, "viewer", "Kit", "kit@studio.example").await;
    let kit_id = me(&mut kit).await["id"].as_i64().unwrap();
    ok(a.post(
        "/api/positions",
        json!({ "name": "Chair", "permissions": ["people.manage", "governance.manage", "governance.appoint"] }),
    )
    .await);
    let mut bodies = vec![];
    for (name, perms) in [
        ("Council", json!(["governance.manage"])),
        ("Film club", json!([])),
    ] {
        let b = id_of(
            &a.post("/api/bodies", json!({ "name": name, "kind": "committee" }))
                .await,
        );
        ok(a.post(
            "/api/positions",
            json!({ "name": format!("{name} head"), "body_id": b, "permissions": perms }),
        )
        .await);
        ok(a.post(
            "/api/positions",
            json!({ "name": format!("{name} seat"), "body_id": b, "seats": 9 }),
        )
        .await);
        bodies.push(b);
    }
    let council_seat = "/api/positions/council-seat/terms";
    let mine = id_of(&a.post(council_seat, json!({ "user_id": jun_id })).await);
    let remys = id_of(&a.post(council_seat, json!({ "user_id": remy_id })).await);
    ok(
        a.post("/api/positions/chair/terms", json!({ "user_id": jun_id }))
            .await,
    );

    // A body whose seats grant nothing more is Jun's to run.
    let club_seat = "/api/positions/film-club-seat/terms";
    let kits = id_of(&jun.post(club_seat, json!({ "user_id": kit_id })).await);
    ok(jun
        .put(
            &format!("/api/bodies/{}", bodies[1]),
            json!({ "name": "Film club", "kind": "committee", "quorum_pct": 10 }),
        )
        .await);
    ok(jun
        .post(&format!("/api/users/{kit_id}/reset-link"), json!({}))
        .await);
    ok(jun
        .post(&format!("{club_seat}/{kits}/end"), json!({}))
        .await);

    // On the council: its name, a member's details, and her own seat.
    ok(jun
        .put(
            &format!("/api/bodies/{}", bodies[0]),
            json!({ "name": "Council", "kind": "council", "description": "Decides" }),
        )
        .await);
    ok(jun
        .put(
            &format!("/api/users/{remy_id}"),
            json!({ "name": "Remy R", "role": "viewer", "disabled": false }),
        )
        .await);
    ok(jun
        .post(&format!("{council_seat}/{mine}/end"), json!({}))
        .await);
    ok(a.post(council_seat, json!({ "user_id": jun_id })).await);

    // Someone who has left it can be deactivated; so can your own account.
    let kits = id_of(&a.post(council_seat, json!({ "user_id": kit_id })).await);
    ok(a.post(&format!("{council_seat}/{kits}/end"), json!({}))
        .await);
    let mut lou = invite(&mut a, "viewer", "Lou", "lou@studio.example").await;
    let lou_id = me(&mut lou).await["id"].as_i64().unwrap();
    let lous_link = jun
        .post(&format!("/api/users/{lou_id}/reset-link"), json!({}))
        .await;
    ok(jun
        .put(
            &format!("/api/users/{kit_id}"),
            json!({ "name": "Kit", "role": "viewer", "disabled": true }),
        )
        .await);
    ok(jun
        .put(
            &format!("/api/users/{jun_id}"),
            json!({ "name": "Jun", "role": "member", "disabled": true }),
        )
        .await);

    // Then the reset links she made stop working too.
    let token = lous_link.body["url"].as_str().unwrap().split('#').nth(1);
    let r = Client::new(&app)
        .post(
            "/api/invites/accept",
            json!({ "token": token, "password": PW }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    assert!(r.text.contains("no longer works"), "{}", r.text);

    // An admin can do all of it.
    ok(a.put(
        &format!("/api/bodies/{}", bodies[0]),
        json!({ "name": "Council", "kind": "council", "quorum_pct": 80 }),
    )
    .await);
    let link = a
        .post(&format!("/api/users/{remy_id}/reset-link"), json!({}))
        .await;
    let token = link.body["url"].as_str().unwrap().split('#').nth(1);
    ok(Client::new(&app)
        .post(
            "/api/invites/accept",
            json!({ "token": token, "password": PW }),
        )
        .await);
    ok(a.post(&format!("{council_seat}/{remys}/end"), json!({}))
        .await);
    ok(a.post(council_seat, json!({ "user_id": remy_id })).await);
    ok(a.put(
        &format!("/api/users/{remy_id}"),
        json!({ "name": "Remy", "role": "viewer", "disabled": true }),
    )
    .await);
}

#[tokio::test]
async fn an_archived_seats_powers_still_guard_its_body() {
    let app = app();
    let mut a = admin(&app).await;
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let id = me(&mut jun).await["id"].as_i64().unwrap();
    let b = id_of(
        &a.post(
            "/api/bodies",
            json!({ "name": "Council", "kind": "council" }),
        )
        .await,
    );
    a.post(
        "/api/positions",
        json!({ "name": "Chair", "permissions": ["governance.manage", "governance.appoint"] }),
    )
    .await;
    a.post(
        "/api/positions",
        json!({ "name": "Head", "body_id": b, "permissions": ["governance.manage"] }),
    )
    .await;
    a.post("/api/positions", json!({ "name": "Seat", "body_id": b }))
        .await;
    assert_eq!(
        a.post("/api/positions/head/archive", json!({ "archived": true }))
            .await
            .status,
        StatusCode::OK
    );
    a.post("/api/positions/chair/terms", json!({ "user_id": id }))
        .await;
    let r = jun
        .post("/api/positions/seat/terms", json!({ "user_id": id }))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.text.contains("your role"), "{}", r.text);
}

/// The studio, Jun with a one-year Chair seat, and a council whose open-ended
/// chair seat grants more than Jun's role has. `council` sits on it.
struct Council {
    admin: Client,
    jun: Client,
    jun_id: i64,
    other: Client,
    council: i64,
}

async fn council_with(app: &axum::Router, jun_sits: bool) -> Council {
    let mut admin = admin(app).await;
    let mut jun = invite(&mut admin, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    let mut other = invite(&mut admin, "viewer", "Remy", "remy@studio.example").await;
    let other_id = me(&mut other).await["id"].as_i64().unwrap();
    admin.post("/api/positions", json!({ "name": "Chair", "term_days": 365, "permissions": ["governance.manage", "governance.appoint"] })).await;
    let council = id_of(
        &admin
            .post(
                "/api/bodies",
                json!({ "name": "Council", "kind": "council" }),
            )
            .await,
    );
    admin.post("/api/positions", json!({ "name": "Council chair", "body_id": council, "permissions": ["governance.manage"] })).await;
    admin
        .post(
            "/api/positions",
            json!({ "name": "Council member", "body_id": council, "seats": 3 }),
        )
        .await;
    let mut seated = vec![other_id];
    if jun_sits {
        seated.push(jun_id);
    }
    for id in seated {
        let r = admin
            .post(
                "/api/positions/council-member/terms",
                json!({ "user_id": id }),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    }
    admin
        .post("/api/positions/chair/terms", json!({ "user_id": jun_id }))
        .await;
    Council {
        admin,
        jun,
        jun_id,
        other,
        council,
    }
}

/// A vote on Jun's own committee can't put her on the council by filling a
/// seat she moves there while the vote is open (review of #61).
#[tokio::test]
async fn a_seat_that_moved_isnt_filled_by_the_old_bodys_vote() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let Council {
        mut jun,
        jun_id,
        council,
        ..
    } = council_with(&app, false).await;
    let club = id_of(
        &jun.post(
            "/api/bodies",
            json!({ "name": "Club", "kind": "committee" }),
        )
        .await,
    );
    for name in ["Club head", "Club seat"] {
        jun.post("/api/positions", json!({ "name": name, "body_id": club }))
            .await;
    }
    jun.post(
        "/api/positions/club-head/terms",
        json!({ "user_id": jun_id }),
    )
    .await;
    let m = id_of(&jun.post("/api/motions", json!({ "body_id": club, "title": "Seat", "kind": "appoint", "position_key": "club-seat", "user_id": jun_id, "open": true })).await);
    let r = jun
        .put(
            "/api/positions/club-seat",
            json!({ "name": "Club seat", "body_id": council }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = jun
        .post(
            &format!("/api/motions/{m}/vote"),
            json!({ "choice": "yes" }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let motions = jun.get("/api/motions").await.body;
    assert!(
        motions["motions"][0]["outcome"]
            .as_str()
            .unwrap()
            .contains("the seat moved to another body"),
        "{}",
        motions["motions"][0]
    );
    let bodies = jun.get("/api/bodies").await.body;
    let c = bodies["bodies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == council)
        .unwrap()
        .clone();
    assert!(
        !c["members"].as_array().unwrap().contains(&json!(jun_id)),
        "{c}"
    );
}

/// The studio lead's vote breaks ties on every body they sit on, whenever
/// they join it. So choosing the lead, or moving that seat to a body that
/// would elect them, needs a role with everything every body's seats give:
/// not sitting on the council right now is no way round (review of #61).
#[tokio::test]
async fn choosing_the_studio_lead_needs_a_role_that_could_fill_every_body() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let Council {
        mut admin,
        mut jun,
        jun_id,
        mut other,
        ..
    } = council_with(&app, true).await;
    let lead = json!({ "user_id": jun_id });
    let r = jun
        .post("/api/positions/studio-lead/terms", lead.clone())
        .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "while seated: {}",
        r.text
    );
    // Stepping down first doesn't help: her earlier vote would still count.
    let terms = jun.get("/api/positions").await.body;
    let term = terms["positions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "council-member")
        .unwrap()["holders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["user_id"] == jun_id)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let r = jun
        .post(
            &format!("/api/positions/council-member/terms/{term}/end"),
            json!({}),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = jun
        .post("/api/positions/studio-lead/terms", lead.clone())
        .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "after stepping down: {}",
        r.text
    );
    // Nor does a committee of her own that would elect her.
    let club = id_of(
        &jun.post(
            "/api/bodies",
            json!({ "name": "Club", "kind": "committee" }),
        )
        .await,
    );
    let moved = json!({ "name": "Studio lead", "body_id": club });
    let r = jun.put("/api/positions/studio-lead", moved.clone()).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    // Renaming the seat in place is still hers to do, and an admin may do all of it.
    let r = jun
        .put(
            "/api/positions/studio-lead",
            json!({ "name": "Studio lead", "description": "Has the final say." }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = other
        .post("/api/positions/studio-lead/terms", lead.clone())
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    let r = admin.post("/api/positions/studio-lead/terms", lead).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = admin.put("/api/positions/studio-lead", moved).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

/// Makes a body with one seat and puts `uid` in it.
async fn body_of_one(a: &mut Client, name: &str, parent: Option<i64>, uid: i64) -> i64 {
    let body = id_of(
        &a.post(
            "/api/bodies",
            json!({ "name": name, "kind": "council", "parent_id": parent }),
        )
        .await,
    );
    let r = a
        .post(
            "/api/positions",
            json!({ "name": format!("{name} seat"), "body_id": body }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let key = r.body["key"].as_str().unwrap().to_string();
    let r = a
        .post(
            &format!("/api/positions/{key}/terms"),
            json!({ "user_id": uid }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    body
}

/// Puts a body somewhere directly, with no motion.
async fn put_under(a: &mut Client, body: i64, name: &str, parent: Option<i64>) -> StatusCode {
    a.put(
        &format!("/api/bodies/{body}"),
        json!({ "name": name, "kind": "council", "parent_id": parent }),
    )
    .await
    .status
}

async fn body_row(c: &mut Client, id: i64) -> Value {
    c.get("/api/bodies").await.body["bodies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == id)
        .unwrap()
        .clone()
}

fn move_motion(by: i64, target: i64, parent: Option<i64>) -> Value {
    json!({ "body_id": by, "title": "Move it", "kind": "move", "target_body_id": target,
            "new_parent_id": parent, "open": true })
}

#[tokio::test]
async fn nobody_gains_or_ends_rule_over_a_voted_body_without_a_motion() {
    let app = app();
    let mut a = admin(&app).await;
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    let mut sol = invite(&mut a, "member", "Sol", "sol@studio.example").await;
    let sol_id = me(&mut sol).await["id"].as_i64().unwrap();
    let mut jun = invite(&mut a, "member", "Jun", "jun@studio.example").await;
    let jun_id = me(&mut jun).await["id"].as_i64().unwrap();
    const OK: StatusCode = StatusCode::OK;
    const NO: StatusCode = StatusCode::BAD_REQUEST;

    // Board > Council > Crew, and a Shadow outside. Until something votes,
    // governance.manage arranges them freely.
    let board = body_of_one(&mut a, "Board", None, admin_id).await;
    let council = body_of_one(&mut a, "Council", Some(board), sol_id).await;
    let crew = body_of_one(&mut a, "Crew", Some(council), jun_id).await;
    let shadow = body_of_one(&mut a, "Shadow", None, admin_id).await;
    assert_eq!(
        put_under(&mut a, council, "Council", Some(shadow)).await,
        OK
    );
    assert_eq!(put_under(&mut a, council, "Council", Some(board)).await, OK);
    assert_eq!(body_row(&mut a, council).await["parent_by_motion"], false);

    // A draft isn't a vote yet; opening one is.
    let first = id_of(
        &jun.post(
            "/api/motions",
            json!({ "body_id": crew, "title": "Begin", "kind": "general" }),
        )
        .await,
    );
    assert_eq!(body_row(&mut a, crew).await["parent_by_motion"], false);
    assert_eq!(
        jun.post(&format!("/api/motions/{first}/open"), json!({}))
            .await
            .status,
        OK
    );

    // Only the Crew has voted, but moving any body above it would move it
    // along: put the Council under the Shadow and the Shadow rules the Crew.
    for (id, name) in [(crew, "Crew"), (council, "Council"), (board, "Board")] {
        assert_eq!(body_row(&mut a, id).await["parent_by_motion"], true);
        assert_eq!(
            put_under(&mut a, id, name, Some(shadow)).await,
            NO,
            "{name}"
        );
    }
    // Taking it out from under the Board is refused as well.
    assert_eq!(put_under(&mut a, council, "Council", None).await, NO);
    assert_eq!(put_under(&mut a, crew, "Crew", Some(board)).await, NO);
    // Everything else about them can still be edited...
    assert_eq!(
        put_under(&mut a, council, "Art council", Some(board)).await,
        OK
    );
    // ...a new body starts with nothing below it...
    let r = a
        .post(
            "/api/bodies",
            json!({ "name": "Above", "kind": "council", "children": [crew], "id": council }),
        )
        .await;
    assert_eq!(r.status, OK, "{}", r.text);
    assert_eq!(body_row(&mut a, crew).await["parent_id"], council);
    // ...and a body that hasn't voted moves freely, under a voted one too.
    assert_eq!(body_row(&mut a, shadow).await["parent_by_motion"], false);
    assert_eq!(put_under(&mut a, shadow, "Shadow", Some(crew)).await, OK);
    assert_eq!(put_under(&mut a, shadow, "Shadow", None).await, OK);

    // Motions: a body can't take what it doesn't rule...
    for bad in [
        move_motion(shadow, council, Some(shadow)),
        // ...a lower body can't slip out from under a higher one, itself or
        // with one below it...
        move_motion(crew, crew, None),
        move_motion(council, council, Some(shadow)),
        move_motion(council, crew, Some(shadow)),
        // ...and the usual rules on places hold.
        move_motion(board, board, Some(crew)),
        move_motion(board, board, Some(board)),
        move_motion(board, council, Some(board)),
        move_motion(board, council, Some(999)),
        move_motion(board, 999, None),
        json!({ "body_id": board, "title": "Which?", "kind": "move" }),
        json!({ "body_id": board, "title": "Quietly", "kind": "move", "target_body_id": council,
                "new_parent_id": null, "visibility": "body" }),
    ] {
        let r = a.post("/api/motions", bad.clone()).await;
        assert_eq!(r.status, NO, "{bad}: {}", r.text);
    }

    // The Council places a body below it, still under the Board. It takes
    // the votes a regulation would (two thirds here).
    let m = id_of(
        &sol.post("/api/motions", move_motion(council, crew, Some(board)))
            .await,
    );
    assert_eq!(motion(&mut sol, m).await.unwrap()["threshold_pct"], 67);
    assert_eq!(body_row(&mut a, crew).await["parent_id"], council);
    assert_eq!(vote(&mut sol, m, "yes").await, OK);
    let row = motion(&mut sol, m).await.unwrap();
    assert_eq!(row["status"], "passed", "{row}");
    assert_eq!(
        (
            row["target_body_id"].as_i64(),
            row["new_parent_id"].as_i64()
        ),
        (Some(crew), Some(board))
    );
    assert_eq!(body_row(&mut a, crew).await["parent_id"], board);

    // The Board decides whether the Shadow gets the Crew: not on a no...
    let m = id_of(
        &a.post("/api/motions", move_motion(board, crew, Some(shadow)))
            .await,
    );
    assert_eq!(vote(&mut a, m, "no").await, OK);
    assert_eq!(body_row(&mut a, crew).await["parent_id"], board);
    // ...and on a yes. Once it has let go, its other open motion about the
    // Crew can't take effect.
    let late = id_of(&a.post("/api/motions", move_motion(board, crew, None)).await);
    let m = id_of(
        &a.post("/api/motions", move_motion(board, crew, Some(shadow)))
            .await,
    );
    assert_eq!(vote(&mut a, m, "yes").await, OK);
    assert_eq!(body_row(&mut a, crew).await["parent_id"], shadow);
    assert_eq!(vote(&mut a, late, "yes").await, OK);
    let row = motion(&mut a, late).await.unwrap();
    assert_eq!(row["status"], "failed", "{row}");
    assert!(
        row["outcome"]
            .as_str()
            .unwrap()
            .contains("couldn't take effect"),
        "{row}"
    );
    assert_eq!(body_row(&mut a, crew).await["parent_id"], shadow);
    let hist = jun.get("/api/activity").await.text;
    assert!(
        hist.contains("body.moved") && hist.contains("under Shadow"),
        "{hist}"
    );

    // A top body that has voted puts itself under another by its own motion.
    let m = id_of(
        &a.post("/api/motions", move_motion(board, board, Some(shadow)))
            .await,
    );
    assert_eq!(vote(&mut a, m, "yes").await, OK);
    assert_eq!(body_row(&mut a, board).await["parent_id"], shadow);
}

#[tokio::test]
async fn where_a_vote_would_put_a_body_stays_put_until_the_vote_ends() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let mut a = admin(&app).await;
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    let mut sol = invite(&mut a, "member", "Sol", "sol@studio.example").await;
    let sol_id = me(&mut sol).await["id"].as_i64().unwrap();
    const OK: StatusCode = StatusCode::OK;
    const NO: StatusCode = StatusCode::BAD_REQUEST;

    // Hall > Design, and a Shadow outside. None of them has voted, so
    // governance.manage arranges them freely until the Board is asked to put
    // its Crew under Design.
    let board = body_of_one(&mut a, "Board", None, sol_id).await;
    let crew = body_of_one(&mut a, "Crew", Some(board), sol_id).await;
    let hall = body_of_one(&mut a, "Hall", None, admin_id).await;
    let design = body_of_one(&mut a, "Design", Some(hall), admin_id).await;
    let shadow = body_of_one(&mut a, "Shadow", None, admin_id).await;
    let draft = id_of(
        &sol.post(
            "/api/motions",
            json!({ "body_id": board, "title": "Move it", "kind": "move",
                    "target_body_id": crew, "new_parent_id": design }),
        )
        .await,
    );
    assert_eq!(put_under(&mut a, design, "Design", None).await, OK);
    assert_eq!(put_under(&mut a, design, "Design", Some(hall)).await, OK);
    assert_eq!(
        sol.post(&format!("/api/motions/{draft}/open"), json!({}))
            .await
            .status,
        OK
    );

    // Slipping the Shadow in above Design, at any level, would hand it the
    // Crew when the vote passes, though nobody voted for that.
    assert_eq!(put_under(&mut a, design, "Design", Some(shadow)).await, NO);
    assert_eq!(put_under(&mut a, design, "Design", None).await, NO);
    assert_eq!(put_under(&mut a, hall, "Hall", Some(shadow)).await, NO);
    // Bodies the vote doesn't lead to still move, and so does the rest of
    // what the form saves.
    assert_eq!(put_under(&mut a, shadow, "Shadow", Some(hall)).await, OK);
    assert_eq!(put_under(&mut a, shadow, "Shadow", None).await, OK);
    assert_eq!(put_under(&mut a, design, "Art", Some(hall)).await, OK);

    // A vote of its own still moves the destination, as it could afterwards.
    let own = id_of(
        &a.post("/api/motions", move_motion(hall, hall, Some(shadow)))
            .await,
    );
    assert_eq!(vote(&mut a, own, "yes").await, OK);
    assert_eq!(body_row(&mut a, hall).await["parent_id"], shadow);
    assert_eq!(put_under(&mut a, design, "Art", None).await, NO);

    // Once the vote ends without moving anything, they're free again.
    assert_eq!(vote(&mut sol, draft, "no").await, OK);
    assert_eq!(put_under(&mut a, design, "Art", None).await, OK);
    // The same when nobody votes and its days run out.
    id_of(
        &sol.post("/api/motions", move_motion(board, crew, Some(design)))
            .await,
    );
    assert_eq!(put_under(&mut a, design, "Art", Some(hall)).await, NO);
    state
        .db
        .call(|c| {
            c.execute(
                "UPDATE motions SET closes_at = '2000-01-01T00:00:00Z' WHERE status = 'open'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(put_under(&mut a, design, "Art", Some(hall)).await, OK);
}

#[tokio::test]
async fn a_move_needs_the_higher_of_the_bodys_two_majorities() {
    let app = app();
    let mut a = admin(&app).await;
    let admin_id = me(&mut a).await["id"].as_i64().unwrap();
    let top = body_of_one(&mut a, "Top", None, admin_id).await;
    for (i, (ordinary, regulations)) in [(80, 50), (50, 80)].into_iter().enumerate() {
        let name = format!("Body {i}");
        let body = body_of_one(&mut a, &name, None, admin_id).await;
        let r = a
            .put(
                &format!("/api/bodies/{body}"),
                json!({ "name": name, "kind": "council", "threshold_pct": ordinary,
                        "reg_threshold_pct": regulations }),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        let m = id_of(
            &a.post("/api/motions", move_motion(body, body, Some(top)))
                .await,
        );
        assert_eq!(motion(&mut a, m).await.unwrap()["threshold_pct"], 80);
    }
}

#[tokio::test]
async fn a_moved_body_brings_the_depth_below_it() {
    let app = app();
    let mut a = admin(&app).await;
    let mut chain = async |prefix: &str, n: usize| {
        let mut ids: Vec<i64> = vec![];
        for i in 0..n {
            let r = a
                .post(
                    "/api/bodies",
                    json!({ "name": format!("{prefix}{i}"), "kind": "council", "parent_id": ids.last() }),
                )
                .await;
            ids.push(id_of(&r));
        }
        ids
    };
    let top = chain("T", 5).await;
    let five = chain("F", 5).await;
    let six = chain("S", 6).await;
    // At most 10 deep in all: 5 under 5 fits, 6 under 5 doesn't.
    assert_eq!(
        put_under(&mut a, six[0], "S0", Some(top[4])).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_under(&mut a, five[0], "F0", Some(top[4])).await,
        StatusCode::OK
    );
}

/// Every place that takes a link takes only web and mail ones: the app puts
/// them in the page for everyone who can see the entry.
#[tokio::test]
async fn a_link_that_could_run_script_is_refused_in_every_field() {
    let app = app();
    let mut a = admin(&app).await;
    let field = json!({ "key": "site", "label": "Site", "type": "url" });
    let r = a
        .post(
            "/api/info-types",
            json!({ "name": "Vendor", "fields": [field] }),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let card = |link: &str, kind: &str| match kind {
        "info" => {
            json!({ "kind": kind, "title": "x", "info_type_id": 1, "data": { "values": { "site": link } } })
        }
        "monitor" => json!({ "kind": kind, "title": "x", "data": { "source_url": link } }),
        _ => {
            json!({ "kind": kind, "title": "x", "date_start": "2026-03-14T18:00:00Z", "data": { "link": link } })
        }
    };
    for kind in ["meeting", "event", "monitor", "info"] {
        for bad in [
            "javascript:alert(1)",
            " JaVaScRiPt:alert(1)",
            "data:text/html,hi",
            "vbscript:x",
            "//x",
        ] {
            let r = a.post("/api/entries", card(bad, kind)).await;
            assert_eq!(
                r.status,
                StatusCode::BAD_REQUEST,
                "{kind} {bad}: {}",
                r.text
            );
        }
        let r = a
            .post("/api/entries", card("https://studio.example/a", kind))
            .await;
        assert_eq!(r.status, StatusCode::OK, "{kind}: {}", r.text);
    }
}

/// One person can't fill the studio's database or everyone's screen.
#[tokio::test]
async fn what_people_type_has_a_limit() {
    let app = app();
    let mut a = admin(&app).await;
    let note = |title: usize, body: usize| json!({ "kind": "note", "title": "x".repeat(title), "body": "x".repeat(body) });
    assert_eq!(
        a.post("/api/entries", note(200, 100_000)).await.status,
        StatusCode::OK
    );
    for (title, body) in [(201, 1), (1, 100_001)] {
        let r = a.post("/api/entries", note(title, body)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{title} {body}");
    }
    let comment = |n: usize| json!({ "body": "x".repeat(n) });
    let path = "/api/entries/1/comments";
    assert_eq!(a.post(path, comment(10_000)).await.status, StatusCode::OK);
    assert_eq!(
        a.post(path, comment(10_001)).await.status,
        StatusCode::BAD_REQUEST
    );

    // Every field within its limit, and together too much.
    let items: Vec<Value> = (0..100)
        .map(|_| json!({ "text": "\u{1F600}".repeat(300) }))
        .collect();
    let r = a
        .post(
            "/api/entries",
            json!({ "kind": "goal", "title": "x", "data": { "key_results": items } }),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    // And nothing over a megabyte is read at all.
    let r = a.post("/api/entries", note(1, 1024 * 1024)).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", r.text);
}
