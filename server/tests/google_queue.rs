//! What happens to a sync when Google refuses, fails, or answers nobody. The
//! stand-in for Google keeps events by the id they came with, as Google does.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{patch, post};
use axum::{Json, Router};
use dashboard_server::config::{Config, GoogleConfig};
use dashboard_server::{AppState, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

#[derive(Default)]
struct Calendar {
    events: HashMap<String, String>,
    /// Ids of events that were deleted: they can't be used again. Google
    /// keeps them as cancelled, and says yes to a change of one.
    deleted: Vec<String>,
    /// Titles tried, in order.
    tried: Vec<String>,
    tokens: usize,
    /// What a new or changed event gets instead: for one title, or for all.
    refuse: Option<(String, StatusCode)>,
    retry_after: Option<&'static str>,
    /// Google's name for the refusal, and whether deletes get it too.
    reason: &'static str,
    refuse_deletes: bool,
    /// The event is kept, and the answer lost.
    lose_answer: bool,
    /// The account can't see the calendar: for so many more requests.
    hidden: usize,
}

type Google = Arc<Mutex<Calendar>>;

impl Calendar {
    /// Whether this request finds no calendar.
    fn is_hidden(&mut self) -> bool {
        let hidden = self.hidden > 0;
        self.hidden = self.hidden.saturating_sub(1);
        hidden
    }

    fn keep(&mut self, id: &str, event: &Value) -> Response {
        let title = event["summary"].as_str().unwrap().to_string();
        self.tried.push(title.clone());
        if let Some((only, status)) = &self.refuse
            && (only.is_empty() || *only == title)
        {
            let error = json!({ "error": { "message": "Bad words.", "errors": [{ "reason": self.reason }] } });
            let mut res = (*status, Json(error)).into_response();
            if let Some(after) = self.retry_after {
                res.headers_mut()
                    .insert("retry-after", after.parse().unwrap());
            }
            return res;
        }
        self.events.insert(id.to_string(), title);
        if self.lose_answer {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        Json(json!({ "id": id })).into_response()
    }
}

async fn google() -> (String, Google) {
    let google = Google::default();
    let new = async |State(g): State<Google>, Json(e): Json<Value>| {
        let mut g = g.lock().unwrap();
        if g.is_hidden() {
            return StatusCode::NOT_FOUND.into_response();
        }
        let id = e["id"].as_str().unwrap().to_string();
        if g.events.contains_key(&id) || g.deleted.contains(&id) {
            return StatusCode::CONFLICT.into_response();
        }
        g.keep(&id, &e)
    };
    let list = async |State(g): State<Google>| {
        if g.lock().unwrap().is_hidden() {
            return StatusCode::NOT_FOUND.into_response();
        }
        Json(json!({ "items": [], "nextSyncToken": "s" })).into_response()
    };
    let change = async |State(g): State<Google>,
                        Path((_, id)): Path<(String, String)>,
                        Json(e): Json<Value>| {
        let mut g = g.lock().unwrap();
        if g.is_hidden() {
            return StatusCode::NOT_FOUND.into_response();
        }
        if g.deleted.contains(&id) {
            if e["status"] != "confirmed" {
                return Json(json!({ "id": id, "status": "cancelled" })).into_response();
            }
            g.deleted.retain(|d| *d != id);
        } else if !g.events.contains_key(&id) {
            return StatusCode::NOT_FOUND.into_response();
        }
        g.keep(&id, &e)
    };
    let delete = async |State(g): State<Google>, Path((_, id)): Path<(String, String)>| {
        let mut g = g.lock().unwrap();
        if g.is_hidden() {
            return StatusCode::NOT_FOUND.into_response();
        }
        if g.refuse_deletes {
            g.tried.push(id);
            let error = json!({ "error": { "errors": [{ "reason": g.reason }] } });
            let status = g.refuse.as_ref().map_or(StatusCode::FORBIDDEN, |r| r.1);
            return (status, Json(error)).into_response();
        }
        match g.events.remove(&id) {
            Some(_) => {
                g.deleted.push(id);
                StatusCode::NO_CONTENT.into_response()
            }
            None if g.deleted.contains(&id) => StatusCode::GONE.into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    };
    let token = async |State(g): State<Google>| {
        g.lock().unwrap().tokens += 1;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        Json(json!({ "access_token": "a", "refresh_token": "r" }))
    };
    let app = Router::new()
        .route("/token", post(token))
        .route("/calendars/{cal}/events", post(new).get(list))
        .route("/calendars/{cal}/events/{id}", patch(change).delete(delete))
        .with_state(google.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{at}"), google)
}

#[derive(Clone)]
struct Studio {
    app: Router,
    state: AppState,
    google: Google,
    cookie: String,
}

impl Studio {
    async fn new() -> Self {
        let (base, google) = google().await;
        let mut cfg = Config::for_tests();
        cfg.google = Some(GoogleConfig {
            client_id: "client".into(),
            client_secret: "secret".into(),
            redirect_url: "http://localhost:8080/api/google/callback".into(),
            sync_minutes: 0,
            auth_url: format!("{base}/auth"),
            token_url: format!("{base}/token"),
            api_base: base,
        });
        let state = AppState::new(cfg).unwrap();
        let mut s = Studio {
            app: router(state.clone()),
            state,
            google,
            cookie: String::new(),
        };
        s.ok(
            "POST",
            "/api/setup",
            json!({ "code": "test-setup-token-123456", "name": "Avery",
            "email": "avery@studio.example", "password": "a long enough password" }),
        )
        .await;
        s.connect().await;
        s.google.lock().unwrap().tokens = 0;
        s
    }

    async fn connect(&mut self) {
        let link = self.ok("POST", "/api/google/connect", json!({})).await;
        let state = link["url"]
            .as_str()
            .unwrap()
            .split("state=")
            .nth(1)
            .unwrap();
        let back = format!("/api/google/callback?code=x&state={state}");
        assert_eq!(self.send("GET", &back, json!({})).await.0, 303);
    }

    async fn send(&mut self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-roma-request", "1")
            .header("content-type", "application/json")
            .header("cookie", &self.cookie)
            .body(Body::from(body.to_string()))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
        let res = self.app.clone().oneshot(req).await.unwrap();
        if let Some(set) = res.headers().get("set-cookie") {
            let set = set.to_str().unwrap();
            self.cookie = set.split(';').next().unwrap().to_string();
        }
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    async fn ok(&mut self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.send(method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn event(&mut self, title: &str) -> Value {
        let event =
            json!({ "kind": "event", "title": title, "date_start": "2026-05-01", "all_day": true });
        self.ok("POST", "/api/entries", event).await
    }

    async fn sync(&mut self) -> Value {
        self.ok("POST", "/api/google/sync", json!({})).await
    }

    async fn stuck(&mut self) -> Vec<Value> {
        let status = self.ok("GET", "/api/google", json!({})).await;
        status["stuck"].as_array().unwrap().clone()
    }

    /// Seconds until a scheduled sync may start again.
    async fn wait(&mut self) -> i64 {
        let state = self.ok("GET", "/api/google", json!({})).await;
        let next = state["next_try_at"].as_str().unwrap();
        let next = chrono::DateTime::parse_from_rfc3339(next).unwrap();
        (next.to_utc() - chrono::Utc::now()).num_seconds()
    }

    fn sql(&self, sql: &str) {
        self.state.db.with(|c| Ok(c.execute_batch(sql)?)).unwrap();
    }

    /// The waits are over.
    fn later(&self) {
        self.sql("UPDATE google_failures SET next_try_at = '2000-01-01T00:00:00Z'");
    }

    /// Titles in the calendar.
    fn calendar(&self) -> Vec<String> {
        let mut t: Vec<_> = self
            .google
            .lock()
            .unwrap()
            .events
            .values()
            .cloned()
            .collect();
        t.sort();
        t
    }

    fn tried(&self) -> usize {
        std::mem::take(&mut self.google.lock().unwrap().tried).len()
    }

    fn refuse(&self, title: &str, status: u16) {
        let status = StatusCode::from_u16(status).unwrap();
        self.google.lock().unwrap().refuse = Some((title.to_string(), status));
    }
}

#[tokio::test]
async fn one_bad_event_holds_up_nothing_and_is_parked() {
    let mut s = Studio::new().await;
    s.refuse("Bad", 400);
    let mut bad = s.event("Bad").await;
    s.event("Good 1").await;
    s.event("Good 2").await;
    let sum = s.sync().await;
    assert_eq!((&sum["pushed"], &sum["failed"]), (&json!(2), &json!(1)));
    assert_eq!(s.calendar(), ["Good 1", "Good 2"]);
    let entry = format!("/api/entries/{}", bad["id"]);
    let shown = s.ok("GET", &entry, json!({})).await;
    assert_eq!(shown["entry"]["synced_to_google"], false);
    // It waits, longer each time, and then for a person.
    s.tried();
    s.sync().await;
    assert_eq!(s.tried(), 0, "it didn't wait");
    for parked in [0, 1] {
        assert_eq!(s.stuck().await[0]["parked"], false);
        s.later();
        assert_eq!(s.sync().await["parked"], parked);
        assert_eq!(s.tried(), 1);
    }
    s.later();
    s.sync().await;
    assert_eq!(s.tried(), 0, "a parked one was tried");
    let stuck = s.stuck().await;
    assert_eq!(stuck.len(), 1);
    assert_eq!(stuck[0]["title"], "Bad");
    assert_eq!(
        (&stuck[0]["parked"], &stuck[0]["attempts"]),
        (&json!(true), &json!(3))
    );
    assert!(stuck[0]["error"].as_str().unwrap().ends_with("Bad words."));

    // Asking for another try, or changing the entry, starts afresh.
    s.ok("POST", "/api/google/retry", json!({})).await;
    assert_eq!(
        (s.tried(), s.stuck().await[0]["attempts"].clone()),
        (1, json!(1))
    );
    bad["title"] = json!("Better");
    s.ok("PUT", &entry, bad).await;
    assert_eq!(s.stuck().await, Vec::<Value>::new());
    assert_eq!(s.sync().await["pushed"], 1);
    assert_eq!(s.calendar(), ["Better", "Good 1", "Good 2"]);
}

/// Times are whole seconds; versions aren't.
#[tokio::test]
async fn an_edit_in_the_second_of_the_sync_still_goes_out() {
    let mut s = Studio::new().await;
    // Without the rule that would hide what this is about.
    s.sql(
        "DROP TRIGGER entries_updated_at;
         CREATE TRIGGER stopped_clock AFTER UPDATE OF updated_at ON entries BEGIN
               UPDATE entries SET updated_at = old.updated_at WHERE id = new.id; END",
    );
    let mut e = s.event("Old").await;
    s.sync().await;
    e["title"] = json!("New");
    let saved = s
        .ok("PUT", &format!("/api/entries/{}", e["id"]), e.clone())
        .await;
    assert_eq!(saved["updated_at"], e["updated_at"]);
    assert_eq!(s.sync().await["pushed"], 1);
    assert_eq!(s.calendar(), ["New"]);
    assert_eq!(s.sync().await["pushed"], 0);
}

#[tokio::test]
async fn an_event_whose_answer_got_lost_is_not_made_twice() {
    let mut s = Studio::new().await;
    s.event("Once").await;
    s.google.lock().unwrap().lose_answer = true;
    assert_eq!(s.sync().await["failed"], 1);
    s.google.lock().unwrap().lose_answer = false;
    s.later();
    assert_eq!(s.sync().await["pushed"], 1);
    assert_eq!(s.calendar(), ["Once"]);
    // Deleted before the answer is known, it leaves Google too.
    let e = s.event("Gone").await;
    s.google.lock().unwrap().lose_answer = true;
    s.sync().await;
    let path = format!("/api/entries/{}", e["id"]);
    s.ok("DELETE", &path, json!({})).await;
    s.ok("POST", &format!("{path}/purge"), json!({})).await;
    assert_eq!(s.sync().await["removed"], 1);
    assert_eq!(s.calendar(), ["Once"]);
    // Its troubles went with it, and the next entry has its own number.
    let left = "SELECT COUNT(*) FROM google_failures";
    let left = s
        .state
        .db
        .with(|c| Ok(c.query_row(left, [], |r| r.get::<_, i64>(0))?));
    assert_eq!(left.unwrap(), 0);
    s.google.lock().unwrap().lose_answer = false;
    assert_ne!(s.event("Next").await["id"], e["id"]);
    assert_eq!(s.sync().await["pushed"], 1);
}

/// Google answers 410 for an event that somebody deleted there.
#[tokio::test]
async fn an_event_already_deleted_in_google_counts_as_deleted() {
    let mut s = Studio::new().await;
    let purged = s.event("Purged").await;
    let archived = s.event("Archived").await;
    s.sync().await;
    {
        let mut g = s.google.lock().unwrap();
        let ids: Vec<_> = g.events.drain().map(|(id, _)| id).collect();
        g.deleted.extend(ids);
    }
    for e in [&purged, &archived] {
        s.ok("DELETE", &format!("/api/entries/{}", e["id"]), json!({}))
            .await;
    }
    let purge = format!("/api/entries/{}/purge", purged["id"]);
    s.ok("POST", &purge, json!({})).await;
    let sum = s.sync().await;
    assert_eq!((&sum["removed"], &sum["failed"]), (&json!(2), &json!(0)));
    assert!(s.stuck().await.is_empty());
    assert_eq!(s.sync().await["removed"], 0, "done once");
}

#[tokio::test]
async fn an_event_deleted_in_google_comes_back_with_an_edit() {
    let mut s = Studio::new().await;
    let mut e = s.event("Kept").await;
    s.sync().await;
    {
        let mut g = s.google.lock().unwrap();
        let id = g.events.drain().next().unwrap().0;
        g.deleted.push(id);
    }
    e["body"] = json!("More");
    s.ok("PUT", &format!("/api/entries/{}", e["id"]), e).await;
    assert_eq!(s.sync().await["pushed"], 1);
    assert_eq!(s.calendar(), ["Kept"]);
}

/// Trouble that isn't the item's fault stops the sync, and blames no item.
#[tokio::test]
async fn when_google_is_the_trouble_the_sync_waits_and_nothing_is_parked() {
    for (status, tries) in [(429, 1), (404, 1), (401, 1), (403, 1), (503, 3)] {
        let mut s = Studio::new().await;
        for i in 0..10 {
            s.event(&format!("Day {i}")).await;
        }
        s.refuse("", status);
        s.google.lock().unwrap().retry_after = Some("7200");
        let (said, answer) = s.send("POST", "/api/google/sync", json!({})).await;
        assert_eq!(said, 503, "{status}: {answer}");
        assert_eq!(s.tried(), tries, "{status}");
        let stuck = s.stuck().await;
        assert_eq!(stuck.len(), if status == 503 { 3 } else { 0 }, "{status}");
        assert!(stuck.iter().all(|i| i["parked"] == false));
        let state = s.ok("GET", "/api/google", json!({})).await;
        assert!(!state["last_error"].is_null());
        let wait = s.wait().await;
        let asked = if status == 429 { 7100..=7200 } else { 25..=90 };
        assert!(asked.contains(&wait), "{status}: {wait}");
        // A scheduled sync waits too, and a person needn't.
        let due = dashboard_server::google::is_due(&s.state);
        assert!(!due.await.unwrap(), "{status}");
        // It is over as soon as Google answers.
        s.google.lock().unwrap().refuse = None;
        s.later();
        assert_eq!(s.sync().await["pushed"], 10, "{status}");
        let state = s.ok("GET", "/api/google", json!({})).await;
        assert_eq!(
            (&state["last_error"], &state["next_try_at"]),
            (&Value::Null, &Value::Null)
        );
    }
}

#[tokio::test]
async fn a_hundred_presses_of_the_button_are_two_syncs() {
    let mut s = Studio::new().await;
    s.event("Once").await;
    let presses: Vec<_> = (0..100)
        .map(|_| {
            let mut s = s.clone();
            tokio::spawn(async move { s.sync().await })
        })
        .collect();
    let mut joined = 0;
    for p in presses {
        joined += usize::from(p.await.unwrap()["joined"] == true);
    }
    let syncs = s.google.lock().unwrap().tokens;
    assert!(syncs <= 3, "{syncs}");
    assert_eq!(joined, 100 - syncs);
    // Not for ever, either.
    let mut last = 200;
    for _ in 0..21 {
        last = s.send("POST", "/api/google/sync", json!({})).await.0;
    }
    assert_eq!(last, 429);
}

#[tokio::test]
async fn whoever_cannot_manage_it_sees_no_errors_and_nobody_a_hidden_title() {
    let mut s = Studio::new().await;
    s.refuse("Secret", 400);
    let mut e = s.event("Secret").await;
    s.sync().await;
    let team = s
        .ok(
            "POST",
            "/api/teams",
            json!({ "name": "Art", "kind": "team" }),
        )
        .await;
    let person = async |s: &mut Studio, permissions: Value| {
        let role = json!({ "name": format!("Role {}", permissions), "permissions": permissions });
        let role = s.ok("POST", "/api/roles", role).await["key"].clone();
        let link = s.ok("POST", "/api/invites", json!({ "role": role })).await;
        let token = link["url"].as_str().unwrap().split('#').nth(1).unwrap();
        let join = json!({ "token": token, "name": "Kit", "email": format!("{}@studio.example", role.as_str().unwrap()),
            "password": "a long enough password" });
        let mut kit = s.clone();
        kit.cookie = String::new();
        kit.ok("POST", "/api/invites/accept", join).await;
        kit
    };
    let mut member = person(&mut s, json!(["entries.create"])).await;
    let seen = member.ok("GET", "/api/google", json!({})).await;
    assert!(seen.get("stuck").is_none(), "{seen}");
    let mut manager = person(&mut s, json!(["integrations.manage"])).await;
    assert_eq!(manager.stuck().await[0]["title"], "Secret");
    e["visibility"] = json!("team");
    e["team_id"] = team["id"].clone();
    s.ok("PUT", &format!("/api/entries/{}", e["id"]), e).await;
    s.sql("UPDATE google_failures SET version = (SELECT version FROM entries)");
    let hidden = manager.stuck().await;
    assert_eq!(
        (&hidden[0]["title"], &hidden[0]["entry_id"]),
        (&Value::Null, &Value::Null)
    );
}

/// Edits ten events that are in Google, which then refuses every change with
/// 403 and this reason, for three syncs. Returns how many requests that took.
async fn ten_edits_refused(reason: &'static str) -> (Studio, usize) {
    let mut s = Studio::new().await;
    let mut all = vec![];
    for i in 0..10 {
        all.push(s.event(&format!("Day {i}")).await);
    }
    assert_eq!(s.sync().await["pushed"], 10);
    s.tried();
    for mut e in all {
        e["body"] = json!("More");
        s.ok("PUT", &format!("/api/entries/{}", e["id"]), e).await;
    }
    s.refuse("", 403);
    s.google.lock().unwrap().reason = reason;
    for _ in 0..3 {
        let (status, _) = s.send("POST", "/api/google/sync", json!({})).await;
        assert_eq!(status, 503, "{reason}");
        s.later();
    }
    let tried = s.tried();
    (s, tried)
}

/// A limit on the whole app, or a calendar that may only be read, is not the
/// events' fault: they go by themselves when it passes.
#[tokio::test]
async fn refusals_that_mean_all_of_them_park_none() {
    for (reason, noted) in [
        ("dailyLimitExceeded", 0),
        ("calendarUsageLimitsExceeded", 0),
        ("requiredAccessLevel", 0),
        ("forbidden", 1), // could be this one event: it waits, the rest don't
        ("", 1),
    ] {
        let (mut s, tried) = ten_edits_refused(reason).await;
        assert_eq!(tried, 3, "{reason}: one request in each sync is enough");
        let stuck = s.stuck().await;
        assert_eq!(stuck.len(), noted, "{reason}");
        assert!(stuck.iter().all(|i| i["parked"] == false), "{reason}");
        s.google.lock().unwrap().refuse = None;
        assert_eq!(s.sync().await["pushed"], 10, "{reason}");
    }
}

/// One event refused in a way that may mean all of them doesn't hold up the
/// rest for longer than a sync.
#[tokio::test]
async fn one_event_refused_like_a_calendar_lets_the_others_by() {
    let mut s = Studio::new().await;
    let mut all = vec![];
    for i in 0..3 {
        all.push(s.event(&format!("Day {i}")).await);
    }
    s.sync().await;
    for mut e in all {
        e["body"] = json!("More");
        s.ok("PUT", &format!("/api/entries/{}", e["id"]), e).await;
    }
    s.refuse("Day 0", 403);
    s.google.lock().unwrap().reason = "forbidden";
    let (status, _) = s.send("POST", "/api/google/sync", json!({})).await;
    assert_eq!(status, 503);
    assert_eq!(s.sync().await["pushed"], 2);
    // And one that is about a single event by its name is simply wrong.
    s.google.lock().unwrap().reason = "forbiddenForNonOrganizer";
    s.later();
    assert_eq!(s.sync().await["failed"], 1);
}

/// What was made team-only or deleted has to leave Google, whatever Google
/// says and however long it takes.
#[tokio::test]
async fn what_must_leave_google_is_never_given_up() {
    for (status, reason) in [(400, ""), (403, "dailyLimitExceeded"), (403, "forbidden")] {
        let mut s = Studio::new().await;
        let mut hidden = s.event("Hidden").await;
        let deleted = s.event("Deleted").await;
        assert_eq!(s.sync().await["pushed"], 2);
        let team = json!({ "name": "Art", "kind": "team" });
        let team = s.ok("POST", "/api/teams", team).await;
        hidden["visibility"] = json!("team");
        hidden["team_id"] = team["id"].clone();
        let path = format!("/api/entries/{}", hidden["id"]);
        s.ok("PUT", &path, hidden).await;
        let path = format!("/api/entries/{}", deleted["id"]);
        s.ok("DELETE", &path, json!({})).await;
        s.ok("POST", &format!("{path}/purge"), json!({})).await;
        s.refuse("", status);
        s.google.lock().unwrap().refuse_deletes = true;
        s.google.lock().unwrap().reason = reason;
        for _ in 0..12 {
            s.send("POST", "/api/google/sync", json!({})).await;
            s.later();
        }
        assert!(s.stuck().await.iter().all(|i| i["parked"] == false));
        s.google.lock().unwrap().refuse_deletes = false;
        assert_eq!(s.sync().await["removed"], 2, "{status} {reason}");
        assert_eq!(s.calendar(), Vec::<String>::new());
    }
}

/// An outage can last longer than any number of tries.
#[tokio::test]
async fn a_long_outage_at_google_parks_nothing_and_waits_longer() {
    let mut s = Studio::new().await;
    for i in 0..3 {
        s.event(&format!("Day {i}")).await;
    }
    s.refuse("", 503);
    let mut waits = vec![];
    for _ in 0..12 {
        let (status, _) = s.send("POST", "/api/google/sync", json!({})).await;
        assert_eq!(status, 503);
        waits.push(s.wait().await);
        s.later();
    }
    // 1, 2, 4... minutes, each half to one and a half times that, up to 6
    // hours.
    for (i, wait) in waits.iter().enumerate() {
        let about = 60 * (1_i64 << i).min(360);
        let near = about / 2 - 5..=about * 3 / 2 + 5;
        assert!(near.contains(wait), "after {}: {waits:?}", i + 1);
    }
    assert!(s.stuck().await.iter().all(|i| i["parked"] == false));
    s.google.lock().unwrap().refuse = None;
    assert_eq!(s.sync().await["pushed"], 3);
}

/// Google's own wait is kept, but not one that would end syncing for good.
#[tokio::test]
async fn a_scheduled_sync_waits_as_long_as_google_asks_up_to_a_day() {
    let mut s = Studio::new().await;
    let due = async |s: &Studio| dashboard_server::google::is_due(&s.state).await.unwrap();
    assert!(due(&s).await);
    s.event("Day").await;
    s.refuse("", 429);
    s.google.lock().unwrap().retry_after = Some("99999999");
    s.send("POST", "/api/google/sync", json!({})).await;
    assert!((86_000..=86_400).contains(&s.wait().await));
    assert!(!due(&s).await);
    s.sql("UPDATE google_sync SET next_try_at = '2026-01-01T00:00:00Z'");
    assert!(due(&s).await);
    s.google.lock().unwrap().refuse = None;
    s.sync().await;
    assert!(due(&s).await);
    s.ok("DELETE", "/api/google", json!({})).await;
    assert!(!due(&s).await, "nothing is connected");
}

/// "Not found" is Google's answer for an event that is gone and for a whole
/// calendar out of sight. Whenever it comes back, also between two requests,
/// each entry ends as one event, and a private one as none.
#[tokio::test]
async fn a_calendar_out_of_sight_for_a_while_keeps_its_events() {
    for requests in [1, 2, 3, 1000] {
        let mut s = Studio::new().await;
        let mut plan = s.event("Plan").await;
        let secret = s.event("Secret").await;
        let kept = s.event("Kept").await;
        s.sync().await;
        assert_eq!(s.calendar(), ["Kept", "Plan", "Secret"]);
        let ids = |s: &Studio| {
            let g = s.google.lock().unwrap();
            let mut ids: Vec<_> = g.events.keys().cloned().collect();
            ids.sort();
            ids
        };
        let before = ids(&s);
        let path = |e: &Value| format!("/api/entries/{}", e["id"]);
        plan["title"] = json!("New plan");
        s.ok("PUT", &path(&plan), plan.clone()).await;
        s.ok("DELETE", &path(&secret), json!({})).await;
        s.google.lock().unwrap().hidden = requests;
        let (status, said) = s.send("POST", "/api/google/sync", json!({})).await;
        if requests == 1000 {
            assert_eq!(status, 503);
            assert!(said.to_string().contains("this calendar"), "{said}");
            // Nothing was given up while nothing could be seen.
            assert_eq!(s.calendar(), ["Kept", "Plan", "Secret"]);
            assert!(s.stuck().await.is_empty());
            assert_eq!(ids(&s), before);
        }
        s.google.lock().unwrap().hidden = 0;
        s.sync().await;
        if requests < 1000 {
            s.sync().await; // clears up what the change in between left
        }
        assert_eq!(s.calendar(), ["Kept", "New plan"], "after {requests}");
        if requests == 1000 {
            let same = ids(&s).iter().all(|id| before.contains(id));
            assert!(same, "changed in place, not made again");
        }
        // And all of them can still be taken out, also when that is the
        // first thing the calendar isn't there for.
        s.ok("DELETE", &path(&plan), json!({})).await;
        s.ok("DELETE", &path(&kept), json!({})).await;
        s.google.lock().unwrap().hidden = requests.min(2);
        s.send("POST", "/api/google/sync", json!({})).await;
        s.google.lock().unwrap().hidden = 0;
        s.sync().await;
        assert_eq!(s.calendar(), Vec::<String>::new(), "after {requests}");
    }
}

/// Another calendar or a new sign-in is what the wait was for.
#[tokio::test]
async fn a_repaired_connection_does_not_wait_for_the_old_failures() {
    let mut s = Studio::new().await;
    let due = async |s: &Studio| dashboard_server::google::is_due(&s.state).await.unwrap();
    let fail = async |s: &mut Studio| {
        s.google.lock().unwrap().hidden = 1000;
        for _ in 0..5 {
            assert_eq!(s.send("POST", "/api/google/sync", json!({})).await.0, 503);
        }
        assert!(s.wait().await > 60);
        assert!(!due(s).await);
        s.google.lock().unwrap().hidden = 0;
    };
    let choose = |id: &str| json!({ "calendar_id": id });
    fail(&mut s).await;
    s.ok("PUT", "/api/google", choose("primary")).await;
    assert!(!due(&s).await, "nothing was changed");
    s.ok("PUT", "/api/google", choose("right@studio.example"))
        .await;
    assert!(due(&s).await, "another calendar");
    fail(&mut s).await;
    s.connect().await;
    assert!(due(&s).await, "signed in again");
    // And the count begins again too.
    s.google.lock().unwrap().hidden = 1000;
    s.send("POST", "/api/google/sync", json!({})).await;
    assert!(s.wait().await <= 90);
}
