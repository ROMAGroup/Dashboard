//! Fake software-health history for the demo database: a month of CI
//! reports for a few made-up projects, sent through the real ingest path so
//! the timeline, flaky tracking and statuses come out exactly as they would
//! live. Every name and number here is invented.

use chrono::{DateTime, Duration, Utc};
use health_report::{
    Benchmark, Commit, Conclusion, Coverage, Diagnostics, Failure, Report, Run, SecurityScan, Suite,
};
use rusqlite::{Connection, params};
use serde_json::json;

use super::store::{self, Auth};
use crate::db::ts;
use crate::error::AppResult;

/// Small deterministic generator so the demo looks the same every time.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
    fn jitter(&mut self, v: f64, pct: f64) -> f64 {
        let r = (self.next() % 2001) as f64 / 1000.0 - 1.0;
        v * (1.0 + r * pct / 100.0)
    }
}

fn sha(project: &str, i: usize) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(format!("{project}-{i}").as_bytes()))[..40].to_string()
}

const TITLES: &[&str] = &[
    "Tidy up the asset loader",
    "Add sprite batching",
    "Fix off-by-one in tile culling",
    "Speed up the physics broadphase",
    "Add save-game versioning",
    "Refactor input mapping",
    "Cache shader permutations",
    "Add controller rumble",
    "Make the camera follow smoother",
    "Split the ECS scheduler",
    "Add hot reload for scripts",
    "Fix audio crackle on pause",
    "Add frame-time histogram",
    "Bump dependencies",
    "Document the build steps",
];

struct Spec<'a> {
    check: &'a str,
    suites: &'a [(&'a str, &'a str, u64)],
}

#[allow(clippy::too_many_arguments)]
fn report(
    project: &str,
    check: &str,
    i: usize,
    attempt: u32,
    at: DateTime<Utc>,
    suites: Vec<Suite>,
    duration_ms: u64,
    coverage: Option<f64>,
    benchmarks: Vec<Benchmark>,
    security: Vec<SecurityScan>,
    warnings: u32,
) -> Report {
    let failed: u64 = suites.iter().map(|s| s.failed).sum();
    Report {
        schema: 1,
        project: project.into(),
        check: check.into(),
        commit: Commit {
            sha: sha(project, i),
            branch: "main".into(),
            committed_at: Some(ts(at)),
            title: Some(TITLES[i % TITLES.len()].into()),
            author: Some(["Jun Park", "Kit Marsh", "Sol Rivera"][i % 3].into()),
        },
        run: Run {
            provider: "github-actions".into(),
            id: format!("{}", 7_000_000 + i * 10),
            attempt,
            workflow: "CI".into(),
            job: check.into(),
            event: "push".into(),
            url: format!(
                "https://github.example/ROMAGroup/{project}/actions/runs/{}",
                7_000_000 + i * 10
            ),
            runner: "github-hosted".into(),
        },
        conclusion: if failed > 0 {
            Conclusion::Failure
        } else {
            Conclusion::Success
        },
        started_at: None,
        finished_at: None,
        duration_ms: Some(duration_ms),
        suites,
        coverage: coverage.map(|lines| Coverage {
            lines: (lines * 10.0).round() / 10.0,
            branches: Some(((lines - 12.0) * 10.0).round() / 10.0),
        }),
        benchmarks,
        security,
        diagnostics: Some(Diagnostics {
            errors: 0,
            warnings,
            samples: vec![],
        }),
        generated_at: None,
        tool: Some("dashboard-report/0.1.0".into()),
    }
}

fn suites(
    spec: &Spec,
    rng: &mut Rng,
    failing: &[(&str, &str, &str)],
    flaky: &[&str],
) -> Vec<Suite> {
    spec.suites
        .iter()
        .map(|(name, group, tests)| {
            let fails: Vec<&(&str, &str, &str)> = failing.iter().filter(|f| f.0 == *name).collect();
            let skipped = rng.range(0, 2);
            let failed = fails.len() as u64;
            Suite {
                name: name.to_string(),
                group: Some(group.to_string()),
                tests: *tests,
                passed: tests - failed - skipped,
                failed,
                skipped,
                duration_ms: Some(rng.range(2_000, 40_000)),
                failures: fails
                    .iter()
                    .map(|f| Failure {
                        test: f.1.to_string(),
                        message: f.2.to_string(),
                        file: Some(format!("src/{name}/mod.rs")),
                        line: Some(rng.range(20, 400) as u32),
                    })
                    .collect(),
                flaky: flaky
                    .iter()
                    .filter_map(|t| {
                        t.split_once('/')
                            .filter(|(s, _)| s == name)
                            .map(|(_, t)| t.to_string())
                    })
                    .collect(),
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn project(
    conn: &Connection,
    slug: &str,
    name: &str,
    repo: &str,
    visibility: &str,
    team: Option<i64>,
    policy: serde_json::Value,
    desc: &str,
) -> AppResult<store::Project> {
    let n = ts(Utc::now());
    conn.execute(
        "INSERT INTO projects (slug, name, description, repo, repo_id, default_branch, visibility, team_id, policy, created_by, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'main', ?6, ?7, ?8, 1, ?9, ?9)",
        params![slug, name, desc, repo, format!("{}", 100 + slug.len()), visibility, team, policy.to_string(), n],
    )?;
    Ok(store::project_by_slug(conn, slug)?.expect("just inserted"))
}

fn oidc(i: usize, check: &str, attempt: u32, at: DateTime<Utc>) -> Auth {
    Auth::Oidc {
        actor: ["jun", "kit", "sol"][i % 3].into(),
        jti: format!("seed-{check}-{i}-{attempt}-{}", at.timestamp()),
        expires_at: at + Duration::minutes(5),
    }
}

pub fn seed(conn: &mut Connection, slice_team: i64) -> AppResult<()> {
    let now = Utc::now();
    let mut rng = Rng(42);

    // Engine: a month of history with a fixed regression, a flaky test, a
    // coverage jump, a slower build, and a failure on the newest commits.
    let engine = project(
        conn,
        "engine",
        "Engine",
        "ROMAGroup/Engine",
        "public",
        None,
        json!({
            "checks": [{ "name": "test", "min_tests": 100 }, { "name": "bench", "required": false }],
            "groups": { "e2e": { "required": false } },
            "coverage": { "check": "test", "min_lines": 65, "max_drop": 3 },
            "benchmarks": { "max_regression_pct": 12 },
            "rules": [{ "name": "Few warnings", "metric": "warnings", "op": "<=", "value": 25, "effect": "unstable" }]
        }),
        "The studio's game engine: renderer, physics, ECS and tools.",
    )?;
    let test = Spec {
        check: "test",
        suites: &[
            ("math", "unit", 64),
            ("physics", "unit", 48),
            ("render", "unit", 37),
            ("ecs", "unit", 52),
            ("scene-load", "e2e", 9),
        ],
    };
    let n = 42;
    for i in 0..n {
        let at = now - Duration::hours(((n - i) as i64) * 17 + 3);
        let mut failing: Vec<(&str, &str, &str)> = vec![];
        if (18..=21).contains(&i) {
            failing.push(("physics", "broadphase_pairs_are_unique", "assertion `left == right` failed\n  left: 214\n right: 212\nduplicate pair (17, 92) after sweep"));
        }
        if i >= n - 2 {
            failing.push((
                "render",
                "sprite_batch_respects_depth",
                "expected draw order [3, 1, 2], got [1, 3, 2]\nat render::batch::tests",
            ));
            failing.push((
                "render",
                "atlas_padding_is_two_pixels",
                "texel bleed at (128, 64): alpha 0.12 > 0.0",
            ));
        }
        if i % 9 == 4 {
            failing.push((
                "scene-load",
                "loads_demo_level_under_two_seconds",
                "took 2.31s (limit 2.00s)",
            ));
        }
        let flaky: Vec<&str> = if i == 30 || i == 35 {
            vec!["ecs/parallel_query_is_deterministic"]
        } else {
            vec![]
        };
        let coverage = 66.0 + (i as f64) * 0.25 + if i >= 12 { 6.0 } else { 0.0 }
            - if i >= n - 2 { 0.6 } else { 0.0 };
        let duration = if i >= 25 {
            rng.range(330_000, 370_000)
        } else {
            rng.range(220_000, 260_000)
        };
        let s = suites(&test, &mut rng, &failing, &flaky);
        // Commit 30's first attempt failed on a timing test, the re-run passed.
        if i == 30 {
            let first = suites(
                &test,
                &mut rng,
                &[(
                    "ecs",
                    "parallel_query_is_deterministic",
                    "order differed between runs (seed 1977)",
                )],
                &[],
            );
            let r = report(
                "engine",
                "test",
                i,
                1,
                at,
                first,
                duration,
                Some(coverage),
                vec![],
                vec![],
                12,
            );
            store::store_report(
                conn,
                &engine,
                &r,
                &oidc(i, "test", 1, at),
                at + Duration::minutes(6),
            )?;
            let r = report(
                "engine",
                "test",
                i,
                2,
                at,
                s,
                duration,
                Some(coverage),
                vec![],
                vec![],
                12,
            );
            store::store_report(
                conn,
                &engine,
                &r,
                &oidc(i, "test", 2, at),
                at + Duration::minutes(14),
            )?;
        } else {
            let r = report(
                "engine",
                "test",
                i,
                1,
                at,
                s,
                duration,
                Some(coverage),
                vec![],
                vec![],
                rng.range(4, 18) as u32,
            );
            store::store_report(
                conn,
                &engine,
                &r,
                &oidc(i, "test", 1, at),
                at + Duration::minutes(6),
            )?;
        }
        let slow = if i >= 36 { 1.18 } else { 1.0 };
        let benches = vec![
            Benchmark {
                name: "physics_step".into(),
                value: rng.jitter(1840.0, 3.0).round(),
                unit: "ns".into(),
                lower_is_better: true,
            },
            Benchmark {
                name: "render_frame".into(),
                value: (rng.jitter(6.2, 3.0) * slow * 100.0).round() / 100.0,
                unit: "ms".into(),
                lower_is_better: true,
            },
            Benchmark {
                name: "ecs_iterate_10k".into(),
                value: rng.jitter(410.0, 4.0).round(),
                unit: "µs".into(),
                lower_is_better: true,
            },
        ];
        let r = report(
            "engine",
            "bench",
            i,
            1,
            at,
            vec![],
            rng.range(90_000, 110_000),
            None,
            benches,
            vec![],
            0,
        );
        store::store_report(
            conn,
            &engine,
            &r,
            &oidc(i, "bench", 1, at),
            at + Duration::minutes(9),
        )?;
    }

    // Dashboard: healthy, but a flaky browser test makes it unstable.
    let dash = project(
        conn,
        "dashboard",
        "Dashboard",
        "ROMAGroup/Dashboard",
        "studio",
        None,
        json!({ "checks": [{ "name": "server" }, { "name": "web" }], "security": { "max_critical": 0, "max_high": 0 } }),
        "This app.",
    )?;
    let server = Spec {
        check: "server",
        suites: &[
            ("api", "integration", 24),
            ("auth", "unit", 18),
            ("health", "unit", 31),
        ],
    };
    let web = Spec {
        check: "web",
        suites: &[("dates", "unit", 14), ("calendar", "e2e", 6)],
    };
    let n = 24;
    for i in 0..n {
        let at = now - Duration::hours(((n - i) as i64) * 28 + 2);
        for spec in [&server, &web] {
            let flaky: Vec<&str> = if spec.check == "web" && (i == 15 || i == n - 1) {
                vec!["calendar/drag_to_reschedule"]
            } else {
                vec![]
            };
            let s = suites(spec, &mut rng, &[], &flaky);
            let cov = if spec.check == "server" {
                Some(72.0 + i as f64 * 0.1)
            } else {
                None
            };
            let sec = if spec.check == "server" {
                vec![SecurityScan {
                    tool: "cargo-audit".into(),
                    critical: 0,
                    high: 0,
                    medium: if i < 10 { 1 } else { 0 },
                    low: 2,
                }]
            } else {
                vec![]
            };
            let r = report(
                "dashboard",
                spec.check,
                i,
                1,
                at,
                s,
                rng.range(80_000, 140_000),
                cov,
                vec![],
                sec,
                0,
            );
            store::store_report(
                conn,
                &dash,
                &r,
                &oidc(i, spec.check, 1, at),
                at + Duration::minutes(4),
            )?;
        }
    }

    // Tools: the newest commit is still waiting for its test job.
    let tools = project(
        conn,
        "tools",
        "Build tools",
        "ROMAGroup/Tools",
        "studio",
        None,
        json!({}),
        "Asset pipeline and packaging scripts.",
    )?;
    let lint = Spec {
        check: "lint",
        suites: &[],
    };
    let ttest = Spec {
        check: "test",
        suites: &[("packer", "unit", 41), ("importer", "unit", 27)],
    };
    let n = 12;
    for i in 0..n {
        let at = if i == n - 1 {
            now - Duration::minutes(12)
        } else {
            now - Duration::hours(((n - i) as i64) * 40)
        };
        for spec in [&lint, &ttest] {
            if i == n - 1 && spec.check == "test" {
                continue;
            }
            let s = suites(spec, &mut rng, &[], &[]);
            let r = report(
                "tools",
                spec.check,
                i,
                1,
                at,
                s,
                rng.range(30_000, 90_000),
                None,
                vec![],
                vec![],
                rng.range(0, 3) as u32,
            );
            store::store_report(
                conn,
                &tools,
                &r,
                &Auth::Token { token_id: 0 },
                at + Duration::minutes(3),
            )?;
        }
    }

    // Prototype: team-only, and nobody has pushed in almost two weeks.
    let proto = project(
        conn,
        "prototype",
        "Vertical slice prototype",
        "ROMAGroup/Prototype",
        "team",
        Some(slice_team),
        json!({ "stale_after_hours": 168 }),
        "Throwaway gameplay prototype for the vertical slice.",
    )?;
    let ptest = Spec {
        check: "test",
        suites: &[("gameplay", "unit", 22)],
    };
    for i in 0..8 {
        let at = now - Duration::days(40 - i as i64 * 3);
        let s = suites(&ptest, &mut rng, &[], &[]);
        let r = report(
            "prototype",
            "test",
            i,
            1,
            at,
            s,
            rng.range(40_000, 60_000),
            Some(58.0 + i as f64),
            vec![],
            vec![],
            0,
        );
        store::store_report(
            conn,
            &proto,
            &r,
            &oidc(i, "test", 1, at),
            at + Duration::minutes(2),
        )?;
    }

    // Website: public and passing.
    let site = project(
        conn,
        "website",
        "Website",
        "ROMAGroup/Website",
        "public",
        None,
        json!({ "coverage": { "min_lines": 80 } }),
        "The public studio site.",
    )?;
    let wtest = Spec {
        check: "test",
        suites: &[("pages", "unit", 33), ("links", "integration", 12)],
    };
    for i in 0..15 {
        let at = now - Duration::hours((15 - i as i64) * 44 + 5);
        let s = suites(&wtest, &mut rng, &[], &[]);
        let sec = vec![SecurityScan {
            tool: "npm audit".into(),
            critical: 0,
            high: 0,
            medium: 0,
            low: 1,
        }];
        let r = report(
            "website",
            "test",
            i,
            1,
            at,
            s,
            rng.range(50_000, 70_000),
            Some(90.0 + (i % 3) as f64 * 0.7),
            vec![],
            sec,
            0,
        );
        store::store_report(
            conn,
            &site,
            &r,
            &oidc(i, "test", 1, at),
            at + Duration::minutes(3),
        )?;
    }
    Ok(())
}
