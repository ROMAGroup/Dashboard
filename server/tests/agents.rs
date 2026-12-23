//! Agent scoreboard over HTTP: only the configured repository's scheduled
//! run on main can send it, each token once, and only signed-in people read it.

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
const REPO: &str = "ROMAGroup/AgentEvals";

struct Res {
    status: StatusCode,
    body: Value,
    text: String,
    cookie: Option<String>,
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
        .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 7], 4000))));
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let cookie = res
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).to_string();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Res {
        status,
        body,
        text,
        cookie,
    }
}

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

fn claims(jti: &str) -> Value {
    let now = chrono::Utc::now().timestamp();
    json!({
        "jti": jti, "iat": now, "nbf": now, "exp": now + 300,
        "iss": "https://token.actions.githubusercontent.com",
        "aud": "http://localhost:8080",
        "repository": REPO, "repository_id": "77", "repository_owner": "ROMAGroup",
        "ref": "refs/heads/main", "sha": "a".repeat(40), "run_id": "5", "run_attempt": "1",
        "workflow": "scoreboard", "event_name": "schedule", "actor": "kit",
        "runner_environment": "github-hosted",
    })
}

fn sign(gh: &FakeGithub, c: &Value) -> String {
    let mut h = Header::new(Algorithm::RS256);
    h.kid = Some("test-key".into());
    encode(&h, c, &gh.key).unwrap()
}

fn board() -> Value {
    json!({
        "schema": "roma.agent-scoreboard/1",
        "generated_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "org": "ROMAGroup", "window_days": 90, "repos": ["ROMAGroup/Engine"], "settle_days": 14,
        "groups": [{ "agent": "claude-code", "model": "Claude Opus 5.6", "prs": 1, "merged": 1,
            "closed_unmerged": 0, "open": 0, "held_up": 1, "held_up_rate": 1.0, "settled": 0,
            "held_up_rate_settled": null, "reverted": 0, "fixed_up": 0, "merged_not_green": 0,
            "green_first_try_rate": 1.0, "median_hours_to_merge": 0.1,
            "median_lines_changed": 12.0, "ci_minutes": 2.0, "ci_minutes_per_merged": 2.0 }],
        "prs": [{ "repo": "ROMAGroup/Engine", "number": 3, "title": "Add a loop",
            "url": "https://github.com/ROMAGroup/Engine/pull/3", "agent": "claude-code",
            "model": "Claude Opus 5.6", "state": "merged", "created_at": "2026-12-11T10:00:00Z",
            "merged_at": "2026-12-11T10:06:00Z", "hours_to_merge": 0.1, "commits": 1,
            "additions": 10, "deletions": 2, "changed_files": 1, "ci": "success",
            "ci_red_runs": 0, "ci_minutes": 2.0, "held_up": true, "settled": false }],
    })
}

async fn upload(app: &Router, token: &str, b: &Value) -> Res {
    let auth = format!("Bearer {token}");
    send(
        app,
        "POST",
        "/v1/agent-scores",
        &[("authorization", &auth)],
        Some(b.to_string()),
    )
    .await
}

async fn app(repo: Option<&str>) -> (Router, FakeGithub) {
    let gh = fake_github().await;
    let mut cfg = Config::for_tests();
    cfg.health.oidc_jwks_url = gh.jwks_url.clone();
    cfg.health.agent_scores_repo = repo.map(str::to_string);
    (router(AppState::new(cfg).unwrap()), gh)
}

async fn signed_in(app: &Router) -> String {
    let r = send(
        app,
        "POST",
        "/api/setup",
        &[("x-roma-request", "1")],
        Some(json!({ "code": SETUP, "name": "Avery", "email": "avery@studio.example", "password": "a long enough password" }).to_string()),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    r.cookie.unwrap()
}

#[tokio::test]
async fn scheduled_main_run_of_the_configured_repo_can_upload_once() {
    let (app, gh) = app(Some(REPO)).await;
    let cookie = signed_in(&app).await;

    let empty = send(&app, "GET", "/api/agents", &[("cookie", &cookie)], None).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.body["scoreboard"], Value::Null);
    assert_eq!(empty.body["configured"], true);

    let tok = sign(&gh, &claims("j1"));
    let r = upload(&app, &tok, &board()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    // The same token can't be used twice.
    let again = upload(&app, &tok, &board()).await;
    assert_eq!(again.status, StatusCode::CONFLICT, "{}", again.text);

    let got = send(&app, "GET", "/api/agents", &[("cookie", &cookie)], None).await;
    assert_eq!(got.body["source"], REPO);
    assert_eq!(got.body["scoreboard"]["prs"][0]["number"], 3);
    assert_eq!(got.body["scoreboard"]["groups"][0]["held_up"], 1);

    // Reading needs a sign-in.
    let anon = send(&app, "GET", "/api/agents", &[], None).await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn other_repos_branches_and_events_are_refused() {
    let (app, gh) = app(Some(REPO)).await;
    let cases: [(&str, Value); 4] = [
        ("repository", json!("ROMAGroup/Engine")),
        ("ref", json!("refs/pull/9/merge")),
        ("ref", json!("refs/heads/feature")),
        ("event_name", json!("pull_request")),
    ];
    for (i, (field, v)) in cases.into_iter().enumerate() {
        let mut c = claims(&format!("bad{i}"));
        c[field] = v;
        let r = upload(&app, &sign(&gh, &c), &board()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{field}: {}", r.text);
    }
    // No token, and a token signed by someone else.
    let r = upload(&app, "", &board()).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
    let other = fake_github().await;
    let r = upload(&app, &sign(&other, &claims("forged")), &board()).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
}

#[tokio::test]
async fn invalid_or_stale_scoreboards_are_refused() {
    let (app, gh) = app(Some(REPO)).await;
    let mut b = board();
    b["prs"][0]["ci"] = json!("green");
    let r = upload(&app, &sign(&gh, &claims("v1")), &b).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let mut b = board();
    b["generated_at"] = json!("2020-01-01T00:00:00Z");
    let r = upload(&app, &sign(&gh, &claims("v2")), &b).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
}

#[tokio::test]
async fn upload_is_off_until_configured() {
    let (app, gh) = app(None).await;
    let r = upload(&app, &sign(&gh, &claims("x")), &board()).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE, "{}", r.text);
}

/// The token must come from GitHub, for this Dashboard, and still be valid.
/// With owners configured, the repository must belong to one of them.
#[tokio::test]
async fn a_token_made_elsewhere_for_elsewhere_or_too_old_is_refused() {
    let gh = fake_github().await;
    let mut cfg = Config::for_tests();
    cfg.health.oidc_jwks_url = gh.jwks_url.clone();
    cfg.health.agent_scores_repo = Some(REPO.into());
    cfg.health.github_owners = vec!["ROMAGroup".into()];
    let app = router(AppState::new(cfg).unwrap());
    let old = chrono::Utc::now().timestamp() - 600;
    for (field, v, want) in [
        ("iss", json!("https://tokens.example"), 401),
        ("aud", json!("https://elsewhere.example"), 401),
        ("exp", json!(old), 401),
        ("repository_owner", json!("someone"), 403),
    ] {
        let mut c = claims(field);
        c[field] = v;
        let r = upload(&app, &sign(&gh, &c), &board()).await;
        assert_eq!(r.status.as_u16(), want, "{field}: {}", r.text);
    }
    let r = upload(&app, &sign(&gh, &claims("good")), &board()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
}

/// Ten bad tokens and the address must wait, thirty tries of any kind and
/// the repository. A good token isn't held up by bad ones.
#[tokio::test]
async fn repeated_tries_from_one_address_are_stopped() {
    let (first, gh) = app(Some(REPO)).await;
    for _ in 0..10 {
        let r = upload(&first, "not a token", &board()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.text);
    }
    let r = upload(&first, "not a token", &board()).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.text);
    let good = sign(&gh, &claims("g1"));
    let r = upload(&first, &good, &board()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    // Used up, it is a bad one.
    let r = upload(&first, &good, &board()).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.text);

    let (second, gh) = app(Some(REPO)).await;
    let mut bad = board();
    bad["schema"] = json!("other");
    let tok = sign(&gh, &claims("g2"));
    for _ in 0..30 {
        let r = upload(&second, &tok, &bad).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    }
    let r = upload(&second, &tok, &board()).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.text);
}

/// The web app puts a PR's address in a link, so only GitHub's get through.
#[tokio::test]
async fn links_on_the_scoreboard_go_to_github_only() {
    let (app, gh) = app(Some(REPO)).await;
    let cookie = signed_in(&app).await;
    for (i, url) in ["javascript:alert(1)", "https://github.com.evil.example/x"]
        .into_iter()
        .enumerate()
    {
        let mut b = board();
        b["prs"][0]["url"] = json!(url);
        let r = upload(&app, &sign(&gh, &claims(&format!("u{i}"))), &b).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
        let got = send(&app, "GET", "/api/agents", &[("cookie", &cookie)], None).await;
        assert_eq!(got.body["scoreboard"]["prs"][0]["url"], "", "{url}");
    }
}
