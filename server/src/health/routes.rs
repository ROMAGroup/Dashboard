//! HTTP surface of software health:
//!
//! - `POST /v1/ingest`: CI reports, authenticated by a GitHub Actions OIDC
//!   token or a project ingest token. No cookies, so no CSRF surface.
//! - `GET /v1/projects/...`: machine-readable status, commits, history and
//!   checks. Public projects need no credentials; private ones need a signed-in
//!   session or a read token.
//! - `GET /{build,tests,coverage,health,status}/{project}.svg`: badges.
//!   Query parameters change presentation only.
//! - `/api/projects/...`: the same reads for the web app, plus management.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use health_report::Report;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::badge::{self, BadgeSpec, Layout, Style, Theme, Tone};
use super::engine::{self, Evaluation, Status};
use super::oidc::Refusal;
use super::policy::Policy;
use super::store::{self, Auth, Project};
use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::{self, CurrentUser};
use crate::crypto;
use crate::db::now;
use crate::error::{AppError, AppResult};
use crate::model::Visibility;
use crate::routes::{ensure_unchanged, version};

// ---------- rate limiting ----------

/// Sliding-window counters, keyed by what is being limited.
#[derive(Default)]
pub struct RateLimiter {
    hits: Mutex<Hits>,
}

#[derive(Default)]
struct Hits {
    by_key: HashMap<String, VecDeque<Instant>>,
    /// Size at which to drop what is out of date next. It doubles with what
    /// is left, so a flood of addresses doesn't cost a full scan each.
    prune_at: usize,
}

/// The longest window anything here is counted over.
const LONGEST: StdDuration = HOUR;

impl RateLimiter {
    fn lock(&self) -> std::sync::MutexGuard<'_, Hits> {
        self.hits.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Counts a hit and says whether it is within `max` per `window`.
    pub fn allow(&self, key: &str, max: usize, window: StdDuration) -> bool {
        debug_assert!(window <= LONGEST);
        let mut hits = self.lock();
        let n = Instant::now();
        if hits.by_key.len() >= hits.prune_at.max(1024) {
            // By the longest window: another key's may be longer than this one.
            hits.by_key
                .retain(|_, q| q.back().is_some_and(|t| n.duration_since(*t) < LONGEST));
            hits.prune_at = hits.by_key.len() * 2;
        }
        let q = hits.by_key.entry(key.to_string()).or_default();
        while q.front().is_some_and(|t| n.duration_since(*t) >= window) {
            q.pop_front();
        }
        if q.len() >= max {
            return false;
        }
        q.push_back(n);
        true
    }

    pub fn count(&self, key: &str, window: StdDuration) -> usize {
        let hits = self.lock();
        let n = Instant::now();
        hits.by_key
            .get(key)
            .map(|q| q.iter().filter(|t| n.duration_since(**t) < window).count())
            .unwrap_or(0)
    }
}

const TEN_MIN: StdDuration = StdDuration::from_secs(600);
const HOUR: StdDuration = StdDuration::from_secs(3600);
/// Reports are small summaries; anything bigger is a mistake or an attack.
pub const MAX_REPORT_BYTES: usize = 512 * 1024;

pub(crate) fn bearer(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim().to_string())
        .filter(|t| !t.is_empty())
}

// ---------- who is reading ----------

pub enum Viewer {
    Anonymous,
    User(Box<CurrentUser>),
    /// A project read token.
    Token(i64),
}

impl FromRequestParts<AppState> for Viewer {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let network = match parts.extensions.get::<ConnectInfo<SocketAddr>>() {
            Some(ConnectInfo(a)) => {
                auth::visitor_network(&parts.headers, *a, state.config.trust_proxy)
            }
            None => String::new(),
        };
        let token = bearer(&parts.headers).map(|t| crypto::hash_token(&t));
        let session = auth::read_cookie(&parts.headers, state.config.session_cookie_name())
            .map(|t| crypto::hash_token(&t));
        let given = token.as_deref().or(session.as_deref());
        state.strangers.let_look(&network, given)?;
        if let Some(token) = token {
            let hash = token.clone();
            let found = state
                .db
                .read(move |c| {
                    Ok(c.query_row(
                        "SELECT id, project_id, last_used_at FROM project_tokens
                         WHERE token_hash = ?1 AND scope = 'read' AND revoked_at IS NULL",
                        [&hash],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?)
                })
                .await?;
            let Some((id, project, used)): Option<(i64, i64, Option<String>)> = found else {
                state.strangers.count(&network)?;
                return Err(AppError::Auth(
                    "That read token isn't valid or was revoked.".into(),
                ));
            };
            // To the minute, so that reading doesn't write every time.
            if used.is_none_or(|u| u < crate::db::ts(Utc::now() - Duration::minutes(1))) {
                let noted = state
                    .db
                    .call(move |c| {
                        c.execute(
                            "UPDATE project_tokens SET last_used_at = ?1 WHERE id = ?2",
                            params![now(), id],
                        )?;
                        Ok(())
                    })
                    .await;
                if let Err(e) = noted {
                    tracing::warn!(?e, "a token's last use was not noted");
                }
            }
            state.strangers.is_good(&token);
            return Ok(Viewer::Token(project));
        }
        Ok(match CurrentUser::from_request_parts(parts, state).await {
            Ok(u) => Viewer::User(Box::new(u)),
            Err(AppError::Unauthorized) => {
                state.strangers.count(&network)?;
                Viewer::Anonymous
            }
            Err(e) => return Err(e),
        })
    }
}

impl Viewer {
    /// Hold this while reading the database: strangers take turns, so they
    /// leave the other connections to people who signed in.
    pub(crate) async fn turn(
        &self,
        state: &AppState,
    ) -> AppResult<Option<tokio::sync::OwnedSemaphorePermit>> {
        match self {
            Viewer::Anonymous => state.strangers.turn().await.map(Some),
            _ => Ok(None),
        }
    }

    pub(crate) fn can_see(&self, p: &Project) -> bool {
        match self {
            Viewer::Anonymous => p.is_public(),
            Viewer::User(u) => u.can_view(p.visibility, p.team_id),
            Viewer::Token(id) => *id == p.id || p.is_public(),
        }
    }

    /// Whether this is someone signed in, or this project's own token. Anyone
    /// else reads a public project as a stranger does.
    pub(crate) fn is_inside(&self, p: &Project) -> bool {
        match self {
            Viewer::Anonymous => false,
            Viewer::User(_) => true,
            Viewer::Token(id) => *id == p.id,
        }
    }
}

/// The project, if this viewer may see it. Private projects that exist and
/// ones that don't look the same from outside.
pub(crate) fn visible(conn: &Connection, viewer: &Viewer, slug: &str) -> AppResult<Project> {
    store::project_by_slug(conn, slug)?
        .filter(|p| viewer.can_see(p))
        .ok_or(AppError::NotFound)
}

/// JSON with caching and CORS that fit the project's visibility: public data
/// may be read from any origin; private data is never cached or shared.
pub(crate) fn reply(p: &Project, v: Value) -> Response {
    let mut res = Json(v).into_response();
    let h = res.headers_mut();
    if p.is_public() {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        h.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
    } else {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

fn ui_url(state: &AppState, p: &Project) -> String {
    format!("{}/projects/{}", state.config.public_origin, p.slug)
}

fn project_json(state: &AppState, p: &Project) -> Value {
    let o = &state.config.public_origin;
    json!({
        "slug": p.slug,
        "name": p.name,
        "description": p.description,
        "repo": p.repo,
        "default_branch": p.default_branch,
        "branch": p.branch(),
        "visibility": p.visibility,
        "team_id": p.team_id,
        "archived": p.archived,
        "url": ui_url(state, p),
        "api": format!("{o}/v1/projects/{}", p.slug),
        "badges": {
            "health": format!("{o}/health/{}.svg", p.slug),
            "status": format!("{o}/status/{}.svg", p.slug),
            "build": format!("{o}/build/{}.svg", p.slug),
            "tests": format!("{o}/tests/{}.svg", p.slug),
            "coverage": format!("{o}/coverage/{}.svg", p.slug),
        },
    })
}

fn healthy(e: &Evaluation) -> Option<bool> {
    let s = match e.status {
        Status::Stale | Status::Pending => e.conclusive_status?,
        s => s,
    };
    match s {
        Status::Passing | Status::Unstable => Some(true),
        Status::Failing => Some(false),
        _ => None,
    }
}

pub(crate) fn status_json(e: &Evaluation) -> Value {
    let mut v = serde_json::to_value(e).unwrap_or(Value::Null);
    v["healthy"] = json!(healthy(e));
    v
}

// ---------- /v1 reads ----------

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    archived: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    viewer: Viewer,
    Query(q): Query<ListQuery>,
) -> AppResult<Response> {
    let with_archived = q.archived.as_deref() == Some("1");
    let stranger = matches!(viewer, Viewer::Anonymous);
    let list = projects_json(&state, viewer, with_archived);
    let json = if stranger {
        let lists = &state.strangers.lists;
        lists.get(&state.db, with_archived, list).await?
    } else {
        list.await?
    };
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    Ok((headers, json.unwrap_or_default()).into_response())
}

async fn projects_json(
    state: &AppState,
    viewer: Viewer,
    with_archived: bool,
) -> AppResult<Option<String>> {
    let _turn = viewer.turn(state).await?;
    let st = state.clone();
    state
        .db
        .read(move |conn| {
            let t = Utc::now();
            let mut out = vec![];
            for p in store::all_projects(conn)? {
                if !viewer.can_see(&p) || (p.archived && !with_archived) {
                    continue;
                }
                let commits = store::load_commits(conn, p.id, &p.branch(), 300)?;
                let e = engine::evaluate_branch(&p.policy, &commits, t);
                let points = engine::history(&p.policy, &commits, t);
                let mut v = project_json(&st, &p);
                v["status"] = status_json(&e);
                v["uptime"] = serde_json::to_value(engine::uptime(&points, t, 30))?;
                // Summaries only in the list; the status endpoint has details.
                if let Some(o) = v["status"].as_object_mut() {
                    o.remove("checks");
                    if let Some(r) = o.get_mut("reasons").and_then(Value::as_array_mut) {
                        r.truncate(3);
                    }
                }
                out.push(v);
            }
            Ok(Some(json!({ "projects": out }).to_string()))
        })
        .await
}

/// The project and how it stands, if this viewer may see it or `key` is its
/// badge key.
async fn judged(
    state: &AppState,
    viewer: Viewer,
    slug: String,
    key: Option<String>,
) -> AppResult<Option<Arc<(Project, Evaluation)>>> {
    let shared = matches!(viewer, Viewer::Anonymous) && key.is_none();
    let name = slug.clone();
    let judge = async {
        let _turn = viewer.turn(state).await?;
        state
            .db
            .read(move |conn| {
                let Some(p) = store::project_by_slug(conn, &slug)? else {
                    return Ok(None);
                };
                let by_key = match (&p.badge_key, &key) {
                    (Some(k), Some(given)) => crypto::constant_time_eq(k, given),
                    _ => false,
                };
                if !(viewer.can_see(&p) || by_key) {
                    return Ok(None);
                }
                let e = store::evaluate(conn, &p, Utc::now())?;
                Ok(Some(Arc::new((p, e))))
            })
            .await
    };
    if shared {
        state.strangers.projects.get(&state.db, name, judge).await
    } else {
        judge.await
    }
}

pub async fn status(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(slug): Path<String>,
) -> AppResult<Response> {
    let found = judged(&state, viewer, slug, None).await?;
    let (p, e) = &*found.ok_or(AppError::NotFound)?;
    let mut v = status_json(e);
    v["project"] = project_json(&state, p);
    v["branch"] = json!(p.branch());
    Ok(reply(p, v))
}

#[derive(Deserialize)]
pub struct BranchQuery {
    branch: Option<String>,
}

fn find_commit(conn: &Connection, p: &Project, sha: &str) -> AppResult<(i64, String, String)> {
    let sha = sha.to_ascii_lowercase();
    if sha.len() < 7 || sha.len() > 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::bad(
            "Give at least 7 hex characters of the commit id.",
        ));
    }
    let mut stmt = conn.prepare(
        "SELECT id, sha, order_at FROM commits WHERE project_id = ?1 AND substr(sha, 1, ?2) = ?3 LIMIT 2",
    )?;
    let found: Vec<(i64, String, String)> = stmt
        .query_map(params![p.id, sha.len() as i64, sha], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    match found.len() {
        0 => Err(AppError::NotFound),
        1 => Ok(found.into_iter().next().unwrap()),
        _ => Err(AppError::bad(
            "That prefix matches more than one commit; give more of it.",
        )),
    }
}

/// Commits on `branch` up to and including the one ordered at `order_at`.
fn commits_up_to(
    conn: &Connection,
    p: &Project,
    branch: &str,
    commit_id: i64,
) -> AppResult<(Vec<engine::CommitData>, usize)> {
    // Load enough to cover baselines and streaks behind this commit.
    let all = store::load_commits(conn, p.id, branch, 2000)?;
    let sha: String =
        conn.query_row("SELECT sha FROM commits WHERE id = ?1", [commit_id], |r| {
            r.get(0)
        })?;
    let i = all
        .iter()
        .position(|c| c.sha == sha)
        .ok_or(AppError::NotFound)?;
    let end = (i + store::WINDOW).min(all.len());
    let slice = all[..end].to_vec();
    Ok((slice, i))
}

fn run_summary(conn: &Connection, where_sql: &str, arg: i64) -> AppResult<Vec<Value>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT r.id, r.check_name, r.branch, r.run_attempt, r.conclusion, r.provider, r.workflow, r.job,
                r.run_id, r.run_url, r.runner, r.event, r.verified, r.auth, r.actor, r.received_at, r.duration_ms,
                r.tests_total, r.tests_passed, r.tests_failed, r.tests_skipped, r.tests_flaky,
                r.coverage_lines, r.warnings, r.errors, c.sha
         FROM runs r JOIN commits c ON c.id = r.commit_id
         WHERE {where_sql} ORDER BY r.received_at DESC, r.id DESC LIMIT 200"
    ))?;
    let rows = stmt
        .query_map([arg], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "check": r.get::<_, String>(1)?,
                "branch": r.get::<_, String>(2)?,
                "attempt": r.get::<_, i64>(3)?,
                "conclusion": r.get::<_, String>(4)?,
                "provider": r.get::<_, String>(5)?,
                "workflow": r.get::<_, String>(6)?,
                "job": r.get::<_, String>(7)?,
                "ci_run_id": r.get::<_, String>(8)?,
                "url": r.get::<_, String>(9)?,
                "runner": r.get::<_, String>(10)?,
                "event": r.get::<_, String>(11)?,
                "verified": r.get::<_, bool>(12)?,
                "auth": r.get::<_, String>(13)?,
                "actor": r.get::<_, String>(14)?,
                "received_at": r.get::<_, String>(15)?,
                "duration_ms": r.get::<_, Option<i64>>(16)?,
                "tests": {
                    "total": r.get::<_, i64>(17)?,
                    "passed": r.get::<_, i64>(18)?,
                    "failed": r.get::<_, i64>(19)?,
                    "skipped": r.get::<_, i64>(20)?,
                    "flaky": r.get::<_, i64>(21)?,
                },
                "coverage": r.get::<_, Option<f64>>(22)?,
                "warnings": r.get::<_, i64>(23)?,
                "errors": r.get::<_, i64>(24)?,
                "commit": r.get::<_, String>(25)?,
            }))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub async fn commit(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((slug, sha)): Path<(String, String)>,
    Query(q): Query<BranchQuery>,
) -> AppResult<Response> {
    let st = state.clone();
    let _turn = viewer.turn(&state).await?;
    state
        .db
        .read(move |conn| {
            let p = visible(conn, &viewer, &slug)?;
            let (id, full, _) = find_commit(conn, &p, &sha)?;
            let branches: Vec<String> = {
                let mut stmt = conn.prepare(
                    "SELECT branch FROM runs WHERE commit_id = ?1 GROUP BY branch ORDER BY MAX(received_at) DESC",
                )?;
                stmt.query_map([id], |r| r.get(0))?.collect::<Result<_, _>>()?
            };
            let branch = match q.branch {
                Some(b) if branches.contains(&b) => b,
                Some(_) => return Err(AppError::bad("This commit has no reports on that branch.")),
                None if branches.contains(&p.branch()) => p.branch(),
                None => branches.first().cloned().ok_or(AppError::NotFound)?,
            };
            let (commits, i) = commits_up_to(conn, &p, &branch, id)?;
            let e = engine::evaluate_commit(&p.policy, &commits, i, Utc::now());
            let (title, author, first_seen): (String, String, String) = conn.query_row(
                "SELECT title, author, first_seen_at FROM commits WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let newer = i > 0;
            let mut v = status_json(&e);
            v["project"] = project_json(&st, &p);
            v["branch"] = json!(branch);
            v["branches"] = json!(branches);
            v["sha"] = json!(full);
            v["title"] = json!(title);
            v["author"] = json!(author);
            v["first_seen_at"] = json!(first_seen);
            v["is_latest"] = json!(!newer);
            v["newer_commit"] = json!(newer.then(|| commits[0].sha.clone()));
            v["runs"] = json!(run_summary(conn, "r.commit_id = ?1", id)?);
            Ok(reply(&p, v))
        })
        .await
}

pub async fn run(
    State(state): State<AppState>,
    viewer: Viewer,
    Path((slug, run_id)): Path<(String, i64)>,
) -> AppResult<Response> {
    let st = state.clone();
    let _turn = viewer.turn(&state).await?;
    state
        .db
        .read(move |conn| {
            let p = visible(conn, &viewer, &slug)?;
            let mut rows = run_summary(conn, "r.id = ?1", run_id)?;
            let mut v = rows.pop().ok_or(AppError::NotFound)?;
            let (pid, report, purged, check, branch, order_at, title): (i64, String, Option<String>, String, String, String, String) =
                conn.query_row(
                    "SELECT r.project_id, r.report, r.details_purged_at, r.check_name, r.branch, c.order_at, c.title
                     FROM runs r JOIN commits c ON c.id = r.commit_id WHERE r.id = ?1",
                    [run_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
                )?;
            if pid != p.id {
                return Err(AppError::NotFound);
            }
            let report: Value = serde_json::from_str(&report)?;
            // Benchmark baselines: median of the same benchmark on the five
            // previous commits of this branch and check.
            let mut benches = vec![];
            for b in report["benchmarks"].as_array().cloned().unwrap_or_default() {
                let name = b["name"].as_str().unwrap_or_default().to_string();
                let mut stmt = conn.prepare(
                    "SELECT b.value FROM run_benchmarks b JOIN runs r ON r.id = b.run_id JOIN commits c ON c.id = r.commit_id
                     WHERE r.project_id = ?1 AND r.branch = ?2 AND r.check_name = ?3 AND b.name = ?4 AND c.order_at < ?5
                     ORDER BY c.order_at DESC LIMIT 5",
                )?;
                let mut prev: Vec<f64> = stmt
                    .query_map(params![p.id, branch, check, name, order_at], |r| r.get(0))?
                    .collect::<Result<_, _>>()?;
                prev.sort_by(|a, b| a.total_cmp(b));
                let baseline = (!prev.is_empty()).then(|| prev[prev.len() / 2]);
                let mut b = b.clone();
                b["baseline"] = json!(baseline);
                benches.push(b);
            }
            v["commit_title"] = json!(title);
            v["suites"] = report["suites"].clone();
            v["benchmarks"] = json!(benches);
            v["coverage_detail"] = report["coverage"].clone();
            v["security"] = report["security"].clone();
            v["diagnostics"] = report["diagnostics"].clone();
            v["started_at"] = report["started_at"].clone();
            v["finished_at"] = report["finished_at"].clone();
            v["tool"] = report["tool"].clone();
            v["details_purged_at"] = json!(purged);
            v["project"] = project_json(&st, &p);
            Ok(reply(&p, v))
        })
        .await
}

#[derive(Deserialize)]
pub struct HistoryQuery {
    days: Option<i64>,
}

pub async fn history(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(slug): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> AppResult<Response> {
    let days = q.days.unwrap_or(30).clamp(1, 90);
    let st = state.clone();
    let _turn = viewer.turn(&state).await?;
    state
        .db
        .read(move |conn| {
            let p = visible(conn, &viewer, &slug)?;
            let t = Utc::now();
            let since = t - Duration::days(days);
            let since_s = crate::db::ts(since);
            let branch = p.branch();
            let commits = store::load_commits(conn, p.id, &branch, 500)?;
            let points = engine::history(&p.policy, &commits, t);
            let uptime = engine::uptime(&points, t, days);
            let recent: Vec<&engine::HistoryPoint> = points
                .iter()
                .filter(|pt| pt.first_seen >= since)
                .take(300)
                .collect();

            // Per-check trends, oldest first: duration, tests, coverage.
            let mut trends: BTreeMap<String, Vec<Value>> = BTreeMap::new();
            let mut bench_trends: BTreeMap<String, Vec<Value>> = BTreeMap::new();
            for c in commits.iter().rev().filter(|c| c.first_seen >= since) {
                let mut runs: BTreeMap<&str, Vec<&engine::RunData>> = BTreeMap::new();
                for r in c.runs.iter().filter(|r| r.conclusion != "cancelled") {
                    runs.entry(r.check.as_str()).or_default().push(r);
                }
                for (check, runs) in runs {
                    let Some(r) = engine::deciding_run(runs.into_iter()) else {
                        continue;
                    };
                    trends.entry(check.to_string()).or_default().push(json!({
                        "sha": c.sha, "at": c.order_at, "duration_ms": r.duration_ms,
                        "tests": r.tests_total, "failed": r.tests_failed, "coverage": r.coverage_lines,
                    }));
                    for b in &r.benchmarks {
                        bench_trends.entry(b.name.clone()).or_default().push(json!({
                            "sha": c.sha, "at": c.order_at, "value": b.value, "unit": b.unit,
                            "lower_is_better": b.lower_is_better, "check": check,
                        }));
                    }
                }
            }

            let mut stmt = conn.prepare(
                "SELECT s.name, s.grp, COUNT(*), SUM(s.failed > 0), SUM(s.failed),
                        MAX(CASE WHEN s.failed > 0 THEN r.received_at END), AVG(s.duration_ms)
                 FROM run_suites s JOIN runs r ON r.id = s.run_id
                 WHERE r.project_id = ?1 AND r.branch = ?2 AND r.received_at >= ?3
                 GROUP BY s.name ORDER BY SUM(s.failed > 0) DESC, SUM(s.failed) DESC, s.name LIMIT 50",
            )?;
            let suites: Vec<Value> = stmt
                .query_map(params![p.id, branch, since_s], |r| {
                    Ok(json!({
                        "name": r.get::<_, String>(0)?,
                        "group": r.get::<_, String>(1)?,
                        "runs": r.get::<_, i64>(2)?,
                        "failed_runs": r.get::<_, i64>(3)?,
                        "failures": r.get::<_, i64>(4)?,
                        "last_failed_at": r.get::<_, Option<String>>(5)?,
                        "avg_duration_ms": r.get::<_, Option<f64>>(6)?.map(|d| d.round() as i64),
                    }))
                })?
                .collect::<Result<_, _>>()?;

            let mut stmt = conn.prepare(
                "SELECT check_name, COUNT(*), SUM(conclusion = 'success'), SUM(conclusion = 'failure')
                 FROM runs WHERE project_id = ?1 AND branch = ?2 AND received_at >= ?3
                 GROUP BY check_name ORDER BY check_name",
            )?;
            let reliability: Vec<Value> = stmt
                .query_map(params![p.id, branch, since_s], |r| {
                    let total: i64 = r.get(1)?;
                    let ok: i64 = r.get(2)?;
                    Ok(json!({
                        "check": r.get::<_, String>(0)?,
                        "runs": total,
                        "succeeded": ok,
                        "failed": r.get::<_, i64>(3)?,
                        "success_pct": if total > 0 { (ok as f64 / total as f64 * 1000.0).round() / 10.0 } else { 0.0 },
                    }))
                })?
                .collect::<Result<_, _>>()?;

            let mut stmt = conn.prepare(
                "SELECT check_name, test, first_seen_at, last_seen_at, times, fixed_at FROM flaky_tests
                 WHERE project_id = ?1 ORDER BY fixed_at IS NOT NULL, last_seen_at DESC LIMIT 50",
            )?;
            let flaky: Vec<Value> = stmt
                .query_map([p.id], |r| {
                    Ok(json!({
                        "check": r.get::<_, String>(0)?,
                        "test": r.get::<_, String>(1)?,
                        "first_seen_at": r.get::<_, String>(2)?,
                        "last_seen_at": r.get::<_, String>(3)?,
                        "times": r.get::<_, i64>(4)?,
                        "fixed_at": r.get::<_, Option<String>>(5)?,
                    }))
                })?
                .collect::<Result<_, _>>()?;

            let events = events(conn, p.id, &since_s)?;
            let v = json!({
                "project": project_json(&st, &p),
                "branch": branch,
                "days": days,
                "uptime": uptime,
                "commits": recent,
                "events": events,
                "suites": suites,
                "reliability": reliability,
                "flaky": flaky,
                "trends": trends.into_iter().map(|(k, v)| json!({ "check": k, "points": v })).collect::<Vec<_>>(),
                "benchmarks": bench_trends.into_iter().map(|(k, v)| json!({ "name": k, "points": v })).collect::<Vec<_>>(),
            });
            Ok(reply(&p, v))
        })
        .await
}

fn events(conn: &Connection, project_id: i64, since: &str) -> AppResult<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT id, at, kind, branch, commit_sha, run_id, title, detail FROM health_events
         WHERE project_id = ?1 AND at >= ?2 ORDER BY at DESC, id DESC LIMIT 200",
    )?;
    let rows = stmt
        .query_map(params![project_id, since], |r| {
            let detail: String = r.get(7)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "at": r.get::<_, String>(1)?,
                "kind": r.get::<_, String>(2)?,
                "branch": r.get::<_, String>(3)?,
                "commit": r.get::<_, Option<String>>(4)?,
                "run_id": r.get::<_, Option<i64>>(5)?,
                "title": r.get::<_, String>(6)?,
                "detail": serde_json::from_str::<Value>(&detail).unwrap_or(Value::Null),
            }))
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

pub async fn checks(
    State(state): State<AppState>,
    viewer: Viewer,
    Path(slug): Path<String>,
) -> AppResult<Response> {
    let st = state.clone();
    let _turn = viewer.turn(&state).await?;
    state
        .db
        .read(move |conn| {
            let p = visible(conn, &viewer, &slug)?;
            let e = store::evaluate(conn, &p, Utc::now())?;
            let mut stmt = conn.prepare(
                "SELECT check_name, MAX(received_at), COUNT(*) FROM runs
                 WHERE project_id = ?1 AND branch = ?2 GROUP BY check_name ORDER BY check_name",
            )?;
            let seen: Vec<Value> = stmt
                .query_map(params![p.id, p.branch()], |r| {
                    Ok(json!({ "name": r.get::<_, String>(0)?, "last_report_at": r.get::<_, String>(1)?, "runs": r.get::<_, i64>(2)? }))
                })?
                .collect::<Result<_, _>>()?;
            let v = json!({
                "project": project_json(&st, &p),
                "branch": p.branch(),
                "policy": p.policy,
                "current": e.checks,
                "seen": seen,
            });
            Ok(reply(&p, v))
        })
        .await
}

// ---------- ingest ----------

/// Who sent a report, before what it says is looked at.
enum Sender {
    Token { token_id: i64, project_id: i64 },
    Github(Box<super::oidc::GithubClaims>),
}

impl From<Refusal> for AppError {
    fn from(r: Refusal) -> Self {
        match r {
            Refusal::Token(m) => AppError::Auth(m),
            Refusal::NoKeys => AppError::Unavailable(
                "GitHub's signing keys can't be fetched right now, so the token can't be checked. Try again in a minute.".into(),
            ),
        }
    }
}

pub async fn ingest(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Response> {
    let ip = auth::client_network(&headers, peer, state.config.trust_proxy);
    let fail_key = format!("authfail:{ip}");
    if !state
        .ingest_limiter
        .allow(&format!("ip:{ip}"), 600, TEN_MIN)
        || state.ingest_limiter.count(&fail_key, TEN_MIN) >= 30
    {
        return Err(AppError::TooManyRequests);
    }
    let denied = |e: AppError| {
        if matches!(e, AppError::Auth(_) | AppError::Denied(_)) {
            state.ingest_limiter.allow(&fail_key, usize::MAX, TEN_MIN);
        }
        e
    };
    if body.len() > MAX_REPORT_BYTES {
        return Err(AppError::bad(format!(
            "The report is {} KB; the limit is {} KB. Send summaries, not logs.",
            body.len() / 1024,
            MAX_REPORT_BYTES / 1024
        )));
    }
    let token = bearer(&headers).ok_or_else(|| {
        denied(AppError::Auth(
            "Send the report with Authorization: Bearer <GitHub Actions OIDC token or project ingest token>.".into(),
        ))
    })?;
    // The token first: reading and cleaning a report takes time, which a
    // stranger can't have.
    let sender = if token.starts_with("rdt_") {
        let hash = crypto::hash_token(&token);
        let found = state
            .db
            .read(move |c| {
                Ok(c.query_row(
                    "SELECT t.id, t.project_id FROM project_tokens t
                     WHERE t.token_hash = ?1 AND t.scope = 'ingest' AND t.revoked_at IS NULL",
                    [&hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?)
            })
            .await?;
        let (token_id, project_id) = found.ok_or_else(|| {
            denied(AppError::Auth(
                "That ingest token isn't valid or was revoked.".into(),
            ))
        })?;
        Sender::Token {
            token_id,
            project_id,
        }
    } else {
        let claims = state.oidc.verify(&state.http, &token).await;
        Sender::Github(Box::new(claims.map_err(|r| denied(r.into()))?))
    };
    let mut report: Report = serde_json::from_slice(&body)
        .map_err(|e| AppError::bad(format!("The report isn't valid: {e}")))?;
    report.sanitize();
    report.validate().map_err(AppError::bad)?;
    let t = Utc::now();
    if let Some(g) = report
        .generated_at
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        && (t - g.with_timezone(&Utc)).abs() > Duration::hours(24)
    {
        return Err(AppError::bad(
            "generated_at is more than a day away from the server's clock. Send reports when they are made.",
        ));
    }

    // Whether it may speak for this project.
    let slug = report.project.clone();
    let named = state
        .db
        .read(move |c| store::project_by_slug(c, &slug))
        .await?;
    let (auth, project) = match sender {
        Sender::Token {
            token_id,
            project_id,
        } => {
            let p = named.filter(|p| p.id == project_id).ok_or_else(|| {
                denied(AppError::Denied(format!(
                    "This token can't report for project {:?}.",
                    report.project
                )))
            })?;
            (Auth::Token { token_id }, p)
        }
        Sender::Github(claims) => {
            let cant = || {
                AppError::Denied(format!(
                    "{} can't report for project {:?}. The project must name this repository.",
                    claims.repository, report.project
                ))
            };
            let p = named
                .filter(|p| !p.repo.is_empty() && p.repo.eq_ignore_ascii_case(&claims.repository))
                .ok_or_else(|| denied(cant()))?;
            if p.repo_id
                .as_ref()
                .is_some_and(|id| *id != claims.repository_id)
            {
                return Err(denied(AppError::Denied(
                "The repository's GitHub id doesn't match the one this project was first verified with. If the repository was re-created, an admin can re-link it in the project settings.".into(),
            )));
            }
            let owners = &state.config.health.github_owners;
            if !owners.is_empty()
                && !owners
                    .iter()
                    .any(|o| o.eq_ignore_ascii_case(&claims.repository_owner))
            {
                return Err(denied(AppError::Denied(format!(
                    "Reports from {} aren't accepted here.",
                    claims.repository_owner
                ))));
            }
            // The report must describe the run GitHub vouched for.
            let mismatch = |what: &str| {
                denied(AppError::Denied(format!(
                    "The report's {what} doesn't match the GitHub token."
                )))
            };
            if report.run.provider != "github-actions" {
                return Err(mismatch("run.provider"));
            }
            if report.commit.sha != claims.sha.to_ascii_lowercase() {
                return Err(mismatch("commit.sha"));
            }
            if report.run.id != claims.run_id
                || report.run.attempt.to_string() != claims.run_attempt
            {
                return Err(mismatch("run id or attempt"));
            }
            if claims.branch().as_deref() != Some(report.commit.branch.as_str()) {
                return Err(mismatch("branch"));
            }
            // Facts from the token win over what the report says.
            if !claims.event_name.is_empty() {
                report.run.event = claims.event_name.clone();
            }
            if !claims.runner_environment.is_empty() {
                report.run.runner = claims.runner_environment.clone();
            }
            if p.repo_id.is_none() {
                let (pid, rid) = (p.id, claims.repository_id.clone());
                state
                    .db
                    .call(move |c| {
                        c.execute(
                            "UPDATE projects SET repo_id = ?1 WHERE id = ?2 AND repo_id IS NULL",
                            params![rid, pid],
                        )?;
                        Ok(())
                    })
                    .await?;
            }
            let expires = DateTime::from_timestamp(claims.exp, 0).unwrap_or(t);
            (
                Auth::Oidc {
                    actor: claims.actor.clone(),
                    jti: claims.jti.clone(),
                    expires_at: expires,
                },
                p,
            )
        }
    };
    if project.archived {
        return Err(AppError::Denied(
            "This project is archived and doesn't accept reports.".into(),
        ));
    }
    if !state
        .ingest_limiter
        .allow(&format!("project:{}", project.id), 1200, HOUR)
    {
        return Err(AppError::TooManyRequests);
    }
    let url_base = ui_url(&state, &project);
    let daily_max = state.config.health.daily_bytes;
    let (stored, e) = state
        .db
        .call(move |c| {
            let stored = store::store_within(c, &project, &report, &auth, t, daily_max)?;
            let e = store::evaluate(c, &project, t)?;
            Ok((stored, e))
        })
        .await?;
    let code = if stored.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        code,
        Json(json!({
            "ok": true,
            "run_id": stored.run_id,
            "duplicate": !stored.created,
            "status": e.status,
            "healthy": healthy(&e),
            "url": format!("{url_base}/runs/{}", stored.run_id),
        })),
    )
        .into_response())
}

// ---------- badges ----------

#[derive(Deserialize)]
pub struct BadgeQuery {
    layout: Option<String>,
    style: Option<String>,
    theme: Option<String>,
    label: Option<String>,
    /// Badge key for private projects. Not a presentation option, but the
    /// only way a private README can show a badge.
    key: Option<String>,
}

#[derive(Clone, Copy)]
pub enum BadgeKind {
    Build,
    Tests,
    Coverage,
    Health,
    Status,
}

fn status_tone(s: Status) -> Tone {
    match s {
        Status::Passing => Tone::Good,
        Status::Failing => Tone::Bad,
        Status::Unstable => Tone::Caution,
        Status::Stale => Tone::Stale,
        Status::Pending => Tone::Info,
        Status::Unknown => Tone::Muted,
    }
}

fn coverage_tone(c: f64) -> Tone {
    if c >= 90.0 {
        Tone::Good
    } else if c >= 75.0 {
        Tone::Fair
    } else if c >= 60.0 {
        Tone::Warn
    } else if c >= 40.0 {
        Tone::Caution
    } else {
        Tone::Bad
    }
}

fn fmt_pct(c: f64) -> String {
    let r = (c * 10.0).round() / 10.0;
    if r.fract() == 0.0 {
        format!("{}%", r as i64)
    } else {
        format!("{r:.1}%")
    }
}

fn fmt_ms(ms: u64) -> String {
    let s = (ms + 500) / 1000;
    if s >= 3600 {
        format!("{}h {}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// What each badge says. Pure, so the same evaluation always draws the same
/// image.
pub fn badge_spec(kind: BadgeKind, p_name: &str, e: &Evaluation) -> BadgeSpec {
    let mut details = vec![];
    if e.tests.total > 0 {
        details.push((
            "tests".to_string(),
            if e.tests.failed > 0 {
                format!("{}/{}", e.tests.passed, e.tests.total)
            } else {
                format!("{} passed", e.tests.passed)
            },
        ));
    }
    if let Some(c) = e.coverage {
        details.push(("coverage".into(), fmt_pct(c)));
    }
    if let Some(d) = e.duration_ms {
        details.push(("time".into(), fmt_ms(d)));
    }
    if let Some(c) = &e.commit {
        details.push(("at".into(), c.sha.chars().take(7).collect()));
    }
    if let Some(u) = e.updated_at {
        details.push(("on".into(), u.format("%Y-%m-%d").to_string()));
    }
    let (label, message, tone) = match kind {
        BadgeKind::Health => (
            "health".to_string(),
            e.status.as_str().to_string(),
            status_tone(e.status),
        ),
        BadgeKind::Status => (
            p_name.to_string(),
            e.status.as_str().to_string(),
            status_tone(e.status),
        ),
        BadgeKind::Build => (
            "build".to_string(),
            e.build.as_str().to_string(),
            status_tone(e.build),
        ),
        BadgeKind::Tests => {
            let t = e.tests;
            if t.total == 0 {
                ("tests".into(), "no tests".into(), Tone::Muted)
            } else if t.failed > 0 {
                (
                    "tests".into(),
                    format!("{} passed, {} failed", t.passed, t.failed),
                    Tone::Bad,
                )
            } else if t.flaky > 0 {
                (
                    "tests".into(),
                    format!("{} passed, {} flaky", t.passed, t.flaky),
                    Tone::Caution,
                )
            } else if t.skipped > 0 {
                (
                    "tests".into(),
                    format!("{} passed, {} skipped", t.passed, t.skipped),
                    Tone::Good,
                )
            } else {
                ("tests".into(), format!("{} passed", t.passed), Tone::Good)
            }
        }
        BadgeKind::Coverage => match e.coverage {
            Some(c) => ("coverage".into(), fmt_pct(c), coverage_tone(c)),
            None => ("coverage".into(), "unknown".into(), Tone::Muted),
        },
    };
    BadgeSpec {
        label,
        message,
        tone,
        details,
    }
}

fn svg_response(svg: String, status: StatusCode, public: bool, headers: &HeaderMap) -> Response {
    let etag = format!("\"{}\"", &hex::encode(Sha256::digest(svg.as_bytes()))[..20]);
    let cache = if public {
        "public, max-age=60, stale-while-revalidate=300"
    } else {
        "private, no-cache"
    };
    let not_modified = status == StatusCode::OK
        && headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    let mut res = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        (status, svg).into_response()
    };
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/svg+xml; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("cross-origin"),
    );
    if public {
        h.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
    }
    res
}

async fn badge(
    state: AppState,
    kind: BadgeKind,
    file: String,
    viewer: Viewer,
    q: BadgeQuery,
    headers: HeaderMap,
) -> Response {
    let opts = (
        Layout::parse(q.layout.as_deref()),
        Style::parse(q.style.as_deref()),
        Theme::parse(q.theme.as_deref()),
    );
    let (Some(layout), Some(style), Some(theme)) = opts else {
        let spec = BadgeSpec {
            label: "badge".into(),
            message: "invalid option".into(),
            tone: Tone::Muted,
            details: vec![],
        };
        let svg = badge::render(&spec, Layout::Standard, Style::Technical, Theme::Light);
        return svg_response(svg, StatusCode::BAD_REQUEST, true, &headers);
    };
    let not_found = || {
        let spec = BadgeSpec {
            label: "badge".into(),
            message: "not found".into(),
            tone: Tone::Muted,
            details: vec![],
        };
        svg_response(
            badge::render(&spec, layout, style, theme),
            StatusCode::NOT_FOUND,
            false,
            &headers,
        )
    };
    let Some(slug) = file.strip_suffix(".svg").map(str::to_string) else {
        return not_found();
    };
    let found = match judged(&state, viewer, slug, q.key.clone()).await {
        Ok(Some(found)) => found,
        Ok(None) => return not_found(),
        Err(e) => return e.into_response(),
    };
    let (p, e) = &*found;
    let mut spec = badge_spec(kind, &p.name, e);
    if let Some(l) = q.label.as_deref() {
        let l = health_report::clean(l, 40);
        if !l.is_empty() {
            spec.label = l;
        }
    }
    let svg = badge::render(&spec, layout, style, theme);
    svg_response(svg, StatusCode::OK, p.is_public(), &headers)
}

macro_rules! badge_route {
    ($name:ident, $kind:expr) => {
        pub async fn $name(
            State(state): State<AppState>,
            viewer: Viewer,
            Path(file): Path<String>,
            Query(q): Query<BadgeQuery>,
            headers: HeaderMap,
        ) -> Response {
            badge(state, $kind, file, viewer, q, headers).await
        }
    };
}

badge_route!(badge_build, BadgeKind::Build);
badge_route!(badge_tests, BadgeKind::Tests);
badge_route!(badge_coverage, BadgeKind::Coverage);
badge_route!(badge_health, BadgeKind::Health);
badge_route!(badge_status, BadgeKind::Status);

// ---------- management (web app, signed in) ----------

#[derive(Deserialize)]
pub struct ProjectInput {
    #[serde(default)]
    slug: Option<String>,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    repo: String,
    #[serde(default)]
    default_branch: Option<String>,
    visibility: String,
    #[serde(default)]
    team_id: Option<i64>,
    /// The policy as JSON (object or text). Omit to keep it.
    #[serde(default)]
    policy: Option<Value>,
    #[serde(default)]
    archived: Option<bool>,
    /// The `version` the editor started from.
    #[serde(default)]
    expected_version: Option<i64>,
}

struct CleanProject {
    name: String,
    description: String,
    repo: String,
    branch: String,
    visibility: Visibility,
    team_id: Option<i64>,
    policy: Option<String>,
}

fn clean_project(conn: &Connection, i: &ProjectInput) -> AppResult<CleanProject> {
    let name = i.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::bad(
            "Give the project a name of up to 80 characters.",
        ));
    }
    let repo = i
        .repo
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_end_matches(".git")
        .to_string();
    let part_ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if !repo.is_empty() {
        match repo.split_once('/') {
            Some((o, n)) if part_ok(o) && part_ok(n) => {}
            _ => {
                return Err(AppError::bad(
                    "Repository must look like owner/name, e.g. ROMAGroup/Engine.",
                ));
            }
        }
    }
    let branch = i
        .default_branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or("main")
        .to_string();
    if !health_report::is_branch(&branch) {
        return Err(AppError::bad("That isn't a valid branch name."));
    }
    let visibility = Visibility::parse(&i.visibility)
        .ok_or_else(|| AppError::bad("Visibility must be public, studio or team."))?;
    let team_id = if visibility == Visibility::Team {
        let id = i
            .team_id
            .ok_or_else(|| AppError::bad("Pick the team that can see this project."))?;
        conn.query_row("SELECT id FROM teams WHERE id = ?1", [id], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
        .ok_or_else(|| AppError::bad("That team doesn't exist."))?;
        Some(id)
    } else {
        None
    };
    let policy = match &i.policy {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let s = if s.trim().is_empty() {
                "{}"
            } else {
                s.as_str()
            };
            Some(Policy::parse(s).map_err(AppError::bad)?)
        }
        Some(v) => Some(Policy::parse(&v.to_string()).map_err(AppError::bad)?),
    }
    .map(|p| serde_json::to_string(&p).unwrap_or_else(|_| "{}".into()));
    Ok(CleanProject {
        name,
        description: i.description.trim().chars().take(500).collect(),
        repo,
        branch,
        visibility,
        team_id,
        policy,
    })
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<ProjectInput>,
) -> AppResult<Json<Value>> {
    user.require("projects.manage")?;
    state
        .db
        .call(move |conn| {
            let c = clean_project(conn, &input)?;
            let slug = input.slug.clone().unwrap_or_default().trim().to_lowercase();
            if !health_report::is_slug(&slug) {
                return Err(AppError::bad(
                    "The short name (used in URLs and reports) can have lowercase letters, digits and dashes.",
                ));
            }
            let n = now();
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO projects (slug, name, description, repo, default_branch, visibility, team_id, policy, created_by, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![slug, c.name, c.description, c.repo, c.branch, c.visibility, c.team_id,
                        c.policy.unwrap_or_else(|| "{}".into()), user.id, n],
            )
            .map_err(|e| match AppError::from(e) {
                AppError::Conflict(_) => AppError::Conflict("A project with that short name already exists.".into()),
                other => other,
            })?;
            activity::log(&tx, Some(user.id), Act::admin("project.created", &c.name, format!("{slug} ({})", c.visibility)))?;
            tx.commit()?;
            Ok(Json(json!({ "slug": slug })))
        })
        .await
}

pub async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(slug): Path<String>,
    Json(input): Json<ProjectInput>,
) -> AppResult<Json<Value>> {
    user.require("projects.manage")?;
    state
        .db
        .call(move |conn| {
            let p = store::project_by_slug(conn, &slug)?.ok_or(AppError::NotFound)?;
            let c = clean_project(conn, &input)?;
            ensure_unchanged(conn, "projects", "id", p.id, input.expected_version)?;
            let repo_changed = !c.repo.eq_ignore_ascii_case(&p.repo);
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE projects SET name = ?1, description = ?2, repo = ?3, default_branch = ?4, visibility = ?5,
                    team_id = ?6, policy = COALESCE(?7, policy),
                    archived_at = CASE WHEN ?8 IS NULL THEN archived_at WHEN ?8 THEN COALESCE(archived_at, ?9) ELSE NULL END,
                    updated_at = ?9,
                    repo_id = CASE WHEN ?10 THEN NULL ELSE repo_id END
                 WHERE id = ?11",
                params![c.name, c.description, c.repo, c.branch, c.visibility, c.team_id, c.policy,
                        input.archived, now(), repo_changed, p.id],
            )?;
            let mut changes = vec![];
            if repo_changed {
                changes.push(format!("repository {} → {}", p.repo, c.repo));
            }
            if c.visibility != p.visibility {
                changes.push(format!("visibility {} → {}", p.visibility, c.visibility));
            }
            if c.policy.is_some() {
                changes.push("policy".into());
            }
            activity::log(&tx, Some(user.id), Act::admin("project.updated", &c.name, changes.join(", ")))?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true, "version": version(conn, "projects", "id", p.id)? })))
        })
        .await
}

pub async fn remove(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(slug): Path<String>,
) -> AppResult<Json<Value>> {
    user.require("projects.manage")?;
    state
        .db
        .call(move |conn| {
            let p = store::project_by_slug(conn, &slug)?.ok_or(AppError::NotFound)?;
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM projects WHERE id = ?1", [p.id])?;
            activity::log(
                &tx,
                Some(user.id),
                Act::admin("project.deleted", &p.name, "with all its reports".into()),
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

/// Settings for managers: raw policy, tokens, badge key and the defaults.
pub async fn settings(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(slug): Path<String>,
) -> AppResult<Json<Value>> {
    user.require("projects.manage")?;
    let st = state.clone();
    state
        .db
        .read(move |conn| {
            let p = store::project_by_slug(conn, &slug)?.ok_or(AppError::NotFound)?;
            let raw: String =
                conn.query_row("SELECT policy FROM projects WHERE id = ?1", [p.id], |r| {
                    r.get(0)
                })?;
            let raw: Value = serde_json::from_str(&raw).unwrap_or(json!({}));
            let mut stmt = conn.prepare(
                "SELECT t.id, t.name, t.scope, t.created_at, t.last_used_at, t.revoked_at, u.name
                 FROM project_tokens t LEFT JOIN users u ON u.id = t.created_by
                 WHERE t.project_id = ?1 ORDER BY t.revoked_at IS NOT NULL, t.created_at DESC",
            )?;
            let tokens: Vec<Value> = stmt
                .query_map([p.id], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "scope": r.get::<_, String>(2)?,
                        "created_at": r.get::<_, String>(3)?,
                        "last_used_at": r.get::<_, Option<String>>(4)?,
                        "revoked_at": r.get::<_, Option<String>>(5)?,
                        "created_by": r.get::<_, Option<String>>(6)?,
                    }))
                })?
                .collect::<Result<_, _>>()?;
            Ok(Json(json!({
                "project": project_json(&st, &p),
                "description": p.description,
                "version": version(conn, "projects", "id", p.id)?,
                "repo_verified": p.repo_id.is_some(),
                "policy": raw,
                "effective_policy": p.policy,
                "default_policy": Policy::default(),
                "badge_key": p.badge_key,
                "tokens": tokens,
                "oidc_audience": st.oidc.audience(),
                "ingest_url": format!("{}/v1/ingest", st.config.public_origin),
            })))
        })
        .await
}

#[derive(Deserialize)]
pub struct TokenInput {
    name: String,
    scope: String,
}

pub async fn create_token(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(slug): Path<String>,
    Json(input): Json<TokenInput>,
) -> AppResult<Json<Value>> {
    user.require("projects.manage")?;
    state
        .db
        .call(move |conn| {
            let p = store::project_by_slug(conn, &slug)?.ok_or(AppError::NotFound)?;
            let name = input.name.trim().to_string();
            if name.is_empty() || name.chars().count() > 80 {
                return Err(AppError::bad("Name the token after where it's used, e.g. \"build machine\"."));
            }
            if !matches!(input.scope.as_str(), "ingest" | "read") {
                return Err(AppError::bad("Scope must be ingest or read."));
            }
            let token = format!("rdt_{}", crypto::random_token());
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO project_tokens (project_id, name, scope, token_hash, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![p.id, name, input.scope, crypto::hash_token(&token), user.id, now()],
            )?;
            activity::log(&tx, Some(user.id), Act::admin("project.token_created", &p.name, format!("{} token \"{name}\"", input.scope)))?;
            tx.commit()?;
            Ok(Json(json!({ "token": token })))
        })
        .await
}

pub async fn revoke_token(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((slug, id)): Path<(String, i64)>,
) -> AppResult<Json<Value>> {
    user.require("projects.manage")?;
    state
        .db
        .call(move |conn| {
            let p = store::project_by_slug(conn, &slug)?.ok_or(AppError::NotFound)?;
            let name: String = conn.query_row(
                "SELECT name FROM project_tokens WHERE id = ?1 AND project_id = ?2",
                params![id, p.id],
                |r| r.get(0),
            )?;
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE project_tokens SET revoked_at = COALESCE(revoked_at, ?1) WHERE id = ?2",
                params![now(), id],
            )?;
            activity::log(
                &tx,
                Some(user.id),
                Act::admin("project.token_revoked", &p.name, format!("\"{name}\"")),
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

pub async fn rotate_badge_key(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(slug): Path<String>,
) -> AppResult<Json<Value>> {
    user.require("projects.manage")?;
    state
        .db
        .write(move |conn| {
            let p = store::project_by_slug(conn, &slug)?.ok_or(AppError::NotFound)?;
            let key = crypto::random_token();
            conn.execute(
                "UPDATE projects SET badge_key = ?1 WHERE id = ?2",
                params![key, p.id],
            )?;
            activity::log(
                conn,
                Some(user.id),
                Act::admin("project.badge_key", &p.name, "new badge key".into()),
            )?;
            Ok(Json(json!({ "badge_key": key })))
        })
        .await
}

pub async fn delete_badge_key(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(slug): Path<String>,
) -> AppResult<Json<Value>> {
    user.require("projects.manage")?;
    state
        .db
        .write(move |conn| {
            let p = store::project_by_slug(conn, &slug)?.ok_or(AppError::NotFound)?;
            conn.execute("UPDATE projects SET badge_key = NULL WHERE id = ?1", [p.id])?;
            activity::log(
                conn,
                Some(user.id),
                Act::admin("project.badge_key", &p.name, "badge key removed".into()),
            )?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

/// Forget the GitHub repository id the project was first verified with, so
/// the next verified report binds a new one (after a repository is re-created).
pub async fn relink_repo(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(slug): Path<String>,
) -> AppResult<Json<Value>> {
    user.require("projects.manage")?;
    state
        .db
        .write(move |conn| {
            let p = store::project_by_slug(conn, &slug)?.ok_or(AppError::NotFound)?;
            conn.execute("UPDATE projects SET repo_id = NULL WHERE id = ?1", [p.id])?;
            activity::log(
                conn,
                Some(user.id),
                Act::admin("project.repo_relinked", &p.name, p.repo.clone()),
            )?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

// ---------- routers ----------

use axum::Router;
use axum::routing::{delete, get, post};

/// `/v1`: the machine API.
pub fn v1() -> Router<AppState> {
    Router::new()
        .route("/ingest", post(ingest))
        .route("/projects", get(list))
        .merge(reads())
}

fn reads() -> Router<AppState> {
    Router::new()
        .route("/projects/{slug}/status", get(status))
        .route("/projects/{slug}/commits/{sha}", get(commit))
        .route("/projects/{slug}/runs/{id}", get(run))
        .route("/projects/{slug}/history", get(history))
        .route("/projects/{slug}/checks", get(checks))
}

/// `/api/projects`: the web app's reads (same handlers) and management.
pub fn api() -> Router<AppState> {
    Router::new()
        .route("/projects", get(list).post(create))
        .route(
            "/projects/{slug}",
            axum::routing::put(update).delete(remove),
        )
        .route("/projects/{slug}/settings", get(settings))
        .route("/projects/{slug}/tokens", post(create_token))
        .route("/projects/{slug}/tokens/{id}", delete(revoke_token))
        .route(
            "/projects/{slug}/badge-key",
            post(rotate_badge_key).delete(delete_badge_key),
        )
        .route("/projects/{slug}/relink", post(relink_repo))
        .merge(reads())
}

/// Badge image paths at the root.
pub fn badges() -> Router<AppState> {
    Router::new()
        .route("/build/{file}", get(badge_build))
        .route("/tests/{file}", get(badge_tests))
        .route("/coverage/{file}", get(badge_coverage))
        .route("/health/{file}", get(badge_health))
        .route("/status/{file}", get(badge_status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_windows() {
        let l = RateLimiter::default();
        for _ in 0..3 {
            assert!(l.allow("k", 3, TEN_MIN));
        }
        assert!(!l.allow("k", 3, TEN_MIN));
        assert!(l.allow("other", 3, TEN_MIN));
        assert_eq!(l.count("k", TEN_MIN), 3);
    }

    #[test]
    fn bearer_parsing() {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, "Bearer abc".parse().unwrap());
        assert_eq!(bearer(&h).as_deref(), Some("abc"));
        h.insert(header::AUTHORIZATION, "Basic abc".parse().unwrap());
        assert_eq!(bearer(&h), None);
    }
}
