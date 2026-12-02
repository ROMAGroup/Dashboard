//! Per-project health policy: which checks count, what fails them, and when
//! results go stale. Stored as JSON on the project; every field has a default,
//! so `{}` is a complete policy.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Policy {
    /// Branch whose newest commit is the project's status. Defaults to the
    /// project's default branch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// How long a commit may wait for its checks before a missing one counts.
    pub pending_minutes: u32,
    /// Results older than this make the status Stale. 0 turns it off.
    pub stale_after_hours: u32,
    /// Ignore reports sent with a project token; only GitHub-verified (OIDC)
    /// reports count.
    pub require_verified: bool,
    /// Checks this project expects. Order is kept for display.
    pub checks: Vec<CheckPolicy>,
    /// What to do with checks that report but aren't listed above.
    pub unlisted_checks: Unlisted,
    /// What a failing optional check (or optional suite group) does.
    pub optional_failure: Effect,
    /// What a flaky test or a pass-on-retry does.
    pub flaky: Effect,
    /// Suite groups (`unit`, `e2e`, ...). A group marked not required only
    /// makes its check unstable when it fails.
    pub groups: BTreeMap<String, GroupPolicy>,
    pub coverage: CoveragePolicy,
    pub benchmarks: BenchmarkPolicy,
    pub security: SecurityPolicy,
    /// Custom rules on any metric.
    pub rules: Vec<Rule>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            branch: None,
            pending_minutes: 60,
            stale_after_hours: 24 * 30,
            require_verified: false,
            checks: vec![],
            unlisted_checks: Unlisted::Required,
            optional_failure: Effect::Unstable,
            flaky: Effect::Unstable,
            groups: BTreeMap::new(),
            coverage: CoveragePolicy::default(),
            benchmarks: BenchmarkPolicy::default(),
            security: SecurityPolicy::default(),
            rules: vec![],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CheckPolicy {
    pub name: String,
    #[serde(default = "yes")]
    pub required: bool,
    /// When this check doesn't report for a commit (after `pending_minutes`):
    /// `fail`, or `use_previous` to carry the last result forward (for
    /// workflows that only run when certain paths change).
    #[serde(default)]
    pub when_missing: WhenMissing,
    /// Fewer tests than this fails the check, so a suite that silently stops
    /// running can't look green.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_tests: Option<u64>,
    /// Longer than this makes the check unstable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_duration_minutes: Option<f64>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WhenMissing {
    #[default]
    Fail,
    UsePrevious,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Unlisted {
    Required,
    Optional,
    Ignore,
}

/// What breaking a rule does to the check.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Ignore,
    Unstable,
    Fail,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GroupPolicy {
    #[serde(default = "yes")]
    pub required: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct CoveragePolicy {
    /// The check whose coverage is the project's coverage. Defaults to the
    /// first check, by name, that reports coverage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_lines: Option<f64>,
    /// Largest allowed drop in line coverage from the previous commit, in
    /// percentage points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_drop: Option<f64>,
    pub effect: Effect,
}

impl Default for CoveragePolicy {
    fn default() -> Self {
        CoveragePolicy {
            check: None,
            min_lines: None,
            max_drop: None,
            effect: Effect::Fail,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct BenchmarkPolicy {
    /// A benchmark this much worse than its baseline (percent) breaks the rule.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_regression_pct: Option<f64>,
    /// Baseline: median of the same benchmark on this many earlier commits.
    pub baseline_commits: u32,
    /// Benchmarks are noisy, so a regression makes the check unstable by default.
    pub effect: Effect,
}

impl Default for BenchmarkPolicy {
    fn default() -> Self {
        BenchmarkPolicy {
            max_regression_pct: Some(10.0),
            baseline_commits: 5,
            effect: Effect::Unstable,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct SecurityPolicy {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_critical: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_high: Option<u32>,
    /// Fail the project when no check reports a security scan.
    pub required: bool,
    pub effect: Effect,
}

impl Default for SecurityPolicy {
    fn default() -> Self {
        SecurityPolicy {
            max_critical: Some(0),
            max_high: None,
            required: false,
            effect: Effect::Fail,
        }
    }
}

/// `metric op value`, e.g. `warnings <= 50`. Applies to every check, or to
/// one when `check` is set. A check that doesn't report the metric skips it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    pub metric: String,
    pub op: Op,
    pub value: f64,
    #[serde(default = "fail")]
    pub effect: Effect,
}

fn fail() -> Effect {
    Effect::Fail
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Op {
    #[serde(rename = "<")]
    Lt,
    #[serde(rename = "<=")]
    Le,
    #[serde(rename = ">")]
    Gt,
    #[serde(rename = ">=")]
    Ge,
    #[serde(rename = "==")]
    Eq,
}

impl Op {
    pub fn holds(self, a: f64, b: f64) -> bool {
        match self {
            Op::Lt => a < b,
            Op::Le => a <= b,
            Op::Gt => a > b,
            Op::Ge => a >= b,
            Op::Eq => (a - b).abs() < 1e-9,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            Op::Ge => ">=",
            Op::Eq => "==",
        }
    }
}

/// Metrics a custom rule can use.
pub const METRICS: &[&str] = &[
    "tests.total",
    "tests.failed",
    "tests.skipped",
    "tests.flaky",
    "coverage.lines",
    "coverage.branches",
    "duration_minutes",
    "errors",
    "warnings",
    "security.critical",
    "security.high",
    "security.medium",
    "security.low",
];

impl Policy {
    /// Parses and checks a stored or submitted policy.
    pub fn parse(json: &str) -> Result<Policy, String> {
        let p: Policy = serde_json::from_str(json).map_err(|e| format!("Policy: {e}"))?;
        p.validate()?;
        Ok(p)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.pending_minutes > 7 * 24 * 60 {
            return Err("pending_minutes can be at most a week".into());
        }
        let mut seen = std::collections::HashSet::new();
        for c in &self.checks {
            if !health_report::is_check_name(&c.name) {
                return Err(format!("Check name {:?} isn't valid", c.name));
            }
            if !seen.insert(c.name.as_str()) {
                return Err(format!("Check {:?} is listed twice", c.name));
            }
            if c.max_duration_minutes
                .is_some_and(|m| !(m > 0.0 && m.is_finite()))
            {
                return Err("max_duration_minutes must be positive".into());
            }
        }
        let pct = |v: Option<f64>| v.is_none_or(|v| v.is_finite() && (0.0..=100.0).contains(&v));
        if !pct(self.coverage.min_lines) || !pct(self.coverage.max_drop) {
            return Err("Coverage limits are percentages between 0 and 100".into());
        }
        if self
            .benchmarks
            .max_regression_pct
            .is_some_and(|v| !(v.is_finite() && v >= 0.0))
        {
            return Err("max_regression_pct must be 0 or more".into());
        }
        if !(1..=50).contains(&self.benchmarks.baseline_commits) {
            return Err("baseline_commits must be between 1 and 50".into());
        }
        if self.rules.len() > 50 {
            return Err("At most 50 custom rules".into());
        }
        for r in &self.rules {
            if r.name.trim().is_empty() || r.name.len() > 100 {
                return Err("Every rule needs a name of up to 100 characters".into());
            }
            let bench = r
                .metric
                .strip_prefix("benchmark:")
                .is_some_and(|n| !n.is_empty());
            if !bench && !METRICS.contains(&r.metric.as_str()) {
                return Err(format!(
                    "Rule {:?}: unknown metric {:?}. Use one of {} or benchmark:<name>",
                    r.name,
                    r.metric,
                    METRICS.join(", ")
                ));
            }
            if !r.value.is_finite() {
                return Err(format!("Rule {:?} needs a finite value", r.name));
            }
        }
        if let Some(b) = &self.branch
            && !health_report::is_branch(b)
        {
            return Err("branch isn't a valid branch name".into());
        }
        Ok(())
    }

    pub fn check(&self, name: &str) -> Option<&CheckPolicy> {
        self.checks.iter().find(|c| c.name == name)
    }

    pub fn group_required(&self, group: &str) -> bool {
        self.groups.get(group).is_none_or(|g| g.required)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_policy_is_the_default() {
        assert_eq!(Policy::parse("{}").unwrap(), Policy::default());
    }

    #[test]
    fn rejects_unknown_fields_and_bad_rules() {
        assert!(Policy::parse(r#"{"pending": 3}"#).is_err());
        assert!(
            Policy::parse(r#"{"rules":[{"name":"x","metric":"vibes","op":"<","value":1}]}"#)
                .is_err()
        );
        let p = Policy::parse(
            r#"{"rules":[{"name":"fast","metric":"benchmark:step","op":"<=","value":5,"effect":"unstable"}],
                "checks":[{"name":"test","min_tests":10},{"name":"lint","required":false}],
                "groups":{"e2e":{"required":false}}}"#,
        )
        .unwrap();
        assert!(!p.group_required("e2e"));
        assert!(p.group_required("unit"));
        assert_eq!(p.check("test").unwrap().when_missing, WhenMissing::Fail);
        assert!(Policy::parse(r#"{"checks":[{"name":"a"},{"name":"a"}]}"#).is_err());
        assert!(Policy::parse(r#"{"coverage":{"min_lines":120}}"#).is_err());
    }
}
