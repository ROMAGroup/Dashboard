//! The number of an entry, a team or an info type is given once. Links, open
//! pages, calendar apps and the history go by it long after it is deleted.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use dashboard_server::config::Config;
use dashboard_server::{AppState, backup, google, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const PW: &str = "a long enough password";

/// A folder that goes when the test ends.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("dash-numbers-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Studio {
    state: AppState,
    app: Router,
    cookie: String,
}

impl Studio {
    /// Starts the app on this file.
    fn start(database: &Path) -> Self {
        let mut config = Config::for_tests();
        config.database_path = database.to_path_buf();
        let state = AppState::new(config).unwrap();
        let app = router(state.clone());
        Studio {
            state,
            app,
            cookie: String::new(),
        }
    }

    async fn new(database: &Path) -> Self {
        let mut s = Self::start(database);
        let first = json!({ "code": "test-setup-token-123456", "name": "Avery",
                            "email": "avery@studio.example", "password": PW });
        s.ok("POST", "/api/setup", first).await;
        s
    }

    async fn sign_in(&mut self) {
        let me = json!({ "email": "avery@studio.example", "password": PW });
        self.ok("POST", "/api/auth/login", me).await;
    }

    async fn send(&mut self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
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
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    async fn ok(&mut self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.send(method, path, body).await;
        assert_eq!(status, StatusCode::OK, "{method} {path}: {v}");
        v
    }

    async fn make(&mut self, what: &str, body: Value) -> i64 {
        let made = self.ok("POST", &format!("/api/{what}"), body).await;
        made["id"].as_i64().unwrap()
    }

    async fn note(&mut self, title: &str) -> i64 {
        let note = json!({ "kind": "note", "title": title });
        self.make("entries", note).await
    }

    async fn purge(&mut self, id: i64) {
        let entry = format!("/api/entries/{id}");
        self.ok("DELETE", &entry, json!({})).await;
        self.ok("POST", &format!("{entry}/purge"), json!({})).await;
    }

    /// What a sync does with one event from Google. Returns the number of the
    /// newest entry after it.
    fn pull(&self, event: &str, status: &str) -> i64 {
        let event = json!([{ "id": event, "status": status, "summary": "Publisher call",
                             "start": { "date": "2026-03-20" }, "end": { "date": "2026-03-21" } }]);
        let sync = |c: &mut _| {
            google::apply_pulled(c, event.as_array().unwrap())?;
            Ok(c.query_row("SELECT MAX(id) FROM entries", [], |r| r.get(0))?)
        };
        self.state.db.with(sync).unwrap()
    }
}

#[tokio::test]
async fn a_deleted_entrys_number_is_never_given_again() {
    let dir = Dir::new("entries");
    let file = dir.0.join("t.sqlite3");
    let mut s = Studio::new(&file).await;
    let kept = s.note("Kept").await;
    let gone = s.note("Gone").await;
    assert_eq!(gone, kept + 1, "one after the other");
    s.purge(gone).await;

    // Neither to what is made next, nor to what Google sends next.
    let next = s.note("Next").await;
    assert_eq!(next, gone + 1);
    let link = format!("/api/entries/{gone}");
    let (status, _) = s.send("GET", &link, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an old link");
    let edit = json!({ "kind": "note", "title": "From an open page" });
    let (status, _) = s.send("PUT", &link, edit).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an open page");
    let path = format!("/api/activity?entry={next}");
    let history = s.ok("GET", &path, json!({})).await;
    let history: Vec<_> = history.as_array().unwrap().iter().collect();
    assert_eq!(history.len(), 1, "{history:?}");
    assert_eq!(history[0]["entry_title"], "Next");
    s.purge(next).await;
    let pulled = s.pull("a", "confirmed");
    assert_eq!(pulled, next + 1);

    // One that Google made and cancelled has no history until it is purged.
    assert_eq!(s.pull("a", "cancelled"), pulled);
    let path = format!("/api/entries/{pulled}/purge");
    s.ok("POST", &path, json!({})).await;

    // Nor after a start, when all that is left is in the file.
    drop(s);
    let mut s = Studio::start(&file);
    s.sign_in().await;
    assert_eq!(s.note("After a restart").await, pulled + 1);
    // With no entry left at all it goes on as well.
    s.purge(pulled + 1).await;
    s.purge(kept).await;
    assert_eq!(s.pull("b", "confirmed"), pulled + 2);
}

/// Its history would open to the members of the new team, and an open page of
/// the old one would save over the new.
#[tokio::test]
async fn a_deleted_teams_number_and_history_go_to_no_other_team() {
    let dir = Dir::new("teams");
    let mut s = Studio::new(&dir.0.join("t.sqlite3")).await;
    let team = |name: &str| json!({ "name": name, "kind": "team" });
    let old = s.make("teams", team("Art")).await;
    let secret = json!({ "kind": "note", "title": "Umbral", "visibility": "team", "team_id": old });
    let (_, me) = s.send("GET", "/api/auth/me", json!({})).await;
    let lead = json!({ "user_id": me["id"], "role": "lead" });
    s.ok("PUT", &format!("/api/teams/{old}/members"), lead)
        .await;
    let entry = s.ok("POST", "/api/entries", secret).await;
    // Shown to everyone later, under another name. What was is still private.
    let mut shown = entry.clone();
    shown["title"] = json!("Style guide");
    shown["visibility"] = json!("studio");
    shown["team_id"] = Value::Null;
    s.ok("PUT", &format!("/api/entries/{}", entry["id"]), shown)
        .await;
    s.ok("DELETE", &format!("/api/teams/{old}"), json!({}))
        .await;
    let new = s.make("teams", team("Audio")).await;
    assert_eq!(new, old + 1);

    let role = json!({ "name": "Reader", "permissions": [] });
    let role = s.ok("POST", "/api/roles", role).await["key"].clone();
    let link = s.ok("POST", "/api/invites", json!({ "role": role })).await;
    let token = link["url"].as_str().unwrap().split('#').nth(1).unwrap();
    let mut kit = Studio {
        state: s.state.clone(),
        app: s.app.clone(),
        cookie: String::new(),
    };
    let join =
        json!({ "token": token, "name": "Kit", "email": "kit@studio.example", "password": PW });
    kit.ok("POST", "/api/invites/accept", join).await;
    let (_, me) = kit.send("GET", "/api/auth/me", json!({})).await;
    let member = json!({ "user_id": me["id"], "role": "member" });
    s.ok("PUT", &format!("/api/teams/{new}/members"), member)
        .await;
    let seen = kit.ok("GET", "/api/activity", json!({})).await.to_string();
    assert!(seen.contains("Audio"), "{seen}");
    assert!(!seen.contains("Umbral"), "{seen}");

    // A team that the history never named, like those of the demo.
    let bare = "INSERT INTO teams (name, kind, created_at) VALUES ('Bare', 'team', 'x')";
    let add = |c: &mut rusqlite::Connection| {
        c.execute(bare, [])?;
        Ok(c.last_insert_rowid())
    };
    let bare = s.state.db.with(add).unwrap();
    s.ok("DELETE", &format!("/api/teams/{bare}"), json!({}))
        .await;
    assert_eq!(s.make("teams", team("Levels")).await, bare + 1);
}

#[tokio::test]
async fn a_deleted_info_types_number_is_never_given_again() {
    let dir = Dir::new("types");
    let mut s = Studio::new(&dir.0.join("t.sqlite3")).await;
    let named = |name: &str| json!({ "name": name, "fields": [] });
    for (name, number) in [("Tools", 1), ("Vendors", 2), ("Domains", 3)] {
        assert_eq!(s.make("info-types", named(name)).await, number);
    }
    for number in [2, 3] {
        s.ok("DELETE", &format!("/api/info-types/{number}"), json!({}))
            .await;
    }
    assert_eq!(s.make("info-types", named("Music")).await, 4);
    s.ok("DELETE", "/api/info-types/4", json!({})).await;
    assert_eq!(s.make("info-types", named("Fonts")).await, 5);
}

/// The copy can't know what was made after it, but links to that are about.
#[tokio::test]
async fn numbers_given_after_a_copy_are_not_given_again_once_it_is_restored() {
    let dir = Dir::new("restore");
    let live = dir.0.join("live.sqlite3");
    let mut s = Studio::new(&live).await;
    let team = |name: &str| json!({ "name": name, "kind": "team" });
    s.note("In the copy").await;
    let (copy, _) = backup::backup(&live, &dir.0.join("copy")).unwrap();
    let lost = [s.note("Lost").await, s.note("Lost too").await];
    let lost_team = s.make("teams", team("Lost")).await;
    drop(s);

    let back = dir.0.join("back/t.sqlite3");
    backup::restore(&copy, &back).unwrap();
    let mut s = Studio::start(&back);
    s.sign_in().await;
    let next = s.note("Next").await;
    assert!(next > lost[1] + 1_000, "{next}");
    assert_eq!(s.note("And on").await, next + 1);
    assert!(s.make("teams", team("Next")).await > lost_team + 1_000);
    // The history says what happened, with a number that nothing has.
    let history = s.ok("GET", "/api/activity", json!({})).await;
    let rows = history.as_array().unwrap();
    let row = rows.iter().find(|r| r["action"] == "entry.copy_restored");
    let row = row.expect("no row about the restore");
    let says = format!("new entries start at number {next}");
    assert!(row["detail"].as_str().unwrap().ends_with(&says), "{row}");
    assert_eq!(row["entry_id"], next - 1);
}
