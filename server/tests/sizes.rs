//! Big answers: what a list leaves out, and an export that is never whole in
//! memory.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use axum::response::Response;
use dashboard_server::config::Config;
use dashboard_server::{AppState, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

struct Studio {
    app: Router,
    state: AppState,
    cookie: String,
    dir: std::path::PathBuf,
}

impl Drop for Studio {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Studio {
    async fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("dash-sizes-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config::for_tests();
        cfg.database_path = dir.join("t.sqlite3");
        let state = AppState::new(cfg).unwrap();
        let mut s = Studio {
            app: router(state.clone()),
            state,
            cookie: String::new(),
            dir,
        };
        let account = json!({ "code": "test-setup-token-123456", "name": "Avery",
            "email": "avery@studio.example", "password": "a long enough password" });
        let res = s.send("POST", "/api/setup", Some(account)).await;
        let set = res.headers()["set-cookie"].to_str().unwrap();
        s.cookie = set.split(';').next().unwrap().to_string();
        s
    }

    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> Response {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-roma-request", "1")
            .header("content-type", "application/json")
            .header("cookie", &self.cookie)
            .body(body.map_or(Body::empty(), |b| Body::from(b.to_string())))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 4000))));
        self.app.clone().oneshot(req).await.unwrap()
    }

    async fn json(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let res = self.send(method, path, body).await;
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    /// Adds notes with this text, straight into the database.
    fn fill(&self, notes: usize, text: &str, data: &str) {
        let add = |c: &mut rusqlite::Connection| {
            let tx = c.transaction()?;
            for i in 0..notes {
                tx.execute(
                    "INSERT INTO entries (kind, title, body, visibility, data, created_by, created_at, updated_at)
                     VALUES ('note', ?1, ?2, 'studio', ?3, 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    rusqlite::params![format!("n{i}"), text, data],
                )?;
            }
            Ok(tx.commit()?)
        };
        self.state.db.with(add).unwrap();
    }
}

#[tokio::test]
async fn lists_hold_the_start_of_a_text_and_the_entry_all_of_it() {
    let s = Studio::new("lists").await;
    let text = "é".repeat(2001);
    let note = |body: &str| Some(json!({ "kind": "note", "title": "Long", "body": body }));
    let (_, long) = s.json("POST", "/api/entries", note(&text)).await;
    let (_, _) = s.json("POST", "/api/entries", note(&text[2..])).await;
    let (_, list) = s.json("GET", "/api/entries?sort=created", None).await;
    let (cut, whole) = (&list[1], &list[0]);
    assert_eq!(cut["body"], text[2..]);
    assert_eq!(cut["body_cut"], true);
    assert_eq!(whole["body"], text[2..]);
    assert_eq!(whole["body_cut"], false);
    let path = format!("/api/entries/{}", long["id"]);
    let (_, entry) = s.json("GET", &path, None).await;
    assert_eq!(entry["entry"]["body"], text);
    // Saving what a list held would lose the rest.
    let (status, answer) = s.json("PUT", &path, Some(cut.clone())).await;
    assert_eq!(status, 400, "{answer}");
    let (status, saved) = s.json("PUT", &path, Some(entry["entry"].clone())).await;
    assert_eq!(status, 200);
    // Nor when the sender doesn't know, or say, that it was cut.
    let kept = |v: &Value| v["entry"]["body"].as_str().unwrap().chars().count();
    let mut unmarked = cut.clone();
    unmarked["expected_updated_at"] = saved["updated_at"].clone();
    unmarked.as_object_mut().unwrap().remove("body_cut");
    let (status, answer) = s.json("PUT", &path, Some(unmarked)).await;
    assert_eq!(status, 400, "{answer}");
    assert_eq!(kept(&s.json("GET", &path, None).await.1), 2001);
    // Someone who shortens it on purpose may, to anything else.
    let shorter = note(&text[4..]);
    assert_eq!(s.json("PUT", &path, shorter).await.0, 200);
    assert_eq!(kept(&s.json("GET", &path, None).await.1), 1999);
}

/// On text, SQLite's own way to cut stops at a NUL.
#[tokio::test]
async fn a_text_with_a_nul_in_it_is_sent_whole_or_called_cut() {
    let s = Studio::new("nul").await;
    for (text, cut) in [
        ("start\u{0}and the rest".to_string(), false),
        (format!("a\u{0}{}", "é".repeat(2000)), true),
        ("\u{1F3AE}".repeat(2000), false),
        ("\u{1F3AE}".repeat(2001), true),
    ] {
        let note = json!({ "kind": "note", "title": "N", "body": text });
        assert_eq!(s.json("POST", "/api/entries", Some(note)).await.0, 200);
        let (_, list) = s.json("GET", "/api/entries?sort=created", None).await;
        let start: String = text.chars().take(2000).collect();
        assert!(list[0]["body"] == start, "{}", list[0]["body"]);
        assert_eq!(list[0]["body_cut"], cut);
    }
}

#[tokio::test]
async fn a_list_has_an_end_however_big_its_entries_are() {
    let s = Studio::new("end").await;
    s.fill(60, "short", "{}");
    let res = s.send("GET", "/api/entries?limit=2000", None).await;
    assert!(!res.headers().contains_key("x-roma-left-out"));
    s.fill(
        200,
        "short",
        &format!("{{\"x\":\"{}\"}}", "x".repeat(60_000)),
    );
    let res = s.send("GET", "/api/entries?limit=2000", None).await;
    assert_eq!(res.headers()["x-roma-left-out"], "1");
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert!(bytes.len() < 5_000_000, "{}", bytes.len());
    let list: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
    assert!((60..=75).contains(&list.len()), "{}", list.len());
    // More than was asked for is left out too, and nothing when all is there.
    for (limit, more) in [(259, true), (260, false)] {
        let path = format!("/api/entries?limit={limit}&q=n");
        s.state
            .db
            .with(|c| Ok(c.execute("UPDATE entries SET data = '{}'", [])?))
            .unwrap();
        let res = s.send("GET", &path, None).await;
        assert_eq!(res.headers().contains_key("x-roma-left-out"), more);
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let list: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(list.len(), limit);
    }
}

/// The parts of an entry and a calendar feed are lists too, and say when
/// they aren't whole.
#[tokio::test]
async fn parts_and_feeds_say_what_they_leave_out() {
    let s = Studio::new("parts").await;
    s.fill(501, "short", "{}");
    let sql = |sql: &str| s.state.db.with(|c| Ok(c.execute_batch(sql)?)).unwrap();
    let day = chrono::Utc::now().format("%Y-%m-%d").to_string();
    sql(&format!(
        "UPDATE entries SET parent_id = 1 WHERE id > 1;
         UPDATE entries SET kind = 'event', date_start = '{day}', all_day = 1;"
    ));
    let feed = s
        .json("POST", "/api/me/calendar-feed", Some(json!({})))
        .await;
    let feed = feed.1["url"].as_str().unwrap().to_string();
    let feed = feed.trim_start_matches("http://localhost:8080").to_string();
    let read = async || {
        let bytes = s.send("GET", &feed, None).await.into_body().collect().await;
        String::from_utf8(bytes.unwrap().to_bytes().to_vec()).unwrap()
    };
    let (_, whole) = s.json("GET", "/api/entries/1", None).await;
    assert_eq!(whole["children"].as_array().unwrap().len(), 500);
    assert_eq!(whole["children_left_out"], false);
    let calendar = read().await;
    assert_eq!(calendar.matches("BEGIN:VEVENT").count(), 501);
    assert!(!calendar.contains("UID:left-out"));

    s.fill(1500, "short", "{}");
    sql(&format!(
        "UPDATE entries SET parent_id = 1, kind = 'event', date_start = '{day}', all_day = 1 WHERE id > 501"
    ));
    let (_, whole) = s.json("GET", "/api/entries/1", None).await;
    assert_eq!(whole["children"].as_array().unwrap().len(), 500);
    assert_eq!(whole["children_left_out"], true);
    let calendar = read().await;
    assert_eq!(calendar.matches("UID:entry-").count(), 2000);
    assert_eq!(calendar.matches("UID:left-out").count(), 1);
    assert!(calendar.contains("SUMMARY:Later dates are missing here"));
}

/// Half a file must not look like a whole one.
#[tokio::test]
async fn an_export_that_fails_is_visibly_broken() {
    let s = Studio::new("broken").await;
    s.fill(100, &"text ".repeat(1000), "{}");
    // The last table it reads but one.
    let rename = "ALTER TABLE comments RENAME TO gone";
    s.state.db.with(|c| Ok(c.execute(rename, [])?)).unwrap();
    let res = s.send("GET", "/api/admin/export", None).await;
    assert_eq!(res.status(), 200, "it has begun by then");
    let mut body = res.into_body();
    let mut pieces = vec![];
    while let Some(piece) = body.frame().await {
        pieces.push(piece.is_ok());
    }
    assert!(pieces.len() > 1 && pieces[0], "{pieces:?}");
    assert_eq!(pieces.last(), Some(&false));
}

#[tokio::test]
async fn an_export_is_written_as_it_is_read_from_one_moment() {
    let s = Studio::new("export").await;
    s.fill(400, &"text \"quoted\" ".repeat(8000), "{}"); // 40 MB
    let res = s.send("GET", "/api/admin/export", None).await;
    assert_eq!(res.headers()["content-type"], "application/json");
    let mut body = res.into_body();
    let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(first.len() < 1_000_000, "{} at once", first.len());
    // Only one at a time, and it keeps nobody from writing or reading.
    let second = s.send("GET", "/api/admin/export", None).await;
    assert_eq!(second.status(), 503);
    let late = json!({ "kind": "note", "title": "Too late" });
    assert_eq!(s.json("POST", "/api/entries", Some(late)).await.0, 200);
    assert_eq!(s.send("GET", "/api/entries", None).await.status(), 200);
    let mut all = first.to_vec();
    while let Some(piece) = body.frame().await {
        all.extend_from_slice(&piece.unwrap().into_data().unwrap());
    }
    let export: Value = serde_json::from_slice(&all).unwrap();
    assert_eq!(export["format"], "roma-dashboard-export");
    assert_eq!(export["entries"].as_array().unwrap().len(), 400);
    assert!(export["users"][0].get("password_hash").is_none());
    // The first admin, and this export itself. Not the note.
    assert_eq!(export["activity"].as_array().unwrap().len(), 2);

    // Someone who leaves halfway frees the place for the next one.
    drop(s.send("GET", "/api/admin/export", None).await);
    let again = async {
        while s.send("GET", "/api/admin/export", None).await.status() != 200 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    let again = tokio::time::timeout(std::time::Duration::from_secs(20), again);
    again.await.expect("the first one still runs");
}

/// What the web app does when someone edits the start that a list held: it
/// no longer looks like the start, and saving it would still lose the rest.
#[tokio::test]
async fn an_edited_start_of_a_text_is_not_saved_over_it() {
    let s = Studio::new("edited").await;
    let text = "é".repeat(2001);
    let note = json!({ "kind": "note", "title": "Long", "body": text });
    s.json("POST", "/api/entries", Some(note)).await;
    let (_, list) = s.json("GET", "/api/entries", None).await;
    for body in ["Now short".to_string(), format!("Intro. {text}")] {
        let mut edited = list[0].clone();
        assert_eq!(edited["body_cut"], true);
        edited["body"] = json!(body);
        let (status, answer) = s.json("PUT", "/api/entries/1", Some(edited)).await;
        assert_eq!(status, 400, "{answer}");
    }
    let (_, entry) = s.json("GET", "/api/entries/1", None).await;
    assert_eq!(entry["entry"]["body"], text);
}
