//! Who got in, who tried, and who took everything along: on record, for
//! admins, without anything secret.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use dashboard_server::config::Config;
use dashboard_server::serve::Stopping;
use dashboard_server::{AppState, access_log, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const PW: &str = "a long enough password";

struct Studio {
    app: Router,
    state: AppState,
}

impl Studio {
    async fn send(
        &self,
        cookie: &str,
        method: &str,
        path: &str,
        body: Value,
    ) -> (u16, Value, String) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-roma-request", "1")
            .header("content-type", "application/json")
            .header("cookie", cookie)
            .body(Body::from(body.to_string()))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([203, 0, 113, 9], 1))));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let set = res.headers().get("set-cookie").map(|c| c.to_str().unwrap());
        let set = set.map_or("", |c| c.split(';').next().unwrap()).to_string();
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or_default(),
            set,
        )
    }

    async fn sign_in(&self, email: &str, password: &str) -> (u16, String) {
        let body = json!({ "email": email, "password": password });
        let (status, _, cookie) = self.send("", "POST", "/api/auth/login", body).await;
        (status, cookie)
    }

    /// Action, title and detail of what this person sees, oldest first.
    async fn seen(&self, cookie: &str, query: &str) -> Vec<[String; 3]> {
        let path = format!("/api/activity{query}");
        let (_, rows, _) = self.send(cookie, "GET", &path, json!({})).await;
        let text = |r: &Value, k: &str| r[k].as_str().unwrap().to_string();
        let mut rows: Vec<_> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|r| ["action", "entry_title", "detail"].map(|k| text(r, k)))
            .collect();
        rows.reverse();
        rows
    }
}

async fn studio() -> (Studio, String) {
    let state = AppState::new(Config::for_tests()).unwrap();
    let s = Studio {
        app: router(state.clone()),
        state,
    };
    let setup = json!({ "code": "test-setup-token-123456", "name": "Avery", "email": "avery@studio.example", "password": PW });
    let (_, _, cookie) = s.send("", "POST", "/api/setup", setup).await;
    (s, cookie)
}

#[tokio::test]
async fn getting_in_and_taking_out_is_on_record() {
    let (s, avery) = studio().await;
    let quiet = s.seen(&avery, "").await;
    let (status, second) = s.sign_in("avery@studio.example", PW).await;
    assert_eq!(status, 200);
    for i in 0..3 {
        s.sign_in("avery@studio.example", &format!("wrong-secret-{i}"))
            .await;
    }
    s.sign_in("typed-secret@studio.example", "wrong-secret-9")
        .await;
    let change = json!({ "current": "wrong-secret-current", "new": "another long password" });
    s.send(&avery, "POST", "/api/me/password", change).await;
    let feed = s
        .send(&avery, "POST", "/api/me/calendar-feed", json!({}))
        .await
        .1;
    s.send(&avery, "DELETE", "/api/me/calendar-feed", json!({}))
        .await;
    s.send(&avery, "DELETE", "/api/me/calendar-feed", json!({}))
        .await; // nothing to end
    s.send(&avery, "GET", "/api/admin/export", json!({})).await;
    s.send(&second, "POST", "/api/me/sign-out-everywhere", json!({}))
        .await;
    s.state.wrong_passwords.write(&s.state.db).await.unwrap();
    let (_, avery) = s.sign_in("avery@studio.example", PW).await;

    let mut rows = s.seen(&avery, "?access=true").await;
    rows.sort();
    let row = |a: &str, t: &str, d: &str| [format!("access.{a}"), t.into(), d.into()];
    let mut want = vec![
        row("signed_in", "Avery", ""),
        row("signed_in", "Avery", ""),
        row("failed", "Avery", "gave a wrong password 4 times"),
        row(
            "failed",
            "No such account",
            "tried addresses without an account once",
        ),
        row("feed_made", "Avery", ""),
        row("feed_ended", "Avery", ""),
        row("exported", "Full export", ""),
        row("signed_out_everywhere", "Avery", ""),
    ];
    want.sort();
    assert_eq!(rows, want);
    // They don't bury what people did, unless asked for.
    assert_eq!(s.seen(&avery, "").await, quiet);

    // Nothing in any column of the history that someone could use.
    let all = |c: &mut rusqlite::Connection| {
        let sql = "SELECT group_concat(at || action || entry_title || visibility || detail) FROM activity";
        Ok(c.query_row(sql, [], |r| r.get::<_, String>(0))?)
    };
    let all = s.state.db.with(all).unwrap();
    let token = feed["url"].as_str().unwrap().rsplit('/').next().unwrap();
    let session = second.split('=').nth(1).unwrap();
    for secret in ["secret", token, session, PW, "203.0.113"] {
        assert!(!all.contains(secret), "{secret} in {all}");
    }
}

#[tokio::test]
async fn only_those_who_manage_people_see_it() {
    let (s, avery) = studio().await;
    s.sign_in("avery@studio.example", "wrong").await;
    s.state.wrong_passwords.write(&s.state.db).await.unwrap();
    for (name, permissions) in [
        ("Sol", json!(["entries.view_all"])),
        ("Kit", json!(["people.manage"])),
    ] {
        let role = json!({ "name": format!("Role {name}"), "permissions": permissions });
        let (_, role, _) = s.send(&avery, "POST", "/api/roles", role).await;
        let link = json!({ "role": role["key"], "email": format!("{name}@studio.example") });
        let (_, link, _) = s.send(&avery, "POST", "/api/invites", link).await;
        let token = link["url"].as_str().unwrap().split('#').nth(1).unwrap();
        let join = json!({ "token": token, "name": name, "password": PW });
        s.send("", "POST", "/api/invites/accept", join).await;
        let (_, cookie) = s.sign_in(&format!("{name}@studio.example"), PW).await;
        let seen = s.seen(&cookie, "?access=true").await.len();
        assert_eq!(seen, if name == "Kit" { 3 } else { 0 }, "{name}");
    }
}

/// Someone who picks a person wants to know who tried their account too.
#[tokio::test]
async fn wrong_passwords_show_with_the_person_whose_account_it_was() {
    let (s, avery) = studio().await;
    s.sign_in("avery@studio.example", "wrong").await;
    s.sign_in("nobody@studio.example", "wrong").await;
    s.state.wrong_passwords.write(&s.state.db).await.unwrap();
    s.sign_in("avery@studio.example", PW).await;
    let theirs = s.seen(&avery, "?access=true&actor=1").await;
    let theirs: Vec<_> = theirs.iter().map(|r| r[0].as_str()).collect();
    assert_eq!(theirs, ["access.failed", "access.signed_in"]);
    assert!(s.seen(&avery, "?access=true&actor=2").await.is_empty());
    // They didn't do it, and the row doesn't say so.
    let get = |path: &'static str| s.send(&avery, "GET", path, json!({}));
    let (_, rows, _) = get("/api/activity?access=true&actor=1").await;
    assert_eq!(rows[1]["action"], "access.failed");
    assert_eq!(rows[1]["actor_name"], Value::Null);
}

/// Counts aren't lost with a write that fails, or when the server stops.
#[tokio::test]
async fn wrong_passwords_are_written_in_the_end() {
    let (s, avery) = studio().await;
    let sql = |sql: &'static str| s.state.db.with(|c| Ok(c.execute_batch(sql)?)).unwrap();
    s.sign_in("avery@studio.example", "wrong").await;
    sql(
        "CREATE TRIGGER full BEFORE INSERT ON activity BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    );
    assert!(s.state.wrong_passwords.write(&s.state.db).await.is_err());
    sql("DROP TRIGGER full");
    let answered = Stopping::default();
    let log = access_log::background(s.state.clone(), answered.clone());
    let log = tokio::spawn(log);
    // The first tick comes at once; what follows waits for the end.
    while s.seen(&avery, "?access=true").await.is_empty() {
        tokio::task::yield_now().await;
    }
    s.sign_in("avery@studio.example", "wrong").await;
    answered.start();
    log.await.unwrap();
    let details = s.seen(&avery, "?access=true").await;
    let details: Vec<_> = details.iter().map(|r| r[2].as_str()).collect();
    assert_eq!(details, ["gave a wrong password once"; 2]);
}

#[tokio::test]
async fn a_removed_reading_or_comment_leaves_a_trace_but_not_its_words() {
    let (s, avery) = studio().await;
    let small = include_str!("small_numbers.sql");
    s.state.db.with(|c| Ok(c.execute_batch(small)?)).unwrap();
    let monitor = json!({ "kind": "monitor", "title": "Players" });
    s.send(&avery, "POST", "/api/entries", monitor).await;
    s.send(
        &avery,
        "POST",
        "/api/entries/1/readings",
        json!({ "value": 5 }),
    )
    .await;
    s.send(
        &avery,
        "POST",
        "/api/entries/1/comments",
        json!({ "body": "Oh no" }),
    )
    .await;
    s.send(&avery, "DELETE", "/api/readings/1", json!({})).await;
    s.send(&avery, "DELETE", "/api/comments/1", json!({})).await;
    let seen = s.seen(&avery, "?entry=1").await;
    let last: Vec<_> = seen[seen.len() - 2..].iter().map(|r| r.join("|")).collect();
    assert_eq!(
        last,
        [
            "entry.reading_removed|Players|5",
            "entry.comment_removed|Players|"
        ]
    );
}
