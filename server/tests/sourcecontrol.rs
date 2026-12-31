//! SourceControl analysis over HTTP: snapshot ingestion and its refusals,
//! judging each instance and server, the product roll-up, history and who
//! may read it.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use chrono::{Duration, SecondsFormat, Utc};
use dashboard_server::config::Config;
use dashboard_server::sourcecontrol::{KEEP, MAX_NODES};
use dashboard_server::{AppState, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const SETUP: &str = "test-setup-token-123456";
const PW: &str = "a long enough password";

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
        .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 7], 4000))));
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

async fn as_admin(
    app: &Router,
    cookie: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Res {
    send(
        app,
        method,
        path,
        &[("x-roma-request", "1"), ("cookie", cookie)],
        body.map(|b| b.to_string()),
    )
    .await
}

async fn project(app: &Router, cookie: &str, slug: &str, visibility: &str) {
    let r = as_admin(
        app,
        cookie,
        "POST",
        "/api/projects",
        Some(json!({ "slug": slug, "name": "SourceControl", "repo": "ROMAGroup/SourceControl", "visibility": visibility })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

async fn token(app: &Router, cookie: &str, slug: &str, scope: &str) -> String {
    let r = as_admin(
        app,
        cookie,
        "POST",
        &format!("/api/projects/{slug}/tokens"),
        Some(json!({ "name": "sc machines", "scope": scope })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    r.body["token"].as_str().unwrap().to_string()
}

async fn post(app: &Router, token: &str, snap: &Value) -> Res {
    let auth = format!("Bearer {token}");
    send(
        app,
        "POST",
        "/v1/sourcecontrol",
        &[("authorization", &auth)],
        Some(snap.to_string()),
    )
    .await
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn instance(id: &str, version: &str) -> Value {
    json!({
        "schema": "roma.sc-snapshot/1",
        "project": "sourcecontrol",
        "kind": "instance",
        "id": id,
        "name": format!("{id} laptop"),
        "person": "Sam",
        "sc_version": version,
        "os": "linux",
        "generated_at": now(),
        "repos": [{
            "branches": 2, "commits": 12, "objects": 50, "store_bytes": 8192,
            "fsck": "ok", "journal": "ok", "leaks": 0,
            "changed_files": 3, "merging": false, "has_remote": true, "ahead": 1, "behind": 4, "locks": 0
        }],
        "disk": { "total_bytes": 1000, "free_bytes": 900 }
    })
}

fn server(id: &str) -> Value {
    json!({
        "schema": "roma.sc-snapshot/1",
        "project": "sourcecontrol",
        "kind": "server",
        "id": id,
        "sc_version": "0.2.0",
        "os": "linux",
        "generated_at": now(),
        "repos": [
            { "name": "driftlight", "branches": 3, "commits": 40, "objects": 300, "store_bytes": 90000, "fsck": "ok", "journal": "ok", "leaks": 0, "locks": 2 },
            { "name": "engine", "branches": 1, "commits": 5, "objects": 20, "store_bytes": 1000, "fsck": "failed", "journal": "ok" }
        ],
        "disk": { "total_bytes": 1000, "free_bytes": 100 },
        "not_measured": ["requests: the network server isn't built yet"]
    })
}

#[tokio::test]
async fn snapshots_are_judged_and_rolled_up_per_product() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    project(&app, &cookie, "sourcecontrol", "studio").await;
    let ingest = token(&app, &cookie, "sourcecontrol", "ingest").await;

    let r = post(&app, &ingest, &instance("aaa1", "0.2.0")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(
        (r.body["level"].as_str(), r.body["kind"].as_str()),
        (Some("ok"), Some("instance"))
    );
    assert!(
        r.body["url"]
            .as_str()
            .unwrap()
            .ends_with("/projects/sourcecontrol/sourcecontrol")
    );

    let mut leaky = instance("bbb2", "0.1.0");
    leaky["repos"][0]["leaks"] = json!(2);
    leaky["person"] = json!("Kai\npassword=hunter2hunter2");
    let r = post(&app, &ingest, &leaky).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.body["level"], "problem");
    let codes: Vec<_> = r.body["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["code"].clone())
        .collect();
    assert_eq!(codes, vec![json!("leaks"), json!("outdated")]);

    let r = post(&app, &ingest, &server("build-host")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.body["level"], "problem");
    let texts: Vec<_> = r.body["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["text"].as_str().unwrap().to_string())
        .collect();
    assert!(
        texts[0].contains("in engine") && texts[1].contains("10.0%"),
        "{texts:?}"
    );

    let r = as_admin(
        &app,
        &cookie,
        "GET",
        "/api/projects/sourcecontrol/sourcecontrol",
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let b = &r.body;
    assert_eq!(b["product"]["latest_version"], "0.2.0");
    assert_eq!(b["product"]["instances"]["total"], 2);
    assert_eq!(b["product"]["instances"]["problem"], 1);
    assert_eq!(b["product"]["instances"]["ok"], 1);
    assert_eq!(b["product"]["servers"]["problem"], 1);
    assert_eq!(
        b["product"]["versions"][0],
        json!({ "name": "0.2.0", "instances": 1, "servers": 1 })
    );
    assert_eq!(
        b["product"]["on_latest_pct"].as_f64().unwrap().round(),
        67.0
    );
    // The product's own CI health rides along (nothing reported yet).
    assert_eq!(b["ci"]["status"], "unknown");
    // Worst first; the person's text was cleaned on the way in.
    assert_eq!(b["instances"][0]["id"], "bbb2");
    let person = b["instances"][0]["person"].as_str().unwrap();
    assert!(
        !person.contains("hunter2") && !person.contains('\n'),
        "{person}"
    );
    assert_eq!(b["instances"][1]["repos"][0]["behind"], 4);
    assert_eq!(b["servers"][0]["repos"][1]["name"], "engine");
    assert_eq!(
        b["servers"][0]["not_measured"][0],
        "requests: the network server isn't built yet"
    );
    assert_eq!(b["rules"]["stale_instance_days"], 7);
    // The same through /v1 with a read token, and private data isn't cached.
    let read = token(&app, &cookie, "sourcecontrol", "read").await;
    let auth = format!("Bearer {read}");
    let r = send(
        &app,
        "GET",
        "/v1/projects/sourcecontrol/sourcecontrol",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.headers["cache-control"], "no-store");
    assert_eq!(r.body["instances"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn history_keeps_the_newest_snapshots_per_node() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    project(&app, &cookie, "sourcecontrol", "studio").await;
    let ingest = token(&app, &cookie, "sourcecontrol", "ingest").await;
    for i in 0..(KEEP + 3) {
        let mut s = instance("aaa1", "0.2.0");
        s["repos"][0]["commits"] = json!(i);
        assert_eq!(post(&app, &ingest, &s).await.status, StatusCode::CREATED);
    }
    // Another node's snapshots are never pruned by this one's.
    assert_eq!(
        post(&app, &ingest, &instance("ccc3", "0.2.0")).await.status,
        StatusCode::CREATED
    );
    let r = as_admin(
        &app,
        &cookie,
        "GET",
        "/api/projects/sourcecontrol/sourcecontrol/instance/aaa1",
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let h = r.body["history"].as_array().unwrap();
    assert_eq!(h.len() as i64, KEEP);
    assert_eq!(h[0]["commits"], KEEP + 2, "newest first");
    assert_eq!(h[KEEP as usize - 1]["commits"], 3, "oldest kept");
    assert_eq!(
        (
            h[0]["ahead"].clone(),
            h[0]["behind"].clone(),
            h[0]["disk_free_bytes"].clone()
        ),
        (json!(1), json!(4), json!(900))
    );
    assert_eq!(r.body["latest_version"], "0.2.0");
    assert_eq!(r.body["level"], "ok");
    let r = as_admin(
        &app,
        &cookie,
        "GET",
        "/api/projects/sourcecontrol/sourcecontrol/instance/ccc3",
        None,
    )
    .await;
    assert_eq!(r.body["history"].as_array().unwrap().len(), 1);
    // An instance and a server are different nodes even with one id.
    for path in [
        "/api/projects/sourcecontrol/sourcecontrol/server/aaa1",
        "/api/projects/sourcecontrol/sourcecontrol/robot/aaa1",
        "/api/projects/sourcecontrol/sourcecontrol/instance/nope",
    ] {
        assert_eq!(
            as_admin(&app, &cookie, "GET", path, None).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn bad_or_unauthorized_snapshots_are_refused() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    project(&app, &cookie, "sourcecontrol", "studio").await;
    project(&app, &cookie, "other", "studio").await;
    let ingest = token(&app, &cookie, "sourcecontrol", "ingest").await;
    let read = token(&app, &cookie, "sourcecontrol", "read").await;
    let other = token(&app, &cookie, "other", "ingest").await;
    let good = instance("aaa1", "0.2.0");

    let r = send(
        &app,
        "POST",
        "/v1/sourcecontrol",
        &[],
        Some(good.to_string()),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    for t in [
        "not-a-project-token",
        "rdt_wrongwrongwrongwrongwrong",
        read.as_str(),
    ] {
        assert_eq!(
            post(&app, t, &good).await.status,
            StatusCode::UNAUTHORIZED,
            "{t}"
        );
    }
    assert_eq!(
        post(&app, &other, &good).await.status,
        StatusCode::FORBIDDEN
    );

    let mut unknown = good.clone();
    unknown["repos"][0]["path"] = json!("/home/sam/game");
    let mut two_repos = good.clone();
    two_repos["repos"] = json!([good["repos"][0], good["repos"][0]]);
    let mut old = good.clone();
    old["generated_at"] =
        json!((Utc::now() - Duration::hours(25)).to_rfc3339_opts(SecondsFormat::Secs, true));
    let mut schema = good.clone();
    schema["schema"] = json!("roma.sc-snapshot/9");
    for (what, s) in [
        ("unknown field", unknown),
        ("two repos", two_repos),
        ("old", old),
        ("schema", schema),
    ] {
        assert_eq!(
            post(&app, &ingest, &s).await.status,
            StatusCode::BAD_REQUEST,
            "{what}"
        );
    }
    let mut big = good.clone();
    big["not_measured"] = json!(["x".repeat(300 * 1024)]);
    let r = post(&app, &ingest, &big).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.text.contains("256 KB"), "{}", r.text);

    // Nothing was stored by any refusal.
    let r = as_admin(
        &app,
        &cookie,
        "GET",
        "/api/projects/sourcecontrol/sourcecontrol",
        None,
    )
    .await;
    assert_eq!(r.body["product"]["instances"]["total"], 0);

    let r = as_admin(
        &app,
        &cookie,
        "PUT",
        "/api/projects/sourcecontrol",
        Some(json!({ "name": "SourceControl", "visibility": "studio", "archived": true })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(
        post(&app, &ingest, &good).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn a_project_tracks_a_bounded_number_of_installations() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let cookie = admin(&app).await;
    project(&app, &cookie, "sourcecontrol", "studio").await;
    let ingest = token(&app, &cookie, "sourcecontrol", "ingest").await;
    assert_eq!(
        post(&app, &ingest, &instance("known", "0.2.0"))
            .await
            .status,
        StatusCode::CREATED
    );
    state
        .db
        .call(|c| {
            let pid: i64 = c.query_row(
                "SELECT id FROM projects WHERE slug = 'sourcecontrol'",
                [],
                |r| r.get(0),
            )?;
            for i in 1..MAX_NODES {
                c.execute(
                    "INSERT INTO sc_nodes (project_id, kind, node_key, first_seen_at, last_seen_at)
                     VALUES (?1, 'instance', ?2, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
                    rusqlite::params![pid, format!("filler{i}")],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let r = post(&app, &ingest, &instance("newcomer", "0.2.0")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    // A node already tracked keeps reporting.
    assert_eq!(
        post(&app, &ingest, &instance("known", "0.2.0"))
            .await
            .status,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn who_may_read_follows_the_project() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    project(&app, &cookie, "sourcecontrol", "studio").await;
    project(&app, &cookie, "open-sc", "public").await;
    let ingest = token(&app, &cookie, "sourcecontrol", "ingest").await;
    assert_eq!(
        post(&app, &ingest, &instance("aaa1", "0.2.0")).await.status,
        StatusCode::CREATED
    );
    for path in [
        "/v1/projects/sourcecontrol/sourcecontrol",
        "/v1/projects/sourcecontrol/sourcecontrol/instance/aaa1",
        "/api/projects/sourcecontrol/sourcecontrol",
        "/v1/projects/missing/sourcecontrol",
    ] {
        assert_eq!(
            send(&app, "GET", path, &[], None).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    // Another project's read token can't read this one.
    let other_read = token(&app, &cookie, "open-sc", "read").await;
    let auth = format!("Bearer {other_read}");
    let r = send(
        &app,
        "GET",
        "/v1/projects/sourcecontrol/sourcecontrol",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&app, "GET", "/v1/projects/open-sc/sourcecontrol", &[], None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.headers["access-control-allow-origin"], "*");
    assert_eq!(r.body["product"]["instances"]["total"], 0);
}

#[tokio::test]
async fn a_revoked_ingest_token_is_refused() {
    let state = AppState::new(Config::for_tests()).unwrap();
    let app = router(state.clone());
    let cookie = admin(&app).await;
    project(&app, &cookie, "sourcecontrol", "studio").await;
    let ingest = token(&app, &cookie, "sourcecontrol", "ingest").await;
    assert_eq!(
        post(&app, &ingest, &instance("aaa1", "0.2.0")).await.status,
        StatusCode::CREATED
    );
    state
        .db
        .call(|c| {
            c.execute(
                "UPDATE project_tokens SET revoked_at = '2026-12-18T00:00:00Z'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        post(&app, &ingest, &instance("aaa1", "0.2.0")).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn signed_out_readers_of_a_public_project_see_no_person() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    project(&app, &cookie, "sourcecontrol", "public").await;
    let ingest = token(&app, &cookie, "sourcecontrol", "ingest").await;
    assert_eq!(
        post(&app, &ingest, &instance("aaa1", "0.2.0")).await.status,
        StatusCode::CREATED
    );
    for path in [
        "/v1/projects/sourcecontrol/sourcecontrol",
        "/v1/projects/sourcecontrol/sourcecontrol/instance/aaa1",
        "/api/projects/sourcecontrol/sourcecontrol",
    ] {
        let r = send(&app, "GET", path, &[], None).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.text);
        assert!(
            !r.text.contains("\"Sam\""),
            "{path} shows the person: {}",
            r.text
        );
    }
    // Signed in, or with the project's read token, the studio still sees who it is.
    let r = as_admin(
        &app,
        &cookie,
        "GET",
        "/api/projects/sourcecontrol/sourcecontrol",
        None,
    )
    .await;
    assert_eq!(r.body["instances"][0]["person"], "Sam", "{}", r.text);
    let read = token(&app, &cookie, "sourcecontrol", "read").await;
    let auth = format!("Bearer {read}");
    let r = send(
        &app,
        "GET",
        "/v1/projects/sourcecontrol/sourcecontrol/instance/aaa1",
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(r.body["person"], "Sam", "{}", r.text);
}

/// `seed-demo` fills the SourceControl tab (review of #52): five working
/// copies and two servers, each with a week of snapshots. An install's id
/// shows in the address to signed-out readers, who never see the person,
/// so no demo id may carry part of the person's name.
#[test]
fn seed_demo_fills_the_sourcecontrol_tab_without_names_in_ids() {
    let db = dashboard_server::db::Db::open(std::path::Path::new(":memory:")).unwrap();
    db.with(|c| {
        dashboard_server::seed::seed_demo(c)?;
        let mut st = c.prepare(
            "SELECT n.kind, n.node_key, COUNT(s.id), MAX(s.body) FROM sc_nodes n
             JOIN projects p ON p.id = n.project_id
             LEFT JOIN sc_snapshots s ON s.node_id = n.id
             WHERE p.slug = 'sourcecontrol' GROUP BY n.id ORDER BY n.kind, n.node_key",
        )?;
        let rows: Vec<(String, String, i64, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        let count = |k: &str| rows.iter().filter(|r| r.0 == k).count();
        assert_eq!(count("instance"), 5, "{rows:?}");
        assert_eq!(count("server"), 2, "{rows:?}");
        // Every demo person's name words, lower case.
        let words: Vec<String> = rows
            .iter()
            .filter_map(|r| {
                let snap: Value = serde_json::from_str(&r.3).ok()?;
                Some(snap["person"].as_str()?.to_lowercase())
            })
            .flat_map(|p| p.split_whitespace().map(str::to_string).collect::<Vec<_>>())
            .collect();
        for (kind, key, snaps, _) in &rows {
            assert_eq!(*snaps, 7, "{kind} {key}: a week of snapshots");
            // An instance's id is a random repository id, so a demo one is
            // 16 hex digits and can't hold a name or initials; a server's
            // is named by its job and holds no one's name.
            if kind == "instance" {
                assert!(
                    key.len() == 16
                        && key
                            .chars()
                            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                    "instance id {key:?} is not shaped like a random repository id"
                );
            }
            for word in &words {
                assert!(
                    !key.to_lowercase().contains(word.as_str()),
                    "{kind} id {key:?} carries {word:?} from a person's name"
                );
            }
        }
        assert!(
            rows.iter()
                .any(|r| r.3.contains("\"person\":\"") && !r.3.contains("\"person\":\"\"")),
            "some demo install names a person, so the check above means something"
        );
        Ok(())
    })
    .unwrap();
}

/// Bad tokens are stopped by address, floods by token, and one project's machines
/// can't fill the store without end.
#[tokio::test]
async fn snapshot_uploads_are_limited() {
    let set_up = async || {
        let state = AppState::new(Config::for_tests()).unwrap();
        let app = router(state.clone());
        let small = include_str!("small_numbers.sql");
        state.db.with(|c| Ok(c.execute_batch(small)?)).unwrap();
        let cookie = admin(&app).await;
        project(&app, &cookie, "sourcecontrol", "studio").await;
        let ingest = token(&app, &cookie, "sourcecontrol", "ingest").await;
        (state, app, ingest)
    };
    let good = instance("aaa1", "0.2.0");

    let (_, app, ingest) = set_up().await;
    for _ in 0..30 {
        let r = post(&app, "rdt_wrongwrongwrongwrongwrong", &good).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let r = post(&app, "rdt_wrongwrongwrongwrongwrong", &good).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "bad tokens");
    // A right one from the same address isn't held up by them.
    let r = post(&app, &ingest, &good).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);

    let (_, app, ingest) = set_up().await;
    for _ in 0..600 {
        let r = post(&app, &ingest, &json!({})).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    let r = post(&app, &ingest, &good).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "one sender");

    let (state, app, ingest) = set_up().await;
    assert_eq!(post(&app, &ingest, &good).await.status, StatusCode::CREATED);
    // The rest of the hour's 2,000, as if many machines had sent them.
    let hour = std::time::Duration::from_secs(3600);
    while state.ingest_limiter.count("sc-project:1", hour) < 2000 {
        assert!(state.ingest_limiter.allow("sc-project:1", 2000, hour));
    }
    let r = post(&app, &ingest, &good).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "one project");
}

/// Another project's token reads a public project as a stranger does.
#[tokio::test]
async fn another_projects_token_sees_no_person_either() {
    let app = router(AppState::new(Config::for_tests()).unwrap());
    let cookie = admin(&app).await;
    project(&app, &cookie, "sourcecontrol", "public").await;
    project(&app, &cookie, "other", "studio").await;
    let ingest = token(&app, &cookie, "sourcecontrol", "ingest").await;
    let r = post(&app, &ingest, &instance("aaa1", "0.2.0")).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let read = token(&app, &cookie, "other", "read").await;
    let auth = format!("Bearer {read}");
    for path in [
        "/v1/projects/sourcecontrol/sourcecontrol",
        "/v1/projects/sourcecontrol/sourcecontrol/instance/aaa1",
    ] {
        let r = send(&app, "GET", path, &[("authorization", &auth)], None).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.text);
        assert!(!r.text.contains("\"Sam\""), "{path}: {}", r.text);
    }
}
