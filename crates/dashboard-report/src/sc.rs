//! `dashboard-report sc`: sends a SourceControl snapshot to the Dashboard.
//!
//! `sc instance` describes one working copy (a directory made with `sc init`
//! or `sc clone`); `sc server` describes every repository under a directory
//! that clones push to. Everything comes from `sc`'s own `--json` output and
//! the size of each `.sc` directory. It sends counts and check results only:
//! never paths, file names, commit messages or the remote's address.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use health_report::sc::{SC_SCHEMA, ScCheck, ScDisk, ScKind, ScRepo, ScSnapshot};
use serde_json::Value;

pub const USAGE: &str = "dashboard-report sc: send a SourceControl snapshot to the ROMA Dashboard

USAGE:
    dashboard-report sc instance [--repo DIR] [OPTIONS]
    dashboard-report sc server --root DIR --id NAME [OPTIONS]

instance  One working copy (default: the current directory). Its id is the
          repository id in .sc/config.json.
server    Every repository directly under DIR (the directories clones push
          to). NAME is how the Dashboard tells this server apart.

OPTIONS:
    --name TEXT        Name people see (default: the id)
    --person NAME      Person responsible (default: SC_PERSON)
    --sc PATH          The sc program (default: sc on PATH)
    --server URL       Dashboard address (or DASHBOARD_URL)
    --project SLUG     Dashboard project, SourceControl's own (or
                       DASHBOARD_PROJECT; default sourcecontrol)
    --dry-run          Print the snapshot instead of sending it
    -h, --help         Show this help

Set DASHBOARD_TOKEN to the project's ingest token. Only counts and check
results are sent: never paths, file names, commit messages or the remote.";

/// Commits read per branch; enough for any repository today.
const LOG_LIMIT: &str = "1000000";

#[derive(Default, Debug)]
pub struct Args {
    pub kind: Option<ScKind>,
    pub repo: Option<PathBuf>,
    pub root: Option<PathBuf>,
    pub id: Option<String>,
    pub name: Option<String>,
    pub person: Option<String>,
    pub sc: Option<String>,
    pub server: Option<String>,
    pub project: Option<String>,
    pub dry_run: bool,
}

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = args.into_iter();
    while let Some(flag) = it.next() {
        let mut val = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match flag.as_str() {
            "-h" | "--help" => return Err(USAGE.into()),
            "instance" if a.kind.is_none() => a.kind = Some(ScKind::Instance),
            "server" if a.kind.is_none() => a.kind = Some(ScKind::Server),
            "--repo" => a.repo = Some(val("--repo")?.into()),
            "--root" => a.root = Some(val("--root")?.into()),
            "--id" => a.id = Some(val("--id")?),
            "--name" => a.name = Some(val("--name")?),
            "--person" => a.person = Some(val("--person")?),
            "--sc" => a.sc = Some(val("--sc")?),
            "--server" => a.server = Some(val("--server")?),
            "--project" => a.project = Some(val("--project")?),
            "--dry-run" => a.dry_run = true,
            "--token" => {
                return Err("Don't pass tokens as arguments; set DASHBOARD_TOKEN instead.".into());
            }
            other => return Err(format!("unknown option {other:?}; see --help")),
        }
    }
    match a.kind {
        None => Err("say which: `sc instance` or `sc server`; see --help".into()),
        Some(ScKind::Instance) if a.root.is_some() || a.id.is_some() => {
            Err("--root and --id are for `sc server`".into())
        }
        Some(ScKind::Server) if a.repo.is_some() => Err("--repo is for `sc instance`".into()),
        Some(ScKind::Server) if a.root.is_none() || a.id.is_none() => {
            Err("`sc server` needs --root DIR and --id NAME".into())
        }
        _ => Ok(a),
    }
}

/// Runs `sc` in `dir` and parses its JSON output.
fn sc_json(sc: &str, dir: &Path, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(sc)
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("couldn't run {sc}: {e}"))?;
    serde_json::from_slice(&out.stdout).map_err(|_| {
        format!(
            "`sc {}` gave no JSON (exit {}): {}",
            args.join(" "),
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        )
    })
}

fn sc_text(sc: &str, dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new(sc)
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("couldn't run {sc}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`sc {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `sc 0.1.0` → `0.1.0`.
pub fn version(text: &str) -> Option<String> {
    let v = text.split_whitespace().last()?;
    v.chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
        .then(|| v.to_string())
}

/// Ids of a `sc log --json` list, newest first.
pub fn log_ids(log: &Value) -> Vec<String> {
    log.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|c| c["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Commits ahead of and behind the remote, from both sides' newest-first
/// histories of the same branch: counted up to the newest commit they share.
/// `None` when they share none.
pub fn ahead_behind(local: &[String], remote: &[String]) -> Option<(u32, u32)> {
    let theirs: HashSet<&String> = remote.iter().collect();
    let ahead = local.iter().position(|id| theirs.contains(id))?;
    let behind = remote.iter().position(|id| *id == local[ahead])?;
    Some((ahead as u32, behind as u32))
}

fn check(v: &Value) -> ScCheck {
    match v["ok"].as_bool() {
        Some(true) => ScCheck::Ok,
        Some(false) => ScCheck::Failed,
        None => ScCheck::NotRun,
    }
}

/// Everything about one repository that both kinds report, from `sc`'s
/// outputs: branches, history of the branch, fsck, audit, leaks and locks.
pub fn repo_from(
    branch: &Value,
    log: &Value,
    fsck: &Value,
    audit: &Value,
    leaks: &Value,
    locks: &Value,
) -> ScRepo {
    let newest = log.as_array().and_then(|a| a.first());
    ScRepo {
        branches: branch["branches"].as_object().map_or(0, |b| b.len() as u32),
        commits: log.as_array().map_or(0, |a| a.len() as u64),
        last_commit_at: newest
            .and_then(|c| c["commit"]["time"].as_i64())
            .map(crate::rfc3339),
        fsck: check(fsck),
        journal: check(audit),
        leaks: leaks["leaks"].as_array().map(|l| l.len() as u32),
        locks: locks.as_array().map(|l| l.len() as u32),
        ..ScRepo::default()
    }
}

/// Number of files and total bytes under `dir`.
pub fn tree_size(dir: &Path) -> (u64, u64) {
    let (mut files, mut bytes) = (0, 0);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(e.path());
            } else {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    (files, bytes)
}

/// Repository id from `.sc/config.json`.
pub fn repo_id(dir: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(dir.join(".sc").join("config.json"))
        .map_err(|_| format!("{} is not a SourceControl repository", dir.display()))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!(".sc/config.json: {e}"))?;
    v["id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| ".sc/config.json has no id".into())
}

/// Total and free space from `df -Pk` output.
pub fn parse_df(text: &str) -> Option<ScDisk> {
    let line = text.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    let total: u64 = cols.get(1)?.parse().ok()?;
    let free: u64 = cols.get(3)?.parse().ok()?;
    (total > 0).then(|| ScDisk {
        total_bytes: total * 1024,
        free_bytes: free.min(total) * 1024,
    })
}

fn disk(dir: &Path) -> Option<ScDisk> {
    if cfg!(windows) {
        return None;
    }
    let out = Command::new("df").arg("-Pk").arg(dir).output().ok()?;
    out.status
        .success()
        .then(|| parse_df(&String::from_utf8_lossy(&out.stdout)))
        .flatten()
}

fn os() -> &'static str {
    match std::env::consts::OS {
        "linux" => "linux",
        "windows" => "windows",
        "macos" => "macos",
        _ => "other",
    }
}

/// The parts every repository needs, read with `sc`. `rev` picks the branch
/// whose history counts (`None` = the current one).
fn read_repo(sc: &str, dir: &Path, rev: Option<&str>) -> Result<(ScRepo, Vec<String>), String> {
    let mut log_args = vec!["log", "--json", "-n", LOG_LIMIT];
    log_args.extend(rev);
    let log = sc_json(sc, dir, &log_args)?;
    let mut repo = repo_from(
        &sc_json(sc, dir, &["branch", "--json"])?,
        &log,
        &sc_json(sc, dir, &["fsck", "--json"])?,
        &sc_json(sc, dir, &["audit", "--json"])?,
        &sc_json(sc, dir, &["leaks", "--json"])?,
        &sc_json(sc, dir, &["locks", "--json"]).unwrap_or(Value::Null),
    );
    (repo.objects, _) = tree_size(&dir.join(".sc").join("objects"));
    (_, repo.store_bytes) = tree_size(&dir.join(".sc"));
    Ok((repo, log_ids(&log)))
}

fn base(a: &Args, kind: ScKind, id: String, sc_version: String) -> ScSnapshot {
    ScSnapshot {
        schema: SC_SCHEMA.into(),
        project: a
            .project
            .clone()
            .or_else(|| crate::env("DASHBOARD_PROJECT"))
            .unwrap_or_else(|| "sourcecontrol".into()),
        kind,
        id,
        name: a.name.clone().unwrap_or_default(),
        person: a
            .person
            .clone()
            .or_else(|| crate::env("SC_PERSON"))
            .unwrap_or_default(),
        sc_version,
        os: os().into(),
        generated_at: crate::now_rfc3339(),
        repos: vec![],
        disk: None,
        service: None,
        not_measured: vec![],
        tool: Some(format!("dashboard-report/{}", env!("CARGO_PKG_VERSION"))),
    }
}

pub fn build(a: &Args) -> Result<ScSnapshot, String> {
    let sc = a.sc.clone().unwrap_or_else(|| "sc".into());
    let here = PathBuf::from(".");
    let ver =
        version(&sc_text(&sc, &here, &["--version"])?).ok_or("couldn't read `sc --version`")?;
    let mut s = match a.kind {
        Some(ScKind::Instance) => {
            let dir = a.repo.clone().unwrap_or(here);
            let mut s = base(a, ScKind::Instance, repo_id(&dir)?, ver);
            let (mut repo, local) = read_repo(&sc, &dir, None)?;
            let status = sc_json(&sc, &dir, &["status", "--json"])?;
            repo.changed_files = status["changes"].as_array().map(|c| c.len() as u32);
            repo.merging = Some(!status["merging"].is_null());
            // The remote's address stays on this machine: only whether one
            // is set and how far apart the two histories are leave it.
            let remote = sc_text(&sc, &dir, &["remote"])
                .ok()
                .filter(|r| !r.is_empty() && !r.starts_with("no remote"));
            repo.has_remote = Some(remote.is_some());
            match (remote, status["branch"].as_str()) {
                (Some(r), Some(b)) => {
                    let theirs =
                        sc_json(&sc, Path::new(&r), &["log", "--json", "-n", LOG_LIMIT, b])
                            .map(|l| log_ids(&l))
                            .unwrap_or_default();
                    match ahead_behind(&local, &theirs) {
                        Some((ahead, behind)) => {
                            (repo.ahead, repo.behind) = (Some(ahead), Some(behind))
                        }
                        None => s.not_measured.push(
                            "ahead/behind: the remote has no history in common with this branch"
                                .into(),
                        ),
                    }
                }
                (Some(_), None) => s
                    .not_measured
                    .push("ahead/behind: no current branch".into()),
                (None, _) => {}
            }
            s.disk = disk(&dir);
            s.repos.push(repo);
            s
        }
        Some(ScKind::Server) => {
            let root = a.root.clone().ok_or("--root is required")?;
            let mut s = base(a, ScKind::Server, a.id.clone().unwrap_or_default(), ver);
            let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
                .map_err(|e| format!("{}: {e}", root.display()))?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join(".sc").join("config.json").is_file())
                .collect();
            dirs.sort();
            if dirs.is_empty() {
                return Err(format!(
                    "no SourceControl repositories under {}",
                    root.display()
                ));
            }
            for d in dirs {
                let (mut repo, _) = read_repo(&sc, &d, None)?;
                repo.name = d
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                s.repos.push(repo);
            }
            s.disk = disk(&root);
            s.not_measured.push(
                "requests, clients, TLS and backups: SourceControl has no network server yet"
                    .into(),
            );
            s
        }
        None => return Err("say which: `sc instance` or `sc server`".into()),
    };
    if s.disk.is_none() {
        s.not_measured
            .push("disk space: not read on this system".into());
    }
    s.sanitize();
    s.validate()?;
    Ok(s)
}

pub fn send(a: &Args, s: &ScSnapshot) -> Result<String, String> {
    let server = crate::server_url(a.server.clone())?;
    let token =
        crate::env("DASHBOARD_TOKEN").ok_or("set DASHBOARD_TOKEN to the project's ingest token")?;
    let agent = crate::agent(&server);
    let body = serde_json::to_string(s).map_err(|e| e.to_string())?;
    let url = format!("{server}/v1/sourcecontrol");
    let mut wait = [2u64, 5].into_iter();
    loop {
        match agent
            .post(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json")
            .send_string(&body)
        {
            Ok(r) => {
                let v: Value = r.into_json().unwrap_or_default();
                let findings: Vec<&str> = v["findings"]
                    .as_array()
                    .map(|f| f.iter().filter_map(|x| x["text"].as_str()).collect())
                    .unwrap_or_default();
                let mut out = format!(
                    "{} → {}",
                    v["url"].as_str().unwrap_or(&url),
                    v["level"].as_str().unwrap_or("?")
                );
                for f in findings {
                    out.push_str(&format!("\n  - {f}"));
                }
                return Ok(out);
            }
            Err(ureq::Error::Status(code, r)) if code < 500 && code != 429 => {
                let v: Value = r.into_json().unwrap_or_default();
                return Err(format!(
                    "the Dashboard refused the snapshot ({code}): {}",
                    v["error"].as_str().unwrap_or("no reason given")
                ));
            }
            Err(e) => match wait.next() {
                Some(secs) => {
                    eprintln!("{e}; retrying in {secs}s");
                    std::thread::sleep(Duration::from_secs(secs));
                }
                None => return Err(format!("couldn't send the snapshot: {e}")),
            },
        }
    }
}

pub fn main(args: impl IntoIterator<Item = String>) -> Result<(), String> {
    let a = match parse_args(args) {
        Err(e) if e == USAGE => {
            println!("{USAGE}");
            return Ok(());
        }
        other => other?,
    };
    let s = build(&a)?;
    let summary = format!(
        "{:?} {} (sc {}): {} repositor{}",
        s.kind,
        s.id,
        s.sc_version,
        s.repos.len(),
        if s.repos.len() == 1 { "y" } else { "ies" }
    )
    .to_lowercase();
    if a.dry_run {
        println!(
            "{}",
            serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?
        );
        eprintln!("dry run: {summary}");
        return Ok(());
    }
    println!("Sent {summary}\n{}", send(&a, &s)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(v: &[&str]) -> Result<Args, String> {
        parse_args(v.iter().map(|s| s.to_string()))
    }

    #[test]
    fn arguments() {
        let a = args(&["instance", "--repo", "x", "--person", "Sam"]).unwrap();
        assert_eq!(
            (a.kind, a.repo, a.person.as_deref()),
            (Some(ScKind::Instance), Some("x".into()), Some("Sam"))
        );
        let a = args(&["server", "--root", "r", "--id", "host"]).unwrap();
        assert_eq!(
            (a.kind, a.id.as_deref()),
            (Some(ScKind::Server), Some("host"))
        );
        for (bad, why) in [
            (vec![], "say which"),
            (vec!["server", "--root", "r"], "needs --root DIR and --id"),
            (vec!["server", "--id", "h"], "needs --root DIR and --id"),
            (vec!["instance", "--id", "h"], "are for `sc server`"),
            (
                vec!["server", "--root", "r", "--id", "h", "--repo", "x"],
                "is for `sc instance`",
            ),
            (vec!["instance", "--token", "rdt_x"], "DASHBOARD_TOKEN"),
            (vec!["instance", "--repo"], "needs a value"),
            (vec!["instance", "server"], "unknown option"),
        ] {
            let e = args(&bad).unwrap_err();
            assert!(e.contains(why), "{bad:?}: {e}");
        }
        assert_eq!(args(&["--help"]).unwrap_err(), USAGE);
    }

    #[test]
    fn version_text() {
        assert_eq!(version("sc 0.1.0").as_deref(), Some("0.1.0"));
        assert_eq!(version("sc"), None);
        assert_eq!(version(""), None);
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn ahead_and_behind() {
        // In step.
        assert_eq!(
            ahead_behind(&ids(&["c", "b", "a"]), &ids(&["c", "b", "a"])),
            Some((0, 0))
        );
        // Two local commits not pushed.
        assert_eq!(
            ahead_behind(&ids(&["e", "d", "c", "a"]), &ids(&["c", "a"])),
            Some((2, 0))
        );
        // Three remote commits not pulled.
        assert_eq!(
            ahead_behind(&ids(&["c", "a"]), &ids(&["f", "e", "d", "c", "a"])),
            Some((0, 3))
        );
        // Both moved since "b".
        assert_eq!(
            ahead_behind(&ids(&["x", "b", "a"]), &ids(&["z", "y", "b", "a"])),
            Some((1, 2))
        );
        // Nothing shared, or nothing at all.
        assert_eq!(ahead_behind(&ids(&["x"]), &ids(&["y"])), None);
        assert_eq!(ahead_behind(&ids(&["x"]), &[]), None);
    }

    #[test]
    fn repo_from_sc_output() {
        // Shapes copied from real `sc ... --json` output.
        let branch = json!({"branches": {"main": "c6", "feature": "d1"}, "current": "main"});
        let log = json!([
            {"commit": {"by": {}, "format": 3, "message": "second", "parents": ["c6"], "time": 1797619551, "tree": "96"}, "id": "d1"},
            {"commit": {"by": {}, "format": 3, "message": "first", "parents": [], "time": 1797600000, "tree": "95"}, "id": "c6"}
        ]);
        let r = repo_from(
            &branch,
            &log,
            &json!({"ok": true, "problems": []}),
            &json!({"ok": false, "entries": 3, "problems": ["x"]}),
            &json!({"leaks": [{"path": "a"}, {"path": "b"}], "ok": false}),
            &json!([{"path": "art.png"}]),
        );
        assert_eq!((r.branches, r.commits), (2, 2));
        assert_eq!(r.last_commit_at.as_deref(), Some("2026-12-18T18:45:51Z"));
        assert_eq!((r.fsck, r.journal), (ScCheck::Ok, ScCheck::Failed));
        assert_eq!((r.leaks, r.locks), (Some(2), Some(1)));
        assert_eq!(log_ids(&log), ids(&["d1", "c6"]));
        // Nothing usable: zeros, not run, unknown.
        let r = repo_from(
            &Value::Null,
            &Value::Null,
            &Value::Null,
            &json!({}),
            &Value::Null,
            &Value::Null,
        );
        assert_eq!((r.branches, r.commits, r.last_commit_at), (0, 0, None));
        assert_eq!(
            (r.fsck, r.journal, r.leaks, r.locks),
            (ScCheck::NotRun, ScCheck::NotRun, None, None)
        );
    }

    #[test]
    fn df_output() {
        let text = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n/dev/sda1        1000      400       600      40% /\n";
        assert_eq!(
            parse_df(text),
            Some(ScDisk {
                total_bytes: 1_024_000,
                free_bytes: 614_400
            })
        );
        assert_eq!(parse_df("header only\n"), None);
        assert_eq!(parse_df("h\n/dev/x 0 0 0 0% /\n"), None);
        // Free never above total.
        assert_eq!(
            parse_df("h\n/dev/x 10 0 20 0% /\n").unwrap().free_bytes,
            10_240
        );
    }

    #[test]
    fn sizes_and_ids_from_disk() {
        let dir = std::env::temp_dir().join(format!("dr-sc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".sc").join("objects").join("ab")).unwrap();
        std::fs::write(
            dir.join(".sc").join("config.json"),
            r#"{"format":3,"id":"d8d8ea1d"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join(".sc").join("objects").join("ab").join("cd"),
            [0u8; 100],
        )
        .unwrap();
        std::fs::write(
            dir.join(".sc").join("objects").join("ab").join("ef"),
            [0u8; 50],
        )
        .unwrap();
        assert_eq!(tree_size(&dir.join(".sc").join("objects")), (2, 150));
        assert_eq!(tree_size(&dir.join(".sc")), (3, 150 + 28));
        assert_eq!(repo_id(&dir).unwrap(), "d8d8ea1d");
        assert!(
            repo_id(&dir.join("nope"))
                .unwrap_err()
                .contains("not a SourceControl repository")
        );
        std::fs::write(dir.join(".sc").join("config.json"), r#"{"format":3}"#).unwrap();
        assert!(repo_id(&dir).unwrap_err().contains("no id"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
