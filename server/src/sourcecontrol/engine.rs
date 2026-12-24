//! Judges SourceControl snapshots. Pure: no SQL, HTTP or clock.
//!
//! Three levels, each built on the one below:
//! - a **node** (one instance or one server) gets a level and findings from
//!   its newest snapshot (`assess`);
//! - the **product** is the roll-up of every node plus SourceControl's own
//!   CI health, which the caller adds (`summarize`).

use std::cmp::Ordering;
use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use health_report::sc::{ScCheck, ScKind, ScSnapshot};
use serde::Serialize;

/// An instance that hasn't reported for this long may be out of date.
pub const STALE_INSTANCE_DAYS: i64 = 7;
/// Servers report often; one silent for a day needs a look.
pub const STALE_SERVER_HOURS: i64 = 24;
/// Nodes silent for longer count as retired: listed, but not "active".
pub const ACTIVE_DAYS: i64 = 30;
pub const DISK_PROBLEM_PCT: f64 = 5.0;
pub const DISK_WARNING_PCT: f64 = 15.0;
pub const TLS_WARNING_DAYS: i64 = 14;
pub const BACKUP_WARNING_HOURS: i64 = 48;
/// Error rates are judged only with at least this many requests.
pub const MIN_REQUESTS: u64 = 100;
pub const ERROR_WARNING_PCT: f64 = 5.0;
pub const ERROR_PROBLEM_PCT: f64 = 20.0;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Stale,
    Warning,
    Problem,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Finding {
    pub level: Level,
    /// Stable machine name, e.g. `damaged`, for agents and counting.
    pub code: &'static str,
    pub text: String,
}

/// A version as numbers, then whether it is a pre-release (sorts lower).
fn version_key(v: &str) -> Option<(Vec<u64>, bool)> {
    let (main, pre) = match v.split_once(['-', '+']) {
        Some((m, rest)) => (m, v[m.len()..].starts_with('-') && !rest.is_empty()),
        None => (v, false),
    };
    let nums = main
        .split('.')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    Some((nums, pre))
}

/// Orders versions like `0.9.0 < 0.10.0` and `1.0.0-rc1 < 1.0.0`. Versions
/// that aren't numbers can't be ordered.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (an, ap) = version_key(a)?;
    let (bn, bp) = version_key(b)?;
    let len = an.len().max(bn.len());
    let pad = |v: &Vec<u64>| {
        (0..len)
            .map(|i| v.get(i).copied().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    Some(pad(&an).cmp(&pad(&bn)).then(bp.cmp(&ap)))
}

/// The newest of these versions, if any can be ordered.
pub fn latest_version<'a>(versions: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut best: Option<&str> = None;
    for v in versions {
        if version_key(v).is_none() {
            continue;
        }
        if best.is_none_or(|b| compare_versions(v, b) == Some(Ordering::Greater)) {
            best = Some(v);
        }
    }
    best.map(str::to_string)
}

fn age_text(d: Duration) -> String {
    if d.num_days() >= 2 {
        format!("{} days", d.num_days())
    } else {
        format!("{} hours", d.num_hours().max(1))
    }
}

fn parse(t: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(t)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Level and findings for one node's newest snapshot, received at `received`.
pub fn assess(
    s: &ScSnapshot,
    received: DateTime<Utc>,
    now: DateTime<Utc>,
    latest: Option<&str>,
) -> (Level, Vec<Finding>) {
    let mut f = Vec::new();
    let mut add = |level, code, text: String| f.push(Finding { level, code, text });
    let server = s.kind == ScKind::Server;
    for r in &s.repos {
        let at = if r.name.is_empty() {
            String::new()
        } else {
            format!(" in {}", r.name)
        };
        if r.fsck == ScCheck::Failed {
            add(
                Level::Problem,
                "damaged",
                format!("Damaged objects or branches{at}: run sc fsck."),
            );
        }
        if r.journal == ScCheck::Failed {
            add(
                Level::Problem,
                "journal",
                format!("The journal's hash chain doesn't verify{at}: run sc audit."),
            );
        }
        if let Some(n) = r.leaks.filter(|n| *n > 0) {
            add(
                Level::Problem,
                "leaks",
                format!("{n} public file(s) in history look like secrets{at}: run sc leaks."),
            );
        }
        if r.merging == Some(true) {
            add(
                Level::Warning,
                "merging",
                "A merge was started and not finished.".into(),
            );
        }
    }
    if let Some(d) = &s.disk {
        let pct = d.free_bytes as f64 * 100.0 / d.total_bytes as f64;
        let level = if pct < DISK_PROBLEM_PCT {
            Some(Level::Problem)
        } else if pct < DISK_WARNING_PCT {
            Some(Level::Warning)
        } else {
            None
        };
        if let Some(l) = level {
            add(l, "disk", format!("Only {pct:.1}% of the disk is free."));
        }
    }
    if let Some(svc) = &s.service {
        if let Some(exp) = svc.tls_expires_at.as_deref().and_then(parse) {
            if exp <= now {
                add(
                    Level::Problem,
                    "tls",
                    "The TLS certificate has expired.".into(),
                );
            } else if exp - now < Duration::days(TLS_WARNING_DAYS) {
                add(
                    Level::Warning,
                    "tls",
                    format!("The TLS certificate expires in {}.", age_text(exp - now)),
                );
            }
        }
        if let Some(b) = svc.last_backup_at.as_deref().and_then(parse)
            && now - b > Duration::hours(BACKUP_WARNING_HOURS)
        {
            add(
                Level::Warning,
                "backup",
                format!("The last backup was {} ago.", age_text(now - b)),
            );
        }
        if let (Some(req), Some(err)) = (svc.requests, svc.errors)
            && req >= MIN_REQUESTS
        {
            let pct = err as f64 * 100.0 / req as f64;
            let level = if pct > ERROR_PROBLEM_PCT {
                Some(Level::Problem)
            } else if pct > ERROR_WARNING_PCT {
                Some(Level::Warning)
            } else {
                None
            };
            if let Some(l) = level {
                add(l, "errors", format!("{pct:.1}% of requests failed."));
            }
        }
    }
    if let Some(l) = latest
        && compare_versions(&s.sc_version, l) == Some(Ordering::Less)
    {
        add(
            Level::Warning,
            "outdated",
            format!("Runs sc {}; the newest in use is {l}.", s.sc_version),
        );
    }
    let stale_after = if server {
        Duration::hours(STALE_SERVER_HOURS)
    } else {
        Duration::days(STALE_INSTANCE_DAYS)
    };
    let silent = now - received;
    if silent > stale_after {
        add(
            Level::Stale,
            "stale",
            format!(
                "No report for {}; this may be out of date.",
                age_text(silent)
            ),
        );
    }
    let worst = f.iter().map(|x| x.level).max().unwrap_or(Level::Ok);
    (worst, f)
}

/// One node as the product roll-up needs it.
pub struct NodeLevel<'a> {
    pub kind: ScKind,
    pub version: &'a str,
    pub os: &'a str,
    pub level: Level,
    pub codes: Vec<&'static str>,
    pub last_seen: DateTime<Utc>,
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Counts {
    pub total: u32,
    /// Reported in the last `ACTIVE_DAYS` days.
    pub active: u32,
    pub ok: u32,
    pub stale: u32,
    pub warning: u32,
    pub problem: u32,
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Split {
    pub name: String,
    pub instances: u32,
    pub servers: u32,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Issue {
    pub code: &'static str,
    pub nodes: u32,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Product {
    pub latest_version: Option<String>,
    pub instances: Counts,
    pub servers: Counts,
    /// Active nodes per version, newest version first.
    pub versions: Vec<Split>,
    /// Active nodes per operating system.
    pub os: Vec<Split>,
    /// Active nodes with each finding, most common first.
    pub issues: Vec<Issue>,
    /// Share of active nodes on the newest version, 0-100.
    pub on_latest_pct: Option<f64>,
}

pub fn summarize(nodes: &[NodeLevel], now: DateTime<Utc>) -> Product {
    let active = |n: &NodeLevel| now - n.last_seen <= Duration::days(ACTIVE_DAYS);
    let latest = latest_version(nodes.iter().filter(|n| active(n)).map(|n| n.version));
    let (mut instances, mut servers) = (Counts::default(), Counts::default());
    let mut versions: BTreeMap<String, Split> = BTreeMap::new();
    let mut os: BTreeMap<String, Split> = BTreeMap::new();
    let mut issues: BTreeMap<&'static str, u32> = BTreeMap::new();
    let (mut live, mut on_latest) = (0u32, 0u32);
    for n in nodes {
        let c = match n.kind {
            ScKind::Instance => &mut instances,
            ScKind::Server => &mut servers,
        };
        c.total += 1;
        *match n.level {
            Level::Ok => &mut c.ok,
            Level::Stale => &mut c.stale,
            Level::Warning => &mut c.warning,
            Level::Problem => &mut c.problem,
        } += 1;
        if !active(n) {
            continue;
        }
        c.active += 1;
        live += 1;
        if latest.as_deref() == Some(n.version) {
            on_latest += 1;
        }
        for (map, key) in [(&mut versions, n.version), (&mut os, n.os)] {
            let s = map.entry(key.to_string()).or_insert_with(|| Split {
                name: key.to_string(),
                ..Split::default()
            });
            match n.kind {
                ScKind::Instance => s.instances += 1,
                ScKind::Server => s.servers += 1,
            }
        }
        for code in &n.codes {
            *issues.entry(code).or_default() += 1;
        }
    }
    let mut versions: Vec<Split> = versions.into_values().collect();
    versions
        .sort_by(|a, b| compare_versions(&b.name, &a.name).unwrap_or_else(|| a.name.cmp(&b.name)));
    let mut issues: Vec<Issue> = issues
        .into_iter()
        .map(|(code, nodes)| Issue { code, nodes })
        .collect();
    issues.sort_by(|a, b| b.nodes.cmp(&a.nodes).then(a.code.cmp(b.code)));
    Product {
        on_latest_pct: (live > 0 && latest.is_some())
            .then_some(on_latest as f64 * 100.0 / live as f64),
        latest_version: latest,
        instances,
        servers,
        versions,
        os: os.into_values().collect(),
        issues,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use health_report::sc::{SC_SCHEMA, ScDisk, ScRepo, ScService};

    fn t(s: &str) -> DateTime<Utc> {
        parse(s).unwrap()
    }

    const NOW: &str = "2026-12-18T12:00:00Z";

    fn snap(kind: ScKind) -> ScSnapshot {
        ScSnapshot {
            schema: SC_SCHEMA.into(),
            project: "sourcecontrol".into(),
            kind,
            id: "a1".into(),
            name: "a1".into(),
            person: String::new(),
            sc_version: "0.2.0".into(),
            os: "linux".into(),
            generated_at: NOW.into(),
            repos: vec![ScRepo {
                branches: 1,
                commits: 3,
                fsck: ScCheck::Ok,
                journal: ScCheck::Ok,
                leaks: Some(0),
                ..Default::default()
            }],
            disk: None,
            service: None,
            not_measured: vec![],
            tool: None,
        }
    }

    fn codes(s: &ScSnapshot, received: &str, latest: Option<&str>) -> (Level, Vec<&'static str>) {
        let (l, f) = assess(s, t(received), t(NOW), latest);
        (l, f.iter().map(|x| x.code).collect())
    }

    #[test]
    fn versions_order_like_people_expect() {
        use Ordering::*;
        assert_eq!(compare_versions("0.9.0", "0.10.0"), Some(Less));
        assert_eq!(compare_versions("1.0", "1.0.0"), Some(Equal));
        assert_eq!(compare_versions("1.0.0-rc1", "1.0.0"), Some(Less));
        assert_eq!(compare_versions("1.0.0+b7", "1.0.0"), Some(Equal));
        assert_eq!(compare_versions("2.0.0", "1.9.9"), Some(Greater));
        assert_eq!(compare_versions("dev", "1.0.0"), None);
        assert_eq!(
            latest_version(["0.9.0", "dev", "0.10.0", "0.10.0-rc2"]).as_deref(),
            Some("0.10.0")
        );
        assert_eq!(latest_version(["dev"]), None);
    }

    #[test]
    fn a_healthy_instance_is_ok() {
        assert_eq!(
            codes(&snap(ScKind::Instance), NOW, Some("0.2.0")),
            (Level::Ok, vec![])
        );
    }

    #[test]
    fn broken_checks_and_leaks_are_problems() {
        for (edit, code) in [
            (
                (|r: &mut ScRepo| r.fsck = ScCheck::Failed) as fn(&mut ScRepo),
                "damaged",
            ),
            (|r| r.journal = ScCheck::Failed, "journal"),
            (|r| r.leaks = Some(2), "leaks"),
        ] {
            let mut s = snap(ScKind::Instance);
            edit(&mut s.repos[0]);
            assert_eq!(codes(&s, NOW, None), (Level::Problem, vec![code]));
        }
        // Not run is not a failure.
        let mut s = snap(ScKind::Instance);
        s.repos[0].fsck = ScCheck::NotRun;
        s.repos[0].journal = ScCheck::NotRun;
        s.repos[0].leaks = None;
        assert_eq!(codes(&s, NOW, None).0, Level::Ok);
    }

    #[test]
    fn server_findings_name_the_repository() {
        let mut s = snap(ScKind::Server);
        s.repos[0].name = "driftlight".into();
        s.repos[0].fsck = ScCheck::Failed;
        let (_, f) = assess(&s, t(NOW), t(NOW), None);
        assert!(f[0].text.contains("in driftlight"), "{}", f[0].text);
    }

    #[test]
    fn merging_and_old_versions_are_warnings() {
        let mut s = snap(ScKind::Instance);
        s.repos[0].merging = Some(true);
        assert_eq!(codes(&s, NOW, None), (Level::Warning, vec!["merging"]));
        let s = snap(ScKind::Instance);
        assert_eq!(
            codes(&s, NOW, Some("0.3.0")),
            (Level::Warning, vec!["outdated"])
        );
        assert_eq!(codes(&s, NOW, Some("0.2.0")).0, Level::Ok);
        assert_eq!(codes(&s, NOW, Some("0.1.0")).0, Level::Ok);
    }

    #[test]
    fn disk_thresholds() {
        for (free, want) in [
            (4, Some(Level::Problem)),
            (5, Some(Level::Warning)),
            (14, Some(Level::Warning)),
            (15, None),
        ] {
            let mut s = snap(ScKind::Server);
            s.disk = Some(ScDisk {
                total_bytes: 100,
                free_bytes: free,
            });
            let (l, c) = codes(&s, NOW, None);
            match want {
                Some(w) => assert_eq!((l, c), (w, vec!["disk"]), "free {free}"),
                None => assert_eq!(l, Level::Ok, "free {free}"),
            }
        }
    }

    #[test]
    fn service_thresholds() {
        let check = |svc: ScService| {
            let mut s = snap(ScKind::Server);
            s.service = Some(svc);
            codes(&s, NOW, None)
        };
        let tls = |at: &str| ScService {
            tls_expires_at: Some(at.into()),
            ..Default::default()
        };
        assert_eq!(
            check(tls("2026-12-18T11:00:00Z")),
            (Level::Problem, vec!["tls"])
        );
        assert_eq!(
            check(tls("2026-12-31T11:00:00Z")),
            (Level::Warning, vec!["tls"])
        );
        assert_eq!(check(tls("2027-01-02T13:00:00Z")).0, Level::Ok);
        let backup = |at: &str| ScService {
            last_backup_at: Some(at.into()),
            ..Default::default()
        };
        assert_eq!(
            check(backup("2026-12-16T11:00:00Z")),
            (Level::Warning, vec!["backup"])
        );
        assert_eq!(check(backup("2026-12-16T13:00:00Z")).0, Level::Ok);
        let errs = |req, err| ScService {
            requests: Some(req),
            errors: Some(err),
            ..Default::default()
        };
        assert_eq!(check(errs(100, 21)), (Level::Problem, vec!["errors"]));
        assert_eq!(check(errs(100, 20)), (Level::Warning, vec!["errors"]));
        assert_eq!(check(errs(100, 6)), (Level::Warning, vec!["errors"]));
        assert_eq!(check(errs(100, 5)).0, Level::Ok);
        // Too few requests to judge.
        assert_eq!(check(errs(99, 99)).0, Level::Ok);
    }

    #[test]
    fn silence_makes_a_node_stale_but_keeps_worse_findings() {
        let s = snap(ScKind::Instance);
        assert_eq!(codes(&s, "2026-12-11T12:00:00Z", None).0, Level::Ok);
        assert_eq!(
            codes(&s, "2026-12-11T11:00:00Z", None),
            (Level::Stale, vec!["stale"])
        );
        let s = snap(ScKind::Server);
        assert_eq!(codes(&s, "2026-12-17T12:00:00Z", None).0, Level::Ok);
        assert_eq!(codes(&s, "2026-12-17T11:00:00Z", None).0, Level::Stale);
        let mut s = snap(ScKind::Server);
        s.repos[0].leaks = Some(1);
        assert_eq!(
            codes(&s, "2026-12-01T00:00:00Z", None),
            (Level::Problem, vec!["leaks", "stale"])
        );
    }

    #[test]
    fn product_rolls_up_active_nodes() {
        let n = |kind, version, os, level, codes: Vec<&'static str>, seen: &str| NodeLevel {
            kind,
            version,
            os,
            level,
            codes,
            last_seen: t(seen),
        };
        let nodes = vec![
            n(ScKind::Instance, "0.2.0", "linux", Level::Ok, vec![], NOW),
            n(
                ScKind::Instance,
                "0.1.0",
                "windows",
                Level::Warning,
                vec!["outdated"],
                NOW,
            ),
            n(
                ScKind::Instance,
                "0.1.0",
                "windows",
                Level::Problem,
                vec!["leaks", "outdated"],
                NOW,
            ),
            n(
                ScKind::Server,
                "0.2.0",
                "linux",
                Level::Stale,
                vec!["stale"],
                "2026-12-16T12:00:00Z",
            ),
            // Retired: counted, never in the active roll-up, can't set latest.
            n(
                ScKind::Instance,
                "9.0.0",
                "macos",
                Level::Stale,
                vec!["stale"],
                "2026-11-01T00:00:00Z",
            ),
        ];
        let p = summarize(&nodes, t(NOW));
        assert_eq!(p.latest_version.as_deref(), Some("0.2.0"));
        assert_eq!(
            p.instances,
            Counts {
                total: 4,
                active: 3,
                ok: 1,
                stale: 1,
                warning: 1,
                problem: 1
            }
        );
        assert_eq!(
            p.servers,
            Counts {
                total: 1,
                active: 1,
                stale: 1,
                ..Default::default()
            }
        );
        let v: Vec<_> = p
            .versions
            .iter()
            .map(|s| (s.name.as_str(), s.instances, s.servers))
            .collect();
        assert_eq!(v, vec![("0.2.0", 1, 1), ("0.1.0", 2, 0)]);
        let o: Vec<_> =
            p.os.iter()
                .map(|s| (s.name.as_str(), s.instances, s.servers))
                .collect();
        assert_eq!(o, vec![("linux", 1, 1), ("windows", 2, 0)]);
        let i: Vec<_> = p.issues.iter().map(|i| (i.code, i.nodes)).collect();
        assert_eq!(i, vec![("outdated", 2), ("leaks", 1), ("stale", 1)]);
        assert_eq!(p.on_latest_pct, Some(50.0));
        let empty = summarize(&[], t(NOW));
        assert_eq!((empty.latest_version, empty.on_latest_pct), (None, None));
    }
}
