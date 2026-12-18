//! `dashboard-report`: builds a sanitized summary of a CI job (tests,
//! coverage, benchmarks, security scans, diagnostics) and sends it to the ROMA
//! Dashboard.
//!
//! In GitHub Actions it authenticates with the job's OIDC token (no secret to
//! store; the job needs `permissions: id-token: write`). Anywhere else it uses
//! a project ingest token from the `DASHBOARD_TOKEN` environment variable.
//! Tokens are never accepted as command-line arguments, so they can't end up
//! in logs or process lists.

mod parse;
mod sc;

use std::process::Command;
use std::time::Duration;

use health_report::{Commit, Conclusion, Diagnostics, Report, Run, SCHEMA_VERSION, Suite};

const USAGE: &str = "dashboard-report: send a CI job's results to the ROMA Dashboard

USAGE:
    dashboard-report --server URL --project SLUG [OPTIONS]
    dashboard-report sc instance|server ...   SourceControl snapshot; see `sc --help`

WHAT TO SEND (all optional, repeat flags for more files; globs work):
    --junit [GROUP=]PATH    JUnit XML test results. GROUP puts the suites in a
                            group, e.g. --junit e2e=reports/e2e/*.xml
    --coverage PATH         lcov, Cobertura XML or a JSON coverage summary
    --bench PATH            Benchmarks: [{\"name\",\"value\",\"unit\",\"lower_is_better\"}]
    --sarif PATH            SARIF security scan results (counts only)
    --diagnostics PATH      Compiler or linter output (counts and a few
                            redacted examples only)

ABOUT THE RUN:
    --check NAME            Check name (default: the GitHub job id, else \"ci\")
    --outcome VALUE         success, failure or cancelled. In GitHub Actions
                            pass ${{ job.status }}. Default: failure if any
                            test failed, else success.
    --duration-ms N         How long the job took
    --run-id ID             CI run id (detected on GitHub, GitLab, Jenkins and
                            Buildkite; required elsewhere)
    --sha SHA --branch NAME Override the detected commit and branch

SENDING:
    --server URL            Dashboard address (or DASHBOARD_URL)
    --project SLUG          Project short name (or DASHBOARD_PROJECT)
    --audience AUD          OIDC audience (default: the server address)
    --dry-run               Print the report instead of sending it
    -h, --help              Show this help

AUTHENTICATION:
    GitHub Actions: OIDC, automatic when the job has id-token: write.
    Elsewhere: set DASHBOARD_TOKEN to a project ingest token.";

#[derive(Default)]
struct Args {
    server: Option<String>,
    project: Option<String>,
    check: Option<String>,
    junit: Vec<String>,
    coverage: Option<String>,
    bench: Vec<String>,
    sarif: Vec<String>,
    diagnostics: Vec<String>,
    outcome: Option<String>,
    duration_ms: Option<u64>,
    run_id: Option<String>,
    sha: Option<String>,
    branch: Option<String>,
    audience: Option<String>,
    dry_run: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match flag.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--server" => a.server = Some(val("--server")?),
            "--project" => a.project = Some(val("--project")?),
            "--check" => a.check = Some(val("--check")?),
            "--junit" => a.junit.push(val("--junit")?),
            "--coverage" => a.coverage = Some(val("--coverage")?),
            "--bench" => a.bench.push(val("--bench")?),
            "--sarif" => a.sarif.push(val("--sarif")?),
            "--diagnostics" => a.diagnostics.push(val("--diagnostics")?),
            "--outcome" => a.outcome = Some(val("--outcome")?),
            "--duration-ms" => {
                a.duration_ms = Some(
                    val("--duration-ms")?
                        .parse()
                        .map_err(|_| "--duration-ms must be a number")?,
                )
            }
            "--run-id" => a.run_id = Some(val("--run-id")?),
            "--sha" => a.sha = Some(val("--sha")?),
            "--branch" => a.branch = Some(val("--branch")?),
            "--audience" => a.audience = Some(val("--audience")?),
            "--dry-run" => a.dry_run = true,
            "--token" => {
                return Err("Don't pass tokens as arguments; set DASHBOARD_TOKEN instead.".into());
            }
            other => return Err(format!("unknown option {other:?}; see --help")),
        }
    }
    Ok(a)
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Expands globs; a pattern that matches nothing is an error so a typo can't
/// silently send an empty report.
fn files(pattern: &str) -> Result<Vec<std::path::PathBuf>, String> {
    let mut out: Vec<_> = glob::glob(pattern)
        .map_err(|e| format!("{pattern}: {e}"))?
        .filter_map(Result::ok)
        .filter(|p| p.is_file())
        .collect();
    out.sort();
    if out.is_empty() {
        return Err(format!("no files match {pattern}"));
    }
    Ok(out)
}

fn read(path: &std::path::Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > 200 * 1024 * 1024 {
        return Err(format!("{} is larger than 200 MB", path.display()));
    }
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

struct CiRun {
    provider: &'static str,
    id: String,
    attempt: u32,
    workflow: String,
    job: String,
    event: String,
    url: String,
    runner: String,
    sha: Option<String>,
    branch: Option<String>,
}

/// What the CI system says about this run.
fn detect_ci() -> Option<CiRun> {
    if env("GITHUB_ACTIONS").as_deref() == Some("true") {
        let id = env("GITHUB_RUN_ID")?;
        let attempt: u32 = env("GITHUB_RUN_ATTEMPT")
            .and_then(|a| a.parse().ok())
            .unwrap_or(1);
        let branch = env("GITHUB_REF").and_then(|r| {
            r.strip_prefix("refs/heads/")
                .map(str::to_string)
                .or_else(|| {
                    r.strip_prefix("refs/pull/")
                        .and_then(|p| p.split('/').next())
                        .map(|n| format!("pull/{n}"))
                })
                .or_else(|| r.strip_prefix("refs/tags/").map(|t| format!("tag/{t}")))
        });
        let url = match (env("GITHUB_SERVER_URL"), env("GITHUB_REPOSITORY")) {
            (Some(s), Some(r)) => format!("{s}/{r}/actions/runs/{id}/attempts/{attempt}"),
            _ => String::new(),
        };
        return Some(CiRun {
            provider: "github-actions",
            id,
            attempt,
            workflow: env("GITHUB_WORKFLOW").unwrap_or_default(),
            job: env("GITHUB_JOB").unwrap_or_default(),
            event: env("GITHUB_EVENT_NAME").unwrap_or_default(),
            url,
            runner: env("RUNNER_ENVIRONMENT").unwrap_or_default(),
            sha: env("GITHUB_SHA"),
            branch,
        });
    }
    if env("GITLAB_CI").is_some() {
        return Some(CiRun {
            provider: "gitlab-ci",
            id: env("CI_PIPELINE_ID")?,
            attempt: 1,
            workflow: env("CI_PIPELINE_NAME").unwrap_or_default(),
            job: env("CI_JOB_NAME").unwrap_or_default(),
            event: env("CI_PIPELINE_SOURCE").unwrap_or_default(),
            url: env("CI_PIPELINE_URL").unwrap_or_default(),
            runner: String::new(),
            sha: env("CI_COMMIT_SHA"),
            branch: env("CI_COMMIT_BRANCH")
                .or_else(|| env("CI_MERGE_REQUEST_IID").map(|n| format!("mr/{n}"))),
        });
    }
    if env("BUILDKITE").is_some() {
        return Some(CiRun {
            provider: "buildkite",
            id: env("BUILDKITE_BUILD_ID")?,
            attempt: env("BUILDKITE_RETRY_COUNT")
                .and_then(|a| a.parse::<u32>().ok())
                .map(|a| a + 1)
                .unwrap_or(1),
            workflow: env("BUILDKITE_PIPELINE_SLUG").unwrap_or_default(),
            job: env("BUILDKITE_STEP_KEY")
                .or_else(|| env("BUILDKITE_LABEL"))
                .unwrap_or_default(),
            event: env("BUILDKITE_SOURCE").unwrap_or_default(),
            url: env("BUILDKITE_BUILD_URL").unwrap_or_default(),
            runner: String::new(),
            sha: env("BUILDKITE_COMMIT"),
            branch: env("BUILDKITE_BRANCH"),
        });
    }
    if env("JENKINS_URL").is_some() {
        return Some(CiRun {
            provider: "jenkins",
            id: env("BUILD_TAG").or_else(|| env("BUILD_NUMBER"))?,
            attempt: 1,
            workflow: env("JOB_NAME").unwrap_or_default(),
            job: env("STAGE_NAME").unwrap_or_default(),
            event: String::new(),
            url: env("BUILD_URL")
                .filter(|u| u.starts_with("https://"))
                .unwrap_or_default(),
            runner: String::new(),
            sha: env("GIT_COMMIT"),
            branch: env("BRANCH_NAME")
                .or_else(|| env("GIT_BRANCH").map(|b| b.trim_start_matches("origin/").to_string())),
        });
    }
    None
}

fn build(a: &Args) -> Result<Report, String> {
    let project = a
        .project
        .clone()
        .or_else(|| env("DASHBOARD_PROJECT"))
        .ok_or("--project (or DASHBOARD_PROJECT) is required")?;
    let ci = detect_ci();
    let provider = ci.as_ref().map(|c| c.provider).unwrap_or("local");
    let run_id = a
        .run_id
        .clone()
        .or_else(|| ci.as_ref().map(|c| c.id.clone()))
        .ok_or("--run-id is required outside a supported CI system")?;
    let sha = a
        .sha
        .clone()
        .or_else(|| ci.as_ref().and_then(|c| c.sha.clone()))
        .or_else(|| git(&["rev-parse", "HEAD"]))
        .ok_or("couldn't find the commit; pass --sha")?
        .to_ascii_lowercase();
    let branch = a
        .branch
        .clone()
        .or_else(|| ci.as_ref().and_then(|c| c.branch.clone()))
        .or_else(|| git(&["rev-parse", "--abbrev-ref", "HEAD"]).filter(|b| b != "HEAD"))
        .ok_or("couldn't find the branch; pass --branch")?;
    let check = a
        .check
        .clone()
        .or_else(|| ci.as_ref().map(|c| c.job.clone()).filter(|j| !j.is_empty()))
        .unwrap_or_else(|| "ci".into());

    let mut suites: Vec<Suite> = vec![];
    for spec in &a.junit {
        let (group, pattern) = match spec.split_once('=') {
            Some((g, p)) if !g.contains('/') && !g.contains('*') => (Some(g), p),
            _ => (None, spec.as_str()),
        };
        for f in files(pattern)? {
            let parsed =
                parse::junit(&read(&f)?, group).map_err(|e| format!("{}: {e}", f.display()))?;
            for s in parsed {
                match suites.iter_mut().find(|x| x.name == s.name) {
                    Some(x) => {
                        x.tests += s.tests;
                        x.passed += s.passed;
                        x.failed += s.failed;
                        x.skipped += s.skipped;
                        x.duration_ms =
                            Some(x.duration_ms.unwrap_or(0) + s.duration_ms.unwrap_or(0));
                        x.failures.extend(s.failures);
                        x.flaky.extend(s.flaky);
                    }
                    None => suites.push(s),
                }
            }
        }
    }
    // Keep the first failure excerpts within the limit; counts stay exact.
    let mut room = health_report::limits::MAX_FAILURES;
    for s in &mut suites {
        s.failures.truncate(room);
        room -= s.failures.len();
    }
    let mut room = health_report::limits::MAX_FLAKY;
    for s in &mut suites {
        s.flaky.truncate(room);
        room -= s.flaky.len();
    }

    let coverage = match &a.coverage {
        Some(p) => {
            let f = files(p)?;
            Some(parse::coverage(&read(&f[0])?).map_err(|e| format!("{}: {e}", f[0].display()))?)
        }
        None => None,
    };
    let mut benchmarks = vec![];
    for p in &a.bench {
        for f in files(p)? {
            benchmarks.extend(
                parse::benchmarks(&read(&f)?).map_err(|e| format!("{}: {e}", f.display()))?,
            );
        }
    }
    let mut security = vec![];
    for p in &a.sarif {
        for f in files(p)? {
            security.extend(parse::sarif(&read(&f)?).map_err(|e| format!("{}: {e}", f.display()))?);
        }
    }
    let mut diagnostics: Option<Diagnostics> = None;
    for p in &a.diagnostics {
        for f in files(p)? {
            let d = parse::diagnostics(&read(&f)?);
            let acc = diagnostics.get_or_insert_with(Diagnostics::default);
            acc.errors += d.errors;
            acc.warnings += d.warnings;
            acc.samples.extend(d.samples);
            acc.samples.truncate(health_report::limits::MAX_SAMPLES);
        }
    }

    let failed: u64 = suites.iter().map(|s| s.failed).sum();
    let conclusion = match a.outcome.as_deref() {
        Some("success") if failed > 0 => Conclusion::Failure,
        Some("success") => Conclusion::Success,
        Some("failure") => Conclusion::Failure,
        Some("cancelled") => Conclusion::Cancelled,
        Some("skipped") => return Err("the job was skipped; nothing to report".into()),
        Some(o) => {
            return Err(format!(
                "--outcome must be success, failure or cancelled, not {o:?}"
            ));
        }
        None if failed > 0 => Conclusion::Failure,
        None => Conclusion::Success,
    };

    let mut report = Report {
        schema: SCHEMA_VERSION,
        project,
        check,
        commit: Commit {
            committed_at: git(&["log", "-1", "--format=%cI", &sha]),
            title: git(&["log", "-1", "--format=%s", &sha]),
            author: git(&["log", "-1", "--format=%an", &sha]),
            sha,
            branch,
        },
        run: Run {
            provider: provider.into(),
            id: run_id,
            attempt: ci.as_ref().map(|c| c.attempt).unwrap_or(1),
            workflow: ci.as_ref().map(|c| c.workflow.clone()).unwrap_or_default(),
            job: ci.as_ref().map(|c| c.job.clone()).unwrap_or_default(),
            event: ci.as_ref().map(|c| c.event.clone()).unwrap_or_default(),
            url: ci.as_ref().map(|c| c.url.clone()).unwrap_or_default(),
            runner: ci.as_ref().map(|c| c.runner.clone()).unwrap_or_default(),
        },
        conclusion,
        started_at: None,
        finished_at: None,
        duration_ms: a.duration_ms,
        suites,
        coverage,
        benchmarks,
        security,
        diagnostics,
        generated_at: Some(now_rfc3339()),
        tool: Some(format!("dashboard-report/{}", env!("CARGO_PKG_VERSION"))),
    };
    report.sanitize();
    report.validate()?;
    Ok(report)
}

/// RFC 3339 UTC from the system clock, without a date library.
fn now_rfc3339() -> String {
    rfc3339(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    )
}

/// RFC 3339 UTC for seconds since 1970.
fn rfc3339(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// HTTP client. Uses HTTPS_PROXY / HTTP_PROXY / ALL_PROXY from the
/// environment except for hosts in NO_PROXY and loopback addresses.
fn agent(server: &str) -> ureq::Agent {
    let host = server
        .split("://")
        .nth(1)
        .unwrap_or("")
        .split(['/', ':'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let no_proxy = env("NO_PROXY")
        .or_else(|| env("no_proxy"))
        .unwrap_or_default();
    let bypass = matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1")
        || no_proxy.split(',').map(str::trim).any(|n| {
            let n = n.trim_start_matches('.').to_ascii_lowercase();
            n == "*" || (!n.is_empty() && (host == n || host.ends_with(&format!(".{n}"))))
        });
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .try_proxy_from_env(!bypass)
        .user_agent(concat!("dashboard-report/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A GitHub Actions OIDC token for `audience`, when the job may have one.
fn github_oidc(agent: &ureq::Agent, audience: &str) -> Result<Option<String>, String> {
    let (Some(url), Some(token)) = (
        env("ACTIONS_ID_TOKEN_REQUEST_URL"),
        env("ACTIONS_ID_TOKEN_REQUEST_TOKEN"),
    ) else {
        return Ok(None);
    };
    let sep = if url.contains('?') { '&' } else { '?' };
    let res = agent
        .get(&format!("{url}{sep}audience={}", encode(audience)))
        .set("Authorization", &format!("bearer {token}"))
        .call()
        .map_err(|e| format!("couldn't get a GitHub OIDC token: {e}"))?;
    let v: serde_json::Value = res
        .into_json()
        .map_err(|e| format!("GitHub OIDC response: {e}"))?;
    Ok(v["value"].as_str().map(str::to_string))
}

/// The Dashboard's address from `--server` or DASHBOARD_URL: https, or plain
/// http on this machine only.
fn server_url(flag: Option<String>) -> Result<String, String> {
    let server = flag
        .or_else(|| env("DASHBOARD_URL"))
        .ok_or("--server (or DASHBOARD_URL) is required")?
        .trim_end_matches('/')
        .to_string();
    if !server.starts_with("https://")
        && !server.starts_with("http://localhost")
        && !server.starts_with("http://127.0.0.1")
    {
        return Err("--server must be https:// (plain http only for localhost)".into());
    }
    Ok(server)
}

fn send(a: &Args, report: &Report) -> Result<String, String> {
    let server = server_url(a.server.clone())?;
    let agent = agent(&server);
    let audience = a.audience.clone().unwrap_or_else(|| server.clone());
    let token = match github_oidc(&agent, &audience)? {
        Some(t) => t,
        None => env("DASHBOARD_TOKEN").ok_or(
            "No credentials. In GitHub Actions give the job `permissions: id-token: write`; elsewhere set DASHBOARD_TOKEN to a project ingest token.",
        )?,
    };
    let body = serde_json::to_string(report).map_err(|e| e.to_string())?;
    let url = format!("{server}/v1/ingest");
    let mut wait = [2u64, 5, 10].into_iter();
    loop {
        let res = agent
            .post(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json")
            .send_string(&body);
        match res {
            Ok(r) => {
                let v: serde_json::Value = r.into_json().unwrap_or_default();
                return Ok(format!(
                    "{} → {}{}",
                    v["url"].as_str().unwrap_or(&url),
                    v["status"].as_str().unwrap_or("?"),
                    if v["duplicate"] == true {
                        " (already received)"
                    } else {
                        ""
                    }
                ));
            }
            Err(ureq::Error::Status(code, r)) if code >= 500 || code == 429 => {
                let msg = r.into_string().unwrap_or_default();
                match wait.next() {
                    Some(s) => {
                        eprintln!("server answered {code}; retrying in {s}s");
                        std::thread::sleep(Duration::from_secs(s));
                    }
                    None => return Err(format!("server answered {code}: {msg}")),
                }
            }
            Err(ureq::Error::Status(code, r)) => {
                let v: serde_json::Value = r.into_json().unwrap_or_default();
                return Err(format!(
                    "the Dashboard refused the report ({code}): {}",
                    v["error"].as_str().unwrap_or("no reason given")
                ));
            }
            Err(e) => match wait.next() {
                Some(s) => {
                    eprintln!("{e}; retrying in {s}s");
                    std::thread::sleep(Duration::from_secs(s));
                }
                None => return Err(format!("couldn't reach the Dashboard: {e}")),
            },
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("sc") {
        if let Err(e) = sc::main(std::env::args().skip(2)) {
            eprintln!("dashboard-report sc: {e}");
            std::process::exit(1);
        }
        return;
    }
    let result = parse_args().and_then(|a| {
        let report = build(&a)?;
        let summary = format!(
            "{}@{} {}: {} tests, {} failed{}",
            report.project,
            &report.commit.sha[..7],
            report.check,
            report.tests_total(),
            report.tests_failed(),
            report
                .coverage
                .as_ref()
                .map(|c| format!(", {:.1}% coverage", c.lines))
                .unwrap_or_default()
        );
        if a.dry_run {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
            eprintln!("dry run: {summary}");
            return Ok(());
        }
        let where_ = send(&a, &report)?;
        println!("Sent {summary}\n{where_}");
        Ok(())
    });
    if let Err(e) = result {
        eprintln!("dashboard-report: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_format() {
        let s = now_rfc3339();
        assert_eq!(s.len(), 20);
        assert!(s.starts_with("20"));
        assert!(s.ends_with('Z'));
    }

    #[test]
    fn audience_is_url_encoded() {
        assert_eq!(encode("https://a.example/x"), "https%3A%2F%2Fa.example%2Fx");
    }
}
