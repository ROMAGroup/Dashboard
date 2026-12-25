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

    /// Somebody who may do nothing special, signed in on their own.
    async fn kit(&mut self) -> (Studio, Value) {
        let role = json!({ "name": "Reader", "permissions": [] });
        let role = self.ok("POST", "/api/roles", role).await["key"].clone();
        let link = self
            .ok("POST", "/api/invites", json!({ "role": role }))
            .await;
        let token = link["url"].as_str().unwrap().split('#').nth(1).unwrap();
        let mut kit = Studio {
            state: self.state.clone(),
            app: self.app.clone(),
            cookie: String::new(),
        };
        let join =
            json!({ "token": token, "name": "Kit", "email": "kit@studio.example", "password": PW });
        kit.ok("POST", "/api/invites/accept", join).await;
        let (_, me) = kit.send("GET", "/api/auth/me", json!({})).await;
        (kit, me["id"].clone())
    }

    async fn join(&mut self, team: i64, user: &Value, role: &str) {
        let member = json!({ "user_id": user, "role": role });
        self.ok("PUT", &format!("/api/teams/{team}/members"), member)
            .await;
    }

    async fn history(&mut self) -> String {
        let all = self.ok("GET", "/api/activity", json!({})).await;
        all.to_string()
    }

    fn sql(&self, all: &str) {
        let run = |c: &mut rusqlite::Connection| Ok(c.execute_batch(all)?);
        self.state.db.with(run).unwrap();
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
    s.join(old, &me["id"], "lead").await;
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

    let (mut kit, me) = s.kit().await;
    s.join(new, &me, "member").await;
    let seen = kit.history().await;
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
    // Or that is still there.
    s.sql("INSERT INTO teams (id, name, kind, created_at) VALUES (70, 'Bare', 'team', 'x')");
    assert_eq!(s.make("teams", team("Sound")).await, 71);
}

/// Where a team has the number of one that was deleted, since it was made
/// before numbers were given once, its members see their own history alone.
#[tokio::test]
async fn a_team_that_got_an_old_number_sees_nothing_from_before_it() {
    let dir = Dir::new("reused");
    let mut s = Studio::new(&dir.0.join("t.sqlite3")).await;
    let (mut kit, me) = s.kit().await;
    let row = |at: &str, action: &str, what: &str| {
        let who = if action == "team.created" {
            "studio"
        } else {
            "team"
        };
        format!(
            "INSERT INTO activity (at, action, entry_title, visibility, team_id, detail)
             VALUES ('2026-01-02T10:00:0{at}Z', '{action}', '{what}', '{who}', 5, '{what}');"
        )
    };
    let team = |at: &str| {
        format!(
            "INSERT INTO teams (id, name, kind, created_at)
             VALUES (5, 'Audio', 'team', '2026-01-02T10:00:0{at}Z');"
        )
    };
    let said = "comment.created";
    // The other team's, up to the second in which this one was made.
    let old = [row("1", said, "Umbral"), row("3", said, "Umbral")].concat();
    s.sql(&old);
    s.sql(&[team("3"), row("3", "team.created", "Audio")].concat());
    s.join(5, &me, "member").await;
    s.sql(&[row("3", said, "Drums"), row("4", said, "Horns")].concat());
    let seen = kit.history().await;
    assert!(seen.contains("Drums") && seen.contains("Horns"), "{seen}");
    assert!(!seen.contains("Umbral"), "{seen}");
    let lens = kit.ok("GET", "/api/activity?team=5", json!({})).await;
    assert!(!lens.to_string().contains("Umbral"), "{lens}");
    // It is all still there, for who sees every team's.
    assert!(s.history().await.contains("Umbral"));

    // Nobody can tell what of that second is whose when no row says it.
    s.sql("DELETE FROM activity WHERE action = 'team.created'");
    let seen = kit.history().await;
    assert!(seen.contains("Horns"), "{seen}");
    assert!(
        !seen.contains("Umbral") && !seen.contains("Drums"),
        "{seen}"
    );
}

/// These are in no link, but a page that is long open can still delete them.
#[tokio::test]
async fn an_old_page_deletes_no_newer_comment_reading_invite_or_project() {
    let dir = Dir::new("small");
    let mut s = Studio::new(&dir.0.join("t.sqlite3")).await;
    let note = s.note("Note").await;
    let monitor = json!({ "kind": "monitor", "title": "Wishlists" });
    let monitor = s.make("entries", monitor).await;
    let newest = |s: &Studio, table: &str| {
        let sql = format!("SELECT MAX(id) FROM {table}");
        let get = |c: &mut rusqlite::Connection| Ok(c.query_row(&sql, [], |r| r.get(0))?);
        s.state.db.with(get).unwrap()
    };
    let project = json!({ "slug": "atlas", "name": "Atlas", "visibility": "studio" });
    for (table, path, body, delete) in [
        (
            "comments",
            format!("/api/entries/{note}/comments"),
            json!({ "body": "Yes" }),
            "/api/comments/",
        ),
        (
            "readings",
            format!("/api/entries/{monitor}/readings"),
            json!({ "value": 4 }),
            "/api/readings/",
        ),
        (
            "invites",
            "/api/invites".into(),
            json!({ "role": "member" }),
            "/api/invites/",
        ),
        (
            "projects",
            "/api/projects".into(),
            project,
            "/api/projects/atlas#",
        ),
    ] {
        s.ok("POST", &path, body.clone()).await;
        let old: i64 = newest(&s, table);
        let old_page = format!("{delete}{old}");
        let old_page = old_page.split('#').next().unwrap();
        s.ok("DELETE", old_page, json!({})).await;
        s.ok("POST", &path, body.clone()).await;
        let new: i64 = newest(&s, table);
        assert!(new > old, "{table}: {old}, {new}");
        if table != "projects" {
            let (status, _) = s.send("DELETE", old_page, json!({})).await;
            assert_ne!(status, StatusCode::OK, "{table}");
            assert_eq!(newest(&s, table), new, "{table}");
        }
        // Past every one there is, whatever the clock says.
        s.sql(&format!(
            "UPDATE {table} SET id = 9000000000000 WHERE id = {new}"
        ));
        let again = match table {
            "projects" => json!({ "slug": "nova", "name": "Nova", "visibility": "studio" }),
            _ => body,
        };
        s.ok("POST", &path, again).await;
        assert_eq!(newest(&s, table), 9_000_000_000_001, "{table}");
    }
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
    // One that is there and has a higher number than were ever made.
    s.sql("UPDATE info_types SET id = 60 WHERE id = 5");
    assert_eq!(s.make("info-types", named("Voices")).await, 61);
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
    // The page makes no link of a row titled so. Members don't see it.
    assert_eq!(row["entry_title"], "(deleted)");
    let (mut kit, _) = s.kit().await;
    let seen = kit.history().await;
    assert!(seen.contains("Next") && !seen.contains("copy_restored"));
}
