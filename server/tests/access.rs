//! Who can reach what, over HTTP: every route in the router signed out and as
//! somebody whose role allows nothing, hidden entries on every route that
//! touches one, and access that has to end (time, sign-out, deactivation).

use std::collections::BTreeSet;
use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use dashboard_server::config::{Config, GoogleConfig};
use dashboard_server::{AppState, auth, crypto, google, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const PW: &str = "a long enough password";
/// In the title or text of everything the walks must never show.
const SECRET: &str = "umbral";

struct Res {
    status: StatusCode,
    body: Value,
    text: String,
    headers: HeaderMap,
}

struct Studio {
    state: AppState,
    app: Router,
    /// The first admin, user 1.
    admin: Person,
}

#[derive(Clone)]
struct Person {
    id: i64,
    cookie: String,
}

impl Studio {
    async fn new() -> Self {
        Self::with(Config::for_tests()).await
    }

    async fn with(config: Config) -> Self {
        let state = AppState::new(config).unwrap();
        let app = router(state.clone());
        let r = request(
            &app,
            "POST",
            "/api/setup",
            &[("x-roma-request", "1")],
            Some(json!({ "code": "test-setup-token-123456", "name": "Avery",
                         "email": "avery@studio.example", "password": PW })),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        let admin = Person {
            id: 1,
            cookie: cookie(&r),
        };
        let small = include_str!("small_numbers.sql");
        state.db.with(|c| Ok(c.execute_batch(small)?)).unwrap();
        Studio { state, app, admin }
    }

    async fn send(&self, who: Option<&Person>, method: &str, path: &str, body: Value) -> Res {
        let mut h = vec![("x-roma-request", "1")];
        if let Some(p) = who {
            h.push(("cookie", p.cookie.as_str()));
        }
        request(&self.app, method, path, &h, Some(body)).await
    }

    async fn get(&self, who: &Person, path: &str) -> Res {
        self.send(Some(who), "GET", path, json!({})).await
    }

    /// Does it as the admin, who may do everything here.
    async fn set_up(&self, method: &str, path: &str, body: Value) -> Value {
        let r = self.send(Some(&self.admin), method, path, body).await;
        assert_eq!(r.status, StatusCode::OK, "{method} {path}: {}", r.text);
        r.body
    }

    /// Someone new whose role has exactly `permissions`.
    async fn person(&self, name: &str, permissions: &[&str]) -> Person {
        let role = self
            .set_up(
                "POST",
                "/api/roles",
                json!({ "name": format!("{name} role"), "permissions": permissions }),
            )
            .await;
        let link = self
            .set_up(
                "POST",
                "/api/invites",
                json!({ "role": role["key"], "email": email(name) }),
            )
            .await;
        let r = self.accept(&token(&link), name, PW).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        let mut p = Person {
            id: 0,
            cookie: cookie(&r),
        };
        p.id = self.get(&p, "/api/auth/me").await.body["id"]
            .as_i64()
            .unwrap();
        p
    }

    async fn accept(&self, token: &str, name: &str, password: &str) -> Res {
        self.send(
            None,
            "POST",
            "/api/invites/accept",
            json!({ "token": token, "name": name, "email": email(name), "password": password }),
        )
        .await
    }

    /// Neither the invite page nor setting a password takes the link.
    async fn link_is_dead(&self, token: &str) {
        let r = self
            .send(
                None,
                "POST",
                "/api/invites/lookup",
                json!({ "token": token }),
            )
            .await;
        assert_eq!(r.body, json!({ "valid": false }));
        let r = self.accept(token, "Late", "another long password").await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
        assert!(!r.headers.contains_key("set-cookie"));
    }

    async fn sign_in(&self, name: &str, password: &str) -> Res {
        self.send(
            None,
            "POST",
            "/api/auth/login",
            json!({ "email": email(name), "password": password }),
        )
        .await
    }

    /// A new session for the same person, without the slow password check.
    async fn again(&self, p: &Person) -> Person {
        let id = p.id;
        let token = self
            .state
            .db
            .call(move |c| auth::create_session(c, id, "test"))
            .await
            .unwrap();
        Person {
            id,
            cookie: format!("roma_session={token}"),
        }
    }
}

async fn request(
    app: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Res {
    let mut b = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        b = b.header(*k, *v);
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
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).to_string();
    Res {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        text,
        headers,
    }
}

fn email(name: &str) -> String {
    format!("{}@studio.example", name.to_lowercase())
}

fn cookie(r: &Res) -> String {
    let c = r.headers["set-cookie"].to_str().unwrap();
    c.split(';').next().unwrap().to_string()
}

fn token(link: &Value) -> String {
    let url = link["url"].as_str().unwrap();
    url.split('#').nth(1).unwrap().to_string()
}

fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap()
}

// ---------- every route ----------

/// Every path the router answers, read from the router itself, so a route
/// added anywhere is walked without anyone listing it here.
fn paths(app: &Router) -> Vec<String> {
    let shown = format!("{app:?}");
    let mut out: Vec<String> = shown
        .split("RouteId(")
        .filter_map(|s| s.split_once("): \"")?.1.split_once('"'))
        .map(|(path, _)| path.to_string())
        // axum's own entries for "no such page".
        .filter(|p| p.len() > 1 && !p.contains("__private"))
        .collect();
    out.sort();
    out.dedup();
    // If axum ever shows its routes another way, say so, not "all is well".
    for known in ["/api/entries/{id}", "/v1/ingest", "/feed/{token}"] {
        assert!(out.iter().any(|p| p == known), "{known} not in {shown}");
    }
    out
}

/// Things for the routes to find. Entry 1 is open to everyone signed in; what
/// carries `SECRET` belongs to a team, a body or an admin.
async fn furnished() -> Studio {
    let mut cfg = Config::for_tests();
    cfg.health.agent_scores_repo = Some("ROMAGroup/AgentEvals".into());
    let s = Studio::with(cfg).await;
    let team = id(&s
        .set_up(
            "POST",
            "/api/teams",
            json!({ "name": "Art", "kind": "team" }),
        )
        .await);
    let open = s
        .set_up(
            "POST",
            "/api/entries",
            json!({ "kind": "monitor", "title": "Frame time" }),
        )
        .await;
    assert_eq!((team, id(&open)), (1, 1));
    s.set_up("POST", "/api/entries/1/readings", json!({ "value": 16 }))
        .await;
    s.set_up("POST", "/api/entries/1/comments", json!({ "body": "Fine" }))
        .await;
    s.set_up(
        "POST",
        "/api/entries",
        json!({ "kind": "note", "title": format!("{SECRET} budget"), "tags": [SECRET],
                "visibility": "team", "team_id": team }),
    )
    .await;
    s.set_up(
        "POST",
        "/api/projects",
        json!({ "slug": "hidden", "name": format!("{SECRET} engine"),
                "visibility": "team", "team_id": team }),
    )
    .await;
    s.set_up(
        "POST",
        "/api/projects/hidden/tokens",
        json!({ "name": "build machine", "scope": "ingest" }),
    )
    .await;
    s.set_up(
        "POST",
        "/api/info-types",
        json!({ "name": "Vendor", "fields": [] }),
    )
    .await;
    s.set_up("POST", "/api/invites", json!({ "role": "viewer" }))
        .await;
    // A motion only its body may read, so motion 1 is a real one.
    let body = s
        .set_up(
            "POST",
            "/api/bodies",
            json!({ "name": "Board", "kind": "council" }),
        )
        .await;
    let seat = s
        .set_up(
            "POST",
            "/api/positions",
            json!({ "name": "Board seat", "body_id": body["id"] }),
        )
        .await;
    s.set_up(
        "POST",
        &format!("/api/positions/{}/terms", seat["key"].as_str().unwrap()),
        json!({ "user_id": 1 }),
    )
    .await;
    s.set_up(
        "POST",
        "/api/motions",
        json!({ "body_id": body["id"], "title": format!("{SECRET} sale"), "text": SECRET,
                "kind": "general", "visibility": "body", "open": true }),
    )
    .await;
    s
}

fn fill(path: &str) -> String {
    path.replace("{slug}", "hidden")
        .replace("{key}", "member")
        .replace("{sha}", &"a".repeat(40))
        .replace("{kind}", "instance")
        .replace("{file}", "hidden.svg")
        .replace("{token}", "guess.ics")
        .replace("{user_id}", "1")
        .replace("{id}", "1")
}

/// A body good enough for every route to read, so a refusal is about who
/// asks and not about what they sent.
fn any_body() -> Value {
    json!({
        "name": "x", "title": "x", "kind": "note", "role": "viewer", "email": "x@studio.example",
        "code": "x", "token": "x", "password": PW, "current": "not my password", "new": PW,
        "visibility": "studio", "fields": [], "permissions": [], "user_id": 1, "value": 1,
        "body": "x", "body_id": 1, "choice": "yes", "calendar_id": "primary", "scope": "read",
        "slug": "x", "disabled": false, "archived": false,
    })
}

/// Asks every route, with every method it answers, and returns what came back.
/// `who` gets a new session each time, as one of the routes signs out.
async fn walk(s: &Studio, who: Option<&Person>) -> Vec<(String, Res)> {
    let mut out = vec![];
    for path in paths(&s.app) {
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            let p = match who {
                Some(p) => Some(s.again(p).await),
                None => None,
            };
            let r = s.send(p.as_ref(), method, &fill(&path), any_body()).await;
            if r.status != StatusCode::METHOD_NOT_ALLOWED {
                out.push((format!("{method} {path}"), r));
            }
        }
    }
    out
}

/// Compares a walk with what is expected: `usual`, except for the routes
/// `listed` with an answer of their own. No answer may hold `SECRET`.
fn check_walk(walked: &[(String, Res)], usual: u16, listed: &[(&str, u16)]) {
    let mut wrong = vec![];
    for (route, r) in walked {
        let want = listed
            .iter()
            .find(|(l, _)| l == route)
            .map_or(usual, |l| l.1);
        if r.status.as_u16() != want {
            wrong.push(format!("{route}: {} instead of {want}", r.status.as_u16()));
        }
        if r.text.to_lowercase().contains(SECRET) {
            wrong.push(format!("{route} shows something hidden: {}", r.text));
        }
    }
    let seen: BTreeSet<&str> = walked.iter().map(|(r, _)| r.as_str()).collect();
    for (l, _) in listed.iter().filter(|(l, _)| !seen.contains(l)) {
        wrong.push(format!("{l} is listed but there is no such route"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Routes that answer someone signed out. A new route belongs here only if
/// strangers may use it. The project and badge reads are open for public
/// projects; this one belongs to a team, so it must look missing.
const OPEN: &[(&str, u16)] = &[
    ("GET /api/health", 200),
    ("GET /api/ready", 200),
    ("GET /api/meta", 200),
    ("GET /api/setup", 200),
    ("POST /api/setup", 403),
    ("POST /api/auth/login", 400),
    ("POST /api/auth/logout", 200),
    ("POST /api/invites/lookup", 200),
    ("POST /api/invites/accept", 400),
    ("GET /api/google/callback", 303),
    ("GET /feed/{token}", 404),
    ("GET /build/{file}", 404),
    ("GET /coverage/{file}", 404),
    ("GET /health/{file}", 404),
    ("GET /status/{file}", 404),
    ("GET /tests/{file}", 404),
    ("GET /api/projects", 200),
    ("GET /api/projects/{slug}/checks", 404),
    ("GET /api/projects/{slug}/commits/{sha}", 404),
    ("GET /api/projects/{slug}/history", 404),
    ("GET /api/projects/{slug}/runs/{id}", 404),
    ("GET /api/projects/{slug}/sourcecontrol", 404),
    ("GET /api/projects/{slug}/sourcecontrol/{kind}/{id}", 404),
    ("GET /api/projects/{slug}/status", 404),
    ("GET /v1/projects", 200),
    ("GET /v1/projects/{slug}/checks", 404),
    ("GET /v1/projects/{slug}/commits/{sha}", 404),
    ("GET /v1/projects/{slug}/history", 404),
    ("GET /v1/projects/{slug}/runs/{id}", 404),
    ("GET /v1/projects/{slug}/sourcecontrol", 404),
    ("GET /v1/projects/{slug}/sourcecontrol/{kind}/{id}", 404),
    ("GET /v1/projects/{slug}/status", 404),
];

/// What signing in adds for a role that allows nothing: reading what the
/// studio shares, and their own account. A new route belongs here only if
/// everyone with an account may use it.
const SIGNED_IN: &[(&str, u16)] = &[
    ("GET /api/activity", 200),
    ("GET /api/agents", 200),
    ("GET /api/auth/me", 200),
    ("GET /api/bodies", 200),
    ("GET /api/entries", 200),
    ("GET /api/entries/{id}", 200),
    // Entry 1 has no date.
    ("GET /api/entries/{id}/calendar.ics", 404),
    ("GET /api/google", 200),
    ("GET /api/info-types", 200),
    ("PUT /api/me", 200),
    ("GET /api/me/calendar-feed", 200),
    ("POST /api/me/calendar-feed", 200),
    ("DELETE /api/me/calendar-feed", 200),
    ("POST /api/me/password", 400),
    ("POST /api/me/sign-out-everywhere", 200),
    ("GET /api/motions", 200),
    ("GET /api/motions/waiting", 200),
    // Motion 1 is only for its body, so it looks missing.
    ("POST /api/motions/{id}/vote", 404),
    ("POST /api/motions/{id}/withdraw", 404),
    ("GET /api/positions", 200),
    // Anyone may leave their own seat; this isn't one.
    ("POST /api/positions/{key}/terms/{id}/end", 404),
    ("GET /api/regulations", 200),
    ("GET /api/roles", 200),
    ("GET /api/tags", 200),
    ("GET /api/teams", 200),
    ("GET /api/users", 200),
    // These take a CI token, never a session.
    ("POST /v1/agent-scores", 401),
    ("POST /v1/ingest", 401),
    ("POST /v1/sourcecontrol", 401),
];

#[tokio::test]
async fn every_route_refuses_a_stranger_unless_listed() {
    let s = furnished().await;
    check_walk(&walk(&s, None).await, 401, OPEN);
}

#[tokio::test]
async fn every_route_refuses_a_role_that_allows_nothing_unless_listed() {
    let s = furnished().await;
    let nobody = s.person("Remy", &[]).await;
    let listed = [OPEN, SIGNED_IN].concat();
    check_walk(&walk(&s, Some(&nobody)).await, 403, &listed);
}

/// The admin may do all of it, so a refusal is about where the request came
/// from: without the app's header, or from another site.
#[tokio::test]
async fn every_write_from_another_site_is_refused() {
    let s = furnished().await;
    let c = s.admin.cookie.as_str();
    let ways: [&[(&str, &str)]; 3] = [
        &[("cookie", c)],
        &[("cookie", c), ("x-roma-request", "0")],
        &[
            ("cookie", c),
            ("x-roma-request", "1"),
            ("origin", "https://evil.example"),
        ],
    ];
    let mut writes = 0;
    for path in paths(&s.app).iter().filter(|p| p.starts_with("/api/")) {
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            for way in ways {
                let r = request(&s.app, method, &fill(path), way, Some(any_body())).await;
                assert_eq!(r.status, StatusCode::FORBIDDEN, "{method} {path} {way:?}");
            }
            writes += 1;
        }
    }
    assert!(writes > 100, "{writes}");
}

// ---------- hidden entries ----------

/// Everything somebody can do with entries, except seeing other teams' ones.
const EDITOR: &[&str] = &[
    "entries.create",
    "entries.edit",
    "entries.archive",
    "entries.delete",
    "comments.add",
    "readings.log",
];

fn hidden(kind: &str, more: Value) -> Value {
    let mut v = json!({ "kind": kind, "title": format!("{SECRET} {kind}"), "visibility": "team",
                        "team_id": 1 });
    v.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    v
}

/// Somebody may change every entry they can see. One they can't see is
/// missing for them on every route that takes an entry, a reading or a
/// comment, and none of those routes touches it.
#[tokio::test]
async fn a_hidden_entry_is_missing_on_every_route() {
    let s = Studio::new().await;
    s.set_up(
        "POST",
        "/api/teams",
        json!({ "name": "Art", "kind": "team" }),
    )
    .await;
    let sol = s.person("Sol", EDITOR).await;
    let e = id(&s
        .set_up("POST", "/api/entries", hidden("monitor", json!({})))
        .await);
    s.set_up(
        "POST",
        &format!("/api/entries/{e}/readings"),
        json!({ "value": 16 }),
    )
    .await;
    s.set_up(
        "POST",
        &format!("/api/entries/{e}/comments"),
        json!({ "body": "x" }),
    )
    .await;
    // Archived, so that only its being hidden stands between it and "purge".
    let gone = id(&s
        .set_up("POST", "/api/entries", hidden("note", json!({})))
        .await);
    s.set_up("DELETE", &format!("/api/entries/{gone}"), json!({}))
        .await;
    let before = s.get(&s.admin, &format!("/api/entries/{e}")).await.text;

    let mut asked = 0;
    for path in paths(&s.app) {
        let numbers = match path.as_str() {
            p if p.starts_with("/api/entries/{id}") => vec![e, gone],
            "/api/readings/{id}" | "/api/comments/{id}" => vec![1],
            _ => continue,
        };
        for n in numbers {
            for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
                let p = path.replace("{id}", &n.to_string());
                let r = s.send(Some(&sol), method, &p, any_body()).await;
                if r.status != StatusCode::METHOD_NOT_ALLOWED {
                    assert_eq!(r.status, StatusCode::NOT_FOUND, "{method} {p}: {}", r.text);
                    asked += 1;
                }
            }
        }
    }
    assert!(asked >= 18, "{asked}");
    let after = s.get(&s.admin, &format!("/api/entries/{e}")).await.text;
    assert_eq!(before, after);

    // Naming it as a parent says no more than naming one that isn't there.
    let part_of = async |parent: i64| {
        let r = s
            .send(
                Some(&sol),
                "POST",
                "/api/entries",
                json!({ "kind": "goal", "title": "Part", "parent_id": parent }),
            )
            .await;
        (r.status, r.text)
    };
    assert_eq!(part_of(e).await, part_of(9999).await);
    assert_eq!(part_of(e).await.0, StatusCode::BAD_REQUEST);
}

/// Lists, search, counts, history and the calendar feed: what a team keeps
/// to itself is in none of them, whichever filter is asked for.
#[tokio::test]
async fn no_list_count_or_feed_shows_a_hidden_entry() {
    let s = Studio::new().await;
    s.set_up(
        "POST",
        "/api/teams",
        json!({ "name": "Art", "kind": "team", "followed_tags": [SECRET] }),
    )
    .await;
    s.set_up(
        "POST",
        "/api/info-types",
        json!({ "name": "Vendor", "fields": [] }),
    )
    .await;
    let sol = s.person("Sol", EDITOR).await;
    let open = id(&s
        .set_up(
            "POST",
            "/api/entries",
            json!({ "kind": "goal", "title": "Ship it", "date_start": "2099-01-02T10:00:00Z" }),
        )
        .await);
    let dated =
        json!({ "date_start": "2099-01-02T10:00:00Z", "tags": [SECRET], "parent_id": open });
    let e = id(&s
        .set_up("POST", "/api/entries", hidden("meeting", dated))
        .await);
    s.set_up(
        "POST",
        "/api/entries",
        hidden("info", json!({ "info_type_id": 1 })),
    )
    .await;
    s.set_up(
        "POST",
        &format!("/api/entries/{e}/comments"),
        json!({ "body": format!("{SECRET} talk") }),
    )
    .await;
    let archived = id(&s
        .set_up("POST", "/api/entries", hidden("note", json!({})))
        .await);
    s.set_up("DELETE", &format!("/api/entries/{archived}"), json!({}))
        .await;

    let feed = async |p: &Person| {
        let r = s
            .send(Some(p), "POST", "/api/me/calendar-feed", json!({}))
            .await;
        let url = r.body["url"].as_str().unwrap().to_string();
        url.trim_start_matches("http://localhost:8080").to_string()
    };
    let (own, theirs) = (feed(&s.admin).await, feed(&sol).await);
    let mut asked = vec![(own, theirs)];
    for path in [
        "/api/entries".to_string(),
        "/api/entries?archived=true".into(),
        format!("/api/entries?q={SECRET}"),
        format!("/api/entries?tag={SECRET}"),
        "/api/entries?team=1".into(),
        "/api/entries?kind=meeting,info".into(),
        "/api/entries?info_type=1".into(),
        "/api/entries?from=2099-01-01&to=2099-01-03".into(),
        format!("/api/entries?parent={open}"),
        format!("/api/entries/{open}"),
        "/api/tags".into(),
        "/api/activity".into(),
        "/api/activity?team=1".into(),
        "/api/activity?actor=1".into(),
        format!("/api/activity?entry={e}"),
    ] {
        asked.push((path.clone(), path));
    }
    for (as_admin, as_sol) in asked {
        let r = s.get(&s.admin, &as_admin).await;
        assert!(
            r.text.contains(SECRET),
            "nothing to hide in {as_admin}: {}",
            r.text
        );
        let r = s.get(&sol, &as_sol).await;
        assert_eq!(r.status, StatusCode::OK, "{as_sol}: {}", r.text);
        assert!(!r.text.contains(SECRET), "{as_sol}: {}", r.text);
    }
    let count = async |p: &Person| s.get(p, "/api/info-types").await.body[0]["entry_count"].clone();
    assert_eq!(
        (count(&s.admin).await, count(&sol).await),
        (json!(1), json!(0))
    );
}

/// Without the permission for other people's, these cover only one's own.
#[tokio::test]
async fn people_change_and_remove_only_what_is_theirs() {
    let s = Studio::new().await;
    let kit = s
        .person("Kit", &["entries.create", "comments.add", "readings.log"])
        .await;
    let monitor = json!({ "kind": "monitor", "title": "Frame time" });
    let theirs = id(&s.set_up("POST", "/api/entries", monitor.clone()).await);
    let r = s
        .send(Some(&kit), "POST", "/api/entries", monitor.clone())
        .await;
    let own = id(&r.body);
    let edit = async |e: i64| {
        s.send(
            Some(&kit),
            "PUT",
            &format!("/api/entries/{e}"),
            monitor.clone(),
        )
        .await
        .status
    };
    assert_eq!(edit(theirs).await, StatusCode::FORBIDDEN);
    assert_eq!(edit(own).await, StatusCode::OK);

    // Reading and comment 1 are the admin's, 2 are Kit's, all on one entry.
    for who in [&s.admin, &kit] {
        for (what, body) in [
            ("readings", json!({ "value": 1 })),
            ("comments", json!({ "body": "x" })),
        ] {
            let path = format!("/api/entries/{own}/{what}");
            let r = s.send(Some(who), "POST", &path, body).await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        }
    }
    for what in ["readings", "comments"] {
        let remove = async |who: &Person, n: i64| {
            s.send(Some(who), "DELETE", &format!("/api/{what}/{n}"), json!({}))
                .await
                .status
        };
        assert_eq!(remove(&kit, 1).await, StatusCode::FORBIDDEN, "{what}");
        assert_eq!(remove(&kit, 2).await, StatusCode::OK, "{what}");
        assert_eq!(remove(&s.admin, 1).await, StatusCode::OK, "{what}");
    }
    // Deleting for good takes two steps, whoever asks.
    let purge = format!("/api/entries/{own}/purge");
    let r = s.send(Some(&s.admin), "POST", &purge, json!({})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
}

/// A lead runs their own team and no other; a member runs none.
#[tokio::test]
async fn leads_change_only_their_own_team() {
    let s = Studio::new().await;
    for name in ["Art", "Audio"] {
        s.set_up(
            "POST",
            "/api/teams",
            json!({ "name": name, "kind": "team" }),
        )
        .await;
    }
    let (lead, member) = (s.person("Kit", &[]).await, s.person("Jun", &[]).await);
    for (p, role) in [(&lead, "lead"), (&member, "member"), (&s.admin, "member")] {
        let put = json!({ "user_id": p.id, "role": role });
        s.set_up("PUT", "/api/teams/1/members", put.clone()).await;
        s.set_up(
            "PUT",
            "/api/teams/2/members",
            json!({ "user_id": p.id, "role": "member" }),
        )
        .await;
    }
    for (who, team, want) in [
        (&member, 1, StatusCode::FORBIDDEN),
        (&lead, 2, StatusCode::FORBIDDEN),
        (&lead, 1, StatusCode::OK),
    ] {
        for (method, path, body) in [
            (
                "PUT",
                format!("/api/teams/{team}"),
                json!({ "name": "New", "kind": "team" }),
            ),
            (
                "PUT",
                format!("/api/teams/{team}/members"),
                json!({ "user_id": who.id, "role": "lead" }),
            ),
            (
                "DELETE",
                format!("/api/teams/{team}/members/{}", s.admin.id),
                json!({}),
            ),
        ] {
            let r = s.send(Some(who), method, &path, body).await;
            assert_eq!(r.status, want, "{method} {path}: {}", r.text);
        }
    }
    // Leaving is up to oneself.
    let own = format!("/api/teams/1/members/{}", member.id);
    let r = s.send(Some(&member), "DELETE", &own, json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

/// Leaving a seat is up to whoever holds it, or to someone who may appoint.
#[tokio::test]
async fn nobody_ends_someone_elses_term_without_the_permission() {
    let s = Studio::new().await;
    let seat = s
        .set_up("POST", "/api/positions", json!({ "name": "Archivist" }))
        .await;
    let terms = format!("/api/positions/{}/terms", seat["key"].as_str().unwrap());
    let (kit, jun) = (s.person("Kit", &[]).await, s.person("Jun", &[]).await);
    s.set_up("POST", &terms, json!({ "user_id": kit.id })).await;
    let end = format!("{terms}/1/end");
    for (who, want) in [(&jun, StatusCode::FORBIDDEN), (&kit, StatusCode::OK)] {
        let r = s.send(Some(who), "POST", &end, json!({})).await;
        assert_eq!(r.status, want, "{}", r.text);
    }
}

/// History keeps that something was deleted for good, not what it said.
#[tokio::test]
async fn history_forgets_what_was_deleted_for_good() {
    let s = Studio::new().await;
    let e = id(&s
        .set_up(
            "POST",
            "/api/entries",
            json!({ "kind": "note", "title": format!("{SECRET} password") }),
        )
        .await);
    let path = format!("/api/entries/{e}");
    s.set_up(
        "POST",
        &format!("{path}/comments"),
        json!({ "body": SECRET }),
    )
    .await;
    s.set_up("DELETE", &path, json!({})).await;
    assert!(s.get(&s.admin, "/api/activity").await.text.contains(SECRET));
    s.set_up("POST", &format!("{path}/purge"), json!({})).await;
    let r = s.get(&s.admin, "/api/activity").await;
    assert!(r.text.contains("entry.purged"), "{}", r.text);
    assert!(!r.text.contains(SECRET), "{}", r.text);
}

// ---------- access that ends ----------

const PAST: &str = "2000-01-01T00:00:00Z";

#[tokio::test]
async fn sessions_end_with_time_sign_out_and_a_new_password() {
    let s = Studio::new().await;
    let works = async |p: &Person| s.get(p, "/api/auth/me").await.status == StatusCode::OK;
    let post = async |p: &Person, path: &str, body: Value| {
        let r = s.send(Some(p), "POST", path, body).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.text);
        r
    };
    // The browser forgets its cookie on sign-out; a copy of it must be dead too.
    let (one, other) = (s.again(&s.admin).await, s.again(&s.admin).await);
    post(&one, "/api/auth/logout", json!({})).await;
    assert!(!works(&one).await && works(&other).await);

    let (one, other) = (s.again(&s.admin).await, s.again(&s.admin).await);
    post(&one, "/api/me/sign-out-everywhere", json!({})).await;
    assert!(!works(&one).await && !works(&other).await);

    let (one, other) = (s.again(&s.admin).await, s.again(&s.admin).await);
    let change = |current: &str| json!({ "current": current, "new": "another long password" });
    let r = s
        .send(
            Some(&one),
            "POST",
            "/api/me/password",
            change("not this one"),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(works(&other).await, "a refused change changes nothing");
    let r = post(&one, "/api/me/password", change(PW)).await;
    assert!(!works(&one).await && !works(&other).await);
    let one = Person {
        cookie: cookie(&r),
        ..one
    };
    assert!(works(&one).await, "whoever changed it stays signed in");

    s.state
        .db
        .call(|c| Ok(c.execute("UPDATE sessions SET expires_at = ?1", [PAST])?))
        .await
        .unwrap();
    assert!(!works(&one).await);
}

#[tokio::test]
async fn invites_and_reset_links_end_with_time() {
    let s = Studio::new().await;
    let kit = s.person("Kit", &[]).await;
    let invite = token(
        &s.set_up("POST", "/api/invites", json!({ "role": "viewer" }))
            .await,
    );
    let reset = format!("/api/users/{}/reset-link", kit.id);
    let reset = token(&s.set_up("POST", &reset, json!({})).await);
    s.state
        .db
        .call(|c| Ok(c.execute("UPDATE invites SET expires_at = ?1", [PAST])?))
        .await
        .unwrap();
    for t in [invite, reset] {
        s.link_is_dead(&t).await;
    }
    assert_eq!(s.sign_in("Kit", PW).await.status, StatusCode::OK);
}

/// The link is looked at first: without a working one, nobody makes the server
/// do the slow part, which comes after the password is found long enough.
#[tokio::test]
async fn a_made_up_link_is_refused_before_the_password_is_looked_at() {
    let s = Studio::new().await;
    let r = s.accept("guess", "Kit", "short").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.text.contains("This link"), "{}", r.text);
}

/// An invite made for one address opens an account for that address only.
#[tokio::test]
async fn an_invite_for_one_address_makes_no_account_for_another() {
    let s = Studio::new().await;
    let link = s
        .set_up(
            "POST",
            "/api/invites",
            json!({ "role": "viewer", "email": "kit@studio.example" }),
        )
        .await;
    s.accept(&token(&link), "Mallory", PW).await;
    let people = s.get(&s.admin, "/api/users").await.text;
    assert!(!people.contains("mallory@studio.example"), "{people}");
}

/// Deactivating an account ends every way in it had: its sessions, password,
/// calendar feed and reset link.
#[tokio::test]
async fn a_deactivated_account_has_no_way_in() {
    let s = Studio::new().await;
    let kit = s.person("Kit", &[]).await;
    let r = s
        .send(Some(&kit), "POST", "/api/me/calendar-feed", json!({}))
        .await;
    let feed = r.body["url"].as_str().unwrap().to_string();
    let feed = feed.trim_start_matches("http://localhost:8080");
    let reset = format!("/api/users/{}/reset-link", kit.id);
    let reset = token(&s.set_up("POST", &reset, json!({})).await);
    let read_feed = async || s.send(None, "GET", feed, json!({})).await.status;
    assert_eq!(read_feed().await, StatusCode::OK);

    let user = format!("/api/users/{}", kit.id);
    let off = json!({ "name": "Kit", "role": "kit-role", "disabled": true });
    s.set_up("PUT", &user, off.clone()).await;
    let me = async |p: &Person| s.get(p, "/api/auth/me").await.status;
    assert_eq!(me(&kit).await, StatusCode::UNAUTHORIZED);
    // Even a session made in the same moment.
    assert_eq!(me(&s.again(&kit).await).await, StatusCode::UNAUTHORIZED);
    assert_eq!(read_feed().await, StatusCode::NOT_FOUND);
    let r = s.sign_in("Kit", PW).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    // Coming back doesn't bring old sessions back.
    let on = json!({ "name": "Kit", "role": "kit-role", "disabled": false });
    s.set_up("PUT", &user, on).await;
    assert_eq!(me(&kit).await, StatusCode::UNAUTHORIZED);
    s.set_up("PUT", &user, off).await;
    s.link_is_dead(&reset).await;
    let make = format!("/api/users/{}/reset-link", kit.id);
    let r = s.send(Some(&s.admin), "POST", &make, json!({})).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    // Coming back brings the old password back, and no link from before.
    let on = json!({ "name": "Kit", "role": "kit-role", "disabled": false });
    s.set_up("PUT", &user, on).await;
    s.link_is_dead(&reset).await;
    assert_eq!(s.sign_in("Kit", PW).await.status, StatusCode::OK);
}

/// A link hands on its maker's right to manage people, so it ends with it:
/// when they are deactivated, and when their role stops allowing it.
#[tokio::test]
async fn links_stop_working_when_their_maker_may_no_longer_make_them() {
    let s = Studio::new().await;
    let kit = s.person("Kit", &[]).await;
    for (name, role_after, disabled) in [("Sol", "sol-role", true), ("Jun", "viewer", false)] {
        let maker = s.person(name, &["people.manage"]).await;
        let link = async |path: String, body: Value| {
            let r = s.send(Some(&maker), "POST", &path, body).await;
            assert_eq!(r.status, StatusCode::OK, "{}", r.text);
            token(&r.body)
        };
        let invites = || link("/api/invites".into(), json!({ "role": "viewer" }));
        let (used, invite) = (invites().await, invites().await);
        let reset = link(format!("/api/users/{}/reset-link", kit.id), json!({})).await;
        let r = s.accept(&used, &format!("{name}-guest"), PW).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);

        s.set_up(
            "PUT",
            &format!("/api/users/{}", maker.id),
            json!({ "name": name, "role": role_after, "disabled": disabled }),
        )
        .await;
        for t in [invite, reset] {
            s.link_is_dead(&t).await;
        }
        assert_eq!(s.sign_in("Kit", PW).await.status, StatusCode::OK);
    }
}

/// An invite gives no role its maker could no longer give.
#[tokio::test]
async fn an_invite_ends_when_its_maker_can_no_longer_give_the_role() {
    let s = Studio::new().await;
    let maker = s.person("Sol", &["people.manage", "data.export"]).await;
    s.set_up(
        "POST",
        "/api/roles",
        json!({ "name": "Archivist", "permissions": ["data.export"] }),
    )
    .await;
    let invite = async || {
        let body = json!({ "role": "archivist" });
        let r = s.send(Some(&maker), "POST", "/api/invites", body).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
        token(&r.body)
    };
    let (used, late) = (invite().await, invite().await);
    assert_eq!(s.accept(&used, "Kit", PW).await.status, StatusCode::OK);
    s.set_up(
        "PUT",
        "/api/roles/sol-role",
        json!({ "name": "Sol role", "permissions": ["people.manage"] }),
    )
    .await;
    s.link_is_dead(&late).await;
}

#[tokio::test]
async fn passwords_have_a_least_and_a_greatest_length_everywhere() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let r = request(
        &router(state),
        "POST",
        "/api/setup",
        &[("x-roma-request", "1")],
        Some(
            json!({ "code": "test-setup-token-123456", "name": "A", "email": "a@studio.example",
                     "password": "x".repeat(1025) }),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let s = Studio::new().await;
    let link = token(
        &s.set_up("POST", "/api/invites", json!({ "role": "viewer" }))
            .await,
    );
    for bad in ["elevenchars".to_string(), "x".repeat(1025)] {
        let r = s.accept(&link, "Kit", &bad).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", bad.len());
        let change = json!({ "current": PW, "new": bad });
        let r = s
            .send(Some(&s.admin), "POST", "/api/me/password", change)
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", bad.len());
    }
    // The refusals used nothing up.
    assert_eq!(s.accept(&link, "Kit", PW).await.status, StatusCode::OK);
}

/// Guessing one password for many people is stopped by address.
#[tokio::test]
async fn failed_sign_ins_are_counted_per_address_too() {
    let s = Studio::new().await;
    for i in 0..20 {
        let r = s.sign_in(&format!("guess{i}"), PW).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{i}");
    }
    let r = s.sign_in("Avery", PW).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
}

// ---------- what answers say ----------

/// The account details only some people see.
#[tokio::test]
async fn private_details_go_only_to_those_who_manage_them() {
    let s = Studio::new().await;
    let kit = s.person("Kit", &[]).await;
    let seen = async |p: &Person| {
        let r = s.get(p, "/api/users").await;
        let people = r.body.as_array().unwrap().clone();
        people.iter().any(|u| !u["last_login_at"].is_null())
    };
    assert!(seen(&s.admin).await);
    assert!(!seen(&kit).await, "when people signed in");
}

/// Google itself is never asked here: each of these is refused before that.
/// The address would refuse the connection if one wasn't.
async fn with_google() -> Studio {
    let mut cfg = Config::for_tests();
    cfg.google = Some(GoogleConfig {
        client_id: "client".into(),
        client_secret: "secret".into(),
        redirect_url: "http://localhost:8080/api/google/callback".into(),
        sync_minutes: 0,
        auth_url: "http://127.0.0.1:9/auth".into(),
        token_url: "http://127.0.0.1:9/token".into(),
        api_base: "http://127.0.0.1:9".into(),
    });
    Studio::with(cfg).await
}

/// The link back from Google works without a session, so only for minutes.
#[tokio::test]
async fn a_google_sign_in_ends_with_time() {
    let s = with_google().await;
    let r = s.set_up("POST", "/api/google/connect", json!({})).await;
    let state = r["url"].as_str().unwrap().split("state=").nth(1).unwrap();
    s.state
        .db
        .call(|c| Ok(c.execute("UPDATE oauth_states SET created_at = ?1", [PAST])?))
        .await
        .unwrap();
    let back = format!("/api/google/callback?code=x&state={state}");
    let r = s.send(None, "GET", &back, json!({})).await;
    let said = r.headers["location"].to_str().unwrap();
    assert!(said.contains("expired"), "{said}");
}

/// Everyone may see that a calendar is connected; whose account it is and
/// what went wrong are for those who manage it. So is taking away an event
/// that came from Google.
#[tokio::test]
async fn google_details_and_events_belong_to_whoever_manages_it() {
    let s = with_google().await;
    let (kit, sol) = (
        s.person("Kit", EDITOR).await,
        s.person("Sol", &["integrations.manage", "entries.archive"])
            .await,
    );
    s.state
        .db
        .call(|c| {
            c.execute(
                "INSERT INTO google_sync (id, account_email, refresh_token, calendar_id, connected_by, connected_at, last_error)
                 VALUES (1, 'umbral@studio.example', 'x', 'primary', 1, ?1, 'umbral error')",
                [PAST],
            )?;
            let event = json!({ "id": "g1", "summary": "Publisher call", "start": { "date": "2099-01-02" } });
            google::apply_pulled(c, &[event])
        })
        .await
        .unwrap();
    let seen = s.get(&kit, "/api/google").await;
    assert_eq!(seen.body["connected"], true);
    assert!(!seen.text.contains(SECRET), "{}", seen.text);
    assert!(s.get(&sol, "/api/google").await.text.contains(SECRET));

    let archive = async |p: &Person| {
        s.send(Some(p), "DELETE", "/api/entries/1", json!({}))
            .await
            .status
    };
    assert_eq!(archive(&kit).await, StatusCode::FORBIDDEN);
    assert_eq!(archive(&sol).await, StatusCode::OK);
}

/// The export has every record and nothing that lets anyone in.
#[tokio::test]
async fn the_export_holds_no_hash_or_token() {
    let s = Studio::new().await;
    let feed = s.set_up("POST", "/api/me/calendar-feed", json!({})).await;
    let feed = feed["url"].as_str().unwrap().to_string();
    let feed = feed.rsplit('/').next().unwrap().trim_end_matches(".ics");
    let invite = token(
        &s.set_up("POST", "/api/invites", json!({ "role": "viewer" }))
            .await,
    );
    let session = s.admin.cookie.split_once('=').unwrap().1;
    let out = s.get(&s.admin, "/api/admin/export").await.text;
    assert!(out.contains("avery@studio.example"));
    assert!(!out.contains("argon2"), "a password hash");
    for (what, t) in [
        ("feed", feed),
        ("invite", invite.as_str()),
        ("session", session),
    ] {
        assert!(!out.contains(t), "{what} token");
        assert!(!out.contains(&crypto::hash_token(t)), "{what} token's hash");
    }
}

#[tokio::test]
async fn every_kind_of_answer_carries_the_security_headers() {
    let mut cfg = Config::for_tests();
    cfg.public_origin = "https://dash.studio.example".into();
    let s = Studio::with(cfg).await;
    let csp = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
               font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; \
               form-action 'self'; frame-ancestors 'none'";
    for (path, signed_in) in [
        ("/api/auth/me", true),
        ("/api/auth/me", false),
        ("/api/no-such-thing", true),
        ("/v1/projects", false),
        ("/feed/guess.ics", false),
        ("/health/missing.svg", false),
        ("/", false),
    ] {
        let who = signed_in.then_some(&s.admin);
        let h = s.send(who, "GET", path, json!({})).await.headers;
        let badge = path.ends_with(".svg");
        for (name, want) in [
            ("content-security-policy", csp),
            ("x-content-type-options", "nosniff"),
            ("x-frame-options", "DENY"),
            ("referrer-policy", "same-origin"),
            ("cross-origin-opener-policy", "same-origin"),
            (
                "cross-origin-resource-policy",
                if badge { "cross-origin" } else { "same-origin" },
            ),
            (
                "permissions-policy",
                "camera=(), microphone=(), geolocation=(), payment=()",
            ),
            (
                "strict-transport-security",
                "max-age=31536000; includeSubDomains",
            ),
        ] {
            let got = h.get(name).map(|v| v.to_str().unwrap());
            assert_eq!(got, Some(want), "{name} of {path}");
        }
        if path.starts_with("/api/") {
            assert_eq!(h["cache-control"], "no-store", "{path}");
        }
    }
}

/// With HTTPS on, as it is unless turned off: the cookie never travels in the
/// clear, no script reads it, no other site or subdomain sends or sets it.
#[tokio::test]
async fn the_session_cookie_is_locked_down() {
    let mut cfg = Config::for_tests();
    cfg.cookie_secure = true;
    let s = Studio::with(cfg).await;
    let r = s.sign_in("Avery", PW).await;
    let flags = "; Path=/; HttpOnly; SameSite=Strict; Max-Age=";
    let set = r.headers["set-cookie"].to_str().unwrap();
    let (name, rest) = set.split_once('=').unwrap();
    assert_eq!(name, "__Host-roma_session");
    assert!(rest.contains(&format!("{flags}1209600; Secure")), "{set}");
    // And signing out takes the same cookie away.
    let r = s
        .send(Some(&s.admin), "POST", "/api/auth/logout", json!({}))
        .await;
    let gone = r.headers["set-cookie"].to_str().unwrap();
    assert_eq!(gone, format!("__Host-roma_session={flags}0; Secure"));
}
