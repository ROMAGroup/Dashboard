//! The health engine. Pure functions from (policy, commits with their runs,
//! now) to a status with reasons. No database, no HTTP, no rendering: the API,
//! the badges and the web app all present what this decides.
//!
//! Commit-aware by construction: the status of a branch is the evaluation of
//! its newest commit. A report for an older commit, however late it arrives,
//! only changes that older commit's record.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use super::policy::{Effect, Policy, Unlisted, WhenMissing};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Passing,
    Failing,
    Unstable,
    Stale,
    Pending,
    Unknown,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Passing => "passing",
            Status::Failing => "failing",
            Status::Unstable => "unstable",
            Status::Stale => "stale",
            Status::Pending => "pending",
            Status::Unknown => "unknown",
        }
    }
    pub fn parse(s: &str) -> Status {
        match s {
            "passing" => Status::Passing,
            "failing" => Status::Failing,
            "unstable" => Status::Unstable,
            "stale" => Status::Stale,
            "pending" => Status::Pending,
            _ => Status::Unknown,
        }
    }
    /// Passing or unstable: the code works.
    pub fn is_ok(self) -> bool {
        matches!(self, Status::Passing | Status::Unstable)
    }
}

// ---------- input ----------

#[derive(Clone, Debug, Default)]
pub struct SuiteData {
    pub name: String,
    pub group: String,
    pub failed: u64,
}

#[derive(Clone, Debug)]
pub struct BenchData {
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub lower_is_better: bool,
}

#[derive(Clone, Debug)]
pub struct RunData {
    pub id: i64,
    pub check: String,
    /// Which CI run sent it: provider and run id. Attempts count within one.
    pub ci_run: String,
    pub attempt: u32,
    /// `success`, `failure` or `cancelled`.
    pub conclusion: String,
    pub verified: bool,
    pub received_at: DateTime<Utc>,
    pub duration_ms: Option<u64>,
    pub tests_total: u64,
    pub tests_passed: u64,
    pub tests_failed: u64,
    pub tests_skipped: u64,
    pub tests_flaky: u64,
    pub coverage_lines: Option<f64>,
    pub coverage_branches: Option<f64>,
    pub errors: u64,
    pub warnings: u64,
    /// critical, high, medium, low. `None` when no scan ran.
    pub security: Option<[u64; 4]>,
    pub suites: Vec<SuiteData>,
    pub benchmarks: Vec<BenchData>,
}

#[derive(Clone, Debug)]
pub struct CommitData {
    pub sha: String,
    pub title: String,
    pub order_at: DateTime<Utc>,
    pub first_seen: DateTime<Utc>,
    /// Every attempt of every check reported for this commit on the branch.
    pub runs: Vec<RunData>,
}

// ---------- output ----------

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Reason {
    /// Stable machine-readable code, e.g. `check_failed`, `coverage_below_min`.
    pub code: &'static str,
    /// `fail`, `unstable` or `info`.
    pub effect: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Passing,
    Unstable,
    Failing,
    Pending,
    Missing,
}

#[derive(Clone, Debug, Serialize)]
pub struct CheckEval {
    pub name: String,
    pub required: bool,
    pub state: CheckState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
    /// Set when the result was carried forward from an earlier commit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_commit: Option<String>,
    /// First commit of the current failing streak of this check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub introduced_by: Option<String>,
    pub tests: Tests,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub flaky: bool,
    pub reasons: Vec<Reason>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
pub struct Tests {
    pub total: u64,
    pub passed: u64,
    pub failed: u64,
    pub skipped: u64,
    pub flaky: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommitRef {
    pub sha: String,
    pub title: String,
    pub order_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Evaluation {
    pub status: Status,
    /// What the results say underneath a Stale or Pending status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conclusive_status: Option<Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitRef>,
    /// When the newest report counted here arrived.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    /// First commit of the current failing streak.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub introduced_by: Option<String>,
    /// CI outcome only: did the required jobs succeed.
    pub build: Status,
    pub tests: Tests,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<f64>,
    /// Longest required check, a proxy for wall-clock time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub reasons: Vec<Reason>,
    pub checks: Vec<CheckEval>,
}

impl Evaluation {
    fn unknown(reason: &str) -> Self {
        Evaluation {
            status: Status::Unknown,
            conclusive_status: None,
            commit: None,
            updated_at: None,
            introduced_by: None,
            build: Status::Unknown,
            tests: Tests::default(),
            coverage: None,
            duration_ms: None,
            reasons: vec![Reason {
                code: "no_reports",
                effect: "info",
                check: None,
                message: reason.into(),
            }],
            checks: vec![],
        }
    }
}

// ---------- evaluation ----------

/// Status of a branch now. `commits` is newest first.
pub fn evaluate_branch(policy: &Policy, commits: &[CommitData], now: DateTime<Utc>) -> Evaluation {
    let Some(i) = first_with_runs(policy, commits) else {
        return Evaluation::unknown("No reports yet.");
    };
    let mut e = evaluate_commit(policy, commits, i, now);
    if policy.stale_after_hours > 0
        && let Some(updated) = newest_report(policy, commits)
        && now - updated > Duration::hours(policy.stale_after_hours.into())
    {
        let underneath = e.conclusive_status.unwrap_or(e.status);
        e.reasons.insert(
            0,
            Reason {
                code: "stale",
                effect: "info",
                check: None,
                message: format!(
                    "The newest report is {} days old; the policy allows {} hours.",
                    (now - updated).num_days(),
                    policy.stale_after_hours
                ),
            },
        );
        e.status = Status::Stale;
        e.conclusive_status = Some(underneath);
    }
    e
}

/// Full evaluation of `commits[i]`, with where failures started.
pub fn evaluate_commit(
    policy: &Policy,
    commits: &[CommitData],
    i: usize,
    now: DateTime<Utc>,
) -> Evaluation {
    let mut e = judge_commit(policy, commits, i, now);
    if e.status == Status::Pending {
        e.conclusive_status = (i + 1..commits.len().min(i + 20))
            .map(|j| judge_commit(policy, commits, j, now).status)
            .find(|s| !matches!(s, Status::Pending | Status::Unknown));
    }
    if e.status == Status::Failing {
        e.introduced_by = Some(streak_start(commits, i, |j| {
            match judge_commit(policy, commits, j, now).status {
                Status::Failing => Some(true),
                Status::Passing | Status::Unstable => Some(false),
                _ => None,
            }
        }));
    }
    for c in &mut e.checks {
        if c.state == CheckState::Failing {
            let name = c.name.clone();
            c.introduced_by = Some(streak_start(commits, i, |j| {
                judge_check_on(policy, commits, j, &name, now).map(|s| s == CheckState::Failing)
            }));
        }
    }
    e
}

/// Walks back from `i` while `failing(j)` says the commit still fails
/// (`None` skips commits with no verdict) and returns the oldest failing one.
fn streak_start(
    commits: &[CommitData],
    i: usize,
    mut failing: impl FnMut(usize) -> Option<bool>,
) -> String {
    let mut start = i;
    for j in i + 1..commits.len().min(i + 60) {
        match failing(j) {
            Some(true) => start = j,
            Some(false) => break,
            None => continue,
        }
    }
    commits[start].sha.clone()
}

fn first_with_runs(policy: &Policy, commits: &[CommitData]) -> Option<usize> {
    commits
        .iter()
        .position(|c| c.runs.iter().any(|r| counts(policy, r)))
}

fn newest_report(policy: &Policy, commits: &[CommitData]) -> Option<DateTime<Utc>> {
    commits
        .iter()
        .flat_map(|c| c.runs.iter())
        .filter(|r| counts(policy, r))
        .map(|r| r.received_at)
        .max()
}

fn counts(policy: &Policy, r: &RunData) -> bool {
    r.verified || !policy.require_verified
}

/// The report that speaks for one check on one commit. Within a CI run the
/// latest attempt wins, whatever order they arrive in. Attempts start at 1
/// again in every run (a nightly run of the same commit, say), so between
/// runs the report that arrived last wins. A cancelled attempt says nothing
/// about the code: it speaks only when there is nothing else.
pub fn deciding_run<'a>(runs: impl Iterator<Item = &'a RunData>) -> Option<&'a RunData> {
    let finished = |r: &RunData| r.conclusion != "cancelled";
    let mut latest: HashMap<&str, &RunData> = HashMap::new();
    for r in runs {
        let e = latest.entry(r.ci_run.as_str()).or_insert(r);
        let key = |r: &RunData| (finished(r), r.attempt, r.received_at, r.id);
        if key(r) > key(e) {
            *e = r;
        }
    }
    latest
        .into_values()
        .max_by_key(|r| (finished(r), r.received_at, r.id))
}

/// The deciding report of each check on a commit, plus whether the check also
/// failed on that commit (a pass on retry).
fn latest_runs<'a>(policy: &Policy, c: &'a CommitData) -> HashMap<&'a str, (&'a RunData, bool)> {
    let mut by: HashMap<&str, Vec<&RunData>> = HashMap::new();
    for r in c.runs.iter().filter(|r| counts(policy, r)) {
        by.entry(r.check.as_str()).or_default().push(r);
    }
    by.into_iter()
        .filter_map(|(k, v)| {
            let latest = deciding_run(v.iter().copied())?;
            let retried =
                latest.conclusion == "success" && v.iter().any(|r| r.conclusion == "failure");
            Some((k, (latest, retried)))
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Required,
    Optional,
}

/// Every check that matters for `commits[i]`, in display order, with its role
/// and whether it is only expected (reported before, listed, not yet here).
fn expected_checks(policy: &Policy, commits: &[CommitData], i: usize) -> Vec<(String, Role, bool)> {
    let here = latest_runs(policy, &commits[i]);
    let role_of = |name: &str| match policy.check(name) {
        Some(c) if c.required => Some(Role::Required),
        Some(_) => Some(Role::Optional),
        None => match policy.unlisted_checks {
            Unlisted::Required => Some(Role::Required),
            Unlisted::Optional => Some(Role::Optional),
            Unlisted::Ignore => None,
        },
    };
    let mut out: Vec<(String, Role, bool)> = vec![];
    for c in &policy.checks {
        out.push((
            c.name.clone(),
            role_of(&c.name).unwrap(),
            !here.contains_key(c.name.as_str()),
        ));
    }
    let mut others: BTreeSet<&str> = here.keys().copied().collect();
    // Unlisted checks the previous commit had are expected here too, so a
    // commit whose slow job hasn't reported yet shows as pending.
    let prev_unlisted: BTreeSet<String> = commits
        .get(i + 1)
        .map(|p| {
            latest_runs(policy, p)
                .keys()
                .filter(|k| policy.check(k).is_none())
                .map(|k| k.to_string())
                .collect()
        })
        .unwrap_or_default();
    for k in &prev_unlisted {
        others.insert(k.as_str());
    }
    for name in others {
        if policy.check(name).is_some() {
            continue;
        }
        if let Some(role) = role_of(name) {
            out.push((name.to_string(), role, !here.contains_key(name)));
        }
    }
    out
}

/// One commit's status, without looking for where a failure began.
fn judge_commit(
    policy: &Policy,
    commits: &[CommitData],
    i: usize,
    now: DateTime<Utc>,
) -> Evaluation {
    let commit = &commits[i];
    let here = latest_runs(policy, commit);
    let waiting = now - commit.first_seen < Duration::minutes(policy.pending_minutes.into());

    let mut checks = vec![];
    let mut reasons = vec![];
    for (name, role, absent) in expected_checks(policy, commits, i) {
        let required = role == Role::Required;
        let reported = here
            .get(name.as_str())
            .filter(|(r, _)| r.conclusion != "cancelled");
        if let Some((run, retried)) = reported {
            checks.push(judge_run(policy, commits, i, run, *retried, required));
            continue;
        }
        let listed = policy.check(&name);
        let what = if absent {
            "hasn't reported"
        } else {
            "was cancelled"
        };
        if waiting {
            checks.push(placeholder(
                &name,
                required,
                CheckState::Pending,
                vec![Reason {
                    code: "check_pending",
                    effect: "info",
                    check: Some(name.clone()),
                    message: format!("{name} {what} yet."),
                }],
            ));
            continue;
        }
        match listed.map(|c| c.when_missing) {
            Some(WhenMissing::UsePrevious) => {
                if let Some(mut prev) = previous_result(policy, commits, i, &name, required) {
                    prev.reasons.push(Reason {
                        code: "carried_forward",
                        effect: "info",
                        check: Some(name.clone()),
                        message: format!(
                            "{name} didn't run on this commit; using its result from {}.",
                            short(prev.from_commit.as_deref().unwrap_or(""))
                        ),
                    });
                    checks.push(prev);
                } else {
                    checks.push(missing(&name, required, what));
                }
            }
            Some(WhenMissing::Fail) => checks.push(missing(&name, required, what)),
            // An unlisted check that stopped reporting is no longer expected.
            None => reasons.push(Reason {
                code: "check_not_reported",
                effect: "info",
                check: Some(name.clone()),
                message: format!("{name} {what} for this commit; it isn't listed in the policy, so it doesn't count."),
            }),
        }
    }

    // Combine.
    let req = || checks.iter().filter(|c| c.required);
    let opt = || checks.iter().filter(|c| !c.required);
    let any_req = |s: CheckState| req().any(|c| c.state == s);
    let opt_bad = opt().any(|c| {
        matches!(
            c.state,
            CheckState::Failing | CheckState::Missing | CheckState::Unstable
        )
    });
    let mut status = if checks.is_empty() {
        Status::Unknown
    } else if any_req(CheckState::Failing) || any_req(CheckState::Missing) {
        Status::Failing
    } else if any_req(CheckState::Pending) {
        Status::Pending
    } else if any_req(CheckState::Unstable) {
        Status::Unstable
    } else {
        Status::Passing
    };
    if opt_bad && status == Status::Passing {
        match policy.optional_failure {
            Effect::Fail => status = Status::Failing,
            Effect::Unstable => status = Status::Unstable,
            Effect::Ignore => {}
        }
    }
    if policy.security.required
        && !checks.is_empty()
        && !here.values().any(|(r, _)| r.security.is_some())
        && status != Status::Pending
    {
        reasons.push(Reason {
            code: "security_scan_missing",
            effect: effect_str(policy.security.effect),
            check: None,
            message: "No check reported a security scan for this commit.".into(),
        });
        status = worsen(status, policy.security.effect);
    }

    let build = if !req().any(|_| true) {
        Status::Unknown
    } else if req()
        .any(|c| c.conclusion.as_deref() == Some("failure") || c.state == CheckState::Missing)
    {
        Status::Failing
    } else if any_req(CheckState::Pending) {
        Status::Pending
    } else {
        Status::Passing
    };

    let mut tests = Tests::default();
    for c in &checks {
        tests.total += c.tests.total;
        tests.passed += c.tests.passed;
        tests.failed += c.tests.failed;
        tests.skipped += c.tests.skipped;
        tests.flaky += c.tests.flaky;
    }
    let coverage = coverage_check(policy, &checks).and_then(|c| c.coverage);
    let duration_ms = req().filter_map(|c| c.duration_ms).max();
    let updated_at = here.values().map(|(r, _)| r.received_at).max();

    // Headline reasons first: failing checks, then unstable ones.
    let mut ordered: Vec<Reason> = vec![];
    for eff in ["fail", "unstable"] {
        for c in &checks {
            ordered.extend(c.reasons.iter().filter(|r| r.effect == eff).cloned());
        }
    }
    for c in &checks {
        ordered.extend(c.reasons.iter().filter(|r| r.effect == "info").cloned());
    }
    ordered.extend(reasons);

    Evaluation {
        status,
        conclusive_status: None,
        commit: Some(CommitRef {
            sha: commit.sha.clone(),
            title: commit.title.clone(),
            order_at: commit.order_at,
        }),
        updated_at,
        introduced_by: None,
        build,
        tests,
        coverage,
        duration_ms,
        reasons: ordered,
        checks,
    }
}

fn worsen(s: Status, e: Effect) -> Status {
    match (s, e) {
        (_, Effect::Fail) => Status::Failing,
        (Status::Passing, Effect::Unstable) => Status::Unstable,
        _ => s,
    }
}

fn coverage_check<'a>(policy: &Policy, checks: &'a [CheckEval]) -> Option<&'a CheckEval> {
    match &policy.coverage.check {
        Some(name) => checks.iter().find(|c| &c.name == name),
        None => checks
            .iter()
            .filter(|c| c.coverage.is_some())
            .min_by(|a, b| a.name.cmp(&b.name)),
    }
}

/// A single check's verdict on `commits[j]`, for walking history.
fn judge_check_on(
    policy: &Policy,
    commits: &[CommitData],
    j: usize,
    name: &str,
    _now: DateTime<Utc>,
) -> Option<CheckState> {
    let here = latest_runs(policy, &commits[j]);
    let (run, retried) = here
        .get(name)
        .filter(|(r, _)| r.conclusion != "cancelled")?;
    Some(judge_run(policy, commits, j, run, *retried, true).state)
}

fn previous_result(
    policy: &Policy,
    commits: &[CommitData],
    i: usize,
    name: &str,
    required: bool,
) -> Option<CheckEval> {
    (i + 1..commits.len().min(i + 50)).find_map(|j| {
        let here = latest_runs(policy, &commits[j]);
        let (run, retried) = here
            .get(name)
            .filter(|(r, _)| r.conclusion != "cancelled")?;
        let mut e = judge_run(policy, commits, j, run, *retried, required);
        e.from_commit = Some(commits[j].sha.clone());
        Some(e)
    })
}

fn placeholder(name: &str, required: bool, state: CheckState, reasons: Vec<Reason>) -> CheckEval {
    CheckEval {
        name: name.into(),
        required,
        state,
        run_id: None,
        attempt: None,
        conclusion: None,
        from_commit: None,
        introduced_by: None,
        tests: Tests::default(),
        coverage: None,
        duration_ms: None,
        flaky: false,
        reasons,
    }
}

fn missing(name: &str, required: bool, what: &str) -> CheckEval {
    placeholder(
        name,
        required,
        CheckState::Missing,
        vec![Reason {
            code: "check_missing",
            effect: if required { "fail" } else { "unstable" },
            check: Some(name.into()),
            message: format!("{name} {what} for this commit."),
        }],
    )
}

fn effect_str(e: Effect) -> &'static str {
    match e {
        Effect::Fail => "fail",
        Effect::Unstable => "unstable",
        Effect::Ignore => "info",
    }
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

fn fmt_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v as i64)
    } else {
        format!("{v:.1}")
    }
}

/// Judges one run against the policy, using earlier commits as baselines.
fn judge_run(
    policy: &Policy,
    commits: &[CommitData],
    i: usize,
    run: &RunData,
    retried: bool,
    required: bool,
) -> CheckEval {
    let name = run.check.as_str();
    let cp = policy.check(name);
    let mut reasons: Vec<Reason> = vec![];
    let mut add = |code: &'static str, effect: Effect, message: String| {
        if effect != Effect::Ignore {
            reasons.push(Reason {
                code,
                effect: effect_str(effect),
                check: Some(name.to_string()),
                message,
            });
        }
    };

    // Outcome of the job itself.
    if run.conclusion == "failure" {
        let optional_failed: u64 = run
            .suites
            .iter()
            .filter(|s| !policy.group_required(&s.group))
            .map(|s| s.failed)
            .sum();
        if run.tests_failed > 0 && optional_failed == run.tests_failed {
            add(
                "optional_suites_failed",
                policy.optional_failure,
                format!(
                    "{name}: {} test{} failed, all in optional suite groups.",
                    run.tests_failed,
                    plural(run.tests_failed)
                ),
            );
        } else if run.tests_failed > 0 {
            add(
                "tests_failed",
                Effect::Fail,
                format!(
                    "{name}: {} of {} tests failed.",
                    run.tests_failed, run.tests_total
                ),
            );
        } else {
            add(
                "check_failed",
                Effect::Fail,
                format!("{name} failed before any test failed (build, lint or setup error)."),
            );
        }
    }
    if let Some(min) = cp.and_then(|c| c.min_tests)
        && run.tests_total < min
    {
        add(
            "too_few_tests",
            Effect::Fail,
            format!(
                "{name} ran {} tests; the policy expects at least {min}.",
                run.tests_total
            ),
        );
    }
    if let (Some(max), Some(d)) = (cp.and_then(|c| c.max_duration_minutes), run.duration_ms)
        && d as f64 / 60_000.0 > max
    {
        add(
            "too_slow",
            Effect::Unstable,
            format!(
                "{name} took {:.1} minutes; the policy allows {}.",
                d as f64 / 60_000.0,
                fmt_num(max)
            ),
        );
    }

    // Flakiness.
    let flaky = retried || run.tests_flaky > 0;
    if retried {
        add(
            "passed_on_retry",
            policy.flaky,
            if run.attempt > 1 {
                format!("{name} failed and then passed on attempt {}.", run.attempt)
            } else {
                format!("{name} failed and then passed in another run.")
            },
        );
    }
    if run.tests_flaky > 0 {
        add(
            "flaky_tests",
            policy.flaky,
            format!(
                "{name}: {} test{} passed only on retry.",
                run.tests_flaky,
                plural(run.tests_flaky)
            ),
        );
    }

    // Coverage.
    let coverage_applies = policy.coverage.check.as_deref().is_none_or(|c| c == name);
    if coverage_applies && let Some(cov) = run.coverage_lines {
        if let Some(min) = policy.coverage.min_lines
            && cov + 1e-9 < min
        {
            add(
                "coverage_below_min",
                policy.coverage.effect,
                format!(
                    "{name}: line coverage {cov:.1}% is below the {}% minimum.",
                    fmt_num(min)
                ),
            );
        }
        if let Some(max_drop) = policy.coverage.max_drop
            && let Some(prev) =
                baseline_values(policy, commits, i, name, 1, |r| r.coverage_lines).first()
            && prev - cov > max_drop + 1e-9
        {
            add(
                "coverage_dropped",
                policy.coverage.effect,
                format!(
                    "{name}: line coverage fell {:.1} points (from {prev:.1}% to {cov:.1}%); the policy allows {}.",
                    prev - cov,
                    fmt_num(max_drop)
                ),
            );
        }
    }

    // Benchmarks.
    if let Some(max) = policy.benchmarks.max_regression_pct {
        for b in &run.benchmarks {
            let mut base = baseline_values(
                policy,
                commits,
                i,
                name,
                policy.benchmarks.baseline_commits as usize,
                |r| {
                    r.benchmarks
                        .iter()
                        .find(|x| x.name == b.name)
                        .map(|x| x.value)
                },
            );
            if base.is_empty() {
                continue;
            }
            let median = median(&mut base);
            if median <= 0.0 {
                continue;
            }
            let worse = if b.lower_is_better {
                (b.value - median) / median * 100.0
            } else {
                (median - b.value) / median * 100.0
            };
            if worse > max + 1e-9 {
                add(
                    "benchmark_regressed",
                    policy.benchmarks.effect,
                    format!(
                        "{name}: benchmark {} is {worse:.1}% worse than its baseline ({} vs {} {}).",
                        b.name,
                        fmt_num(b.value),
                        fmt_num(median),
                        b.unit
                    ),
                );
            }
        }
    }

    // Security.
    if let Some([crit, high, _, _]) = run.security {
        if let Some(max) = policy.security.max_critical
            && crit > max.into()
        {
            add(
                "security_critical",
                policy.security.effect,
                format!("{name}: {crit} critical security finding{}.", plural(crit)),
            );
        }
        if let Some(max) = policy.security.max_high
            && high > max.into()
        {
            add(
                "security_high",
                policy.security.effect,
                format!(
                    "{name}: {high} high-severity security finding{}.",
                    plural(high)
                ),
            );
        }
    }

    // Custom rules.
    for rule in &policy.rules {
        if rule.check.as_deref().is_some_and(|c| c != name) {
            continue;
        }
        let Some(v) = metric(run, &rule.metric) else {
            continue;
        };
        if !rule.op.holds(v, rule.value) {
            add(
                "rule_broken",
                rule.effect,
                format!(
                    "{name}: rule \"{}\" needs {} {} {}, got {}.",
                    rule.name,
                    rule.metric,
                    rule.op.as_str(),
                    fmt_num(rule.value),
                    fmt_num(v)
                ),
            );
        }
    }

    let state = if reasons.iter().any(|r| r.effect == "fail") {
        CheckState::Failing
    } else if reasons.iter().any(|r| r.effect == "unstable") {
        CheckState::Unstable
    } else {
        CheckState::Passing
    };
    CheckEval {
        name: name.to_string(),
        required,
        state,
        run_id: Some(run.id),
        attempt: Some(run.attempt),
        conclusion: Some(run.conclusion.clone()),
        from_commit: None,
        introduced_by: None,
        tests: Tests {
            total: run.tests_total,
            passed: run.tests_passed,
            failed: run.tests_failed,
            skipped: run.tests_skipped,
            flaky: run.tests_flaky,
        },
        coverage: run.coverage_lines,
        duration_ms: run.duration_ms,
        flaky,
        reasons,
    }
}

fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn metric(run: &RunData, m: &str) -> Option<f64> {
    if let Some(name) = m.strip_prefix("benchmark:") {
        return run
            .benchmarks
            .iter()
            .find(|b| b.name == name)
            .map(|b| b.value);
    }
    let sec = |k: usize| run.security.map(|s| s[k] as f64);
    match m {
        "tests.total" => Some(run.tests_total as f64),
        "tests.failed" => Some(run.tests_failed as f64),
        "tests.skipped" => Some(run.tests_skipped as f64),
        "tests.flaky" => Some(run.tests_flaky as f64),
        "coverage.lines" => run.coverage_lines,
        "coverage.branches" => run.coverage_branches,
        "duration_minutes" => run.duration_ms.map(|d| d as f64 / 60_000.0),
        "errors" => Some(run.errors as f64),
        "warnings" => Some(run.warnings as f64),
        "security.critical" => sec(0),
        "security.high" => sec(1),
        "security.medium" => sec(2),
        "security.low" => sec(3),
        _ => None,
    }
}

/// The metric from the latest successful-or-failed attempt of `check` on up to
/// `n` earlier commits that reported it, newest first.
fn baseline_values(
    policy: &Policy,
    commits: &[CommitData],
    i: usize,
    check: &str,
    n: usize,
    f: impl Fn(&RunData) -> Option<f64>,
) -> Vec<f64> {
    commits
        .iter()
        .skip(i + 1)
        .filter_map(|c| {
            latest_runs(policy, c)
                .get(check)
                .filter(|(r, _)| r.conclusion != "cancelled")
                .and_then(|(r, _)| f(r))
        })
        .take(n)
        .collect()
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

// ---------- history ----------

#[derive(Clone, Debug, Serialize)]
pub struct HistoryPoint {
    pub sha: String,
    pub title: String,
    pub order_at: DateTime<Utc>,
    /// When the commit's first report arrived: when it became the newest.
    pub first_seen: DateTime<Utc>,
    pub status: Status,
    pub tests: Tests,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// Status of every commit, newest first.
pub fn history(policy: &Policy, commits: &[CommitData], now: DateTime<Utc>) -> Vec<HistoryPoint> {
    (0..commits.len())
        .filter(|&i| commits[i].runs.iter().any(|r| counts(policy, r)))
        .map(|i| {
            let e = judge_commit(policy, commits, i, now);
            HistoryPoint {
                sha: commits[i].sha.clone(),
                title: commits[i].title.clone(),
                order_at: commits[i].order_at,
                first_seen: commits[i].first_seen,
                status: e.status,
                tests: e.tests,
                coverage: e.coverage,
                duration_ms: e.duration_ms,
            }
        })
        .collect()
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Day {
    /// `YYYY-MM-DD` (UTC).
    pub date: String,
    /// The worst status the branch had during the day. Unknown before the
    /// first report.
    pub status: Status,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Uptime {
    /// Share of the window, in percent, the branch was passing or unstable.
    /// `None` when there is no data in the window.
    pub healthy_pct: Option<f64>,
    pub days: Vec<Day>,
}

/// How healthy the branch was over the last `days` days. Each commit's status
/// holds from when its first report arrived until the next commit's did.
pub fn uptime(points: &[HistoryPoint], now: DateTime<Utc>, days: i64) -> Uptime {
    let mut spans: Vec<(DateTime<Utc>, Status)> = points
        .iter()
        .filter(|p| p.status != Status::Pending)
        .map(|p| (p.first_seen, p.status))
        .collect();
    spans.sort_by_key(|s| s.0);
    let status_between = |from: DateTime<Utc>, to: DateTime<Utc>| -> (Vec<Status>, i64, i64) {
        let mut seen = vec![];
        let (mut ok, mut known) = (0i64, 0i64);
        for (k, (start, st)) in spans.iter().enumerate() {
            let end = spans.get(k + 1).map(|s| s.0).unwrap_or(now);
            let a = (*start).max(from);
            let b = end.min(to);
            if b > a || (*start >= from && *start < to) {
                seen.push(*st);
            }
            if b > a {
                let secs = (b - a).num_seconds();
                known += secs;
                if st.is_ok() {
                    ok += secs;
                }
            }
        }
        (seen, ok, known)
    };
    let today = now.date_naive();
    let mut out = vec![];
    let (mut ok_total, mut known_total) = (0, 0);
    for d in (0..days).rev() {
        let date = today - chrono::Days::new(d as u64);
        let from = date.and_hms_opt(0, 0, 0).unwrap().and_utc();
        let to = (from + Duration::days(1)).min(now);
        let (seen, ok, known) = status_between(from, to);
        ok_total += ok;
        known_total += known;
        let status = [Status::Failing, Status::Unstable, Status::Passing]
            .into_iter()
            .find(|s| seen.contains(s))
            .unwrap_or(Status::Unknown);
        out.push(Day {
            date: date.format("%Y-%m-%d").to_string(),
            status,
        });
    }
    Uptime {
        healthy_pct: (known_total > 0)
            .then(|| (ok_total as f64 / known_total as f64 * 1000.0).round() / 10.0),
        days: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::policy::{CheckPolicy, Op, Rule};

    fn t(mins: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + Duration::minutes(mins)
    }

    fn run(id: i64, check: &str, conclusion: &str, at: i64) -> RunData {
        RunData {
            id,
            check: check.into(),
            ci_run: "ci/100".into(),
            attempt: 1,
            conclusion: conclusion.into(),
            verified: true,
            received_at: t(at),
            duration_ms: Some(60_000),
            tests_total: 10,
            tests_passed: if conclusion == "failure" { 9 } else { 10 },
            tests_failed: if conclusion == "failure" { 1 } else { 0 },
            tests_skipped: 0,
            tests_flaky: 0,
            coverage_lines: None,
            coverage_branches: None,
            errors: 0,
            warnings: 0,
            security: None,
            suites: vec![SuiteData {
                name: "core".into(),
                group: String::new(),
                failed: if conclusion == "failure" { 1 } else { 0 },
            }],
            benchmarks: vec![],
        }
    }

    fn commit(sha: &str, at: i64, runs: Vec<RunData>) -> CommitData {
        CommitData {
            sha: sha.repeat(40)[..40].into(),
            title: format!("commit {sha}"),
            order_at: t(at),
            first_seen: t(at),
            runs,
        }
    }

    /// Commits newest first, as the store hands them over.
    fn newest_first(mut v: Vec<CommitData>) -> Vec<CommitData> {
        v.sort_by_key(|c| std::cmp::Reverse(c.order_at));
        v
    }

    #[test]
    fn no_reports_is_unknown() {
        let e = evaluate_branch(&Policy::default(), &[], t(0));
        assert_eq!(e.status, Status::Unknown);
    }

    #[test]
    fn passing_and_failing() {
        let p = Policy::default();
        let c = vec![commit("a", 0, vec![run(1, "test", "success", 5)])];
        assert_eq!(evaluate_branch(&p, &c, t(100)).status, Status::Passing);
        let c = vec![commit("a", 0, vec![run(1, "test", "failure", 5)])];
        let e = evaluate_branch(&p, &c, t(100));
        assert_eq!(e.status, Status::Failing);
        assert_eq!(e.build, Status::Failing);
        assert_eq!(e.reasons[0].code, "tests_failed");
        assert_eq!(e.introduced_by.as_deref(), Some(&*"a".repeat(40)));
    }

    #[test]
    fn a_late_report_for_an_older_commit_never_overrides_the_newer_one() {
        let p = Policy::default();
        // Newer commit b passed. Then a slow re-run of older commit a arrives
        // later, failing.
        let commits = newest_first(vec![
            commit("a", 0, vec![run(1, "test", "failure", 500)]),
            commit("b", 10, vec![run(2, "test", "success", 20)]),
        ]);
        let e = evaluate_branch(&p, &commits, t(600));
        assert_eq!(e.status, Status::Passing);
        assert_eq!(e.commit.unwrap().sha, "b".repeat(40));
        // And the other way round: an old pass can't hide a new failure.
        let commits = newest_first(vec![
            commit("a", 0, vec![run(1, "test", "success", 500)]),
            commit("b", 10, vec![run(2, "test", "failure", 20)]),
        ]);
        assert_eq!(
            evaluate_branch(&p, &commits, t(600)).status,
            Status::Failing
        );
    }

    #[test]
    fn latest_attempt_wins_and_a_pass_on_retry_is_unstable() {
        let mut first = run(1, "test", "failure", 5);
        first.attempt = 1;
        let mut second = run(2, "test", "success", 9);
        second.attempt = 2;
        let c = vec![commit("a", 0, vec![second.clone(), first.clone()])];
        let e = evaluate_branch(&Policy::default(), &c, t(100));
        assert_eq!(e.status, Status::Unstable);
        assert_eq!(e.reasons[0].code, "passed_on_retry");
        let p = Policy {
            flaky: Effect::Ignore,
            ..Policy::default()
        };
        assert_eq!(evaluate_branch(&p, &c, t(100)).status, Status::Passing);
        // An older attempt arriving last doesn't win either.
        first.received_at = t(50);
        let c = vec![commit("a", 0, vec![second, first])];
        assert_eq!(evaluate_branch(&p, &c, t(100)).status, Status::Passing);
    }

    /// Reports of `test` on one commit, in the order they arrive:
    /// (CI run, attempt, conclusion).
    fn after(steps: &[(&str, u32, &str)]) -> Evaluation {
        let runs = steps
            .iter()
            .zip(1..)
            .map(|((ci_run, attempt, conclusion), n)| RunData {
                ci_run: ci_run.to_string(),
                attempt: *attempt,
                ..run(n, "test", conclusion, 5 * n)
            })
            .chain([run(99, "build", "success", 1)])
            .collect();
        evaluate_branch(&Policy::default(), &[commit("a", 0, runs)], t(100))
    }

    #[test]
    fn a_new_run_counts_even_when_an_older_one_had_more_attempts() {
        // The push run was re-run and passed; tonight's run of the same
        // commit fails.
        let e = after(&[
            ("100", 1, "failure"),
            ("100", 2, "success"),
            ("200", 1, "failure"),
        ]);
        assert_eq!((e.status, e.build), (Status::Failing, Status::Failing));
        // And the other way round.
        let e = after(&[
            ("100", 1, "failure"),
            ("100", 2, "failure"),
            ("200", 1, "success"),
        ]);
        assert_eq!((e.status, e.build), (Status::Unstable, Status::Passing));
        assert_eq!(
            e.reasons[0].message,
            "test failed and then passed in another run."
        );
        // Within a run the attempt still decides, not the arrival.
        let e = after(&[
            ("200", 1, "success"),
            ("100", 2, "success"),
            ("100", 1, "failure"),
        ]);
        assert_eq!(e.status, Status::Unstable);
        assert_eq!(
            e.reasons[0].message,
            "test failed and then passed on attempt 2."
        );
    }

    #[test]
    fn between_runs_arrival_decides_and_the_id_breaks_a_tie() {
        let report = |id, ci_run: &str, conclusion, at| RunData {
            ci_run: ci_run.into(),
            ..run(id, "test", conclusion, at)
        };
        let late = [
            report(1, "200", "failure", 20),
            report(2, "100", "success", 10),
        ];
        let tied = [
            report(1, "100", "success", 10),
            report(2, "200", "failure", 10),
        ];
        // Many times: the runs sit in a map with no fixed order.
        for _ in 0..50 {
            assert_eq!(deciding_run(late.iter()).unwrap().id, 1);
            assert_eq!(deciding_run(tied.iter()).unwrap().id, 2);
        }
    }

    #[test]
    fn a_cancelled_attempt_never_hides_a_result() {
        let e = after(&[("100", 1, "failure"), ("100", 2, "cancelled")]);
        assert_eq!((e.status, e.build), (Status::Failing, Status::Failing));
        let e = after(&[("100", 1, "failure"), ("200", 1, "cancelled")]);
        assert_eq!((e.status, e.build), (Status::Failing, Status::Failing));
        let e = after(&[("100", 1, "success"), ("100", 2, "cancelled")]);
        assert_eq!(e.status, Status::Passing);
        assert!(e.reasons.is_empty(), "{:?}", e.reasons);
        // Nothing but cancelled attempts is still no result.
        let e = after(&[("100", 1, "cancelled"), ("200", 1, "cancelled")]);
        assert!(e.reasons.iter().any(|r| r.code == "check_not_reported"));
    }

    #[test]
    fn pending_until_every_expected_check_reports() {
        let p = Policy::default();
        let commits = newest_first(vec![
            commit(
                "a",
                0,
                vec![run(1, "test", "success", 5), run(2, "lint", "success", 5)],
            ),
            commit("b", 100, vec![run(3, "lint", "success", 102)]),
        ]);
        let e = evaluate_branch(&p, &commits, t(110));
        assert_eq!(e.status, Status::Pending);
        assert_eq!(e.conclusive_status, Some(Status::Passing));
        assert_eq!(e.build, Status::Pending);
        // After the pending window an unlisted check that stopped reporting no
        // longer counts.
        let e = evaluate_branch(&p, &commits, t(100 + 61));
        assert_eq!(e.status, Status::Passing);
        assert!(e.reasons.iter().any(|r| r.code == "check_not_reported"));
    }

    #[test]
    fn listed_checks_that_never_report_fail_or_carry_forward() {
        let mut p = Policy {
            checks: vec![CheckPolicy {
                name: "e2e".into(),
                required: true,
                when_missing: WhenMissing::Fail,
                min_tests: None,
                max_duration_minutes: None,
            }],
            ..Policy::default()
        };
        let commits = newest_first(vec![
            commit("a", 0, vec![run(1, "e2e", "success", 5)]),
            commit("b", 100, vec![run(2, "test", "success", 102)]),
        ]);
        assert_eq!(
            evaluate_branch(&p, &commits, t(120)).status,
            Status::Pending
        );
        let e = evaluate_branch(&p, &commits, t(200));
        assert_eq!(e.status, Status::Failing);
        assert_eq!(e.reasons[0].code, "check_missing");
        p.checks[0].when_missing = WhenMissing::UsePrevious;
        let e = evaluate_branch(&p, &commits, t(200));
        assert_eq!(e.status, Status::Passing);
        let e2e = e.checks.iter().find(|c| c.name == "e2e").unwrap();
        assert_eq!(e2e.from_commit.as_deref(), Some(&*"a".repeat(40)));
    }

    #[test]
    fn stale_when_reports_are_old() {
        let p = Policy {
            stale_after_hours: 24,
            ..Policy::default()
        };
        let c = vec![commit("a", 0, vec![run(1, "test", "failure", 5)])];
        let e = evaluate_branch(&p, &c, t(5 + 25 * 60));
        assert_eq!(e.status, Status::Stale);
        assert_eq!(e.conclusive_status, Some(Status::Failing));
    }

    #[test]
    fn optional_checks_and_groups_only_make_it_unstable() {
        let p = Policy::parse(
            r#"{"checks":[{"name":"test"},{"name":"docs","required":false}],
                "groups":{"e2e":{"required":false}}}"#,
        )
        .unwrap();
        let c = vec![commit(
            "a",
            0,
            vec![run(1, "test", "success", 5), run(2, "docs", "failure", 5)],
        )];
        assert_eq!(evaluate_branch(&p, &c, t(100)).status, Status::Unstable);

        let mut r = run(1, "test", "failure", 5);
        r.suites = vec![SuiteData {
            name: "browser".into(),
            group: "e2e".into(),
            failed: 1,
        }];
        let c = vec![commit("a", 0, vec![r, run(2, "docs", "success", 5)])];
        let e = evaluate_branch(&p, &c, t(100));
        assert_eq!(e.status, Status::Unstable);
        assert_eq!(e.reasons[0].code, "optional_suites_failed");
    }

    #[test]
    fn introduced_by_points_at_the_first_failing_commit() {
        let p = Policy::default();
        let commits = newest_first(vec![
            commit("a", 0, vec![run(1, "test", "success", 1)]),
            commit("b", 10, vec![run(2, "test", "failure", 11)]),
            commit("c", 20, vec![run(3, "test", "failure", 21)]),
        ]);
        let e = evaluate_branch(&p, &commits, t(100));
        assert_eq!(e.introduced_by.as_deref(), Some(&*"b".repeat(40)));
        assert_eq!(e.checks[0].introduced_by.as_deref(), Some(&*"b".repeat(40)));
    }

    #[test]
    fn coverage_benchmarks_security_and_rules() {
        let p = Policy::parse(
            r#"{"coverage":{"min_lines":80,"max_drop":2},
                "benchmarks":{"max_regression_pct":10,"baseline_commits":3},
                "security":{"max_critical":0,"max_high":2},
                "rules":[{"name":"few warnings","metric":"warnings","op":"<=","value":5,"effect":"unstable"}]}"#,
        )
        .unwrap();
        let with = |id, at, cov: f64, bench: f64| {
            let mut r = run(id, "test", "success", at);
            r.coverage_lines = Some(cov);
            r.benchmarks = vec![BenchData {
                name: "step".into(),
                value: bench,
                unit: "ns".into(),
                lower_is_better: true,
            }];
            r
        };
        let base = vec![
            commit("a", 0, vec![with(1, 1, 90.0, 100.0)]),
            commit("b", 10, vec![with(2, 11, 90.0, 104.0)]),
        ];
        let ok = newest_first(
            [
                base.clone(),
                vec![commit("c", 20, vec![with(3, 21, 89.0, 105.0)])],
            ]
            .concat(),
        );
        let e = evaluate_branch(&p, &ok, t(100));
        assert_eq!(e.status, Status::Passing, "{:?}", e.reasons);
        assert_eq!(e.coverage, Some(89.0));

        let dropped = newest_first(
            [
                base.clone(),
                vec![commit("c", 20, vec![with(3, 21, 85.0, 100.0)])],
            ]
            .concat(),
        );
        let e = evaluate_branch(&p, &dropped, t(100));
        assert_eq!(e.status, Status::Failing);
        assert_eq!(e.reasons[0].code, "coverage_dropped");

        let slow = newest_first(
            [
                base.clone(),
                vec![commit("c", 20, vec![with(3, 21, 90.0, 130.0)])],
            ]
            .concat(),
        );
        let e = evaluate_branch(&p, &slow, t(100));
        assert_eq!(e.status, Status::Unstable);
        assert_eq!(e.reasons[0].code, "benchmark_regressed");

        let mut r = with(3, 21, 90.0, 100.0);
        r.security = Some([0, 3, 0, 0]);
        r.warnings = 9;
        let e = evaluate_branch(
            &p,
            &newest_first([base, vec![commit("c", 20, vec![r])]].concat()),
            t(100),
        );
        assert_eq!(e.status, Status::Failing);
        let codes: Vec<_> = e.reasons.iter().map(|r| r.code).collect();
        assert_eq!(codes, vec!["security_high", "rule_broken"]);
    }

    #[test]
    fn min_tests_catches_a_suite_that_stopped_running() {
        let p = Policy {
            checks: vec![CheckPolicy {
                name: "test".into(),
                required: true,
                when_missing: WhenMissing::Fail,
                min_tests: Some(50),
                max_duration_minutes: None,
            }],
            ..Policy::default()
        };
        let c = vec![commit("a", 0, vec![run(1, "test", "success", 5)])];
        let e = evaluate_branch(&p, &c, t(100));
        assert_eq!(e.status, Status::Failing);
        assert_eq!(e.reasons[0].code, "too_few_tests");
    }

    #[test]
    fn unverified_reports_can_be_ignored() {
        let mut r = run(1, "test", "success", 5);
        r.verified = false;
        let c = vec![commit("a", 0, vec![r])];
        assert_eq!(
            evaluate_branch(&Policy::default(), &c, t(100)).status,
            Status::Passing
        );
        let p = Policy {
            require_verified: true,
            ..Policy::default()
        };
        assert_eq!(evaluate_branch(&p, &c, t(100)).status, Status::Unknown);
    }

    #[test]
    fn rules_scoped_to_a_check() {
        let p = Policy {
            rules: vec![Rule {
                name: "lint clean".into(),
                check: Some("lint".into()),
                metric: "warnings".into(),
                op: Op::Eq,
                value: 0.0,
                effect: Effect::Fail,
            }],
            ..Policy::default()
        };
        let mut test = run(1, "test", "success", 5);
        test.warnings = 4;
        let c = vec![commit("a", 0, vec![test])];
        assert_eq!(evaluate_branch(&p, &c, t(100)).status, Status::Passing);
    }

    #[test]
    fn uptime_over_days() {
        let p = Policy::default();
        let day = 24 * 60;
        let commits = newest_first(vec![
            commit("a", 0, vec![run(1, "test", "success", 0)]),
            commit("b", day, vec![run(2, "test", "failure", day)]),
            commit(
                "c",
                day + 12 * 60,
                vec![run(3, "test", "success", day + 12 * 60)],
            ),
        ]);
        let now = t(3 * day - 60);
        let h = history(&p, &commits, now);
        assert_eq!(h.len(), 3);
        let u = uptime(&h, now, 4);
        let statuses: Vec<_> = u.days.iter().map(|d| d.status).collect();
        assert_eq!(
            statuses,
            vec![
                Status::Unknown,
                Status::Passing,
                Status::Failing,
                Status::Passing
            ]
        );
        assert_eq!(u.days[3].date, "2026-11-03");
        // 71 hours known, failing for 12 of them.
        let expect = ((71.0 - 12.0) / 71.0 * 1000.0_f64).round() / 10.0;
        assert_eq!(u.healthy_pct, Some(expect));
    }
}
