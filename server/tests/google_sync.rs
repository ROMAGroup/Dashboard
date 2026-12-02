//! Google Calendar sync against a local fake of Google's OAuth and Calendar
//! APIs. No real Google account or network is used.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{Request, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine;
use dashboard_server::config::{Config, GoogleConfig};
use dashboard_server::{AppState, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

#[derive(Default)]
struct Fake {
    inserted: Vec<Value>,
    deleted: Vec<String>,
    list_calls: usize,
}

type Shared = Arc<Mutex<Fake>>;

async fn fake_google() -> (String, Shared) {
    let shared: Shared = Arc::default();
    let id_payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(br#"{"email":"calendar@studio.example"}"#);
    let token = move || {
        let id_token = format!("h.{id_payload}.s");
        async move {
            Json(
                json!({ "access_token": "access", "refresh_token": "refresh", "id_token": id_token }),
            )
        }
    };
    let app = Router::new()
        .route("/token", post(token))
        .route(
            "/calendars/{cal}/events",
            post(|State(s): State<Shared>, Json(body): Json<Value>| async move {
                let mut f = s.lock().unwrap();
                f.inserted.push(body);
                Json(json!({ "id": format!("g{}", f.inserted.len()) }))
            })
            .get(|State(s): State<Shared>| async move {
                s.lock().unwrap().list_calls += 1;
                Json(json!({
                    "items": [
                        { "id": "ext1", "status": "confirmed", "summary": "Publisher call",
                          "start": { "dateTime": "2026-03-20T16:00:00-05:00" }, "end": { "dateTime": "2026-03-20T17:00:00-05:00" } },
                        { "id": "g1", "status": "confirmed", "summary": "Ours, echoed back",
                          "extendedProperties": { "private": { "roma_entry_id": "1" } },
                          "start": { "date": "2026-03-21" }, "end": { "date": "2026-03-22" } }
                    ],
                    "nextSyncToken": "sync-1"
                }))
            }),
        )
        .route(
            "/calendars/{cal}/events/{id}",
            delete(|State(s): State<Shared>, Path((_c, id)): Path<(String, String)>| async move {
                s.lock().unwrap().deleted.push(id);
                StatusCode::NO_CONTENT
            })
            .patch(|| async { Json(json!({})) }),
        )
        .route("/health", get(|| async { "ok" }))
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), shared)
}

async fn call(
    app: &Router,
    cookie: &mut Option<String>,
    method: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("x-roma-request", "1")
        .header("content-type", "application/json");
    if let Some(c) = cookie.as_ref() {
        b = b.header("cookie", c.as_str());
    }
    let mut req = b.body(Body::from(body.to_string())).unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    let res = app.clone().oneshot(req).await.unwrap();
    if let Some(sc) = res.headers().get("set-cookie") {
        *cookie = Some(sc.to_str().unwrap().split(';').next().unwrap().to_string());
    }
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        headers,
    )
}

#[tokio::test]
async fn connect_push_and_pull() {
    let (base, fake) = fake_google().await;
    let mut cfg = Config::for_tests();
    cfg.google = Some(GoogleConfig {
        client_id: "client".into(),
        client_secret: "secret".into(),
        redirect_url: "http://localhost:8080/api/google/callback".into(),
        sync_minutes: 0,
        auth_url: format!("{base}/auth"),
        token_url: format!("{base}/token"),
        api_base: base.clone(),
    });
    let app = router(AppState::new(cfg).unwrap());
    let mut ck = None;
    let (s, _, _) = call(&app, &mut ck, "POST", "/api/setup", json!({ "code": "test-setup-token-123456", "name": "A", "email": "a@studio.example", "password": "a long enough password" })).await;
    assert_eq!(s, StatusCode::OK);

    // Sync before connecting is a clear error, not a crash.
    let (s, _, _) = call(&app, &mut ck, "POST", "/api/google/sync", json!({})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (_, v, _) = call(&app, &mut ck, "POST", "/api/google/connect", json!({})).await;
    let url = v["url"].as_str().unwrap();
    assert!(url.contains("access_type=offline") && url.contains("calendar.events"));
    let state = url.split("state=").nth(1).unwrap();

    // A forged state is refused.
    let mut anon = None;
    let (s, _, h) = call(
        &app,
        &mut anon,
        "GET",
        "/api/google/callback?code=x&state=forged",
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert!(
        h.get("location")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("google_error")
    );

    // The real one works without a session cookie (Google's redirect is cross-site).
    let (s, _, h) = call(
        &app,
        &mut anon,
        "GET",
        &format!("/api/google/callback?code=x&state={state}"),
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert_eq!(
        h.get("location").unwrap(),
        "/settings/integrations?google=connected"
    );
    // ...and only once.
    let (_, _, h) = call(
        &app,
        &mut anon,
        "GET",
        &format!("/api/google/callback?code=x&state={state}"),
        json!({}),
    )
    .await;
    assert!(
        h.get("location")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("google_error")
    );

    let (_, st, _) = call(&app, &mut ck, "GET", "/api/google", json!({})).await;
    assert_eq!(st["connected"], true);
    assert_eq!(st["account_email"], "calendar@studio.example");

    // One studio meeting, one team-only meeting.
    let (_, t, _) = call(
        &app,
        &mut ck,
        "POST",
        "/api/teams",
        json!({ "name": "Art", "kind": "team" }),
    )
    .await;
    let team = t["id"].as_i64().unwrap();
    let (_, me, _) = call(&app, &mut ck, "GET", "/api/auth/me", json!({})).await;
    call(
        &app,
        &mut ck,
        "PUT",
        &format!("/api/teams/{team}/members"),
        json!({ "user_id": me["id"], "role": "lead" }),
    )
    .await;
    let (_, studio, _) = call(
        &app,
        &mut ck,
        "POST",
        "/api/entries",
        json!({ "kind": "meeting", "title": "Weekly sync", "date_start": "2026-03-18T23:00:00Z" }),
    )
    .await;
    let (_, private, _) = call(&app, &mut ck, "POST", "/api/entries", json!({ "kind": "meeting", "title": "Private review", "date_start": "2026-03-19T23:00:00Z", "visibility": "team", "team_id": team })).await;

    let (s, sum, _) = call(&app, &mut ck, "POST", "/api/google/sync", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{sum}");
    assert_eq!(sum["pushed"], 1);
    assert_eq!(sum["pulled"], 1, "our own echoed event is skipped");
    {
        let f = fake.lock().unwrap();
        assert_eq!(f.inserted.len(), 1);
        assert_eq!(f.inserted[0]["summary"], "Weekly sync");
        assert!(
            !serde_json::to_string(&f.inserted)
                .unwrap()
                .contains("Private review")
        );
    }

    // The pulled event is read-only in the dashboard.
    let (_, list, _) = call(&app, &mut ck, "GET", "/api/entries?kind=event", json!({})).await;
    let pulled = &list.as_array().unwrap()[0];
    assert_eq!(pulled["title"], "Publisher call");
    assert_eq!(pulled["source"], "google");
    assert_eq!(pulled["date_start"], "2026-03-20T21:00:00Z");
    assert_eq!(pulled["can_edit"], false);

    // Making the studio meeting team-only removes it from Google.
    let mut upd = studio.clone();
    upd["visibility"] = json!("team");
    upd["team_id"] = json!(team);
    let (s, _, _) = call(
        &app,
        &mut ck,
        "PUT",
        &format!("/api/entries/{}", studio["id"]),
        upd,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (_, sum, _) = call(&app, &mut ck, "POST", "/api/google/sync", json!({})).await;
    assert_eq!(sum["removed"], 1);
    assert_eq!(fake.lock().unwrap().deleted, vec!["g1".to_string()]);
    let _ = private;
}
