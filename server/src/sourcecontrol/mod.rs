//! SourceControl analysis: the product, each instance developers use, and
//! the servers that host the shared repositories (docs/sourcecontrol.md).
//!
//! - `POST /v1/sourcecontrol`: a snapshot from `dashboard-report sc`,
//!   authenticated by a project ingest token. No cookies, so no CSRF surface.
//! - `GET /v1/projects/{slug}/sourcecontrol[/{kind}/{id}]` and the same under
//!   `/api` for the web app: the roll-up and one node's history. Who may read
//!   is the project's own rule (`health::routes::visible`).

pub mod engine;
pub mod seed;

use std::net::SocketAddr;
use std::time::Duration as StdDuration;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Duration, Utc};
use health_report::sc::{ScKind, ScSnapshot};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::AppState;
use crate::auth;
use crate::crypto;
use crate::db::ts;
use crate::error::{AppError, AppResult};
use crate::health::routes::{Viewer, bearer, reply, status_json, visible};
use crate::health::store::{self, Project};
use engine::{Level, NodeLevel};

/// Snapshots kept per node; older ones are deleted.
pub const KEEP: i64 = 100;
/// Installations one project may track. A new one past this is refused.
pub const MAX_NODES: i64 = 1000;
pub const MAX_BYTES: usize = 256 * 1024;
const TEN_MIN: StdDuration = StdDuration::from_secs(600);
const HOUR: StdDuration = StdDuration::from_secs(3600);

pub fn v1() -> Router<AppState> {
    Router::new()
        .route("/sourcecontrol", post(ingest))
        .merge(reads())
}

pub fn api() -> Router<AppState> {
    reads()
}

fn reads() -> Router<AppState> {
    Router::new()
        .route("/projects/{slug}/sourcecontrol", get(summary))
        .route("/projects/{slug}/sourcecontrol/{kind}/{id}", get(node))
}

fn kind_str(k: ScKind) -> &'static str {
    match k {
        ScKind::Instance => "instance",
        ScKind::Server => "server",
    }
}

/// One node with its newest snapshot.
struct Node {
    id: i64,
    first_seen_at: String,
    last_seen_at: DateTime<Utc>,
    snap: ScSnapshot,
}

fn parse_ts(s: &str) -> AppResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| AppError::internal(format!("bad stored time {s:?}: {e}")))
}

fn load_nodes(c: &Connection, project_id: i64) -> AppResult<Vec<Node>> {
    let mut st = c.prepare(
        "SELECT n.id, n.first_seen_at, n.last_seen_at, s.body FROM sc_nodes n
         JOIN sc_snapshots s ON s.id = (SELECT MAX(id) FROM sc_snapshots WHERE node_id = n.id)
         WHERE n.project_id = ?1",
    )?;
    let rows = st
        .query_map([project_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|(id, first_seen_at, last, body)| {
            Ok(Node {
                id,
                first_seen_at,
                last_seen_at: parse_ts(&last)?,
                snap: serde_json::from_str(&body)
                    .map_err(|e| AppError::internal(format!("bad stored snapshot: {e}")))?,
            })
        })
        .collect()
}

/// The newest version among nodes active now: what "outdated" is measured by.
fn latest(nodes: &[Node], now: DateTime<Utc>) -> Option<String> {
    engine::latest_version(
        nodes
            .iter()
            .filter(|n| now - n.last_seen_at <= Duration::days(engine::ACTIVE_DAYS))
            .map(|n| n.snap.sc_version.as_str()),
    )
}

fn node_json(n: &Node, level: Level, findings: &[engine::Finding]) -> Value {
    let s = &n.snap;
    json!({
        "kind": kind_str(s.kind),
        "id": s.id,
        "name": s.name,
        "person": s.person,
        "sc_version": s.sc_version,
        "os": s.os,
        "first_seen_at": n.first_seen_at,
        "last_seen_at": ts(n.last_seen_at),
        "generated_at": s.generated_at,
        "level": level,
        "findings": findings,
        "repos": s.repos,
        "disk": s.disk,
        "service": s.service,
        "not_measured": s.not_measured,
    })
}

/// Every node judged, worst first, and the product roll-up.
fn analyze(c: &Connection, p: &Project, now: DateTime<Utc>) -> AppResult<Value> {
    let nodes = load_nodes(c, p.id)?;
    let newest = latest(&nodes, now);
    let mut judged: Vec<_> = nodes
        .iter()
        .map(|n| {
            let (l, f) = engine::assess(&n.snap, n.last_seen_at, now, newest.as_deref());
            (n, l, f)
        })
        .collect();
    judged.sort_by(|a, b| {
        b.1.cmp(&a.1).then_with(|| {
            a.0.snap
                .name
                .to_lowercase()
                .cmp(&b.0.snap.name.to_lowercase())
        })
    });
    let levels: Vec<NodeLevel> = judged
        .iter()
        .map(|(n, l, f)| NodeLevel {
            kind: n.snap.kind,
            version: &n.snap.sc_version,
            os: &n.snap.os,
            level: *l,
            codes: f.iter().map(|x| x.code).collect(),
            last_seen: n.last_seen_at,
        })
        .collect();
    let product = engine::summarize(&levels, now);
    let of = |k: ScKind| -> Vec<Value> {
        judged
            .iter()
            .filter(|(n, ..)| n.snap.kind == k)
            .map(|(n, l, f)| node_json(n, *l, f))
            .collect()
    };
    let ci = store::evaluate(c, p, now)?;
    Ok(json!({
        "project": { "slug": p.slug, "name": p.name, "repo": p.repo },
        "generated_at": ts(now),
        "ci": status_json(&ci),
        "product": product,
        "instances": of(ScKind::Instance),
        "servers": of(ScKind::Server),
        "rules": {
            "stale_instance_days": engine::STALE_INSTANCE_DAYS,
            "stale_server_hours": engine::STALE_SERVER_HOURS,
            "active_days": engine::ACTIVE_DAYS,
            "disk_warning_pct": engine::DISK_WARNING_PCT,
            "disk_problem_pct": engine::DISK_PROBLEM_PCT,
            "tls_warning_days": engine::TLS_WARNING_DAYS,
            "backup_warning_hours": engine::BACKUP_WARNING_HOURS,
            "error_warning_pct": engine::ERROR_WARNING_PCT,
            "error_problem_pct": engine::ERROR_PROBLEM_PCT,
        },
    }))
}

pub async fn summary(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(slug): Path<String>,
) -> AppResult<Response> {
    state
        .db
        .call(move |c| {
            let p = visible(c, &viewer, &slug)?;
            let mut v = analyze(c, &p, Utc::now())?;
            if matches!(viewer, Viewer::Anonymous) {
                for list in ["instances", "servers"] {
                    if let Some(nodes) = v[list].as_array_mut() {
                        nodes.iter_mut().for_each(hide_person);
                    }
                }
            }
            Ok(reply(&p, v))
        })
        .await
}

/// Signed-out readers of a public project don't learn who works where and
/// when: the person goes, the counts stay.
fn hide_person(node: &mut Value) {
    node["person"] = Value::Null;
}

/// One node: its newest snapshot judged, and its kept history, newest first.
pub async fn node(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((slug, kind, id)): Path<(String, String, String)>,
) -> AppResult<Response> {
    let kind = match kind.as_str() {
        "instance" => ScKind::Instance,
        "server" => ScKind::Server,
        _ => return Err(AppError::NotFound),
    };
    state
        .db
        .call(move |c| {
            let p = visible(c, &viewer, &slug)?;
            let now = Utc::now();
            let nodes = load_nodes(c, p.id)?;
            let newest = latest(&nodes, now);
            let n = nodes
                .iter()
                .find(|n| n.snap.kind == kind && n.snap.id == id)
                .ok_or(AppError::NotFound)?;
            let (l, f) = engine::assess(&n.snap, n.last_seen_at, now, newest.as_deref());
            let mut st = c.prepare(
                "SELECT received_at, body FROM sc_snapshots WHERE node_id = ?1 ORDER BY id DESC",
            )?;
            let history = st
                .query_map([n.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .filter_map(|(at, body)| {
                    let s: ScSnapshot = serde_json::from_str(&body).ok()?;
                    Some(json!({
                        "received_at": at,
                        "sc_version": s.sc_version,
                        "commits": s.repos.iter().map(|r| r.commits).sum::<u64>(),
                        "store_bytes": s.repos.iter().map(|r| r.store_bytes).sum::<u64>(),
                        "changed_files": s.repos.iter().filter_map(|r| r.changed_files).sum::<u32>(),
                        "ahead": s.repos.first().and_then(|r| r.ahead),
                        "behind": s.repos.first().and_then(|r| r.behind),
                        "disk_free_bytes": s.disk.as_ref().map(|d| d.free_bytes),
                    }))
                })
                .collect::<Vec<_>>();
            let mut v = node_json(n, l, &f);
            v["latest_version"] = json!(newest);
            v["history"] = json!(history);
            if matches!(viewer, Viewer::Anonymous) {
                hide_person(&mut v);
            }
            Ok(reply(&p, v))
        })
        .await
}

/// Stores one snapshot and keeps the newest `KEEP` for its node. Returns
/// `Err(Denied)` when the project already tracks `MAX_NODES` and this is a
/// new one.
pub(crate) fn store_snapshot(
    c: &mut Connection,
    project_id: i64,
    token_id: Option<i64>,
    s: &ScSnapshot,
    at: DateTime<Utc>,
) -> AppResult<()> {
    let body = serde_json::to_string(s).map_err(|e| AppError::internal(e.to_string()))?;
    let tx = c.transaction()?;
    let kind = kind_str(s.kind);
    let existing: Option<i64> = tx
        .query_row(
            "SELECT id FROM sc_nodes WHERE project_id = ?1 AND kind = ?2 AND node_key = ?3",
            params![project_id, kind, s.id],
            |r| r.get(0),
        )
        .optional()?;
    let node_id = match existing {
        Some(id) => {
            tx.execute(
                "UPDATE sc_nodes SET last_seen_at = ?1 WHERE id = ?2",
                params![ts(at), id],
            )?;
            id
        }
        None => {
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM sc_nodes WHERE project_id = ?1",
                [project_id],
                |r| r.get(0),
            )?;
            if count >= MAX_NODES {
                return Err(AppError::Denied(format!(
                    "This project already tracks {MAX_NODES} SourceControl installations."
                )));
            }
            tx.execute(
                "INSERT INTO sc_nodes (project_id, kind, node_key, first_seen_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![project_id, kind, s.id, ts(at)],
            )?;
            tx.last_insert_rowid()
        }
    };
    tx.execute(
        "INSERT INTO sc_snapshots (node_id, received_at, token_id, body) VALUES (?1, ?2, ?3, ?4)",
        params![node_id, ts(at), token_id, body],
    )?;
    tx.execute(
        "DELETE FROM sc_snapshots WHERE node_id = ?1 AND id NOT IN
         (SELECT id FROM sc_snapshots WHERE node_id = ?1 ORDER BY id DESC LIMIT ?2)",
        params![node_id, KEEP],
    )?;
    tx.commit()?;
    Ok(())
}

/// `POST /v1/sourcecontrol`: one snapshot, sent with a project ingest token.
pub async fn ingest(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Response> {
    let ip = auth::client_ip(&headers, Some(peer.ip()), state.config.trust_proxy)
        .map(|i| i.to_string())
        .unwrap_or_default();
    let fail_key = format!("sc-authfail:{ip}");
    if !state
        .ingest_limiter
        .allow(&format!("sc-ip:{ip}"), 600, TEN_MIN)
        || state.ingest_limiter.count(&fail_key, TEN_MIN) >= 30
    {
        return Err(AppError::TooManyRequests);
    }
    let denied = |e: AppError| {
        state.ingest_limiter.allow(&fail_key, usize::MAX, TEN_MIN);
        e
    };
    if body.len() > MAX_BYTES {
        return Err(AppError::bad(format!(
            "The snapshot is over {} KB. Send counts, not files.",
            MAX_BYTES / 1024
        )));
    }
    let token = bearer(&headers)
        .filter(|t| t.starts_with("rdt_"))
        .ok_or_else(|| {
            denied(AppError::Auth(
                "Send the snapshot with Authorization: Bearer <project ingest token>.".into(),
            ))
        })?;
    let mut snap: ScSnapshot = serde_json::from_slice(&body)
        .map_err(|e| AppError::bad(format!("The snapshot isn't valid: {e}")))?;
    snap.sanitize();
    snap.validate().map_err(AppError::bad)?;
    let now = Utc::now();
    let generated = DateTime::parse_from_rfc3339(&snap.generated_at)
        .map_err(|_| AppError::bad("generated_at must be an RFC 3339 time"))?
        .with_timezone(&Utc);
    if (now - generated).abs() > Duration::hours(24) {
        return Err(AppError::bad(
            "generated_at is more than a day from the server's clock. Send snapshots when they are made.",
        ));
    }
    let (hash, slug) = (crypto::hash_token(&token), snap.project.clone());
    let found = state
        .db
        .call(move |c| {
            let row: Option<(i64, i64)> = c
                .query_row(
                    "SELECT id, project_id FROM project_tokens
                     WHERE token_hash = ?1 AND scope = 'ingest' AND revoked_at IS NULL",
                    [&hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((token_id, pid)) = row else {
                return Ok(None);
            };
            Ok(Some((
                token_id,
                store::project_by_slug(c, &slug)?.filter(|p| p.id == pid),
            )))
        })
        .await?;
    let (token_id, project) = match found {
        None => {
            return Err(denied(AppError::Auth(
                "That ingest token isn't valid or was revoked.".into(),
            )));
        }
        Some((_, None)) => {
            return Err(denied(AppError::Denied(format!(
                "This token can't report for project {:?}.",
                snap.project
            ))));
        }
        Some((t, Some(p))) => (t, p),
    };
    if project.archived {
        return Err(AppError::Denied(
            "This project is archived and doesn't accept snapshots.".into(),
        ));
    }
    if !state
        .ingest_limiter
        .allow(&format!("sc-project:{}", project.id), 2000, HOUR)
    {
        return Err(AppError::TooManyRequests);
    }
    let url = format!(
        "{}/projects/{}/sourcecontrol",
        state.config.public_origin, project.slug
    );
    let (kind, id) = (snap.kind, snap.id.clone());
    let (level, findings) = state
        .db
        .call(move |c| {
            store_snapshot(c, project.id, Some(token_id), &snap, now)?;
            let nodes = load_nodes(c, project.id)?;
            Ok(engine::assess(
                &snap,
                now,
                now,
                latest(&nodes, now).as_deref(),
            ))
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "kind": kind_str(kind),
            "id": id,
            "level": level,
            "findings": findings,
            "url": url,
        })),
    )
        .into_response())
}
