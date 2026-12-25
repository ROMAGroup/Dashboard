//! Google Calendar sync against a local fake of Google's OAuth and Calendar
//! APIs. No real Google account or network is used.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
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
    patched: Vec<(String, Value)>,
    list_calls: usize,
    /// The sync token of the last listing: where it carried on from.
    listed_from: Option<String>,
    /// The account that signs in, and how long an insert takes.
    account: String,
    insert_ms: u64,
    /// The same for a delete, and for each of the pages of a listing.
    delete_ms: u64,
    pages: usize,
    page_ms: u64,
    /// The account can't see the calendar; an event was deleted in Google.
    no_access: bool,
    event_gone: bool,
    /// The ids that events came with, in the order they came: "g1" is the
    /// first.
    ids: Vec<String>,
}

impl Fake {
    /// What the tests call the event with this id.
    fn name(&self, id: &str) -> String {
        match self.ids.iter().position(|i| i == id) {
            Some(n) => format!("g{}", n + 1),
            None => id.to_string(),
        }
    }
}

type Shared = Arc<Mutex<Fake>>;

async fn fake_google() -> (String, Shared) {
    let shared: Shared = Arc::default();
    shared.lock().unwrap().account = "calendar@studio.example".into();
    let token = |State(s): State<Shared>| async move {
        let claims = json!({ "email": s.lock().unwrap().account });
        let payload =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes());
        Json(
            json!({ "access_token": "access", "refresh_token": "refresh", "id_token": format!("h.{payload}.s") }),
        )
    };
    let app = Router::new()
        .route("/token", post(token))
        .route(
            "/calendars/{cal}/events",
            post(|State(s): State<Shared>, Json(body): Json<Value>| async move {
                // Google has the event before it has answered.
                let (id, wait) = {
                    let mut f = s.lock().unwrap();
                    let id = body["id"].as_str().unwrap().to_string();
                    assert!(id.len() >= 5 && id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='v')));
                    assert!(!f.ids.contains(&id), "an id used twice");
                    f.ids.push(id.clone());
                    f.inserted.push(body);
                    (id, f.insert_ms)
                };
                tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                Json(json!({ "id": id }))
            })
            .get(|State(s): State<Shared>, Query(q): Query<HashMap<String, String>>| async move {
                let page: usize = q.get("pageToken").map_or(1, |t| t.parse().unwrap());
                let (pages, wait) = {
                    let mut f = s.lock().unwrap();
                    f.list_calls += 1;
                    if f.no_access {
                        return StatusCode::NOT_FOUND.into_response();
                    }
                    if q.get("maxResults").map(String::as_str) != Some("1") {
                        f.listed_from = q.get("syncToken").cloned();
                    }
                    (f.pages, f.page_ms)
                };
                tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                let (next, done) = if page < pages {
                    (json!((page + 1).to_string()), Value::Null)
                } else {
                    (Value::Null, json!("sync-1"))
                };
                Json(json!({
                    "items": [
                        { "id": "ext1", "status": "confirmed", "summary": "Publisher call",
                          "start": { "dateTime": "2026-03-20T16:00:00-05:00" }, "end": { "dateTime": "2026-03-20T17:00:00-05:00" } },
                        { "id": "g1", "status": "confirmed", "summary": "Ours, echoed back",
                          "extendedProperties": { "private": { "roma_entry_id": "1" } },
                          "start": { "date": "2026-03-21" }, "end": { "date": "2026-03-22" } }
                    ],
                    "nextPageToken": next,
                    "nextSyncToken": done
                }))
                .into_response()
            }),
        )
        .route(
            "/calendars/{cal}/events/{id}",
            delete(|State(s): State<Shared>, Path((_c, id)): Path<(String, String)>| async move {
                let wait = s.lock().unwrap().delete_ms;
                tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
                let mut f = s.lock().unwrap();
                if f.no_access || f.event_gone {
                    return StatusCode::NOT_FOUND;
                }
                let id = f.name(&id);
                f.deleted.push(id);
                StatusCode::NO_CONTENT
            })
            .patch(|State(s): State<Shared>, Path((_c, id)): Path<(String, String)>, Json(body): Json<Value>| async move {
                let mut f = s.lock().unwrap();
                let id = f.name(&id);
                f.patched.push((id, body));
                Json(json!({}))
            }),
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

type Client = (Router, Option<String>);

/// A server whose admin has connected Google Calendar.
async fn connected() -> (Client, Shared) {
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
    let mut c = (router(AppState::new(cfg).unwrap()), None);
    ok(&mut c, "POST", "/api/setup", json!({ "code": "test-setup-token-123456", "name": "A", "email": "a@studio.example", "password": "a long enough password" })).await;
    connect(&mut c).await;
    (c, fake)
}

async fn ok(c: &mut Client, method: &str, path: &str, body: Value) -> Value {
    let (s, v, _) = call(&c.0, &mut c.1, method, path, body).await;
    assert_eq!(s, StatusCode::OK, "{method} {path}: {v}");
    v
}

async fn connect(c: &mut Client) {
    let v = ok(c, "POST", "/api/google/connect", json!({})).await;
    let state = v["url"].as_str().unwrap().split("state=").nth(1).unwrap();
    let back = format!("/api/google/callback?code=x&state={state}");
    let (_, _, h) = call(&c.0, &mut None, "GET", &back, json!({})).await;
    assert_eq!(h["location"], "/settings/integrations?google=connected");
}

async fn sync(c: &mut Client) -> Value {
    ok(c, "POST", "/api/google/sync", json!({})).await
}

async fn meeting(c: &mut Client, title: &str) -> Value {
    ok(
        c,
        "POST",
        "/api/entries",
        json!({ "kind": "meeting", "title": title, "date_start": "2026-12-28T23:00:00Z" }),
    )
    .await
}

async fn purge(c: &mut Client, e: &Value) {
    ok(c, "DELETE", &format!("/api/entries/{}", e["id"]), json!({})).await;
    ok(
        c,
        "POST",
        &format!("/api/entries/{}/purge", e["id"]),
        json!({}),
    )
    .await;
}

#[tokio::test]
async fn an_entry_deleted_permanently_leaves_google() {
    let (mut c, fake) = connected().await;
    let e = meeting(&mut c, "Never should have been entered").await;
    let kept = meeting(&mut c, "Weekly sync").await;
    sync(&mut c).await;
    purge(&mut c, &e).await;
    // One that never got there leaves nothing to do.
    let unsent = meeting(&mut c, "Not sent yet").await;
    purge(&mut c, &unsent).await;
    assert_eq!(sync(&mut c).await["removed"], 1);
    assert_eq!(fake.lock().unwrap().deleted, ["g1"]);
    // Done once, and the other event stays.
    assert_eq!(sync(&mut c).await["removed"], 0);
    let _ = kept;
}

#[tokio::test]
async fn an_entry_deleted_while_it_is_sent_leaves_google() {
    let (mut c, fake) = connected().await;
    fake.lock().unwrap().insert_ms = 2_000;
    let e = meeting(&mut c, "Never should have been entered").await;
    let mut other = c.clone();
    tokio::join!(sync(&mut c), async {
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        purge(&mut other, &e).await;
        // An entry made meanwhile is not taken for it.
        let note = json!({ "kind": "note", "title": "Something else" });
        let note = ok(&mut other, "POST", "/api/entries", note).await;
        assert_ne!(note["id"], e["id"]);
    });
    assert_eq!(fake.lock().unwrap().inserted.len(), 1);
    assert_eq!(sync(&mut c).await["removed"], 1);
    assert_eq!(fake.lock().unwrap().deleted, ["g1"]);
}

#[tokio::test]
async fn connecting_the_same_calendar_again_sends_nothing_twice() {
    let (mut c, fake) = connected().await;
    let e = meeting(&mut c, "Weekly sync").await;
    let gone = meeting(&mut c, "Cancelled show").await;
    sync(&mut c).await;
    ok(&mut c, "DELETE", "/api/google", json!({})).await;
    // What happens in between is caught up on.
    purge(&mut c, &gone).await;
    connect(&mut c).await;
    let sum = sync(&mut c).await;
    assert_eq!(
        (&sum["pushed"], &sum["removed"]),
        (&json!(0), &json!(1)),
        "{sum}"
    );
    assert_eq!(fake.lock().unwrap().listed_from, None);
    // Connecting on top of a connection is no different, and pulls on from
    // where it was.
    connect(&mut c).await;
    assert_eq!(sync(&mut c).await["pushed"], 0);
    assert_eq!(fake.lock().unwrap().inserted.len(), 2);
    assert_eq!(fake.lock().unwrap().listed_from.as_deref(), Some("sync-1"));
    let _ = e;
}

#[tokio::test]
async fn another_accounts_own_calendar_starts_from_nothing() {
    for disconnect in [true, false] {
        let (mut c, fake) = connected().await;
        let gone = meeting(&mut c, "Old show").await;
        meeting(&mut c, "Weekly sync").await;
        sync(&mut c).await;
        purge(&mut c, &gone).await;
        if disconnect {
            ok(&mut c, "DELETE", "/api/google", json!({})).await;
        }
        fake.lock().unwrap().account = "second@studio.example".into();
        connect(&mut c).await;
        let sum = sync(&mut c).await;
        assert_eq!(
            (&sum["pushed"], &sum["removed"]),
            (&json!(1), &json!(0)),
            "{disconnect}: {sum}"
        );
        assert!(fake.lock().unwrap().deleted.is_empty());
        assert_eq!(fake.lock().unwrap().listed_from, None);
    }
}

#[tokio::test]
async fn a_shared_calendar_is_the_same_for_another_account() {
    let (mut c, fake) = connected().await;
    // Which calendar it was goes by the last disconnect, not the first.
    ok(&mut c, "DELETE", "/api/google", json!({})).await;
    connect(&mut c).await;
    let shared = json!({ "calendar_id": "studio@group.calendar.example" });
    ok(&mut c, "PUT", "/api/google", shared).await;
    meeting(&mut c, "Weekly sync").await;
    sync(&mut c).await;
    ok(&mut c, "DELETE", "/api/google", json!({})).await;
    fake.lock().unwrap().account = "second@studio.example".into();
    connect(&mut c).await;
    let status = ok(&mut c, "GET", "/api/google", json!({})).await;
    assert_eq!(status["calendar_id"], "studio@group.calendar.example");
    assert_eq!(status["account_email"], "second@studio.example");
    assert_eq!(sync(&mut c).await["pushed"], 0);
}

#[tokio::test]
async fn two_syncs_at_once_send_an_event_once() {
    let (mut c, fake) = connected().await;
    fake.lock().unwrap().insert_ms = 300;
    meeting(&mut c, "Weekly sync").await;
    let mut other = c.clone();
    let (a, b) = tokio::join!(sync(&mut c), sync(&mut other));
    // The second either comes in time to share the first one's answer, or
    // finds nothing left to send.
    let sent = |s: &Value| match s["joined"].as_bool() {
        Some(true) => 0,
        _ => s["pushed"].as_u64().unwrap(),
    };
    assert_eq!(sent(&a) + sent(&b), 1, "{a} {b}");
    assert_eq!(fake.lock().unwrap().inserted.len(), 1);
}

#[tokio::test]
async fn an_edit_made_while_google_answers_goes_out_next_time() {
    let (mut c, fake) = connected().await;
    fake.lock().unwrap().insert_ms = 2_500;
    let mut e = meeting(&mut c, "Weekly sync").await;
    let mut other = c.clone();
    tokio::join!(sync(&mut c), async {
        // Times are whole seconds, so the edit is at least one later.
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        e["title"] = json!("Moved to Tuesday");
        ok(
            &mut other,
            "PUT",
            &format!("/api/entries/{}", e["id"]),
            e.clone(),
        )
        .await;
    });
    assert_eq!(fake.lock().unwrap().inserted[0]["summary"], "Weekly sync");
    assert_eq!(sync(&mut c).await["pushed"], 1);
    {
        let f = fake.lock().unwrap();
        assert_eq!(
            (f.patched[0].0.as_str(), &f.patched[0].1["summary"]),
            ("g1", &json!("Moved to Tuesday"))
        );
    }
    assert_eq!(sync(&mut c).await["pushed"], 0, "and only once");
}

#[tokio::test]
async fn a_sync_makes_way_for_whoever_waits() {
    let (mut c, fake) = connected().await;
    for i in 0..5 {
        meeting(&mut c, &format!("Day {i}")).await;
    }
    fake.lock().unwrap().insert_ms = 400;
    let mut other = c.clone();
    let mut waited = std::time::Duration::ZERO;
    let (sum, ()) = tokio::join!(sync(&mut c), async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let start = std::time::Instant::now();
        ok(&mut other, "DELETE", "/api/google", json!({})).await;
        waited = start.elapsed();
    });
    assert!(waited.as_millis() < 1_000, "{waited:?}");
    assert_eq!(sum["pushed"], 1);
    // The rest goes out after connecting again, and nothing twice.
    connect(&mut c).await;
    assert_eq!(sync(&mut c).await["pushed"], 4);
    assert_eq!(fake.lock().unwrap().inserted.len(), 5);
}

#[tokio::test]
async fn a_sync_whose_request_is_cut_off_doubles_nothing() {
    let (mut c, fake) = connected().await;
    for i in 0..3 {
        meeting(&mut c, &format!("Day {i}")).await;
    }
    fake.lock().unwrap().insert_ms = 200;
    let cut = std::time::Duration::from_millis(100);
    let asked = tokio::time::timeout(cut, sync(&mut c)).await;
    assert!(asked.is_err(), "the request was dropped in the middle");
    assert_eq!(sync(&mut c).await["pushed"], 0, "the first one ran on");
    assert_eq!(fake.lock().unwrap().inserted.len(), 3);
}

/// Until Google has seen enough of a sync for what comes next.
async fn until(fake: &Shared, seen: impl Fn(&Fake) -> bool) {
    while !seen(&fake.lock().unwrap()) {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// Whoever waits for the running sync stops it early, until they are gone.
#[tokio::test]
async fn a_waiter_that_is_cut_off_stops_no_later_sync() {
    let (mut c, fake) = connected().await;
    for i in 0..4 {
        meeting(&mut c, &format!("Day {i}")).await;
    }
    fake.lock().unwrap().insert_ms = 500;
    let (mut o, mut o2) = (c.clone(), c.clone());
    let (sum, cut) = tokio::join!(sync(&mut c), async {
        until(&fake, |f| !f.inserted.is_empty()).await;
        let asked = call(&o.0, &mut o.1, "DELETE", "/api/google", json!({}));
        let soon = std::time::Duration::from_millis(100);
        tokio::time::timeout(soon, asked).await.is_err()
    });
    assert!(cut);
    let again = sync(&mut o2).await;
    let sent = |s: &Value| s["pushed"].as_u64().unwrap();
    assert_eq!(sent(&sum) + sent(&again), 4, "{sum} {again}");
}

/// A sync that deletes or lists stops for whoever waits too, not only one
/// that sends, and the next one does what it left.
#[tokio::test]
async fn a_long_delete_or_listing_stops_for_whoever_waits() {
    let (mut c, fake) = connected().await;
    let mut other = c.clone();
    let mut all = vec![];
    for i in 0..6 {
        all.push(meeting(&mut c, &format!("Day {i}")).await);
    }
    sync(&mut c).await;
    for e in &all {
        purge(&mut c, e).await;
    }
    fake.lock().unwrap().delete_ms = 300;
    let (sum, ()) = tokio::join!(sync(&mut c), async {
        until(&fake, |f| !f.deleted.is_empty()).await;
        connect(&mut other).await;
    });
    let removed = |s: &Value| s["removed"].as_u64().unwrap();
    assert!((1..6).contains(&removed(&sum)), "{sum}");
    assert_eq!(removed(&sum) + removed(&sync(&mut c).await), 6);

    fake.lock().unwrap().pages = 6;
    fake.lock().unwrap().page_ms = 300;
    let before = fake.lock().unwrap().list_calls;
    tokio::join!(sync(&mut c), async {
        until(&fake, |f| f.list_calls > before).await;
        let shared = json!({ "calendar_id": "studio@group.calendar.example" });
        ok(&mut other, "PUT", "/api/google", shared).await;
    });
    let calls = fake.lock().unwrap().list_calls - before;
    assert!((1..6).contains(&calls), "{calls}");
    fake.lock().unwrap().page_ms = 0;
    assert_eq!(sync(&mut c).await["pulled"], 6, "every page");
}

/// Google may not say whose account it is. Its "primary" calendar could then
/// be anybody's, so the event ids from before count for nothing.
#[tokio::test]
async fn an_account_without_an_address_is_never_taken_for_the_last_one() {
    for disconnect in [true, false] {
        let (mut c, fake) = connected().await;
        fake.lock().unwrap().account = String::new();
        connect(&mut c).await;
        meeting(&mut c, "Weekly sync").await;
        assert_eq!(sync(&mut c).await["pushed"], 1);
        if disconnect {
            ok(&mut c, "DELETE", "/api/google", json!({})).await;
        }
        connect(&mut c).await;
        assert_eq!(sync(&mut c).await["pushed"], 1, "{disconnect}");
        assert_eq!(fake.lock().unwrap().listed_from, None);
        // A shared calendar is the same one, whoever signs in.
        let shared = json!({ "calendar_id": "studio@group.calendar.example" });
        ok(&mut c, "PUT", "/api/google", shared).await;
        assert_eq!(sync(&mut c).await["pushed"], 1);
        connect(&mut c).await;
        assert_eq!(sync(&mut c).await["pushed"], 0);
    }
}

#[tokio::test]
async fn a_calendar_changed_during_a_sync_gets_every_event() {
    let (mut c, fake) = connected().await;
    for i in 0..3 {
        meeting(&mut c, &format!("Day {i}")).await;
    }
    fake.lock().unwrap().insert_ms = 300;
    let mut other = c.clone();
    tokio::join!(sync(&mut c), async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let shared = json!({ "calendar_id": "studio@group.calendar.example" });
        ok(&mut other, "PUT", "/api/google", shared).await;
    });
    assert_eq!(sync(&mut c).await["pushed"], 3);
    // The same for the primary calendar of another account.
    let primary = json!({ "calendar_id": "primary" });
    ok(&mut c, "PUT", "/api/google", primary).await;
    fake.lock().unwrap().account = "second@studio.example".into();
    tokio::join!(sync(&mut c), async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        connect(&mut other).await;
    });
    assert_eq!(sync(&mut c).await["pushed"], 3);
}

#[tokio::test]
async fn an_event_counts_as_deleted_only_if_the_calendar_answers() {
    let (mut c, fake) = connected().await;
    let purged = meeting(&mut c, "Deleted for good").await;
    let archived = meeting(&mut c, "Archived").await;
    sync(&mut c).await;
    purge(&mut c, &purged).await;
    let path = format!("/api/entries/{}", archived["id"]);
    ok(&mut c, "DELETE", &path, json!({})).await;
    fake.lock().unwrap().no_access = true;
    let (s, v, _) = call(&c.0, &mut c.1, "POST", "/api/google/sync", json!({})).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    fake.lock().unwrap().no_access = false;
    assert_eq!(sync(&mut c).await["removed"], 2);
    assert_eq!(fake.lock().unwrap().deleted, ["g1", "g2"]);
    // One that somebody deleted in Google is done.
    let third = meeting(&mut c, "Deleted in Google").await;
    sync(&mut c).await;
    fake.lock().unwrap().event_gone = true;
    purge(&mut c, &third).await;
    assert_eq!(sync(&mut c).await["removed"], 1);
    assert_eq!(sync(&mut c).await["removed"], 0);
}

/// The link back from Google works without a session, so it must belong to
/// someone who may still connect a calendar.
#[tokio::test]
async fn someone_who_lost_the_permission_cant_finish_connecting() {
    let (mut admin, _) = connected().await;
    ok(&mut admin, "DELETE", "/api/google", json!({})).await;
    let role = json!({ "name": "Planner", "permissions": ["integrations.manage"] });
    ok(&mut admin, "POST", "/api/roles", role).await;
    let link = json!({ "role": "planner", "email": "kit@studio.example" });
    let link = ok(&mut admin, "POST", "/api/invites", link).await;
    let token = link["url"].as_str().unwrap().split('#').nth(1).unwrap();
    let mut kit = (admin.0.clone(), None);
    let join = json!({ "token": token, "name": "Kit", "password": "a long enough password" });
    ok(&mut kit, "POST", "/api/invites/accept", join).await;
    let v = ok(&mut kit, "POST", "/api/google/connect", json!({})).await;
    let state = v["url"].as_str().unwrap().split("state=").nth(1).unwrap();

    let id = ok(&mut kit, "GET", "/api/auth/me", json!({})).await["id"].clone();
    let demoted = json!({ "name": "Kit", "role": "viewer", "disabled": false });
    ok(&mut admin, "PUT", &format!("/api/users/{id}"), demoted).await;
    let back = format!("/api/google/callback?code=x&state={state}");
    let (_, _, h) = call(&kit.0, &mut None, "GET", &back, json!({})).await;
    assert!(h["location"].to_str().unwrap().contains("google_error"));
    let status = ok(&mut admin, "GET", "/api/google", json!({})).await;
    assert_eq!(status["connected"], false);
}

/// The timer between two syncs must not hold up a stop.
#[tokio::test]
async fn the_worker_ends_when_the_server_stops() {
    let mut cfg = Config::for_tests();
    cfg.google = Some(GoogleConfig {
        client_id: "client".into(),
        client_secret: "secret".into(),
        redirect_url: "http://localhost:8080/api/google/callback".into(),
        sync_minutes: 60,
        auth_url: "http://127.0.0.1:9/auth".into(),
        token_url: "http://127.0.0.1:9/token".into(),
        api_base: "http://127.0.0.1:9".into(),
    });
    let state = AppState::new(cfg).unwrap();
    let worker = tokio::spawn(dashboard_server::google::background(state.clone()));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!worker.is_finished());
    state.stopping.start();
    let ended = tokio::time::timeout(std::time::Duration::from_secs(10), worker);
    ended.await.expect("still waits").unwrap();
}
