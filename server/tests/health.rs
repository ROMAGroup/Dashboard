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

async fn fake_github() -> FakeGithub {
    let mut rng = rand::rng();
    let private = rsa::PrivateKey::new(&mut rng, 2048).unwrap();
    let public = private.to_public_key();
    let jwks = json!({ "keys": [{
        "kty": "RSA", "kid": "test-key", "alg": "RS256", "use": "sig",
        "n": URL_SAFE_NO_PAD.encode(public.n().to_be_bytes_trimmed_vartime()),
        "e": URL_SAFE_NO_PAD.encode(public.e().to_be_bytes_trimmed_vartime()),
    }]});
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
        ingest(&app, "rdt_wrong", &rep).await;
    }
    assert_eq!(
        ingest(&app, &token, &rep).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}
