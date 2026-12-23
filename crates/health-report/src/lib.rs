//! The report a CI job sends to the ROMA Dashboard.
//!
//! A report is a structured, sanitized summary of one check (one CI job) on one
//! commit: test suites with counts and short failure excerpts, coverage,
//! benchmarks, security scan counts and diagnostics. It never carries full logs,
//! environment variables or files. Unknown fields are rejected so nothing else
//! can ride along.
//!
//! The uploader sanitizes before sending and the server sanitizes again on
//! receipt; the server's copy is the one that counts.

pub mod sc;

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;

/// Hard limits. A report over any of these is rejected, not truncated, except
/// for text fields, which are shortened.
pub mod limits {
    pub const MAX_SUITES: usize = 500;
    pub const MAX_FAILURES: usize = 200;
    pub const MAX_FLAKY: usize = 200;
    pub const MAX_BENCHMARKS: usize = 500;
    pub const MAX_SCANS: usize = 20;
    pub const MAX_SAMPLES: usize = 20;
    pub const MESSAGE_CHARS: usize = 2000;
    pub const NAME_CHARS: usize = 200;
    pub const MAX_TESTS: u64 = 10_000_000;
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// Format version, currently 1.
    pub schema: u32,
    /// Project slug in the Dashboard.
    pub project: String,
    /// Name of the check this report is for, e.g. `test` or `ci / lint`.
    /// One CI job usually reports one check.
    pub check: String,
    pub commit: Commit,
    pub run: Run,
    pub conclusion: Conclusion,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suites: Vec<Suite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub benchmarks: Vec<Benchmark>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub security: Vec<SecurityScan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<Diagnostics>,
    /// When the uploader built the report (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<String>,
    /// Uploader name and version, e.g. `dashboard-report/0.1.0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Commit {
    /// Full 40 (SHA-1) or 64 (SHA-256) character hex commit id.
    pub sha: String,
    /// Branch name without `refs/heads/`. For pull requests, `pull/<n>`.
    pub branch: String,
    /// Committer date (RFC 3339). Orders commits on a branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_at: Option<String>,
    /// First line of the commit message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// `github-actions`, `gitlab-ci`, `jenkins`, `buildkite` or `local`.
    pub provider: String,
    /// The CI system's run id. Together with attempt and check it makes the
    /// report unique, so sending the same report twice changes nothing.
    pub id: String,
    #[serde(default = "one")]
    pub attempt: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workflow: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub job: String,
    /// Trigger, e.g. `push`, `pull_request`, `schedule`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub event: String,
    /// Link to the run in the CI system, where the full logs stay.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// `github-hosted`, `self-hosted` or empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub runner: String,
}

fn one() -> u32 {
    1
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Conclusion {
    Success,
    Failure,
    Cancelled,
}

impl Conclusion {
    pub fn as_str(self) -> &'static str {
        match self {
            Conclusion::Success => "success",
            Conclusion::Failure => "failure",
            Conclusion::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    pub name: String,
    /// Suite group such as `unit`, `integration` or `e2e`. Policies can make a
    /// group optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub tests: u64,
    pub passed: u64,
    pub failed: u64,
    #[serde(default)]
    pub skipped: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Failed tests with a short excerpt each. At most 200 per report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<Failure>,
    /// Tests that failed and then passed on retry within this run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flaky: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub test: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    /// Line coverage, percent.
    pub lines: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branches: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Benchmark {
    pub name: String,
    pub value: f64,
    /// e.g. `ns`, `ms`, `MB`, `fps`.
    pub unit: String,
    #[serde(default = "yes")]
    pub lower_is_better: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SecurityScan {
    pub tool: String,
    #[serde(default)]
    pub critical: u32,
    #[serde(default)]
    pub high: u32,
    #[serde(default)]
    pub medium: u32,
    #[serde(default)]
    pub low: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Diagnostics {
    #[serde(default)]
    pub errors: u32,
    #[serde(default)]
    pub warnings: u32,
    /// A few short, redacted example messages. Never whole logs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<String>,
}

impl Report {
    pub fn tests_total(&self) -> u64 {
        self.suites.iter().map(|s| s.tests).sum()
    }
    pub fn tests_passed(&self) -> u64 {
        self.suites.iter().map(|s| s.passed).sum()
    }
    pub fn tests_failed(&self) -> u64 {
        self.suites.iter().map(|s| s.failed).sum()
    }
    pub fn tests_skipped(&self) -> u64 {
        self.suites.iter().map(|s| s.skipped).sum()
    }
    pub fn flaky_count(&self) -> u64 {
        self.suites.iter().map(|s| s.flaky.len() as u64).sum()
    }

    /// Redacts secrets and shortens text in place. Run before `validate`.
    pub fn sanitize(&mut self) {
        let short = |s: &mut String| *s = clean(s, limits::NAME_CHARS);
        short(&mut self.project);
        short(&mut self.check);
        if let Some(t) = &mut self.commit.title {
            *t = clean(t, limits::NAME_CHARS);
        }
        if let Some(a) = &mut self.commit.author {
            *a = clean(a, limits::NAME_CHARS);
        }
        for s in [
            &mut self.run.workflow,
            &mut self.run.job,
            &mut self.run.event,
            &mut self.run.runner,
        ] {
            short(s);
        }
        self.run.url = clean(&self.run.url, 500);
        for suite in &mut self.suites {
            short(&mut suite.name);
            if let Some(g) = &mut suite.group {
                short(g);
            }
            for f in &mut suite.failures {
                short(&mut f.test);
                f.message = clean(&f.message, limits::MESSAGE_CHARS);
                if let Some(file) = &mut f.file {
                    *file = clean(file, 300);
                }
            }
            for t in &mut suite.flaky {
                short(t);
            }
        }
        for b in &mut self.benchmarks {
            short(&mut b.name);
            short(&mut b.unit);
        }
        for s in &mut self.security {
            short(&mut s.tool);
        }
        if let Some(d) = &mut self.diagnostics {
            d.samples.truncate(limits::MAX_SAMPLES);
            for s in &mut d.samples {
                *s = clean(s, 500);
            }
        }
        if let Some(t) = &mut self.tool {
            short(t);
        }
    }

    /// Checks the report is well formed and within limits. The message says
    /// exactly what is wrong so a CI log shows how to fix it.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != SCHEMA_VERSION {
            return Err(format!(
                "schema must be {SCHEMA_VERSION}, got {}",
                self.schema
            ));
        }
        if !is_slug(&self.project) {
            return Err("project must be a slug: lowercase letters, digits and dashes".into());
        }
        if !is_check_name(&self.check) {
            return Err(
                "check must be 1-100 characters of letters, digits, spaces and . _ / : -".into(),
            );
        }
        if !is_sha(&self.commit.sha) {
            return Err("commit.sha must be a full 40 or 64 character lowercase hex id".into());
        }
        if !is_branch(&self.commit.branch) {
            return Err("commit.branch is not a valid branch name".into());
        }
        for (field, v) in [
            ("commit.committed_at", &self.commit.committed_at),
            ("started_at", &self.started_at),
            ("finished_at", &self.finished_at),
            ("generated_at", &self.generated_at),
        ] {
            if let Some(v) = v
                && !looks_like_rfc3339(v)
            {
                return Err(format!("{field} must be an RFC 3339 timestamp"));
            }
        }
        if !matches!(
            self.run.provider.as_str(),
            "github-actions" | "gitlab-ci" | "jenkins" | "buildkite" | "local"
        ) {
            return Err(
                "run.provider must be github-actions, gitlab-ci, jenkins, buildkite or local"
                    .into(),
            );
        }
        if self.run.id.is_empty()
            || self.run.id.len() > 100
            || !self
                .run
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c))
        {
            return Err("run.id must be 1-100 characters of letters, digits and - _ . :".into());
        }
        if self.run.attempt == 0 || self.run.attempt > 1000 {
            return Err("run.attempt must be between 1 and 1000".into());
        }
        if !self.run.url.is_empty() && !self.run.url.starts_with("https://") {
            return Err("run.url must be an https link".into());
        }
        if self.suites.len() > limits::MAX_SUITES {
            return Err(format!("at most {} suites", limits::MAX_SUITES));
        }
        let failures: usize = self.suites.iter().map(|s| s.failures.len()).sum();
        if failures > limits::MAX_FAILURES {
            return Err(format!(
                "at most {} failure excerpts per report; send the first ones",
                limits::MAX_FAILURES
            ));
        }
        let flaky: usize = self.suites.iter().map(|s| s.flaky.len()).sum();
        if flaky > limits::MAX_FLAKY {
            return Err(format!("at most {} flaky test names", limits::MAX_FLAKY));
        }
        for s in &self.suites {
            if s.name.trim().is_empty() {
                return Err("every suite needs a name".into());
            }
            if s.tests > limits::MAX_TESTS {
                return Err(format!("suite {:?} has too many tests", s.name));
            }
            let counted = s.passed.checked_add(s.failed);
            if counted.and_then(|n| n.checked_add(s.skipped)) != Some(s.tests) {
                return Err(format!(
                    "suite {:?}: passed + failed + skipped must equal tests",
                    s.name
                ));
            }
            if s.failures.len() as u64 > s.failed {
                return Err(format!(
                    "suite {:?} lists more failures than it counts",
                    s.name
                ));
            }
        }
        let mut names = std::collections::HashSet::new();
        for s in &self.suites {
            if !names.insert(s.name.as_str()) {
                return Err(format!("suite {:?} appears twice", s.name));
            }
        }
        if let Some(c) = &self.coverage
            && (!pct(c.lines) || c.branches.is_some_and(|b| !pct(b)))
        {
            return Err("coverage values must be percentages between 0 and 100".into());
        }
        if self.benchmarks.len() > limits::MAX_BENCHMARKS {
            return Err(format!("at most {} benchmarks", limits::MAX_BENCHMARKS));
        }
        let mut names = std::collections::HashSet::new();
        for b in &self.benchmarks {
            if b.name.trim().is_empty() || !b.value.is_finite() || b.value < 0.0 {
                return Err(format!(
                    "benchmark {:?} needs a name and a finite value of 0 or more",
                    b.name
                ));
            }
            if !names.insert(b.name.as_str()) {
                return Err(format!("benchmark {:?} appears twice", b.name));
            }
        }
        if self.security.len() > limits::MAX_SCANS {
            return Err(format!("at most {} security scans", limits::MAX_SCANS));
        }
        if self.security.iter().any(|s| s.tool.trim().is_empty()) {
            return Err("every security scan needs a tool name".into());
        }
        if self.conclusion == Conclusion::Success && self.tests_failed() > 0 {
            return Err("a report with failed tests can't conclude success".into());
        }
        Ok(())
    }
}

fn pct(v: f64) -> bool {
    v.is_finite() && (0.0..=100.0).contains(&v)
}

pub fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 60
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

pub fn is_check_name(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty()
        && t.len() == s.len()
        && s.chars().count() <= 100
        && s.chars()
            .all(|c| c.is_alphanumeric() || " ._/:-()".contains(c))
}

pub fn is_sha(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64)
        && s.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

pub fn is_branch(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && !s.starts_with('/')
        && !s.ends_with('/')
        && !s.contains("..")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./+@".contains(c))
}

pub(crate) fn looks_like_rfc3339(s: &str) -> bool {
    let b = s.as_bytes();
    s.len() >= 20
        && s.len() <= 40
        && b[4] == b'-'
        && b[7] == b'-'
        && (b[10] == b'T' || b[10] == b't')
        && b[13] == b':'
}

static ANSI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07]*\x07").unwrap());

static SECRETS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)",
            "[REDACTED PRIVATE KEY]",
        ),
        (r"\bgh[pousr]_[A-Za-z0-9]{20,}", "[REDACTED]"),
        (r"\bgithub_pat_[A-Za-z0-9_]{20,}", "[REDACTED]"),
        (r"\brdt_[A-Za-z0-9_-]{16,}", "[REDACTED]"),
        (r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", "[REDACTED]"),
        (r"\bAIza[0-9A-Za-z_-]{30,}", "[REDACTED]"),
        (r"\bxox[abposr]-[A-Za-z0-9-]{10,}", "[REDACTED]"),
        (r"\bsk-[A-Za-z0-9_-]{20,}", "[REDACTED]"),
        (
            r"\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}",
            "[REDACTED JWT]",
        ),
        (r"(?i)\b(bearer|basic|token)\s+[A-Za-z0-9._~+/=-]{12,}", "$1 [REDACTED]"),
        (r"(?i)(://)[^/\s:@]+:[^/\s@]+@", "${1}[REDACTED]@"),
        (
            r#"(?i)\b([A-Za-z0-9_]*(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|credentials?)[A-Za-z0-9_]*)(\s*[:=]\s*)("[^"\n]*"|'[^'\n]*'|[^\s,;]+)"#,
            "$1$2[REDACTED]",
        ),
    ]
    .into_iter()
    .map(|(p, r)| (Regex::new(p).unwrap(), r))
    .collect()
});

/// Removes terminal escapes and control characters, redacts anything that
/// looks like a credential, and shortens to `max` characters.
pub fn clean(s: &str, max: usize) -> String {
    let no_ansi = ANSI.replace_all(s, "");
    let mut out: String = no_ansi
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect();
    for (re, rep) in SECRETS.iter() {
        if re.is_match(&out) {
            out = re.replace_all(&out, *rep).into_owned();
        }
    }
    let trimmed = out.trim();
    if trimmed.chars().count() > max {
        let mut t: String = trimmed.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn sample() -> Report {
        Report {
            schema: 1,
            project: "engine".into(),
            check: "test".into(),
            commit: Commit {
                sha: "a".repeat(40),
                branch: "main".into(),
                committed_at: Some("2026-11-30T10:00:00Z".into()),
                title: Some("Add physics step".into()),
                author: None,
            },
            run: Run {
                provider: "github-actions".into(),
                id: "123".into(),
                attempt: 1,
                workflow: "CI".into(),
                job: "test".into(),
                event: "push".into(),
                url: "https://github.com/ROMAGroup/Engine/actions/runs/123".into(),
                runner: "github-hosted".into(),
            },
            conclusion: Conclusion::Failure,
            started_at: None,
            finished_at: None,
            duration_ms: Some(1000),
            suites: vec![Suite {
                name: "physics".into(),
                group: Some("unit".into()),
                tests: 3,
                passed: 2,
                failed: 1,
                skipped: 0,
                duration_ms: Some(20),
                failures: vec![Failure {
                    test: "step_is_stable".into(),
                    message: "assertion failed".into(),
                    file: None,
                    line: None,
                }],
                flaky: vec![],
            }],
            coverage: Some(Coverage {
                lines: 81.5,
                branches: None,
            }),
            benchmarks: vec![],
            security: vec![],
            diagnostics: None,
            generated_at: None,
            tool: None,
        }
    }

    #[test]
    fn valid_report_passes() {
        sample().validate().unwrap();
    }

    #[test]
    fn rejects_inconsistent_or_unsafe_reports() {
        let mut r = sample();
        r.suites[0].passed = 3;
        assert!(r.validate().unwrap_err().contains("must equal"));

        let mut r = sample();
        r.conclusion = Conclusion::Success;
        assert!(r.validate().is_err(), "failed tests can't be a success");

        let mut r = sample();
        r.commit.sha = "abc".into();
        assert!(r.validate().is_err());

        let mut r = sample();
        r.commit.branch = "../main".into();
        assert!(r.validate().is_err());

        let mut r = sample();
        r.run.url = "javascript:alert(1)".into();
        assert!(r.validate().is_err());

        let mut r = sample();
        r.coverage = Some(Coverage {
            lines: f64::NAN,
            branches: None,
        });
        assert!(r.validate().is_err());

        let mut r = sample();
        r.suites.push(r.suites[0].clone());
        assert!(r.validate().unwrap_err().contains("twice"));
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let mut v = serde_json::to_value(sample()).unwrap();
        v["env"] = serde_json::json!({ "AWS_SECRET": "x" });
        assert!(serde_json::from_value::<Report>(v).is_err());
        let mut v = serde_json::to_value(sample()).unwrap();
        v["suites"][0]["log"] = serde_json::json!("full log");
        assert!(serde_json::from_value::<Report>(v).is_err());
    }

    #[test]
    fn clean_redacts_secrets_and_escapes() {
        let s = "\x1b[31mFAIL\x1b[0m token=ghp_abcdefghijklmnopqrstuvwxyz0123456789 \
                 url https://bob:hunter2@studio.example/x AWS_SECRET_ACCESS_KEY=abc123 \
                 Authorization: Bearer abcdefghijklmnop.qrstu";
        let c = clean(s, 1000);
        assert!(c.starts_with("FAIL"), "{c}");
        assert!(!c.contains("ghp_"), "{c}");
        assert!(!c.contains("hunter2"), "{c}");
        assert!(!c.contains("abc123"), "{c}");
        assert!(!c.contains("abcdefghijklmnop"), "{c}");
        assert!(!c.contains('\x1b'));
        let key = "x\n-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----\ny";
        assert_eq!(clean(key, 1000), "x\n[REDACTED PRIVATE KEY]\ny");
        // Ordinary test output survives.
        let ok = "expected 3, got 4 at src/physics.rs:42";
        assert_eq!(clean(ok, 1000), ok);
        // Commit ids are not mistaken for secrets.
        let sha = "a".repeat(40);
        assert_eq!(clean(&sha, 1000), sha);
    }

    #[test]
    fn counts_that_only_add_up_by_overflowing_are_refused() {
        let mut r = sample();
        r.suites[0].tests = 1;
        r.suites[0].failed = 2;
        r.suites[0].passed = u64::MAX;
        assert!(r.validate().unwrap_err().contains("must equal"));
    }

    #[test]
    fn reports_over_a_limit_are_refused() {
        use limits::*;
        type Edit = fn(&mut Report);
        let over: Vec<(&str, Edit)> = vec![
            ("schema", |r| r.schema = 2),
            ("project", |r| r.project = "../engine".into()),
            ("check", |r| r.check = "<b>".into()),
            ("run.provider", |r| r.run.provider = "other".into()),
            ("run.id", |r| r.run.id = "1/2".into()),
            ("run.id", |r| r.run.id = "1".repeat(101)),
            ("run.attempt", |r| r.run.attempt = 0),
            ("run.attempt", |r| r.run.attempt = 1001),
            ("generated_at", |r| r.generated_at = Some("soon".into())),
            ("suites", |r| {
                r.suites[0].failures.clear();
                r.suites = vec![r.suites[0].clone(); MAX_SUITES + 1];
            }),
            ("failure excerpts", |r| {
                r.suites[0].tests = MAX_FAILURES as u64 + 3;
                r.suites[0].failed = MAX_FAILURES as u64 + 1;
                r.suites[0].failures = vec![r.suites[0].failures[0].clone(); MAX_FAILURES + 1];
            }),
            ("more failures than it counts", |r| {
                let f = r.suites[0].failures[0].clone();
                r.suites[0].failures.push(f);
            }),
            ("flaky", |r| {
                r.suites[0].flaky = vec!["t".into(); MAX_FLAKY + 1]
            }),
            ("too many tests", |r| {
                r.suites[0].tests = MAX_TESTS + 1;
                r.suites[0].passed = MAX_TESTS;
            }),
            ("benchmarks", |r| {
                r.benchmarks = (0..=MAX_BENCHMARKS)
                    .map(|i| Benchmark {
                        name: format!("b{i}"),
                        value: 1.0,
                        unit: "ms".into(),
                        lower_is_better: true,
                    })
                    .collect();
            }),
            ("finite", |r| {
                r.benchmarks = vec![Benchmark {
                    name: "b".into(),
                    value: f64::INFINITY,
                    unit: "ms".into(),
                    lower_is_better: true,
                }]
            }),
            ("security scans", |r| {
                r.security = vec![
                    SecurityScan {
                        tool: "audit".into(),
                        critical: 0,
                        high: 0,
                        medium: 0,
                        low: 0,
                    };
                    MAX_SCANS + 1
                ]
            }),
        ];
        for (want, edit) in over {
            let mut r = sample();
            edit(&mut r);
            let e = r.validate().expect_err(want);
            assert!(e.contains(want), "{want}: {e}");
        }
    }

    /// Each kind of secret alone, with no `token=` beside it to give it away.
    #[test]
    fn every_kind_of_secret_is_redacted_on_its_own() {
        let x = "Zq7".repeat(12);
        for secret in [
            format!("ghp_{x}"),
            format!("gho_{x}"),
            format!("github_pat_{x}"),
            format!("rdt_{x}"),
            format!("AKIA{}", "Q7".repeat(8)),
            format!("ASIA{}", "Q7".repeat(8)),
            format!("AIza{x}"),
            format!("xoxb-{x}"),
            format!("sk-{x}"),
            format!("eyJ{x}.{x}.{x}"),
            format!("Basic {x}"),
            format!("https://kit:{x}@studio.example/a"),
            format!("DB_PASSWORD: \"{x} {x}\""),
            format!("api-key='{x} {x}'"),
            // Cut off before its last line.
            format!("-----BEGIN PRIVATE KEY-----\n{x}\n{x}"),
        ] {
            let c = clean(&format!("saw {secret} here"), 1000);
            assert!(c.starts_with("saw "), "{c}");
            for part in ["Zq7", "Q7Q7"] {
                assert!(!c.contains(part), "{secret} became {c}");
            }
        }
    }

    /// A secret in any text field, split by a colour code or not, is gone
    /// before the report is stored. A new text field belongs in here.
    #[test]
    fn sanitize_covers_every_text_field() {
        let secret = format!("a\u{7}b gh\u{1b}[31mp_{} c", "Zq7".repeat(12));
        let t = || secret.clone();
        let mut r = sample();
        r.project = t();
        r.check = t();
        r.commit.title = Some(t());
        r.commit.author = Some(t());
        r.run.workflow = t();
        r.run.job = t();
        r.run.event = t();
        r.run.url = t();
        r.run.runner = t();
        r.suites[0].name = t();
        r.suites[0].group = Some(t());
        r.suites[0].failures[0] = Failure {
            test: t(),
            message: t(),
            file: Some(t()),
            line: None,
        };
        r.suites[0].flaky = vec![t()];
        r.benchmarks = vec![Benchmark {
            name: t(),
            value: 1.0,
            unit: t(),
            lower_is_better: true,
        }];
        r.security = vec![SecurityScan {
            tool: t(),
            critical: 0,
            high: 0,
            medium: 0,
            low: 0,
        }];
        r.diagnostics = Some(Diagnostics {
            errors: 1,
            warnings: 0,
            samples: vec![t(); limits::MAX_SAMPLES + 5],
        });
        r.tool = Some(t());
        r.sanitize();
        let out = serde_json::to_string(&r).unwrap();
        assert!(!out.contains("Zq7"), "{out}");
        assert!(!out.contains("\\u00"), "a control character: {out}");
        assert_eq!(
            out.matches("ab [REDACTED] c").count(),
            19 + limits::MAX_SAMPLES
        );
        assert_eq!(r.diagnostics.unwrap().samples.len(), limits::MAX_SAMPLES);
    }

    #[test]
    fn clean_truncates_by_characters() {
        let c = clean(&"é".repeat(50), 10);
        assert_eq!(c.chars().count(), 10);
        assert!(c.ends_with('…'));
    }

    #[test]
    fn sanitize_shortens_messages() {
        let mut r = sample();
        r.suites[0].failures[0].message = "x".repeat(10_000);
        r.sanitize();
        assert_eq!(
            r.suites[0].failures[0].message.chars().count(),
            limits::MESSAGE_CHARS
        );
        r.validate().unwrap();
    }
}
