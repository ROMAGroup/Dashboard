//! Database side of software health: projects, storing reports, loading the
//! commits the engine evaluates, timeline events and retention.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use health_report::Report;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::engine::{self, BenchData, CommitData, Evaluation, RunData, Status, SuiteData};
use super::policy::Policy;
use crate::db::ts;
use crate::error::{AppError, AppResult};
use crate::model::Visibility;

/// How many recent commits on a branch the engine looks at.
pub const WINDOW: usize = 60;

#[derive(Clone, Debug, Serialize)]
pub struct Project {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub repo: String,
    #[serde(skip)]
    pub repo_id: Option<String>,
    pub default_branch: String,
    pub visibility: Visibility,
    pub team_id: Option<i64>,
    #[serde(skip)]
    pub policy: Policy,
    #[serde(skip)]
    pub badge_key: Option<String>,
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl Project {
    /// The branch whose newest commit is the project's status.
    pub fn branch(&self) -> String {
        self.policy
            .branch
            .clone()
            .unwrap_or_else(|| self.default_branch.clone())
    }
    pub fn is_public(&self) -> bool {
        self.visibility == Visibility::Public
    }
}

const PROJECT_COLS: &str = "id, slug, name, description, repo, repo_id, default_branch, visibility, team_id, policy, badge_key, archived_at, created_at, updated_at";

fn project_row(r: &rusqlite::Row) -> rusqlite::Result<Project> {
    let policy: String = r.get(9)?;
    Ok(Project {
        id: r.get(0)?,
        slug: r.get(1)?,
        name: r.get(2)?,
        description: r.get(3)?,
        repo: r.get(4)?,
        repo_id: r.get(5)?,
        default_branch: r.get(6)?,
        visibility: r.get(7)?,
        team_id: r.get(8)?,
        // A stored policy was validated when saved; fall back to defaults
        // rather than failing reads if the schema ever moves on.
        policy: Policy::parse(&policy).unwrap_or_default(),
        badge_key: r.get(10)?,
        archived: r.get::<_, Option<String>>(11)?.is_some(),
        created_at: r.get(12)?,
        updated_at: r.get(13)?,
    })
}

pub fn project_by_slug(conn: &Connection, slug: &str) -> AppResult<Option<Project>> {
    Ok(conn
        .query_row(
            &format!("SELECT {PROJECT_COLS} FROM projects WHERE slug = ?1"),
            [slug],
            project_row,
        )
        .optional()?)
}

pub fn all_projects(conn: &Connection) -> AppResult<Vec<Project>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {PROJECT_COLS} FROM projects ORDER BY name COLLATE NOCASE"
    ))?;
    let rows = stmt
        .query_map([], project_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn parse_ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_default()
}

// ---------- loading for the engine ----------

struct RunRow {
    data: RunData,
    commit_id: i64,
}

fn run_from_row(r: &rusqlite::Row) -> rusqlite::Result<RunRow> {
    let sec: [Option<i64>; 4] = [r.get(16)?, r.get(17)?, r.get(18)?, r.get(19)?];
    let received: String = r.get(6)?;
    Ok(RunRow {
        commit_id: r.get(1)?,
        data: RunData {
            id: r.get(0)?,
            check: r.get(2)?,
            ci_run: r.get(21)?,
            attempt: r.get(3)?,
            conclusion: r.get(4)?,
            verified: r.get(5)?,
            received_at: parse_ts(&received),
            duration_ms: r.get::<_, Option<i64>>(7)?.map(|v| v as u64),
            tests_total: r.get::<_, i64>(8)? as u64,
            tests_passed: r.get::<_, i64>(9)? as u64,
            tests_failed: r.get::<_, i64>(10)? as u64,
            tests_skipped: r.get::<_, i64>(11)? as u64,
            tests_flaky: r.get::<_, i64>(12)? as u64,
            coverage_lines: r.get(13)?,
            coverage_branches: r.get(14)?,
            errors: 0,
            warnings: r.get::<_, i64>(15)? as u64,
            security: sec[0].map(|c| {
                [
                    c as u64,
                    sec[1].unwrap_or(0) as u64,
                    sec[2].unwrap_or(0) as u64,
                    sec[3].unwrap_or(0) as u64,
                ]
            }),
            suites: vec![],
            benchmarks: vec![],
        },
    })
}

const RUN_COLS: &str = "r.id, r.commit_id, r.check_name, r.run_attempt, r.conclusion, r.verified, r.received_at, r.duration_ms, r.tests_total, r.tests_passed, r.tests_failed, r.tests_skipped, r.tests_flaky, r.coverage_lines, r.coverage_branches, r.warnings, r.sec_critical, r.sec_high, r.sec_medium, r.sec_low, r.errors, r.provider || '/' || r.run_id";

/// The newest `limit` commits with reports on `branch`, newest first, each
/// with every run on that branch.
pub fn load_commits(
    conn: &Connection,
    project_id: i64,
    branch: &str,
    limit: usize,
) -> AppResult<Vec<CommitData>> {
    let mut stmt = conn.prepare(
        "SELECT c.id, c.sha, c.title, c.order_at, c.first_seen_at FROM commits c
         WHERE c.project_id = ?1
           AND EXISTS (SELECT 1 FROM runs r WHERE r.commit_id = c.id AND r.branch = ?2)
         ORDER BY c.order_at DESC, c.first_seen_at DESC, c.id DESC
         LIMIT ?3",
    )?;
    let commits: Vec<(i64, CommitData)> = stmt
        .query_map(params![project_id, branch, limit as i64], |r| {
            let order: String = r.get(3)?;
            let first: String = r.get(4)?;
            Ok((
                r.get(0)?,
                CommitData {
                    sha: r.get(1)?,
                    title: r.get(2)?,
                    order_at: parse_ts(&order),
                    first_seen: parse_ts(&first),
                    runs: vec![],
                },
            ))
        })?
        .collect::<Result<_, _>>()?;
    if commits.is_empty() {
        return Ok(vec![]);
    }
    let ids: Vec<String> = commits.iter().map(|(id, _)| id.to_string()).collect();
    let id_list = ids.join(",");
    // Ids are integers from the database, so inlining them is safe.
    let mut stmt = conn.prepare(&format!(
        "SELECT {RUN_COLS} FROM runs r WHERE r.commit_id IN ({id_list}) AND r.branch = ?1"
    ))?;
    let mut runs: Vec<RunRow> = stmt
        .query_map([branch], |r| {
            let mut row = run_from_row(r)?;
            row.data.errors = r.get::<_, i64>(20)? as u64;
            Ok(row)
        })?
        .collect::<Result<_, _>>()?;
    attach_details(conn, runs.iter_mut().map(|r| &mut r.data).collect())?;
    let mut by_commit: HashMap<i64, Vec<RunData>> = HashMap::new();
    for r in runs {
        by_commit.entry(r.commit_id).or_default().push(r.data);
    }
    Ok(commits
        .into_iter()
        .map(|(id, mut c)| {
            c.runs = by_commit.remove(&id).unwrap_or_default();
            c
        })
        .collect())
}

fn attach_details(conn: &Connection, mut runs: Vec<&mut RunData>) -> AppResult<()> {
    if runs.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = runs.iter().map(|r| r.id.to_string()).collect();
    let id_list = ids.join(",");
    let mut suites: HashMap<i64, Vec<SuiteData>> = HashMap::new();
    let mut stmt = conn.prepare(&format!(
        "SELECT run_id, name, grp, failed FROM run_suites WHERE run_id IN ({id_list})"
    ))?;
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            SuiteData {
                name: r.get(1)?,
                group: r.get(2)?,
                failed: r.get::<_, i64>(3)? as u64,
            },
        ))
    })? {
        let (id, s) = row?;
        suites.entry(id).or_default().push(s);
    }
    let mut benches: HashMap<i64, Vec<BenchData>> = HashMap::new();
    let mut stmt = conn.prepare(&format!(
        "SELECT run_id, name, value, unit, lower_is_better FROM run_benchmarks WHERE run_id IN ({id_list})"
    ))?;
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            BenchData {
                name: r.get(1)?,
                value: r.get(2)?,
                unit: r.get(3)?,
                lower_is_better: r.get(4)?,
            },
        ))
    })? {
        let (id, b) = row?;
        benches.entry(id).or_default().push(b);
    }
    for r in runs.iter_mut() {
        r.suites = suites.remove(&r.id).unwrap_or_default();
        r.benchmarks = benches.remove(&r.id).unwrap_or_default();
    }
    Ok(())
}

/// The project's status now.
pub fn evaluate(conn: &Connection, p: &Project, now: DateTime<Utc>) -> AppResult<Evaluation> {
    let commits = load_commits(conn, p.id, &p.branch(), WINDOW)?;
    Ok(engine::evaluate_branch(&p.policy, &commits, now))
}

// ---------- ingest ----------

pub enum Auth {
    /// GitHub proved repository, commit, ref and run.
    Oidc {
        actor: String,
        jti: String,
        expires_at: DateTime<Utc>,
    },
    /// A project token holder sent it.
    Token { token_id: i64 },
}

pub struct Stored {
    pub run_id: i64,
    pub created: bool,
}

pub fn idem_key(r: &Report) -> String {
    format!(
        "{}:{}:{}:{}",
        r.run.provider, r.run.id, r.run.attempt, r.check
    )
}

/// Identity of a report's content. When it was generated and by which
/// uploader version don't count, so re-sending the same results is a no-op.
pub fn report_hash(r: &Report) -> String {
    let mut r = r.clone();
    r.generated_at = None;
    r.tool = None;
    let json = serde_json::to_string(&r).unwrap_or_default();
    hex::encode(Sha256::digest(json.as_bytes()))
}

/// Stores a sanitized, validated, authenticated report and updates the
/// project's timeline. Sending the same report again returns the stored run;
/// a different report under the same run, attempt and check is refused.
pub fn store_report(
    conn: &mut Connection,
    p: &Project,
    report: &Report,
    auth: &Auth,
    now: DateTime<Utc>,
) -> AppResult<Stored> {
    store_within(conn, p, report, auth, now, None)
}

/// `store_report`, unless the project's reports pass `daily_max` bytes today.
pub fn store_within(
    conn: &mut Connection,
    p: &Project,
    report: &Report,
    auth: &Auth,
    now: DateTime<Utc>,
    daily_max: Option<i64>,
) -> AppResult<Stored> {
    let key = idem_key(report);
    let hash = report_hash(report);
    let tx = conn.transaction()?;

    if let Auth::Oidc {
        jti, expires_at, ..
    } = auth
    {
        let used: Option<String> = tx
            .query_row(
                "SELECT idem_key FROM oidc_replay WHERE jti = ?1",
                [jti],
                |r| r.get(0),
            )
            .optional()?;
        match used {
            Some(k) if k != key => {
                return Err(AppError::Conflict(
                    "This token was already used for another report. Request a new token for each upload."
                        .into(),
                ));
            }
            Some(_) => {}
            None => {
                tx.execute(
                    "INSERT INTO oidc_replay (jti, idem_key, expires_at) VALUES (?1, ?2, ?3)",
                    params![jti, key, ts(*expires_at)],
                )?;
            }
        }
    }

    let existing: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, report_hash FROM runs WHERE project_id = ?1 AND idem_key = ?2",
            params![p.id, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((id, h)) = existing {
        if h == hash {
            tx.commit()?;
            return Ok(Stored {
                run_id: id,
                created: false,
            });
        }
        return Err(AppError::Conflict(
            "A different report for this run, attempt and check was already received. Reports can't be changed; re-run the job to send a new attempt."
                .into(),
        ));
    }

    let json = serde_json::to_string(report)?;
    if let Some(max) = daily_max {
        count_usage(&tx, p, now, json.len() as i64, max)?;
    }
    let branch = p.branch();
    let tracked = report.commit.branch == branch;
    let before = if tracked {
        Some(engine::evaluate_branch(
            &p.policy,
            &load_commits(&tx, p.id, &branch, WINDOW)?,
            now,
        ))
    } else {
        None
    };
    let first_report: bool = !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id = ?1)",
        [p.id],
        |r| r.get(0),
    )?;

    // Commit, ordered by its committer date but never later than now, so a
    // wrong clock can't pin a commit as the newest forever.
    let order_at = report
        .commit
        .committed_at
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc).min(now))
        .unwrap_or(now);
    tx.execute(
        "INSERT INTO commits (project_id, sha, order_at, title, author, first_seen_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (project_id, sha) DO UPDATE SET
           title = CASE WHEN commits.title = '' THEN excluded.title ELSE commits.title END,
           author = CASE WHEN commits.author = '' THEN excluded.author ELSE commits.author END",
        params![
            p.id,
            report.commit.sha,
            ts(order_at),
            report.commit.title.clone().unwrap_or_default(),
            report.commit.author.clone().unwrap_or_default(),
            ts(now)
        ],
    )?;
    let commit_id: i64 = tx.query_row(
        "SELECT id FROM commits WHERE project_id = ?1 AND sha = ?2",
        params![p.id, report.commit.sha],
        |r| r.get(0),
    )?;

    let sec = |f: fn(&health_report::SecurityScan) -> u32| -> Option<i64> {
        (!report.security.is_empty()).then(|| report.security.iter().map(|s| f(s) as i64).sum())
    };
    let (verified, method, actor) = match auth {
        Auth::Oidc { actor, .. } => (true, "oidc", actor.as_str()),
        Auth::Token { .. } => (false, "token", ""),
    };
    let diag = report.diagnostics.clone().unwrap_or_default();
    tx.execute(
        "INSERT INTO runs (project_id, commit_id, idem_key, report_hash, check_name, branch, event, provider,
            workflow, job, run_id, run_attempt, run_url, runner, conclusion, started_at, finished_at, duration_ms,
            tests_total, tests_passed, tests_failed, tests_skipped, tests_flaky, coverage_lines, coverage_branches,
            errors, warnings, sec_critical, sec_high, sec_medium, sec_low, auth, verified, actor, received_at, report)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21,
            ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36)",
        params![
            p.id,
            commit_id,
            key,
            hash,
            report.check,
            report.commit.branch,
            report.run.event,
            report.run.provider,
            report.run.workflow,
            report.run.job,
            report.run.id,
            report.run.attempt,
            report.run.url,
            report.run.runner,
            report.conclusion.as_str(),
            report.started_at,
            report.finished_at,
            report.duration_ms.map(|d| d as i64),
            report.tests_total() as i64,
            report.tests_passed() as i64,
            report.tests_failed() as i64,
            report.tests_skipped() as i64,
            report.flaky_count() as i64,
            report.coverage.as_ref().map(|c| c.lines),
            report.coverage.as_ref().and_then(|c| c.branches),
            diag.errors,
            diag.warnings,
            sec(|s| s.critical),
            sec(|s| s.high),
            sec(|s| s.medium),
            sec(|s| s.low),
            method,
            verified,
            actor,
            ts(now),
            json,
        ],
    )?;
    let run_id = tx.last_insert_rowid();

    let known_suites: HashSet<String> = if first_report {
        HashSet::new()
    } else {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT s.name FROM run_suites s JOIN runs r ON r.id = s.run_id WHERE r.project_id = ?1",
        )?;
        stmt.query_map([p.id], |r| r.get(0))?
            .collect::<Result<_, _>>()?
    };
    for s in &report.suites {
        tx.execute(
            "INSERT INTO run_suites (run_id, name, grp, tests, passed, failed, skipped, duration_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                run_id,
                s.name,
                s.group.clone().unwrap_or_default(),
                s.tests as i64,
                s.passed as i64,
                s.failed as i64,
                s.skipped as i64,
                s.duration_ms.map(|d| d as i64)
            ],
        )?;
    }
    for b in &report.benchmarks {
        tx.execute(
            "INSERT INTO run_benchmarks (run_id, name, value, unit, lower_is_better) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![run_id, b.name, b.value, b.unit, b.lower_is_better],
        )?;
    }

    let mut events = Events::new(p.id, &report.commit.branch, &report.commit.sha, run_id, now);
    track_flaky(&tx, p, report, commit_id, run_id, now, &mut events)?;

    if tracked {
        let commits = load_commits(&tx, p.id, &branch, WINDOW)?;
        let after = engine::evaluate_branch(&p.policy, &commits, now);
        let newest = commits.first().is_some_and(|c| c.sha == report.commit.sha);
        if first_report {
            let suites: Vec<&str> = report.suites.iter().map(|s| s.name.as_str()).collect();
            events.push(
                "first_report",
                format!("First report: {}", report.check),
                json!({ "check": report.check, "suites": suites, "tests": report.tests_total() }),
            );
        } else {
            let new: Vec<&str> = report
                .suites
                .iter()
                .map(|s| s.name.as_str())
                .filter(|n| !known_suites.contains(*n))
                .collect();
            if !new.is_empty() {
                events.push(
                    "suites_added",
                    if new.len() == 1 {
                        format!("New suite: {}", new[0])
                    } else {
                        format!("{} new suites", new.len())
                    },
                    json!({ "check": report.check, "suites": new }),
                );
            }
        }
        if newest {
            metric_events(&commits, &p.policy, report, &mut events);
        }
        status_events(&tx, p, before.as_ref(), &after, &mut events)?;
        let conclusive = match after.status {
            Status::Pending | Status::Stale => after.conclusive_status.unwrap_or(after.status),
            s => s,
        };
        if conclusive != Status::Pending {
            tx.execute(
                "INSERT INTO branch_state (project_id, branch, status, commit_sha, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (project_id, branch) DO UPDATE SET status = excluded.status,
                   commit_sha = excluded.commit_sha, updated_at = excluded.updated_at",
                params![
                    p.id,
                    branch,
                    conclusive.as_str(),
                    after.commit.as_ref().map(|c| c.sha.clone()),
                    ts(now)
                ],
            )?;
        }
    }
    events.write(&tx)?;
    if let Auth::Token { token_id } = auth {
        tx.execute(
            "UPDATE project_tokens SET last_used_at = ?1 WHERE id = ?2",
            params![ts(now), token_id],
        )?;
    }
    tx.commit()?;
    Ok(Stored {
        run_id,
        created: true,
    })
}

struct Events<'a> {
    project_id: i64,
    branch: &'a str,
    sha: &'a str,
    run_id: i64,
    at: DateTime<Utc>,
    list: Vec<(&'static str, String, Value)>,
}

impl<'a> Events<'a> {
    fn new(project_id: i64, branch: &'a str, sha: &'a str, run_id: i64, at: DateTime<Utc>) -> Self {
        Events {
            project_id,
            branch,
            sha,
            run_id,
            at,
            list: vec![],
        }
    }
    fn push(&mut self, kind: &'static str, title: String, detail: Value) {
        self.list.push((kind, title, detail));
    }
    fn write(self, conn: &Connection) -> AppResult<()> {
        for (kind, title, detail) in self.list {
            conn.execute(
                "INSERT INTO health_events (project_id, at, kind, branch, commit_sha, run_id, title, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    self.project_id,
                    ts(self.at),
                    kind,
                    self.branch,
                    self.sha,
                    self.run_id,
                    title,
                    detail.to_string()
                ],
            )?;
        }
        Ok(())
    }
}

fn status_events(
    conn: &Connection,
    p: &Project,
    before: Option<&Evaluation>,
    after: &Evaluation,
    events: &mut Events,
) -> AppResult<()> {
    let prev: Option<Status> = conn
        .query_row(
            "SELECT status FROM branch_state WHERE project_id = ?1 AND branch = ?2",
            params![p.id, p.branch()],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(|s| Status::parse(&s));
    let now_status = match after.status {
        Status::Pending | Status::Stale => after.conclusive_status,
        s => Some(s),
    };
    let Some(now_status) = now_status else {
        return Ok(());
    };
    let was_failing = prev == Some(Status::Failing);
    let headline = after
        .reasons
        .first()
        .map(|r| r.message.clone())
        .unwrap_or_default();
    if now_status == Status::Failing && !was_failing {
        let by = after
            .introduced_by
            .clone()
            .or(after.commit.as_ref().map(|c| c.sha.clone()));
        events.push(
            "regression",
            "Health regressed to failing".into(),
            json!({ "introduced_by": by, "reason": headline, "from": prev.map(|s| s.as_str()) }),
        );
    } else if was_failing && now_status.is_ok() {
        events.push(
            "recovered",
            format!("Recovered: {}", now_status.as_str()),
            json!({ "status": now_status.as_str() }),
        );
    }
    if now_status == Status::Passing {
        let had: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM health_events WHERE project_id = ?1 AND kind = 'first_passing')",
            [p.id],
            |r| r.get(0),
        )?;
        if !had {
            events.push(
                "first_passing",
                "Fully testable: every required check passed".into(),
                json!({ "checks": after.checks.iter().map(|c| c.name.clone()).collect::<Vec<_>>() }),
            );
        }
    }
    let _ = before;
    Ok(())
}

/// Coverage, build time, benchmark and security changes against the previous
/// commit on the branch. Only for the newest commit, so late reports for old
/// commits don't add confusing history.
fn metric_events(commits: &[CommitData], policy: &Policy, report: &Report, events: &mut Events) {
    let check = report.check.as_str();
    let prev: Vec<&RunData> = commits
        .iter()
        .skip(1)
        .filter_map(|c| {
            engine::deciding_run(
                c.runs
                    .iter()
                    .filter(|r| r.check == check && r.conclusion != "cancelled"),
            )
        })
        .take(6)
        .collect();
    let Some(last) = prev.first() else { return };

    if let (Some(now), Some(before)) = (
        report.coverage.as_ref().map(|c| c.lines),
        last.coverage_lines,
    ) && (now - before).abs() >= 5.0
    {
        events.push(
            "coverage_change",
            format!(
                "Coverage {} {:.1} points to {now:.1}%",
                if now > before { "rose" } else { "fell" },
                (now - before).abs()
            ),
            json!({ "check": check, "from": before, "to": now }),
        );
    }

    let durations: Vec<f64> = prev
        .iter()
        .filter_map(|r| r.duration_ms.map(|d| d as f64))
        .collect();
    if let Some(d) = report.duration_ms
        && durations.len() >= 3
        && let Some(median) = level_shift(&durations, d as f64, |base, v| {
            (v - base).abs() >= 30_000.0 && (v - base).abs() / base >= 0.25
        })
    {
        let d = d as f64;
        events.push(
            "duration_change",
            format!(
                "{check} got {} ({} → {})",
                if d > median { "slower" } else { "faster" },
                fmt_duration(median),
                fmt_duration(d)
            ),
            json!({ "check": check, "from_ms": median.round() as i64, "to_ms": d as i64 }),
        );
    }

    let threshold = policy
        .benchmarks
        .max_regression_pct
        .unwrap_or(10.0)
        .max(5.0);
    for b in &report.benchmarks {
        let base: Vec<f64> = prev
            .iter()
            .filter_map(|r| {
                r.benchmarks
                    .iter()
                    .find(|x| x.name == b.name)
                    .map(|x| x.value)
            })
            .collect();
        let Some(median) = level_shift(&base, b.value, |base, v| {
            ((v - base) / base * 100.0).abs() >= threshold
        }) else {
            continue;
        };
        let change = (b.value - median) / median * 100.0;
        let better = if b.lower_is_better {
            change < 0.0
        } else {
            change > 0.0
        };
        events.push(
            "performance_change",
            format!(
                "{} {} {:.0}%",
                b.name,
                if better { "improved" } else { "regressed" },
                change.abs()
            ),
            json!({ "check": check, "benchmark": b.name, "from": median, "to": b.value, "unit": b.unit, "better": better }),
        );
    }

    if !report.security.is_empty() {
        let crit: u64 = report.security.iter().map(|s| u64::from(s.critical)).sum();
        let high: u64 = report.security.iter().map(|s| u64::from(s.high)).sum();
        if let Some([pc, ph, _, _]) = last.security
            && crit * 1000 + high > pc * 1000 + ph
        {
            events.push(
                "security_change",
                format!("New security findings: {crit} critical, {high} high"),
                json!({ "check": check, "critical": crit, "high": high, "previous": { "critical": pc, "high": ph } }),
            );
        }
    }
}

fn median(v: &[f64]) -> Option<f64> {
    let mut v: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    Some(v[v.len() / 2])
}

/// Whether `current` moved significantly from the median of the previous
/// values (newest first, up to five), and the previous value had not already
/// moved the same way. Returns the baseline median. The second condition keeps
/// one change from being announced again on each following commit.
fn level_shift(prev: &[f64], current: f64, significant: impl Fn(f64, f64) -> bool) -> Option<f64> {
    let base = median(&prev[..prev.len().min(5)]).filter(|m| *m > 0.0)?;
    if !significant(base, current) {
        return None;
    }
    if prev.len() >= 2
        && let Some(before) = median(&prev[1..prev.len().min(6)]).filter(|m| *m > 0.0)
        && significant(before, prev[0])
        && (prev[0] > before) == (current > base)
    {
        return None;
    }
    Some(base)
}

fn fmt_duration(ms: f64) -> String {
    let s = (ms / 1000.0).round() as i64;
    if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// Records flaky tests (reported by the runner, or failing in an earlier
/// report of the same check on the same commit and passing now) and marks
/// tests fixed once they stay clean for 10 runs of their check.
fn track_flaky(
    conn: &Connection,
    p: &Project,
    report: &Report,
    commit_id: i64,
    run_id: i64,
    now: DateTime<Utc>,
    events: &mut Events,
) -> AppResult<()> {
    let mut flaky: Vec<String> = report
        .suites
        .iter()
        .flat_map(|s| s.flaky.iter().map(move |t| format!("{} › {t}", s.name)))
        .collect();
    if report.conclusion == health_report::Conclusion::Success {
        // Failures since the check last passed on this commit: the ones
        // before that pass were counted when it arrived.
        let mut stmt = conn.prepare(
            "SELECT report FROM runs WHERE commit_id = ?1 AND check_name = ?2 AND conclusion = 'failure'
             AND id > COALESCE((SELECT MAX(id) FROM runs WHERE commit_id = ?1 AND check_name = ?2
                                AND id <> ?3 AND conclusion = 'success'), 0)",
        )?;
        let earlier: Vec<String> = stmt
            .query_map(params![commit_id, report.check, run_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for json in earlier {
            if let Ok(prev) = serde_json::from_str::<Report>(&json) {
                for s in prev.suites {
                    for f in s.failures {
                        flaky.push(format!("{} › {}", s.name, f.test));
                    }
                }
            }
        }
    }
    flaky.sort();
    flaky.dedup();
    let n = ts(now);
    for test in &flaky {
        let known: Option<Option<String>> = conn
            .query_row(
                "SELECT fixed_at FROM flaky_tests WHERE project_id = ?1 AND check_name = ?2 AND test = ?3",
                params![p.id, report.check, test],
                |r| r.get(0),
            )
            .optional()?;
        conn.execute(
            "INSERT INTO flaky_tests (project_id, check_name, test, first_seen_at, last_seen_at, last_run_id)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5)
             ON CONFLICT (project_id, check_name, test) DO UPDATE SET
               last_seen_at = excluded.last_seen_at, last_run_id = excluded.last_run_id,
               times = flaky_tests.times + 1, fixed_at = NULL",
            params![p.id, report.check, test, n, run_id],
        )?;
        if known.is_none() || known.is_some_and(|f| f.is_some()) {
            events.push(
                "flaky_detected",
                format!("Flaky test: {test}"),
                json!({ "check": report.check, "test": test }),
            );
        }
    }
    // Clean for 10 runs of the check since it last flaked: fixed.
    let mut stmt = conn.prepare(
        "SELECT f.test FROM flaky_tests f
         WHERE f.project_id = ?1 AND f.check_name = ?2 AND f.fixed_at IS NULL
           AND (SELECT COUNT(*) FROM runs r WHERE r.project_id = f.project_id
                AND r.check_name = f.check_name AND r.id > f.last_run_id) >= 10",
    )?;
    let fixed: Vec<String> = stmt
        .query_map(params![p.id, report.check], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for test in fixed {
        if flaky.contains(&test) {
            continue;
        }
        conn.execute(
            "UPDATE flaky_tests SET fixed_at = ?1 WHERE project_id = ?2 AND check_name = ?3 AND test = ?4",
            params![n, p.id, report.check, test],
        )?;
        events.push(
            "flaky_fixed",
            format!("Flaky test fixed: {test}"),
            json!({ "check": report.check, "test": test }),
        );
    }
    Ok(())
}

/// Adds to what the project's reports took today, unless that is too much.
/// Reports are kept for good, so this is what bounds a runaway job.
fn count_usage(
    conn: &Connection,
    p: &Project,
    now: DateTime<Utc>,
    bytes: i64,
    max: i64,
) -> AppResult<()> {
    let day = now.format("%Y-%m-%d").to_string();
    let used: i64 = conn.query_row(
        "INSERT INTO report_usage (project_id, day, bytes) VALUES (?1, ?2, ?3)
         ON CONFLICT (project_id, day) DO UPDATE SET bytes = bytes + excluded.bytes
         RETURNING bytes",
        params![p.id, day, bytes],
        |r| r.get(0),
    )?;
    if used > max {
        return Err(AppError::OverLimit(format!(
            "{} has sent its {} MB of reports for today. It starts again at midnight UTC. Whoever runs the server can raise HEALTH_DAILY_MB.",
            p.name,
            max / MB
        )));
    }
    Ok(())
}

pub const MB: i64 = 1024 * 1024;

// ---------- retention ----------

/// Drops failure excerpts and diagnostic samples from reports older than
/// `days`. Counts, durations and statuses stay. Also forgets used OIDC token
/// ids once the tokens have expired.
pub fn purge(conn: &mut Connection, days: u32, now: DateTime<Utc>) -> AppResult<usize> {
    conn.execute(
        "DELETE FROM oidc_replay WHERE expires_at < ?1",
        [ts(now - Duration::hours(1))],
    )?;
    let cutoff = ts(now - Duration::days(days.into()));
    let rows: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, report FROM runs WHERE received_at < ?1 AND details_purged_at IS NULL LIMIT 1000",
        )?;
        stmt.query_map([&cutoff], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    let tx = conn.transaction()?;
    for (id, json) in &rows {
        let mut v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
        if let Some(suites) = v.get_mut("suites").and_then(Value::as_array_mut) {
            for s in suites {
                if let Some(o) = s.as_object_mut() {
                    o.remove("failures");
                }
            }
        }
        if let Some(d) = v.get_mut("diagnostics").and_then(Value::as_object_mut) {
            d.remove("samples");
        }
        tx.execute(
            "UPDATE runs SET report = ?1, details_purged_at = ?2 WHERE id = ?3",
            params![v.to_string(), ts(now), id],
        )?;
    }
    tx.commit()?;
    Ok(rows.len())
}

/// Deletes whole reports from before `days` ago, at most `most` at a time,
/// except on each project's newest commits, which its status is worked out
/// from. Only when whoever runs the server asked for it (HEALTH_KEEP_DAYS).
pub fn delete_old(
    conn: &mut Connection,
    days: u32,
    now: DateTime<Utc>,
    most: usize,
) -> AppResult<usize> {
    let cutoff = ts(now - Duration::days(days.into()));
    let tx = conn.transaction()?;
    let mut deleted = 0;
    let projects: Vec<i64> = {
        let mut stmt = tx.prepare("SELECT id FROM projects")?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?
    };
    for p in projects {
        deleted += tx.execute(
            "DELETE FROM runs WHERE id IN (
                 SELECT id FROM runs WHERE project_id = ?1 AND received_at < ?2
                   AND commit_id NOT IN (SELECT id FROM commits WHERE project_id = ?1
                       ORDER BY order_at DESC, first_seen_at DESC, id DESC LIMIT ?3)
                 LIMIT ?4)",
            params![p, cutoff, WINDOW as i64, (most - deleted) as i64],
        )?;
        if deleted >= most {
            break;
        }
    }
    if deleted > 0 {
        tx.execute(
            "DELETE FROM commits WHERE first_seen_at < ?1
               AND NOT EXISTS (SELECT 1 FROM runs WHERE commit_id = commits.id)",
            [&cutoff],
        )?;
    }
    tx.commit()?;
    Ok(deleted)
}
