//! Software health over HTTP: verified ingestion, idempotency, replay and
//! forgery resistance, access control, badges and the /v1 API.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use dashboard_server::config::Config;
use dashboard_server::{AppState, router};
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::pkcs1::EncodeRsaPrivateKey;
use rsa::traits::PublicKeyParts;
use serde_json::{Value, json};
use tower::ServiceExt;

const SETUP: &str = "test-setup-token-123456";
const PW: &str = "a long enough password";
const REPO: &str = "ROMAGroup/Engine";

struct Res {
    status: StatusCode,
    body: Value,
    text: String,
    headers: axum::http::HeaderMap,
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<String>,
) -> Res {
    let mut b = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let mut req = match body {
        Some(s) => b
            .header("content-type", "application/json")
            .body(Body::from(s))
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
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Res {
        status,
        body,
        text,
        headers,
    }
}

/// Signed-in admin session cookie.
async fn admin(app: &Router) -> String {
    let r = send(
        app,
        "POST",
        "/api/setup",
        &[("x-roma-request", "1")],
        Some(json!({ "code": SETUP, "name": "Avery", "email": "avery@studio.example", "password": PW }).to_string()),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let sc = r.headers.get("set-cookie").unwrap().to_str().unwrap();
    sc.split(';').next().unwrap().to_string()
}

async fn as_admin(app: &Router, cookie: &str, method: &str, path: &str, body: Value) -> Res {
    send(
        app,
        method,
        path,
        &[("x-roma-request", "1"), ("cookie", cookie)],
        Some(body.to_string()),
    )
    .await
}

async fn ingest(app: &Router, token: &str, report: &Value) -> Res {
    let auth = format!("Bearer {token}");
    send(
        app,
        "POST",
        "/v1/ingest",
        &[("authorization", &auth)],
        Some(report.to_string()),
    )
    .await
}

fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

fn report(project: &str, sha: &str, run: &str, failed: u64, committed_at: &str) -> Value {
    json!({
        "schema": 1,
        "project": project,
        "check": "test",
        "commit": { "sha": sha, "branch": "main", "committed_at": committed_at, "title": "A change" },
        "run": { "provider": "local", "id": run, "attempt": 1 },
        "conclusion": if failed > 0 { "failure" } else { "success" },
        "duration_ms": 61000,
        "suites": [{
            "name": "physics", "group": "unit", "tests": 10, "passed": 10 - failed, "failed": failed, "skipped": 0,
            "failures": (0..failed).map(|i| json!({ "test": format!("case_{i}"), "message": "expected 1, got 2 token=ghp_abcdefghijklmnopqrstuvwxyz0123456789" })).collect::<Vec<_>>()
        }],
        "coverage": { "lines": 82.5 }
    })
}

async fn setup_project(app: &Router, cookie: &str, slug: &str, visibility: &str) -> String {
    let r = as_admin(
        app,
        cookie,
        "POST",
        "/api/projects",
        json!({ "slug": slug, "name": "Engine", "repo": REPO, "visibility": visibility }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = as_admin(
        app,
        cookie,
        "POST",
        &format!("/api/projects/{slug}/tokens"),
        json!({ "name": "build machine", "scope": "ingest" }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    r.body["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn token_ingest_is_validated_idempotent_and_immutable() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "public").await;

    // No credentials, a wrong token, and a token for another project all fail.
    let rep = report("engine", &sha('a'), "100", 0, "2026-11-01T10:00:00Z");
    let r = send(&app, "POST", "/v1/ingest", &[], Some(rep.to_string())).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        ingest(&app, "rdt_nope", &rep).await.status,
        StatusCode::UNAUTHORIZED
    );
    let other = setup_project(&app, &cookie, "tools", "public").await;
    assert_eq!(
        ingest(&app, &other, &rep).await.status,
        StatusCode::FORBIDDEN
    );

    // Malformed and inconsistent reports are rejected with a reason.
    let mut bad = rep.clone();
    bad["suites"][0]["passed"] = json!(3);
    let r = ingest(&app, &token, &bad).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.text.contains("must equal"), "{}", r.text);
    let mut bad = rep.clone();
    bad["env"] = json!({ "SECRET": "x" });
    assert_eq!(
        ingest(&app, &token, &bad).await.status,
        StatusCode::BAD_REQUEST
    );
    let mut bad = rep.clone();
    bad["conclusion"] = json!("success");
    bad["suites"][0]["failed"] = json!(1);
    bad["suites"][0]["passed"] = json!(9);
    assert_eq!(
        ingest(&app, &token, &bad).await.status,
        StatusCode::BAD_REQUEST,
        "fake pass"
    );

    let r = ingest(&app, &token, &rep).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let run_id = r.body["run_id"].as_i64().unwrap();
    assert_eq!(r.body["status"], "passing");

    // Same report again: accepted, nothing new stored.
    let r = ingest(&app, &token, &rep).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.body["duplicate"], true);
    assert_eq!(r.body["run_id"].as_i64().unwrap(), run_id);

    // A different report for the same run, attempt and check is refused.
    let changed = report("engine", &sha('a'), "100", 2, "2026-11-01T10:00:00Z");
    assert_eq!(
        ingest(&app, &token, &changed).await.status,
        StatusCode::CONFLICT
    );

    // Token reports are recorded as unverified; secrets were redacted.
    let r = send(
        &app,
        "GET",
        &format!("/v1/projects/engine/runs/{run_id}"),
        &[],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["verified"], false);
    assert_eq!(r.body["auth"], "token");

    let failing = report("engine", &sha('b'), "101", 2, "2026-11-01T11:00:00Z");
    let r = ingest(&app, &token, &failing).await;
    assert_eq!(r.body["status"], "failing");
    let fid = r.body["run_id"].as_i64().unwrap();
    let r = send(
        &app,
        "GET",
        &format!("/v1/projects/engine/runs/{fid}"),
        &[],
        None,
    )
    .await;
    assert!(!r.text.contains("ghp_"), "secret leaked: {}", r.text);
    assert!(r.text.contains("[REDACTED]"));

    // Revoked tokens stop working.
    let r = as_admin(
        &app,
        &cookie,
        "GET",
        "/api/projects/engine/settings",
        json!({}),
    )
    .await;
    let tid = r.body["tokens"][0]["id"].as_i64().unwrap();
    as_admin(
        &app,
        &cookie,
        "DELETE",
        &format!("/api/projects/engine/tokens/{tid}"),
        json!({}),
    )
    .await;
    let next = report("engine", &sha('c'), "102", 0, "2026-11-01T12:00:00Z");
    assert_eq!(
        ingest(&app, &token, &next).await.status,
        StatusCode::UNAUTHORIZED
    );
}

/// Several scanners each at the limit add up to more than one count can hold.
#[tokio::test]
async fn scan_totals_past_one_counters_limit_are_still_announced() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "studio").await;
    let scan = |tool: &str, critical: u32, high: u32| json!({ "tool": tool, "critical": critical, "high": high });
    let mut first = report("engine", &sha('a'), "1", 0, "2026-12-01T10:00:00Z");
    first["security"] = json!([scan("one", 0, 0)]);
    let mut second = report("engine", &sha('b'), "2", 0, "2026-12-01T11:00:00Z");
    second["security"] = json!([scan("one", u32::MAX, u32::MAX), scan("two", 1, 1)]);
    for r in [first, second] {
        let r = ingest(&app, &token, &r).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    }
    let path = "/v1/projects/engine/history?days=30";
    let h = as_admin(&app, &cookie, "GET", path, json!({})).await;
    assert!(
        h.text.contains("4294967296 critical, 4294967296 high"),
        "{}",
        h.text
    );
}

#[tokio::test]
async fn an_older_commit_reported_late_never_overwrites_a_newer_one() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "public").await;

    let newer = report("engine", &sha('b'), "201", 0, "2026-11-02T10:00:00Z");
    assert_eq!(
        ingest(&app, &token, &newer).await.status,
        StatusCode::CREATED
    );
    // A slow job for an older commit finishes afterwards, failing.
    let older = report("engine", &sha('a'), "200", 3, "2026-11-01T10:00:00Z");
    let r = ingest(&app, &token, &older).await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.body["status"], "passing");

    let s = send(&app, "GET", "/v1/projects/engine/status", &[], None).await;
    assert_eq!(s.body["status"], "passing");
    assert_eq!(s.body["commit"]["sha"], sha('b'));
    assert_eq!(s.body["healthy"], true);

    // The older commit keeps its own failing record.
    let c = send(
        &app,
        "GET",
        &format!("/v1/projects/engine/commits/{}", &sha('a')[..8]),
        &[],
        None,
    )
    .await;
    assert_eq!(c.status, StatusCode::OK, "{}", c.text);
    assert_eq!(c.body["status"], "failing");
    assert_eq!(c.body["is_latest"], false);
    assert_eq!(c.body["newer_commit"], sha('b'));

    // A commit dated in the future can't jump ahead of real ones forever.
    let future = report("engine", &sha('f'), "202", 1, "2099-01-01T00:00:00Z");
    ingest(&app, &token, &future).await;
    let next = report(
        "engine",
        &sha('c'),
        "203",
        0,
        &chrono::Utc::now().to_rfc3339(),
    );
    ingest(&app, &token, &next).await;
    let s = send(&app, "GET", "/v1/projects/engine/status", &[], None).await;
    assert_eq!(s.body["commit"]["sha"], sha('c'), "{}", s.text);

    // History and the timeline noticed the regression.
    let h = send(
        &app,
        "GET",
        "/v1/projects/engine/history?days=30",
        &[],
        None,
    )
    .await;
    assert_eq!(h.status, StatusCode::OK);
    let kinds: Vec<&str> = h.body["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"first_report"), "{kinds:?}");
    assert!(kinds.contains(&"regression"), "{kinds:?}");
    assert!(kinds.contains(&"recovered"), "{kinds:?}");
    assert_eq!(h.body["suites"][0]["name"], "physics");
}

/// Attempts count from 1 again in every CI run, so a nightly run's first
/// attempt must not lose to the second attempt of this morning's push run.
#[tokio::test]
async fn a_nightly_failure_shows_after_a_rerun_passed() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "public").await;
    let send_run = async |sha: &str, run: &str, attempt: u32, failed: u64, lines: f64, at: &str| {
        let mut r = report("engine", sha, run, failed, at);
        r["run"]["attempt"] = json!(attempt);
        r["coverage"]["lines"] = json!(lines);
        let r = ingest(&app, &token, &r).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
        r.body["status"].as_str().unwrap().to_string()
    };
    let day = "2026-12-01T10:00:00Z";
    assert_eq!(send_run(&sha('a'), "100", 1, 2, 80.0, day).await, "failing");
    assert_eq!(
        send_run(&sha('a'), "100", 2, 0, 80.0, day).await,
        "unstable"
    );
    assert_eq!(send_run(&sha('a'), "200", 1, 3, 50.0, day).await, "failing");

    let s = send(&app, "GET", "/v1/projects/engine/status", &[], None).await;
    assert_eq!(s.body["status"], "failing", "{}", s.text);
    assert_eq!(s.body["healthy"], false);
    assert_eq!(s.body["build"], "failing");

    // The next commit is compared with the nightly run's coverage, not with
    // the morning's 80%, and the trend shows the nightly run too.
    send_run(&sha('b'), "300", 1, 0, 51.0, "2026-12-02T10:00:00Z").await;
    let h = send(&app, "GET", "/v1/projects/engine/history", &[], None).await;
    let kinds: Vec<&str> = h.body["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"recovered"), "{kinds:?}");
    assert!(!kinds.contains(&"coverage_change"), "{kinds:?}");
    let points = &h.body["trends"][0]["points"];
    assert_eq!(points[0]["failed"], 3, "{points}");
    assert_eq!(points[0]["coverage"], 50.0, "{points}");
}

/// Reports for commit `a`, as (check, provider, CI run, attempt, failed
/// tests, or -1 for cancelled). Returns the last status and the history.
async fn play(reports: &[(&str, &str, &str, u32, i64)]) -> (String, Value) {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "public").await;
    let mut status = String::new();
    for (check, provider, run, attempt, failed) in reports {
        let failures = (*failed).max(0) as u64;
        let mut r = report("engine", &sha('a'), run, failures, "2026-12-01T10:00:00Z");
        r["check"] = json!(check);
        r["run"] = json!({ "provider": provider, "id": run, "attempt": attempt });
        if *failed < 0 {
            r["conclusion"] = json!("cancelled");
        }
        let r = ingest(&app, &token, &r).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
        status = r.body["status"].as_str().unwrap().to_string();
    }
    let h = send(&app, "GET", "/v1/projects/engine/history", &[], None).await;
    (status, h.body)
}

#[tokio::test]
async fn a_pass_in_another_run_lists_the_flaky_tests_once() {
    let mut reports = vec![
        ("test", "local", "100", 1, 2),
        ("test", "local", "200", 1, 0),
    ];
    let times = |h: &Value| -> Vec<i64> {
        let flaky = h["flaky"].as_array().unwrap();
        flaky.iter().map(|f| f["times"].as_i64().unwrap()).collect()
    };
    let (status, h) = play(&reports).await;
    assert_eq!(
        (status.as_str(), times(&h)),
        ("unstable", vec![1, 1]),
        "{h}"
    );
    // Another pass says nothing new about them; another failure does.
    reports.push(("test", "local", "300", 1, 0));
    assert_eq!(times(&play(&reports).await.1), [1, 1]);
    reports.push(("test", "local", "400", 1, 1));
    reports.push(("test", "local", "400", 2, 0));
    assert_eq!(times(&play(&reports).await.1).iter().sum::<i64>(), 3);
    // A failure of another check is not this one's.
    let other = [
        ("lint", "local", "100", 1, 1),
        ("test", "local", "100", 1, 0),
    ];
    assert!(times(&play(&other).await.1).is_empty());
}

#[tokio::test]
async fn a_ci_run_is_told_apart_by_provider_and_number_not_attempt() {
    // Two systems can use one number: the failure that came last counts.
    let two = [
        ("test", "jenkins", "100", 2, 0),
        ("test", "local", "100", 1, 1),
    ];
    assert_eq!(play(&two).await.0, "failing");
    // Within one run a late first attempt does not undo the second.
    let one = [
        ("test", "local", "100", 2, 0),
        ("test", "local", "100", 1, 1),
    ];
    assert_eq!(play(&one).await.0, "unstable");
}

#[tokio::test]
async fn cancelled_reports_have_no_trend_point() {
    let (_, h) = play(&[("a", "local", "100", 1, 0), ("b", "local", "100", 1, -1)]).await;
    let points: usize = h["trends"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["points"].as_array().unwrap().len())
        .sum();
    assert_eq!(points, 1, "{}", h["trends"]);
}

#[tokio::test]
async fn private_projects_stay_private() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "secret-game", "studio").await;
    let rep = report("secret-game", &sha('a'), "1", 0, "2026-11-01T10:00:00Z");
    assert_eq!(ingest(&app, &token, &rep).await.status, StatusCode::CREATED);

    // Anonymous: indistinguishable from a project that doesn't exist.
    for path in [
        "/v1/projects/secret-game/status",
        "/v1/projects/secret-game/history",
        "/v1/projects/secret-game/checks",
        "/v1/projects/secret-game/runs/1",
    ] {
        assert_eq!(
            send(&app, "GET", path, &[], None).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    let r = send(&app, "GET", "/v1/projects", &[], None).await;
    assert_eq!(r.body["projects"].as_array().unwrap().len(), 0);
    let b = send(&app, "GET", "/health/secret-game.svg", &[], None).await;
    assert_eq!(b.status, StatusCode::NOT_FOUND);
    assert!(b.text.contains("not found"));
    let missing = send(&app, "GET", "/health/nothing-here.svg", &[], None).await;
    assert_eq!(missing.text, b.text, "private and missing look the same");

    // An ingest token is not a read token.
    let auth = format!("Bearer {token}");
    let r = send(
        &app,
        "GET",
        "/v1/projects/secret-game/status",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    // A read token, a session, or the badge key work.
    let rt = as_admin(
        &app,
        &cookie,
        "POST",
        "/api/projects/secret-game/tokens",
        json!({ "name": "agent", "scope": "read" }),
    )
    .await;
    let read = format!("Bearer {}", rt.body["token"].as_str().unwrap());
    let r = send(
        &app,
        "GET",
        "/v1/projects/secret-game/status",
        &[("authorization", &read)],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.headers.get("cache-control").unwrap(), "no-store");
    assert!(r.headers.get("access-control-allow-origin").is_none());
    let r = send(
        &app,
        "GET",
        "/v1/projects/secret-game/status",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let k = as_admin(
        &app,
        &cookie,
        "POST",
        "/api/projects/secret-game/badge-key",
        json!({}),
    )
    .await;
    let key = k.body["badge_key"].as_str().unwrap();
    let b = send(
        &app,
        "GET",
        &format!("/health/secret-game.svg?key={key}"),
        &[],
        None,
    )
    .await;
    assert_eq!(b.status, StatusCode::OK);
    assert!(b.text.contains("passing"));
    assert!(
        b.headers
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("private")
    );
    let b = send(&app, "GET", "/health/secret-game.svg?key=wrong", &[], None).await;
    assert_eq!(b.status, StatusCode::NOT_FOUND);

    // Managing projects needs the permission.
    let r = send(
        &app,
        "POST",
        "/api/projects",
        &[("x-roma-request", "1")],
        Some(json!({ "slug": "x", "name": "X", "visibility": "public" }).to_string()),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn badges_are_deterministic_and_cacheable() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "public").await;
    ingest(
        &app,
        &token,
        &report("engine", &sha('a'), "1", 0, "2026-11-01T10:00:00Z"),
    )
    .await;

    for kind in ["build", "tests", "coverage", "health", "status"] {
        let path = format!("/{kind}/engine.svg?layout=expanded&theme=dark&style=expressive");
        let a = send(&app, "GET", &path, &[], None).await;
        assert_eq!(a.status, StatusCode::OK, "{kind}");
        assert_eq!(
            a.headers.get("content-type").unwrap(),
            "image/svg+xml; charset=utf-8"
        );
        assert_eq!(
            a.headers.get("cross-origin-resource-policy").unwrap(),
            "cross-origin"
        );
        assert_eq!(a.headers.get("access-control-allow-origin").unwrap(), "*");
        let b = send(&app, "GET", &path, &[], None).await;
        assert_eq!(a.text, b.text, "{kind} is deterministic");
        let etag = a.headers.get("etag").unwrap().to_str().unwrap().to_string();
        let c = send(&app, "GET", &path, &[("if-none-match", &etag)], None).await;
        assert_eq!(c.status, StatusCode::NOT_MODIFIED);
    }
    let t = send(&app, "GET", "/tests/engine.svg", &[], None).await;
    assert!(t.text.contains("10 passed"), "{}", t.text);
    let c = send(&app, "GET", "/coverage/engine.svg", &[], None).await;
    assert!(c.text.contains("82.5%"));
    let bad = send(&app, "GET", "/health/engine.svg?layout=giant", &[], None).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let not_svg = send(&app, "GET", "/health/engine.png", &[], None).await;
    assert_eq!(not_svg.status, StatusCode::NOT_FOUND);
}

// ---------- GitHub OIDC ----------

struct FakeGithub {
    key: EncodingKey,
    jwks_url: String,
}

/// A key pair, and the page GitHub would publish it on.
fn key_page(kid: &str) -> (rsa::PrivateKey, Value) {
    let private = rsa::PrivateKey::new(&mut rand::rng(), 2048).unwrap();
    let public = private.to_public_key();
    let page = json!({ "keys": [{
        "kty": "RSA", "kid": kid, "alg": "RS256", "use": "sig",
        "n": URL_SAFE_NO_PAD.encode(public.n().to_be_bytes_trimmed_vartime()),
        "e": URL_SAFE_NO_PAD.encode(public.e().to_be_bytes_trimmed_vartime()),
    }]});
    (private, page)
}

async fn fake_github() -> FakeGithub {
    let (private, jwks) = key_page("test-key");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route(
        "/jwks",
        axum::routing::get(move || {
            let j = jwks.clone();
            async move { axum::Json(j) }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let der = private.to_pkcs1_der().unwrap();
    FakeGithub {
        key: EncodingKey::from_rsa_der(der.as_bytes()),
        jwks_url: format!("http://{addr}/jwks"),
    }
}

fn claims(jti: &str, sha: &str, run: &str) -> Value {
    let now = chrono::Utc::now().timestamp();
    json!({
        "jti": jti, "iat": now, "nbf": now, "exp": now + 300,
        "iss": "https://token.actions.githubusercontent.com",
        "aud": "http://localhost:8080",
        "sub": format!("repo:{REPO}:ref:refs/heads/main"),
        "repository": REPO, "repository_id": "4242", "repository_owner": "ROMAGroup",
        "ref": "refs/heads/main", "sha": sha, "run_id": run, "run_attempt": "1",
        "workflow": "CI", "event_name": "push", "actor": "kit", "runner_environment": "github-hosted",
    })
}

fn sign(gh: &FakeGithub, claims: &Value) -> String {
    let mut h = Header::new(Algorithm::RS256);
    h.kid = Some("test-key".into());
    encode(&h, claims, &gh.key).unwrap()
}

fn gh_report(sha: &str, run: &str, failed: u64) -> Value {
    let mut r = report("engine", sha, run, failed, "2026-11-01T10:00:00Z");
    r["run"]["provider"] = json!("github-actions");
    r
}

#[tokio::test]
async fn github_oidc_reports_are_verified_and_bound_to_the_repository() {
    let gh = fake_github().await;
    let mut cfg = Config::for_tests();
    cfg.health.oidc_jwks_url = gh.jwks_url.clone();
    let app = router(AppState::new(cfg).unwrap());
    let cookie = admin(&app).await;
    setup_project(&app, &cookie, "engine", "public").await;

    let rep = gh_report(&sha('a'), "900", 0);
    let tok = sign(&gh, &claims("jti-1", &sha('a'), "900"));
    let r = ingest(&app, &tok, &rep).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let run = send(
        &app,
        "GET",
        &format!("/v1/projects/engine/runs/{}", r.body["run_id"]),
        &[],
        None,
    )
    .await;
    assert_eq!(run.body["verified"], true);
    assert_eq!(run.body["actor"], "kit");
    assert_eq!(run.body["runner"], "github-hosted");

    // Retrying the same upload with the same token is harmless.
    assert_eq!(ingest(&app, &tok, &rep).await.status, StatusCode::OK);
    // Reusing the token for a different report is a replay.
    let other = gh_report(&sha('b'), "901", 0);
    let r = ingest(&app, &tok, &other).await;
    assert_ne!(r.status.as_u16() / 100, 2, "{}", r.text);

    // The report must describe the run GitHub vouched for.
    let tok = sign(&gh, &claims("jti-2", &sha('c'), "902"));
    let forged = gh_report(&sha('d'), "902", 0);
    let r = ingest(&app, &tok, &forged).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.text.contains("commit.sha"), "{}", r.text);

    // A pull request can't report as main.
    let mut c = claims("jti-3", &sha('e'), "903");
    c["ref"] = json!("refs/pull/7/merge");
    let r = ingest(&app, &sign(&gh, &c), &gh_report(&sha('e'), "903", 0)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let mut pr = gh_report(&sha('e'), "903", 0);
    pr["commit"]["branch"] = json!("pull/7");
    let r = ingest(&app, &sign(&gh, &c), &pr).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let s = send(&app, "GET", "/v1/projects/engine/status", &[], None).await;
    assert_eq!(
        s.body["commit"]["sha"],
        sha('a'),
        "PR results don't touch main"
    );

    // Another repository can't report for this project.
    let mut c = claims("jti-4", &sha('f'), "904");
    c["repository"] = json!("someone/Engine");
    assert_eq!(
        ingest(&app, &sign(&gh, &c), &gh_report(&sha('f'), "904", 0))
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    // Same name, different repository id (deleted and re-created): refused.
    let mut c = claims("jti-5", &sha('f'), "905");
    c["repository_id"] = json!("9999");
    let r = ingest(&app, &sign(&gh, &c), &gh_report(&sha('f'), "905", 0)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.text.contains("GitHub id"));

    // Wrong audience, expired, or signed by someone else.
    let mut c = claims("jti-6", &sha('f'), "906");
    c["aud"] = json!("https://elsewhere.example");
    assert_eq!(
        ingest(&app, &sign(&gh, &c), &gh_report(&sha('f'), "906", 0))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let mut c = claims("jti-7", &sha('f'), "907");
    c["exp"] = json!(chrono::Utc::now().timestamp() - 600);
    assert_eq!(
        ingest(&app, &sign(&gh, &c), &gh_report(&sha('f'), "907", 0))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let impostor = fake_github().await;
    let c = claims("jti-8", &sha('f'), "908");
    let r = ingest(&app, &sign(&impostor, &c), &gh_report(&sha('f'), "908", 0)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);

    // Policy can ignore unverified reports entirely.
    let r = as_admin(
        &app,
        &cookie,
        "PUT",
        "/api/projects/engine",
        json!({
            "name": "Engine", "repo": REPO, "visibility": "public",
            "policy": { "require_verified": true, "pending_minutes": 0 }
        }),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let tok = as_admin(
        &app,
        &cookie,
        "POST",
        "/api/projects/engine/tokens",
        json!({ "name": "runner", "scope": "ingest" }),
    )
    .await;
    let tok = tok.body["token"].as_str().unwrap().to_string();
    let mut fake_fail = report(
        "engine",
        &sha('9'),
        "77",
        4,
        &chrono::Utc::now().to_rfc3339(),
    );
    fake_fail["check"] = json!("test");
    ingest(&app, &tok, &fake_fail).await;
    let s = send(&app, "GET", "/v1/projects/engine/status", &[], None).await;
    assert_eq!(s.body["status"], "passing", "{}", s.text);
    assert_eq!(s.body["commit"]["sha"], sha('a'));

    // An invalid policy is refused with a reason.
    let r = as_admin(
        &app,
        &cookie,
        "PUT",
        "/api/projects/engine",
        json!({
            "name": "Engine", "repo": REPO, "visibility": "public", "policy": { "nope": 1 }
        }),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn ingest_is_size_and_rate_limited() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "public").await;
    let mut big = report("engine", &sha('a'), "1", 0, "2026-11-01T10:00:00Z");
    big["tool"] = json!("x".repeat(600 * 1024));
    let r = ingest(&app, &token, &big).await;
    assert!(
        r.status == StatusCode::BAD_REQUEST || r.status == StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        r.status
    );

    // Repeated bad credentials from one address get blocked.
    let rep = report("engine", &sha('a'), "1", 0, "2026-11-01T10:00:00Z");
    for _ in 0..30 {
        let r = ingest(&app, "rdt_wrong", &rep).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        ingest(&app, "rdt_wrong", &rep).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

/// What a GitHub token must say besides its signature: who made it and how it
/// is signed. With owners configured, the repository must belong to one. The
/// report must be of the very run the token was made in.
#[tokio::test]
async fn every_claim_of_a_github_token_is_checked() {
    let gh = fake_github().await;
    let mut cfg = Config::for_tests();
    cfg.health.oidc_jwks_url = gh.jwks_url.clone();
    cfg.health.github_owners = vec!["ROMAGroup".into()];
    let app = router(AppState::new(cfg).unwrap());
    let cookie = admin(&app).await;
    setup_project(&app, &cookie, "engine", "public").await;
    let rep = gh_report(&sha('a'), "900", 0);
    let good = claims("j", &sha('a'), "900");
    for (field, v, want) in [
        ("iss", json!("https://tokens.example"), 401),
        ("repository_owner", json!("someone"), 403),
        ("run_id", json!("901"), 403),
        ("run_attempt", json!("2"), 403),
        ("ref", json!("refs/heads/other"), 403),
    ] {
        let mut c = good.clone();
        c[field] = v;
        let r = ingest(&app, &sign(&gh, &c), &rep).await;
        assert_eq!(r.status.as_u16(), want, "{field}: {}", r.text);
    }
    let mut elsewhere = rep.clone();
    elsewhere["run"]["provider"] = json!("jenkins");
    let r = ingest(&app, &sign(&gh, &good), &elsewhere).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);

    // Signed with a secret of the sender's own, or with a key GitHub never had.
    let mut h = Header::new(Algorithm::HS256);
    h.kid = Some("test-key".into());
    let own = encode(&h, &good, &EncodingKey::from_secret(&[7; 32]).unwrap()).unwrap();
    let mut h = Header::new(Algorithm::RS256);
    h.kid = Some("another-key".into());
    let unknown = encode(&h, &good, &gh.key).unwrap();
    for t in [own, unknown] {
        let r = ingest(&app, &t, &rep).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
    }

    // A good one: what GitHub says about the run wins over the report.
    let mut boast = rep.clone();
    boast["run"]["event"] = json!("release");
    boast["run"]["runner"] = json!("self-hosted");
    let r = ingest(&app, &sign(&gh, &good), &boast).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let path = format!("/v1/projects/engine/runs/{}", r.body["run_id"]);
    let run = send(&app, "GET", &path, &[], None).await.body;
    assert_eq!(
        (&run["event"], &run["runner"]),
        (&json!("push"), &json!("github-hosted"))
    );
}

/// A token does one thing, for one project, until it is revoked or the
/// project is archived.
#[tokio::test]
async fn a_project_token_does_only_what_it_was_made_for() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let ingest_token = setup_project(&app, &cookie, "engine", "studio").await;
    let other = setup_project(&app, &cookie, "tools", "studio").await;
    let make = async |scope: &str| {
        let body = json!({ "name": "agent", "scope": scope });
        let r = as_admin(&app, &cookie, "POST", "/api/projects/engine/tokens", body).await;
        r.body["token"].as_str().unwrap().to_string()
    };
    let rep = report("engine", &sha('a'), "1", 0, "2026-11-01T10:00:00Z");
    let r = ingest(&app, &ingest_token, &rep).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let run = r.body["run_id"].clone();

    let read = make("read").await;
    let next = report("engine", &sha('b'), "2", 0, "2026-11-01T11:00:00Z");
    let r = ingest(&app, &read, &next).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "reading isn't sending");
    let get = async |token: &str, path: &str| {
        let auth = format!("Bearer {token}");
        send(&app, "GET", path, &[("authorization", &auth)], None)
            .await
            .status
    };
    let status = "/v1/projects/engine/status";
    assert_eq!(get(&read, status).await, StatusCode::OK);
    assert_eq!(
        get(&read, "/v1/projects/tools/status").await,
        StatusCode::NOT_FOUND
    );
    // A run is found under its own project only.
    let r = as_admin(
        &app,
        &cookie,
        "GET",
        &format!("/v1/projects/tools/runs/{run}"),
        json!({}),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // Tokens are revoked through their own project, and then they're dead.
    let settings = as_admin(
        &app,
        &cookie,
        "GET",
        "/api/projects/engine/settings",
        json!({}),
    )
    .await;
    assert!(!settings.text.contains(&read) && !settings.text.contains("rdt_"));
    for t in settings.body["tokens"].as_array().unwrap() {
        let path = |slug: &str| format!("/api/projects/{slug}/tokens/{}", t["id"]);
        let r = as_admin(&app, &cookie, "DELETE", &path("tools"), json!({})).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        if t["scope"] == "read" {
            assert_eq!(get(&read, status).await, StatusCode::OK);
            as_admin(&app, &cookie, "DELETE", &path("engine"), json!({})).await;
        }
    }
    assert_eq!(get(&read, status).await, StatusCode::UNAUTHORIZED);

    let archive =
        json!({ "name": "Tools", "repo": REPO, "visibility": "studio", "archived": true });
    let r = as_admin(&app, &cookie, "PUT", "/api/projects/tools", archive).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let rep = report("tools", &sha('a'), "1", 0, "2026-11-01T10:00:00Z");
    assert_eq!(
        ingest(&app, &other, &rep).await.status,
        StatusCode::FORBIDDEN
    );
}

/// Old badge links die when the key is changed or removed.
#[tokio::test]
async fn a_changed_or_removed_badge_key_ends_the_old_one() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    setup_project(&app, &cookie, "engine", "studio").await;
    let path = "/api/projects/engine/badge-key";
    let badge = async |key: &str| {
        let path = format!("/health/engine.svg?key={key}");
        send(&app, "GET", &path, &[], None).await.status
    };
    let key = |r: Res| r.body["badge_key"].as_str().unwrap().to_string();
    let first = key(as_admin(&app, &cookie, "POST", path, json!({})).await);
    assert_eq!(badge(&first).await, StatusCode::OK);
    let second = key(as_admin(&app, &cookie, "POST", path, json!({})).await);
    assert_eq!(badge(&first).await, StatusCode::NOT_FOUND);
    assert_eq!(badge(&second).await, StatusCode::OK);
    as_admin(&app, &cookie, "DELETE", path, json!({})).await;
    assert_eq!(badge(&second).await, StatusCode::NOT_FOUND);
    assert_eq!(badge("").await, StatusCode::NOT_FOUND);
}

/// Pointing a project at another repository forgets the first one's id, and
/// neither field takes anything but a repository and a branch.
#[tokio::test]
async fn a_projects_repository_and_branch_are_checked() {
    let gh = fake_github().await;
    let mut cfg = Config::for_tests();
    cfg.health.oidc_jwks_url = gh.jwks_url.clone();
    let app = router(AppState::new(cfg).unwrap());
    let cookie = admin(&app).await;
    setup_project(&app, &cookie, "engine", "public").await;
    let set = async |repo: &str, branch: &str| {
        let body = json!({ "name": "Engine", "visibility": "public", "repo": repo, "default_branch": branch });
        as_admin(&app, &cookie, "PUT", "/api/projects/engine", body)
            .await
            .status
    };
    for (repo, branch) in [
        ("ROMAGroup", "main"),
        ("ROMAGroup/Engine/x", "main"),
        ("https://evil.example/ROMAGroup", "main"),
        ("ROMAGroup/En gine", "main"),
        (REPO, "../main"),
        (REPO, "a b"),
    ] {
        assert_eq!(
            set(repo, branch).await,
            StatusCode::BAD_REQUEST,
            "{repo} {branch}"
        );
    }
    let tok = sign(&gh, &claims("j1", &sha('a'), "900"));
    let r = ingest(&app, &tok, &gh_report(&sha('a'), "900", 0)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(set("ROMAGroup/Engine2", "main").await, StatusCode::OK);
    let mut c = claims("j2", &sha('b'), "901");
    c["repository"] = json!("ROMAGroup/Engine2");
    c["repository_id"] = json!("5151");
    let r = ingest(&app, &sign(&gh, &c), &gh_report(&sha('b'), "901", 0)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
}

/// Reports are taken while they're news, so many from one address and so many
/// for one project.
#[tokio::test]
async fn reports_are_limited_by_age_address_and_project() {
    let set_up = async || {
        let state = AppState::new(Config::for_tests()).unwrap();
        let app = router(state.clone());
        let small = include_str!("small_numbers.sql");
        state.db.with(|c| Ok(c.execute_batch(small)?)).unwrap();
        let cookie = admin(&app).await;
        let token = setup_project(&app, &cookie, "engine", "public").await;
        (state, app, token)
    };
    let mut rep = report("engine", &sha('a'), "1", 0, "2026-11-01T10:00:00Z");

    let (state, app, token) = set_up().await;
    let at = |hours: i64| json!((chrono::Utc::now() + chrono::Duration::hours(hours)).to_rfc3339());
    for hours in [-25, 25] {
        rep["generated_at"] = at(hours);
        let r = ingest(&app, &token, &rep).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{hours}: {}", r.text);
    }
    rep["generated_at"] = at(0);
    let r = ingest(&app, &token, &rep).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    // The rest of the hour's 1,200, as if many machines had sent them.
    let hour = std::time::Duration::from_secs(3600);
    while state.ingest_limiter.count("project:1", hour) < 1200 {
        assert!(state.ingest_limiter.allow("project:1", 1200, hour));
    }
    let r = ingest(&app, &token, &rep).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "one project");

    let (_, app, token) = set_up().await;
    for _ in 0..600 {
        let r = ingest(&app, &token, &json!({})).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    let r = ingest(&app, &token, &rep).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "one sender");
}

/// A team's project is for that team, and for those who see every team's.
#[tokio::test]
async fn a_teams_project_is_missing_for_everyone_else() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    let post = async |who: &str, path: &str, body: Value| {
        let r = as_admin(&app, who, "POST", path, body).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.text);
        r
    };
    post(
        &cookie,
        "/api/teams",
        json!({ "name": "Art", "kind": "team" }),
    )
    .await;
    let project = json!({ "slug": "umbral", "name": "Umbral", "visibility": "team", "team_id": 1 });
    post(&cookie, "/api/projects", project).await;
    let link = json!({ "role": "member", "email": "kit@studio.example" });
    let link = post(&cookie, "/api/invites", link).await;
    let token = link.body["url"]
        .as_str()
        .unwrap()
        .split('#')
        .nth(1)
        .unwrap();
    let join = json!({ "token": token, "name": "Kit", "password": PW });
    let r = post("", "/api/invites/accept", join).await;
    let kit = r.headers["set-cookie"].to_str().unwrap();
    let kit = kit.split(';').next().unwrap();
    let sees = async |who: &str| {
        let list = as_admin(&app, who, "GET", "/api/projects", json!({}))
            .await
            .text;
        let one = as_admin(&app, who, "GET", "/api/projects/umbral/status", json!({})).await;
        (list.contains("umbral"), one.status == StatusCode::OK)
    };
    assert_eq!(sees(&cookie).await, (true, true));
    assert_eq!(sees(kit).await, (false, false));
    let join = json!({ "user_id": 2, "role": "member" });
    as_admin(&app, &cookie, "PUT", "/api/teams/1/members", join).await;
    assert_eq!(sees(kit).await, (true, true));
}

/// Tokens naming keys GitHub never had don't make us ask GitHub each time.
#[tokio::test]
async fn made_up_key_names_dont_make_us_fetch_keys_again() {
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = asked.clone();
    let page = key_page("another").1;
    let keys = axum::routing::get(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let page = page.clone();
        async { axum::Json(page) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = Config::for_tests();
    cfg.health.oidc_jwks_url = format!("http://{}/jwks", listener.local_addr().unwrap());
    let jwks = Router::new().route("/jwks", keys);
    tokio::spawn(async move { axum::serve(listener, jwks).await.unwrap() });
    let app = router(AppState::new(cfg).unwrap());
    let key = rsa::PrivateKey::new(&mut rand::rng(), 2048).unwrap();
    let key = EncodingKey::from_rsa_der(key.to_pkcs1_der().unwrap().as_bytes());
    for i in 0..5 {
        let mut h = Header::new(Algorithm::RS256);
        h.kid = Some(format!("made-up-{i}"));
        let tok = encode(&h, &claims("j", &sha('a'), "1"), &key).unwrap();
        let r = ingest(&app, &tok, &gh_report(&sha('a'), "1", 0)).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
    }
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
}

// ---------- strangers ----------

#[tokio::test]
async fn strangers_have_a_limit_that_members_do_not_feel() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    setup_project(&app, &cookie, "engine", "public").await;
    let get = async |path: &str, headers: &[(&str, &str)]| {
        send(&app, "GET", path, headers, None).await.status
    };
    let feed = as_admin(&app, &cookie, "POST", "/api/me/calendar-feed", json!({})).await;
    let feed = feed.body["url"].as_str().unwrap().to_string();
    let feed = feed.trim_start_matches("http://localhost:8080");
    assert_eq!(get(feed, &[]).await, StatusCode::OK);
    // A made-up token or session counts, or they would be a way around.
    let made_up = [
        ("authorization", "Bearer rdr_made_up"),
        ("cookie", "roma_session=made-up"),
    ];
    for i in 0..239 {
        let status = get("/health/engine.svg", &made_up[i % 2..][..1]).await;
        assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{i}");
    }
    let r = send(&app, "GET", "/v1/projects", &[], None).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(r.headers["retry-after"], "60");
    for path in ["/health/engine.svg", "/v1/projects/engine/history", feed] {
        assert_eq!(get(path, &[]).await, 429, "{path}");
        assert_eq!(get(path, &made_up[..1]).await, 429, "{path}");
    }
    // Someone signed in at the same address carries on.
    assert_eq!(get("/v1/projects", &[("cookie", &cookie)]).await, 200);
}

/// Past the limit, looking a made-up token up costs the database a turn each
/// time, which is what the limit is there to stop.
#[tokio::test]
async fn a_refused_stranger_does_not_touch_the_database() {
    let dir = std::env::temp_dir().join(format!("dash-refused-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::for_tests();
    cfg.database_path = dir.join("t.sqlite3");
    let state = AppState::new(cfg).unwrap();
    let app = router(state.clone());
    let cookie = admin(&app).await;
    let project = as_admin(
        &app,
        &cookie,
        "POST",
        "/api/projects",
        json!({ "slug": "engine", "name": "Engine", "repo": REPO, "visibility": "studio" }),
    )
    .await;
    assert_eq!(project.status, StatusCode::OK, "{}", project.text);
    let token = json!({ "name": "board", "scope": "read" });
    let token = as_admin(&app, &cookie, "POST", "/api/projects/engine/tokens", token).await;
    let token = format!("Bearer {}", token.body["token"].as_str().unwrap());
    let status = "/v1/projects/engine/status";
    let get = async |headers: &[(&str, &str)]| send(&app, "GET", status, headers, None).await;
    let made_up = [("authorization", "Bearer rdr_made_up")];
    let right = [("authorization", token.as_str())];
    assert_eq!(get(&right).await.status, 200);
    for i in 0..240 {
        assert_eq!(get(&made_up).await.status, 401, "{i}");
    }
    for i in 0..30 {
        let r = ingest(&app, "rdt_made_up", &json!({})).await;
        assert_eq!(r.status, 401, "{i}");
    }
    // Every connection that reads is busy.
    let (let_go, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
    for _ in 0..4 {
        let (db, wait) = (state.db.clone(), wait.clone());
        let (tell, started) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            db.read(move |_| {
                let _ = tell.send(());
                let _ = wait.lock().unwrap().recv();
                Ok(())
            })
            .await
        });
        // On a machine with fewer connections the last ones wait.
        let soon = std::time::Duration::from_millis(500);
        let _ = tokio::time::timeout(soon, started).await;
    }
    let soon = std::time::Duration::from_secs(2);
    for headers in [&made_up[..], &[("cookie", "roma_session=made-up")], &[]] {
        let refused = tokio::time::timeout(soon, get(headers)).await;
        assert_eq!(refused.expect("waited for the database").status, 429);
    }
    let upload = json!({});
    let refused = tokio::time::timeout(soon, ingest(&app, "rdt_made_up", &upload)).await;
    assert_eq!(refused.expect("waited for the database").status, 429);
    drop(let_go);
    // The right ones from the same address go on.
    assert_eq!(get(&right).await.status, 200);
    assert_eq!(get(&[("cookie", &cookie)]).await.status, 200);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn what_strangers_get_is_kept_but_never_out_of_date() {
    let dir = std::env::temp_dir().join(format!("dash-kept-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = Config::for_tests();
    cfg.database_path = dir.join("t.sqlite3");
    let app = router(AppState::new(cfg.clone()).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "public").await;
    let paths = [
        "/v1/projects",
        "/v1/projects/engine/status",
        "/tests/engine.svg",
    ];
    let get = async |path: &str| send(&app, "GET", path, &[], None).await;
    for path in paths {
        assert_eq!(get(path).await.status, StatusCode::OK, "{path}");
    }
    // A report counts at once.
    let at = "2026-03-01T10:00:00Z";
    let r = ingest(&app, &token, &report("engine", &sha('a'), "1", 0, at)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let list = get("/v1/projects").await;
    assert_eq!(list.body["projects"][0]["status"]["tests"]["total"], 10);
    assert!(get("/tests/engine.svg").await.text.contains("10 passed"));

    // It is kept: a change this program didn't make isn't seen right away.
    let change = |sql: &str| {
        let c = rusqlite::Connection::open(&cfg.database_path).unwrap();
        c.execute(sql, []).unwrap();
    };
    let status = get("/v1/projects/engine/status").await.text;
    change("UPDATE projects SET name = 'Renamed'");
    assert_eq!(get("/v1/projects").await.text, list.text);
    assert_eq!(get("/v1/projects/engine/status").await.text, status);

    // Made private, it is gone for strangers with the next request.
    let private = json!({ "name": "Engine", "repo": REPO, "visibility": "studio" });
    let r = as_admin(&app, &cookie, "PUT", "/api/projects/engine", private).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(get(paths[0]).await.body, json!({ "projects": [] }));
    assert_eq!(get(paths[1]).await.status, StatusCode::NOT_FOUND);
    assert_eq!(get(paths[2]).await.status, StatusCode::NOT_FOUND);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn strangers_take_turns_on_the_database() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "public").await;
    let at = "2026-03-01T10:00:00Z";
    let r = ingest(&app, &token, &report("engine", &sha('a'), "1", 0, at)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let commit = format!("/commits/{}", sha('a'));
    let engine = "/v1/projects/engine";
    let ask = |path: String, headers: Vec<(&'static str, String)>| {
        let app = app.clone();
        tokio::spawn(async move {
            let h: Vec<_> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            send(&app, "GET", &path, &h, None).await.status
        })
    };
    for path in [
        "/history",
        "/checks",
        "/status",
        "/sourcecontrol",
        commit.as_str(),
        "/runs/1",
        "",
    ] {
        let path = if path.is_empty() {
            "/v1/projects".into()
        } else {
            format!("{engine}{path}")
        };
        let turn = state.strangers.turn().await.unwrap();
        let mut waits = ask(path.clone(), vec![]);
        let member = ask(path.clone(), vec![("cookie", cookie.clone())]).await;
        assert_eq!(member.unwrap(), StatusCode::OK, "{path}");
        let early = tokio::time::timeout(std::time::Duration::from_millis(50), &mut waits).await;
        assert!(early.is_err(), "{path} didn't wait its turn");
        drop(turn);
        assert_eq!(waits.await.unwrap(), StatusCode::OK, "{path}");
    }
}

/// Counting something else, over a shorter time, forgets nothing.
#[test]
fn a_flood_of_addresses_does_not_reset_an_hourly_limit() {
    let limiter = dashboard_server::health::routes::RateLimiter::default();
    let hour = std::time::Duration::from_secs(3600);
    assert!(limiter.allow("project", 1, hour));
    for i in 0..3000 {
        limiter.allow(&format!("ip:{i}"), 1, std::time::Duration::from_nanos(1));
    }
    assert!(!limiter.allow("project", 1, hour));
}

/// A provider may hand one customer a whole /48: 65,536 networks to ask from.
#[tokio::test]
async fn changing_ipv6_networks_gets_no_more_answers() {
    let mut cfg = Config::for_tests();
    cfg.trust_proxy = true;
    let app = router(AppState::new(cfg).unwrap());
    let ask = async |path: &str, from: String| {
        let from = [("x-forwarded-for", from.as_str())];
        send(&app, "GET", path, &from, None).await.status
    };
    // A made-up feed counts too, and is "not found" until it is too much.
    for (customer, path) in [(5, "/v1/projects"), (6, "/feed/made-up.ics")] {
        let mut refused = 0;
        for i in 0..250 {
            let status = ask(path, format!("2001:db8:{customer}:{i:x}::1")).await;
            refused += u32::from(status == StatusCode::TOO_MANY_REQUESTS);
        }
        assert_eq!(refused, 10, "{path}");
        let neighbour = ask(path, "2001:db8:7::1".into()).await;
        assert_ne!(neighbour, StatusCode::TOO_MANY_REQUESTS, "{path}");
    }
}

/// Uploads refused to one network say nothing about the next one, which may
/// be another customer's: it isn't refused before its token is looked at.
#[tokio::test]
async fn a_neighbours_refused_uploads_are_its_own() {
    let mut cfg = Config::for_tests();
    cfg.trust_proxy = true;
    cfg.health.agent_scores_repo = Some("studio/engine".into());
    let app = router(AppState::new(cfg).unwrap());
    let cookie = admin(&app).await;
    let token = setup_project(&app, &cookie, "engine", "public").await;
    let mut rep = report("engine", &sha('a'), "1", 0, "2026-11-01T10:00:00Z");
    rep["generated_at"] = json!(chrono::Utc::now().to_rfc3339());
    let upload = async |path: &str, from: &str, token: &str| {
        let token = format!("Bearer {token}");
        let headers = [("x-forwarded-for", from), ("authorization", &token)];
        let sent = send(&app, "POST", path, &headers, Some(rep.to_string()));
        sent.await.status
    };
    let (one, next) = ("2001:db8:1:1::1", "2001:db8:1:2::1");
    for path in ["/v1/ingest", "/v1/sourcecontrol", "/v1/agent-scores"] {
        for _ in 0..30 {
            upload(path, one, "made-up").await;
        }
        assert_eq!(upload(path, one, "made-up").await, 429, "{path}");
        assert_eq!(upload(path, next, "made-up").await, 401, "{path}");
    }
    assert_eq!(upload("/v1/ingest", next, &token).await, 201);
}

// ---------- what reports may cost ----------

/// A report is only read once its token is known to be good: the refusal is
/// about the token, not about what it came with.
#[tokio::test]
async fn a_strangers_report_is_not_even_read() {
    let gh = fake_github().await;
    let mut cfg = Config::for_tests();
    cfg.health.oidc_jwks_url = gh.jwks_url.clone();
    let app = router(AppState::new(cfg).unwrap());
    let mut expired = claims("j", &sha('a'), "1");
    expired["exp"] = json!(1_700_000_000);
    for token in ["nope", "rdt_made_up", &sign(&gh, &expired)] {
        let auth = format!("Bearer {token}");
        for path in ["/v1/ingest", "/v1/sourcecontrol"] {
            let r = send(
                &app,
                "POST",
                path,
                &[("authorization", &auth)],
                Some("{ not a report".into()),
            )
            .await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path}: {}", r.text);
        }
    }
}

/// CI can't help it when GitHub's keys can't be had. It is told to come back,
/// isn't locked out for it, and GitHub isn't asked again each time.
#[tokio::test]
async fn when_githubs_keys_are_missing_nobody_is_blamed() {
    let unusable = json!({ "keys": [{ "kty": "EC", "kid": "test-key" }] });
    for (status, page) in [
        (500, "".to_string()),
        (200, "<html>".into()),
        (200, json!({ "keys": [] }).to_string()),
        (200, unusable.to_string()),
    ] {
        without_githubs_keys(StatusCode::from_u16(status).unwrap(), page).await;
    }
}

async fn without_githubs_keys(status: StatusCode, page: String) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let keys = axum::routing::get(move || {
        count.fetch_add(1, Ordering::SeqCst);
        let page = page.clone();
        async move { (status, page) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = Config::for_tests();
    cfg.health.oidc_jwks_url = format!("http://{}/jwks", listener.local_addr().unwrap());
    cfg.health.agent_scores_repo = Some("ROMAGroup/AgentEvals".into());
    let jwks = Router::new().route("/jwks", keys);
    tokio::spawn(async move { axum::serve(listener, jwks).await.unwrap() });
    let app = router(AppState::new(cfg).unwrap());
    let cookie = admin(&app).await;
    let project = setup_project(&app, &cookie, "engine", "public").await;
    let gh = fake_github().await;
    let token = format!("Bearer {}", sign(&gh, &claims("j", &sha('a'), "1")));
    for i in 0..40 {
        // The scoreboard takes 30 uploads in ten minutes from one place.
        let path = if i % 3 == 0 {
            "/v1/agent-scores"
        } else {
            "/v1/ingest"
        };
        let body = Some(gh_report(&sha('a'), "1", 0).to_string());
        let r = send(&app, "POST", path, &[("authorization", &token)], body).await;
        assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE, "{i} {}", r.text);
        assert_eq!(r.headers["retry-after"], "60");
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    let at = "2026-11-01T10:00:00Z";
    let r = ingest(&app, &project, &report("engine", &sha('b'), "2", 0, at)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
}

#[tokio::test]
async fn many_uploads_at_once_fetch_githubs_keys_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let page = key_page("another").1;
    let keys = axum::routing::get(move || {
        count.fetch_add(1, Ordering::SeqCst);
        let page = page.clone();
        async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            axum::Json(page)
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = Config::for_tests();
    cfg.health.oidc_jwks_url = format!("http://{}/jwks", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, Router::new().route("/jwks", keys))
            .await
            .unwrap()
    });
    let app = router(AppState::new(cfg).unwrap());
    let token = sign(&fake_github().await, &claims("j", &sha('a'), "1"));
    let all: Vec<_> = (0..20)
        .map(|_| {
            let (app, token) = (app.clone(), token.clone());
            tokio::spawn(async move { ingest(&app, &token, &json!({})).await.status })
        })
        .collect();
    for one in all {
        assert_eq!(one.await.unwrap(), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_project_can_add_only_so_much_a_day() {
    let mut cfg = Config::for_tests();
    cfg.health.daily_bytes = Some(1500);
    let state = AppState::new(cfg).unwrap();
    let app = router(state.clone());
    let cookie = admin(&app).await;
    let engine = setup_project(&app, &cookie, "engine", "public").await;
    let other = setup_project(&app, &cookie, "other", "public").await;
    let at = "2026-11-01T10:00:00Z";
    let rep = |project: &str, run: &str| report(project, &sha('a'), run, 0, at);
    let mut sent = 0;
    let refused = loop {
        let r = ingest(&app, &engine, &rep("engine", &format!("{sent}"))).await;
        if r.status != StatusCode::CREATED {
            break r;
        }
        sent += 1;
        assert!(sent < 10, "no end to it");
    };
    assert!(sent >= 2, "{sent}");
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(refused.text.contains("HEALTH_DAILY_MB"), "{}", refused.text);
    // Sending one again adds nothing, and others have their own.
    let r = ingest(&app, &engine, &rep("engine", "0")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let r = ingest(&app, &other, &rep("other", "0")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    // Tomorrow.
    let yesterday = "UPDATE report_usage SET day = '2000-01-01'";
    state.db.with(|c| Ok(c.execute(yesterday, [])?)).unwrap();
    let r = ingest(&app, &engine, &rep("engine", "next")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
}

#[tokio::test]
async fn old_reports_go_only_when_asked_and_never_the_newest() {
    use dashboard_server::health::store::{WINDOW, delete_old};
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let small = include_str!("small_numbers.sql");
    state.db.with(|c| Ok(c.execute_batch(small)?)).unwrap();
    let cookie = admin(&app).await;
    for slug in ["engine", "quiet"] {
        setup_project(&app, &cookie, slug, "public").await;
    }
    // A hundred commits a day apart on one project, three old ones on another.
    let fill = |c: &mut rusqlite::Connection| {
        let tx = c.transaction()?;
        for (project, commits) in [(1, 100), (2, 3)] {
            for i in 0..commits {
                let at = chrono::Utc::now() - chrono::Duration::days(200 + i);
                let at = at.format("%Y-%m-%dT%H:%M:%SZ").to_string();
                let sha = format!("{:040x}", project * 1000 + i);
                tx.execute(
                    "INSERT INTO commits (project_id, sha, order_at, first_seen_at) VALUES (?1, ?2, ?3, ?3)",
                    rusqlite::params![project, sha, at],
                )?;
                tx.execute(
                    "INSERT INTO runs (project_id, commit_id, idem_key, report_hash, check_name, branch, provider,
                        run_id, run_attempt, conclusion, auth, verified, received_at, report)
                     VALUES (?1, last_insert_rowid(), ?2, 'h', 'test', 'main', 'local', ?2, 1, 'success', 'token', 0, ?3, '{}')",
                    rusqlite::params![project, sha, at],
                )?;
            }
        }
        Ok(tx.commit()?)
    };
    state.db.with(fill).unwrap();
    let count = |c: &mut rusqlite::Connection| {
        let sql = "SELECT (SELECT COUNT(*) FROM runs WHERE project_id = 1), (SELECT COUNT(*) FROM runs WHERE project_id = 2),
                   (SELECT COUNT(*) FROM commits)";
        Ok(c.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
    };
    let now = chrono::Utc::now();
    let kept = |days, most| {
        let deleted = |c: &mut rusqlite::Connection| delete_old(c, days, now, most);
        (
            state.db.with(deleted).unwrap(),
            state.db.with(count).unwrap(),
        )
    };
    assert_eq!(kept(400, 1000), (0, (100, 3, 103)));
    assert_eq!(kept(30, 15), (15, (85, 3, 88)), "a bit at a time");
    let newest = WINDOW as i64;
    assert_eq!(kept(30, 1000), (25, (newest, 3, newest + 3)));
    assert_eq!(kept(30, 1000).0, 0);
}

/// Whoever shares an address with someone who guesses, or floods, still gets
/// a right token's upload in, also one that was never used and right after a
/// start. The one who guesses gets nothing for free.
#[tokio::test]
async fn a_right_token_gets_through_whatever_its_neighbours_do() {
    let dir = std::env::temp_dir().join(format!("dash-right-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let gh = fake_github().await;
    let mut cfg = Config::for_tests();
    cfg.database_path = dir.join("t.sqlite3");
    cfg.health.oidc_jwks_url = gh.jwks_url.clone();
    let start = || {
        let state = AppState::new(cfg.clone()).unwrap();
        (router(state.clone()), state)
    };
    let (app, state) = start();
    let cookie = admin(&app).await;
    let old = setup_project(&app, &cookie, "engine", "public").await;
    let token = async |app: &Router, scope: &str| {
        let body = json!({ "name": "later", "scope": scope });
        let path = "/api/projects/engine/tokens";
        let r = as_admin(app, &cookie, "POST", path, body).await;
        r.body["token"].as_str().unwrap().to_string()
    };
    let (read, revoked) = (token(&app, "read").await, token(&app, "ingest").await);
    let gone = "UPDATE project_tokens SET revoked_at = created_at
                WHERE id = (SELECT MAX(id) FROM project_tokens)";
    state.db.with(|c| Ok(c.execute(gone, [])?)).unwrap();
    drop((app, state));

    let (app, _) = start();
    let rep = |run: &str| {
        let mut rep = report("engine", &sha('a'), run, 0, "2026-11-01T10:00:00Z");
        rep["generated_at"] = json!(chrono::Utc::now().to_rfc3339());
        rep
    };
    // More than the refusals, and than the uploads, that one address may have.
    for i in 0..650 {
        let r = ingest(&app, "rdt_made_up", &json!({})).await;
        assert_eq!(r.status.as_u16(), if i < 30 { 401 } else { 429 }, "{i}");
    }
    assert_eq!(
        ingest(&app, &old, &rep("1")).await.status,
        201,
        "not used since the start"
    );
    let new = token(&app, "ingest").await;
    assert_eq!(
        ingest(&app, &new, &rep("2")).await.status,
        201,
        "made just now"
    );
    let by_github = sign(&gh, &claims("right", &sha('a'), "3"));
    let r = ingest(&app, &by_github, &gh_report(&sha('a'), "3", 0)).await;
    assert_eq!(r.status, 201, "GitHub's: {}", r.text);
    // What isn't right says no more than any other guess.
    let mut elsewhere = rep("4");
    elsewhere["project"] = json!("another");
    let mut forged = claims("forged", &sha('a'), "9");
    forged["aud"] = json!("https://elsewhere.example");
    for (token, body) in [
        (&revoked, rep("5")),
        (&old, elsewhere),
        (&sign(&gh, &forged), rep("9")),
    ] {
        assert_eq!(ingest(&app, token, &body).await.status, 429);
    }

    // Reading, the same.
    let see = async |token: &str| {
        let token = format!("Bearer {token}");
        let headers = [("authorization", token.as_str())];
        send(&app, "GET", "/v1/projects", &headers, None)
            .await
            .status
    };
    for _ in 0..240 {
        see("rdt_made_up").await;
    }
    assert_eq!(see("rdt_made_up").await, 429);
    assert_eq!(see(&read).await, 200, "never used before");
    std::fs::remove_dir_all(&dir).unwrap();
}
