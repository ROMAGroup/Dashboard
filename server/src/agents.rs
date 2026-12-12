//! Agent scoreboard: how well AI agents' pull requests hold up.
//!
//! AgentEvals scores every PR in the studio's public repositories and sends
//! the result here once a day from its own `main` branch, proven with a GitHub
//! Actions OIDC token (docs/agent-scoreboard.md). The Dashboard only stores
//! and shows it: the scoring rules live in AgentEvals.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::{get, post};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration as StdDuration;

use crate::AppState;
use crate::auth::{self, CurrentUser};
use crate::db::ts;
use crate::error::{AppError, AppResult};

pub const SCHEMA: &str = "roma.agent-scoreboard/1";
/// Snapshots kept; older ones are deleted. Each is a few hundred KB at most.
const KEEP: i64 = 60;
const MAX_PRS: usize = 3000;
const MAX_GROUPS: usize = 500;
const MAX_BYTES: usize = 1024 * 1024;
/// Events allowed to publish: the daily schedule and a manual run.
const EVENTS: &[&str] = &["schedule", "workflow_dispatch"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scoreboard {
    pub schema: String,
    pub generated_at: String,
    pub org: String,
    pub window_days: u32,
    pub repos: Vec<String>,
    #[serde(default)]
    pub skipped_repos: Vec<String>,
    pub settle_days: u32,
    pub groups: Vec<Group>,
    #[serde(default)]
    pub by_repo: Vec<Group>,
    pub prs: Vec<Pr>,
    #[serde(default)]
    pub not_measured: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub prs: u32,
    pub merged: u32,
    pub closed_unmerged: u32,
    pub open: u32,
    pub held_up: u32,
    pub held_up_rate: Option<f64>,
    pub settled: u32,
    pub held_up_rate_settled: Option<f64>,
    pub reverted: u32,
    pub fixed_up: u32,
    pub merged_not_green: u32,
    #[serde(default)]
    pub merged_without_ci: u32,
    pub green_first_try_rate: Option<f64>,
    pub median_hours_to_merge: Option<f64>,
    pub median_lines_changed: Option<f64>,
    pub ci_minutes: f64,
    pub ci_minutes_per_merged: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pr {
    pub repo: String,
    pub number: u32,
    pub title: String,
    pub url: String,
    pub agent: String,
    pub model: String,
    #[serde(default)]
    pub task: String,
    pub state: String,
    pub created_at: String,
    pub merged_at: Option<String>,
    pub hours_to_merge: Option<f64>,
    pub commits: u32,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    pub changed_files: Option<u32>,
    pub ci: String,
    pub ci_red_runs: u32,
    pub ci_minutes: f64,
    #[serde(default)]
    pub reverted_by: String,
    #[serde(default)]
    pub fixups: Vec<u32>,
    pub held_up: Option<bool>,
    pub settled: bool,
}

/// Printable text only, cut to `max` characters.
fn clean(s: &mut String, max: usize) {
    let t: String = s.chars().filter(|c| !c.is_control()).take(max).collect();
    *s = t;
}

fn one_of(v: &str, allowed: &[&str], what: &str) -> Result<(), String> {
    if allowed.contains(&v) {
        Ok(())
    } else {
        Err(format!("{what} must be one of {allowed:?}, got {v:?}"))
    }
}

fn rate(v: Option<f64>, what: &str) -> Result<(), String> {
    match v {
        Some(x) if !(0.0..=1.0).contains(&x) || x.is_nan() => {
            Err(format!("{what} must be between 0 and 1"))
        }
        _ => Ok(()),
    }
}

fn finite(v: Option<f64>, what: &str) -> Result<(), String> {
    match v {
        Some(x) if !x.is_finite() || x < 0.0 => Err(format!("{what} must be a positive number")),
        _ => Ok(()),
    }
}

impl Scoreboard {
    /// Checks shape and limits, and strips anything that could render badly.
    pub fn validate(&mut self) -> Result<(), String> {
        if self.schema != SCHEMA {
            return Err(format!("schema must be {SCHEMA:?}"));
        }
        DateTime::parse_from_rfc3339(&self.generated_at)
            .map_err(|_| "generated_at must be an RFC 3339 time".to_string())?;
        if self.prs.len() > MAX_PRS {
            return Err(format!("at most {MAX_PRS} PRs per scoreboard"));
        }
        if self.groups.len() + self.by_repo.len() > MAX_GROUPS {
            return Err(format!("at most {MAX_GROUPS} groups per scoreboard"));
        }
        clean(&mut self.org, 100);
        for r in self.repos.iter_mut().chain(self.skipped_repos.iter_mut()) {
            clean(r, 200);
        }
        self.repos.truncate(500);
        self.skipped_repos.truncate(500);
        self.not_measured.truncate(20);
        for n in &mut self.not_measured {
            clean(n, 400);
        }
        for g in self.groups.iter_mut().chain(self.by_repo.iter_mut()) {
            clean(&mut g.agent, 40);
            if let Some(m) = g.model.as_mut() {
                clean(m, 80);
            }
            if let Some(r) = g.repo.as_mut() {
                clean(r, 200);
            }
            for (v, w) in [
                (g.held_up_rate, "held_up_rate"),
                (g.held_up_rate_settled, "held_up_rate_settled"),
                (g.green_first_try_rate, "green_first_try_rate"),
            ] {
                rate(v, w)?;
            }
            for (v, w) in [
                (g.median_hours_to_merge, "median_hours_to_merge"),
                (g.median_lines_changed, "median_lines_changed"),
                (Some(g.ci_minutes), "ci_minutes"),
                (g.ci_minutes_per_merged, "ci_minutes_per_merged"),
            ] {
                finite(v, w)?;
            }
            if g.merged > g.prs || g.held_up > g.merged {
                return Err(format!("group {} has impossible counts", g.agent));
            }
        }
        for p in &mut self.prs {
            clean(&mut p.repo, 200);
            clean(&mut p.title, 200);
            clean(&mut p.agent, 40);
            clean(&mut p.model, 80);
            clean(&mut p.task, 100);
            clean(&mut p.reverted_by, 40);
            clean(&mut p.url, 300);
            // Links go to GitHub only.
            if !p.url.starts_with("https://github.com/") {
                p.url.clear();
            }
            one_of(&p.state, &["merged", "closed", "open"], "state")?;
            one_of(&p.ci, &["success", "failure", "pending", "none"], "ci")?;
            for t in [Some(&p.created_at), p.merged_at.as_ref()]
                .into_iter()
                .flatten()
            {
                DateTime::parse_from_rfc3339(t)
                    .map_err(|_| format!("PR {} has a bad time {t:?}", p.number))?;
            }
            finite(p.hours_to_merge, "hours_to_merge")?;
            finite(Some(p.ci_minutes), "ci_minutes")?;
            p.fixups.truncate(50);
        }
        Ok(())
    }
}

pub fn v1() -> Router<AppState> {
    Router::new().route("/agent-scores", post(ingest))
}

pub fn api() -> Router<AppState> {
    Router::new().route("/agents", get(latest))
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim().to_string())
        .filter(|t| !t.is_empty())
}

const TEN_MIN: StdDuration = StdDuration::from_secs(600);

/// `POST /v1/agent-scores`: a scoreboard from the configured repository's
/// `main` branch, scheduled or run by hand, proven by GitHub OIDC.
pub async fn ingest(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<(StatusCode, Json<Value>)> {
    let ip = auth::client_ip(&headers, Some(peer.ip()), state.config.trust_proxy)
        .map(|i| i.to_string())
        .unwrap_or_default();
    let fail_key = format!("agents-authfail:{ip}");
    if !state
        .ingest_limiter
        .allow(&format!("agents-ip:{ip}"), 30, TEN_MIN)
        || state.ingest_limiter.count(&fail_key, TEN_MIN) >= 10
    {
        return Err(AppError::TooManyRequests);
    }
    let denied = |e: AppError| {
        state.ingest_limiter.allow(&fail_key, usize::MAX, TEN_MIN);
        e
    };
    let Some(repo) = state.config.health.agent_scores_repo.clone() else {
        return Err(AppError::Unavailable(
            "The agent scoreboard isn't set up here. Set AGENT_SCORES_REPOSITORY.".into(),
        ));
    };
    if body.len() > MAX_BYTES {
        return Err(AppError::bad("The scoreboard is over 1 MB."));
    }
    let token = bearer(&headers).ok_or_else(|| {
        denied(AppError::Auth(
            "Send the scoreboard with Authorization: Bearer <GitHub Actions OIDC token>.".into(),
        ))
    })?;
    let claims = state
        .oidc
        .verify(&state.http, &token)
        .await
        .map_err(|m| denied(AppError::Auth(m)))?;
    if !claims.repository.eq_ignore_ascii_case(&repo) {
        return Err(denied(AppError::Denied(format!(
            "Only {repo} can send the agent scoreboard."
        ))));
    }
    let owners = &state.config.health.github_owners;
    if !owners.is_empty()
        && !owners
            .iter()
            .any(|o| o.eq_ignore_ascii_case(&claims.repository_owner))
    {
        return Err(denied(AppError::Denied(format!(
            "Scoreboards from {} aren't accepted here.",
            claims.repository_owner
        ))));
    }
    // A pull request could change the scoring code; only main publishes.
    if claims.git_ref != "refs/heads/main" || !EVENTS.contains(&claims.event_name.as_str()) {
        return Err(denied(AppError::Denied(
            "Only the scheduled or manual run on main can send the scoreboard.".into(),
        )));
    }
    let mut board: Scoreboard = serde_json::from_slice(&body)
        .map_err(|e| AppError::bad(format!("The scoreboard isn't valid: {e}")))?;
    board.validate().map_err(AppError::bad)?;
    let t = Utc::now();
    let generated = DateTime::parse_from_rfc3339(&board.generated_at)
        .map(|g| g.with_timezone(&Utc))
        .unwrap_or(t);
    if (t - generated).abs() > Duration::hours(24) {
        return Err(AppError::bad(
            "generated_at is more than a day from the server's clock.",
        ));
    }
    let stored = serde_json::to_string(&board).map_err(|e| AppError::internal(e.to_string()))?;
    let (src, run, jti, at, gen_at) = (
        claims.repository.clone(),
        claims.run_id.clone(),
        claims.jti.clone(),
        ts(t),
        ts(generated),
    );
    let id = state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            // One token, one upload: a stolen token can't be replayed.
            let seen: Option<i64> = tx
                .query_row(
                    "SELECT id FROM agent_score_snapshots WHERE jti = ?1",
                    [&jti],
                    |r| r.get(0),
                )
                .optional()?;
            if seen.is_some() {
                return Err(AppError::Conflict(
                    "This token was already used. Each upload needs a new token.".into(),
                ));
            }
            tx.execute(
                "INSERT INTO agent_score_snapshots (received_at, generated_at, source_repo, run_id, jti, body)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![at, gen_at, src, run, jti, stored],
            )?;
            let id = tx.last_insert_rowid();
            tx.execute(
                "DELETE FROM agent_score_snapshots WHERE id NOT IN
                 (SELECT id FROM agent_score_snapshots ORDER BY id DESC LIMIT ?1)",
                [KEEP],
            )?;
            tx.commit()?;
            Ok(id)
        })
        .await
        .map_err(denied_if_conflict(&state, &fail_key))?;
    Ok((StatusCode::CREATED, Json(json!({ "ok": true, "id": id }))))
}

fn denied_if_conflict<'a>(
    state: &'a AppState,
    fail_key: &'a str,
) -> impl Fn(AppError) -> AppError + 'a {
    move |e| {
        if matches!(e, AppError::Conflict(_)) {
            state.ingest_limiter.allow(fail_key, usize::MAX, TEN_MIN);
        }
        e
    }
}

/// `GET /api/agents`: the newest scoreboard, for anyone signed in. It holds
/// only public GitHub facts, so no team or role filtering applies.
pub async fn latest(State(state): State<AppState>, _user: CurrentUser) -> AppResult<Json<Value>> {
    let configured = state.config.health.agent_scores_repo.is_some();
    let row = state
        .db
        .call(|c| {
            Ok(c.query_row(
                "SELECT received_at, source_repo, body FROM agent_score_snapshots ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
            )
            .optional()?)
        })
        .await?;
    let Some((received_at, source, body)) = row else {
        return Ok(Json(
            json!({ "configured": configured, "received_at": null, "source": null, "scoreboard": null }),
        ));
    };
    let board: Value =
        serde_json::from_str(&body).map_err(|e| AppError::internal(e.to_string()))?;
    Ok(Json(json!({
        "configured": configured,
        "received_at": received_at,
        "source": source,
        "scoreboard": board,
    })))
}

/// Store a scoreboard without a token: demo data and tests.
pub fn store_unverified(
    c: &rusqlite::Connection,
    board: &Scoreboard,
    at: DateTime<Utc>,
) -> AppResult<()> {
    let body = serde_json::to_string(board).map_err(|e| AppError::internal(e.to_string()))?;
    c.execute(
        "INSERT INTO agent_score_snapshots (received_at, generated_at, source_repo, run_id, jti, body)
         VALUES (?1, ?1, 'demo', 'demo', ?2, ?3)",
        params![ts(at), format!("demo-{}", at.timestamp_nanos_opt().unwrap_or(0)), body],
    )?;
    Ok(())
}

/// Made-up scoreboard for `seed-demo`: three agents on two repositories.
pub fn demo(now: DateTime<Utc>) -> Scoreboard {
    let setups = [
        ("claude-code", "Claude Opus 5.5"),
        ("claude-code", "Claude Fable 5.2"),
        ("codex", "gpt-5.5-codex"),
        ("human", ""),
    ];
    let titles = [
        "Fixed timestep loop with interpolation",
        "Asset import: refuse files over the size budget",
        "Speed up path search on large grids",
        "Save files keep working after a format change",
        "Input buffering for jumps",
        "Audio mixer: duck music under dialogue",
        "Editor: undo for terrain painting",
        "CI: run the slow tests only on main",
    ];
    let mut prs = Vec::new();
    for i in 0..30u32 {
        let (agent, model) = setups[[0, 0, 1, 0, 2, 0, 3][i as usize % 7]];
        let repo = if i % 3 == 0 {
            "ROMAGroup/Tools"
        } else {
            "ROMAGroup/Engine"
        };
        let created = now - Duration::hours(i64::from(i) * 19 + 3);
        let state = match i % 11 {
            4 => "closed",
            0 => "open",
            _ => "merged",
        };
        let merged = state == "merged";
        let h = 0.2 + f64::from(i % 5) * 0.7;
        let red = if i % 6 == 1 { 1 } else { 0 };
        let reverted = merged && i == 9;
        let fixups = if merged && (i == 5 || i == 16) {
            vec![i + 100]
        } else {
            vec![]
        };
        let ci = if state == "open" {
            "pending"
        } else if i == 23 {
            "failure"
        } else {
            "success"
        };
        let held = merged.then_some(ci == "success" && !reverted && fixups.is_empty());
        prs.push(Pr {
            repo: repo.into(),
            number: 100 - i,
            title: titles[i as usize % titles.len()].into(),
            url: format!("https://github.com/{repo}/pull/{}", 100 - i),
            agent: agent.into(),
            model: model.into(),
            task: String::new(),
            state: state.into(),
            created_at: ts(created),
            merged_at: merged.then(|| ts(created + Duration::minutes((h * 60.0) as i64))),
            hours_to_merge: merged.then_some(h),
            commits: 1 + i % 3,
            additions: Some(20 + i * 13 % 300),
            deletions: Some(3 + i * 7 % 90),
            changed_files: Some(1 + i % 6),
            ci: ci.into(),
            ci_red_runs: red,
            ci_minutes: 2.5 + f64::from(i % 4) * 1.5,
            reverted_by: if reverted {
                "3f9c2a7d1b44".into()
            } else {
                String::new()
            },
            fixups,
            held_up: held,
            settled: merged && i >= 18,
        });
    }
    let groups = aggregate(&prs, |p| (None, p.agent.clone(), Some(p.model.clone())));
    let by_repo = aggregate(&prs, |p| (Some(p.repo.clone()), p.agent.clone(), None));
    Scoreboard {
        schema: SCHEMA.into(),
        generated_at: ts(now),
        org: "ROMAGroup".into(),
        window_days: 90,
        repos: vec!["ROMAGroup/Engine".into(), "ROMAGroup/Tools".into()],
        skipped_repos: vec![],
        settle_days: 14,
        groups,
        by_repo,
        prs,
        not_measured: vec![
            "Token or dollar cost per PR: agents don't record it in the PR.".into(),
            "The prompt itself: GitHub doesn't have it.".into(),
        ],
    }
}

type Key = (Option<String>, String, Option<String>);

/// Demo-only roll-up, the same rules as AgentEvals' `aggregate`.
fn aggregate(prs: &[Pr], key: impl Fn(&Pr) -> Key) -> Vec<Group> {
    let mut map: std::collections::BTreeMap<Key, Vec<&Pr>> = Default::default();
    for p in prs {
        map.entry(key(p)).or_default().push(p);
    }
    let rate =
        |n: usize, d: usize| (d > 0).then(|| (n as f64 / d as f64 * 1000.0).round() / 1000.0);
    let median = |mut v: Vec<f64>| {
        v.sort_by(|a, b| a.total_cmp(b));
        (!v.is_empty()).then(|| {
            let m = v.len() / 2;
            if v.len() % 2 == 1 {
                v[m]
            } else {
                (v[m - 1] + v[m]) / 2.0
            }
        })
    };
    map.into_iter()
        .map(|((repo, agent, model), g)| {
            let merged: Vec<&&Pr> = g.iter().filter(|p| p.state == "merged").collect();
            let settled: Vec<&&&Pr> = merged.iter().filter(|p| p.settled).collect();
            let held = merged.iter().filter(|p| p.held_up == Some(true)).count();
            let ci: f64 = g.iter().map(|p| p.ci_minutes).sum();
            Group {
                repo,
                agent,
                model,
                prs: g.len() as u32,
                merged: merged.len() as u32,
                closed_unmerged: g.iter().filter(|p| p.state == "closed").count() as u32,
                open: g.iter().filter(|p| p.state == "open").count() as u32,
                held_up: held as u32,
                held_up_rate: rate(held, merged.len()),
                settled: settled.len() as u32,
                held_up_rate_settled: rate(
                    settled.iter().filter(|p| p.held_up == Some(true)).count(),
                    settled.len(),
                ),
                reverted: merged.iter().filter(|p| !p.reverted_by.is_empty()).count() as u32,
                fixed_up: merged.iter().filter(|p| !p.fixups.is_empty()).count() as u32,
                merged_not_green: merged
                    .iter()
                    .filter(|p| p.ci != "success" && p.ci != "none")
                    .count() as u32,
                merged_without_ci: merged.iter().filter(|p| p.ci == "none").count() as u32,
                green_first_try_rate: rate(
                    merged.iter().filter(|p| p.ci_red_runs == 0).count(),
                    merged.len(),
                ),
                median_hours_to_merge: median(
                    merged.iter().filter_map(|p| p.hours_to_merge).collect(),
                ),
                median_lines_changed: median(
                    merged
                        .iter()
                        .map(|p| f64::from(p.additions.unwrap_or(0) + p.deletions.unwrap_or(0)))
                        .collect(),
                ),
                ci_minutes: (ci * 10.0).round() / 10.0,
                ci_minutes_per_merged: (!merged.is_empty())
                    .then(|| (ci / merged.len() as f64 * 10.0).round() / 10.0),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn sample() -> Value {
        json!({
            "schema": SCHEMA, "generated_at": "2026-12-12T06:00:00Z", "org": "Example",
            "window_days": 90, "repos": ["Example/Engine"], "settle_days": 14,
            "groups": [{ "agent": "claude-code", "model": "Claude Opus 5.5", "prs": 2, "merged": 1,
                "closed_unmerged": 0, "open": 1, "held_up": 1, "held_up_rate": 1.0, "settled": 0,
                "held_up_rate_settled": null, "reverted": 0, "fixed_up": 0, "merged_not_green": 0,
                "green_first_try_rate": 1.0, "median_hours_to_merge": 0.5,
                "median_lines_changed": 40.0, "ci_minutes": 3.0, "ci_minutes_per_merged": 3.0 }],
            "prs": [{ "repo": "Example/Engine", "number": 1, "title": "Add\u{0007} a thing",
                "url": "javascript:alert(1)", "agent": "claude-code", "model": "Claude Opus 5.5",
                "state": "merged", "created_at": "2026-12-11T10:00:00Z",
                "merged_at": "2026-12-11T10:30:00Z", "hours_to_merge": 0.5, "commits": 1,
                "additions": 30, "deletions": 10, "changed_files": 2, "ci": "success",
                "ci_red_runs": 0, "ci_minutes": 3.0, "held_up": true, "settled": false }],
        })
    }

    #[test]
    fn demo_is_valid() {
        let mut b = demo(Utc::now());
        b.validate().unwrap();
        assert_eq!(b.prs.len(), 30);
        let total: u32 = b.groups.iter().map(|g| g.prs).sum();
        assert_eq!(total, 30);
    }

    #[test]
    fn validate_cleans_and_limits() {
        let mut b: Scoreboard = serde_json::from_value(sample()).unwrap();
        b.validate().unwrap();
        assert_eq!(b.prs[0].title, "Add a thing");
        assert_eq!(b.prs[0].url, "", "non-GitHub links are dropped");
    }

    #[test]
    fn validate_refuses_bad_values() {
        let cases: [(&str, Value); 5] = [
            ("/schema", json!("other/1")),
            ("/prs/0/state", json!("weird")),
            ("/prs/0/ci", json!("green")),
            ("/groups/0/held_up_rate", json!(1.5)),
            ("/groups/0/held_up", json!(5)),
        ];
        for (path, v) in cases {
            let mut s = sample();
            *s.pointer_mut(path).unwrap() = v;
            let mut b: Scoreboard = serde_json::from_value(s).unwrap();
            assert!(b.validate().is_err(), "{path} should be refused");
        }
    }
}
