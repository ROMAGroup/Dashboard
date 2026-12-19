//! Fake SourceControl installations for `seed-demo`: a few developers'
//! working copies and two servers, with a week of history, so the
//! SourceControl tab and the usage guide have something to show.

use chrono::{DateTime, Duration, Utc};
use health_report::sc::{SC_SCHEMA, ScCheck, ScDisk, ScKind, ScRepo, ScSnapshot};
use rusqlite::Connection;
use serde_json::json;

use crate::error::AppResult;
use crate::health::seed::project;

const GB: u64 = 1024 * 1024 * 1024;

fn t(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

struct Inst {
    id: &'static str,
    name: &'static str,
    person: &'static str,
    version: &'static str,
    os: &'static str,
    /// Hours since the newest snapshot.
    last_hours: i64,
    changed: u32,
    ahead: u32,
    behind: u32,
    merging: bool,
    fsck: ScCheck,
    leaks: u32,
    free_pct: u64,
}

fn instance(i: &Inst, at: DateTime<Utc>, step: u64) -> ScSnapshot {
    ScSnapshot {
        schema: SC_SCHEMA.into(),
        project: "sourcecontrol".into(),
        kind: ScKind::Instance,
        id: i.id.into(),
        name: i.name.into(),
        person: i.person.into(),
        sc_version: i.version.into(),
        os: i.os.into(),
        generated_at: t(at),
        repos: vec![ScRepo {
            branches: 3,
            commits: 410 + step * 6,
            objects: 5200 + step * 70,
            store_bytes: (180 + step * 3) * 1024 * 1024,
            last_commit_at: Some(t(at - Duration::hours(2))),
            fsck: i.fsck,
            journal: ScCheck::Ok,
            leaks: Some(i.leaks),
            changed_files: Some(i.changed),
            merging: Some(i.merging),
            has_remote: Some(true),
            ahead: Some(i.ahead),
            behind: Some(i.behind),
            locks: Some(0),
            ..Default::default()
        }],
        disk: Some(ScDisk {
            total_bytes: 512 * GB,
            free_bytes: 512 * GB * i.free_pct / 100,
        }),
        service: None,
        not_measured: if i.os == "windows" {
            vec!["Free disk space: not read on Windows yet.".into()]
        } else {
            vec![]
        },
        tool: Some("dashboard-report".into()),
    }
}

fn server(id: &str, name: &str, at: DateTime<Utc>, step: u64, free_pct: u64) -> ScSnapshot {
    let repo = |n: &str, commits: u64| ScRepo {
        name: n.into(),
        branches: 1,
        commits: commits + step * 4,
        objects: commits * 12,
        store_bytes: commits * 90 * 1024,
        last_commit_at: Some(t(at - Duration::hours(1))),
        fsck: ScCheck::Ok,
        journal: ScCheck::Ok,
        leaks: Some(0),
        ..Default::default()
    };
    ScSnapshot {
        schema: SC_SCHEMA.into(),
        project: "sourcecontrol".into(),
        kind: ScKind::Server,
        id: id.into(),
        name: name.into(),
        person: String::new(),
        sc_version: "0.4.0".into(),
        os: "linux".into(),
        generated_at: t(at),
        repos: vec![repo("engine", 1800), repo("game", 950), repo("tools", 400)],
        disk: Some(ScDisk {
            total_bytes: 2048 * GB,
            free_bytes: 2048 * GB * free_pct / 100,
        }),
        service: None,
        not_measured: vec![
            "Requests, errors, clients, TLS and backups: SourceControl has no network server yet."
                .into(),
        ],
        tool: Some("dashboard-report".into()),
    }
}

pub fn seed(conn: &mut Connection) -> AppResult<()> {
    let now = Utc::now();
    let p = project(
        conn,
        "sourcecontrol",
        "SourceControl",
        "ROMAGroup/SourceControl",
        "public",
        None,
        json!({ "checks": [{ "name": "test" }] }),
        "ROMA's own version control: the product, every working copy and the servers.",
    )?;
    let ok = ScCheck::Ok;
    let insts = [
        Inst {
            id: "3f9a2c71e0b45d18",
            name: "Engine copy",
            person: "Jun Park",
            version: "0.4.0",
            os: "linux",
            last_hours: 1,
            changed: 4,
            ahead: 2,
            behind: 0,
            merging: false,
            fsck: ok,
            leaks: 0,
            free_pct: 61,
        },
        Inst {
            id: "8b04e6d29c7a1f53",
            name: "Game copy",
            person: "Kit Marsh",
            version: "0.4.0",
            os: "macos",
            last_hours: 3,
            changed: 0,
            ahead: 0,
            behind: 0,
            merging: false,
            fsck: ok,
            leaks: 0,
            free_pct: 44,
        },
        Inst {
            id: "c61d7f0a4e92b8e5",
            name: "Art copy",
            person: "Sol Rivera",
            version: "0.3.2",
            os: "windows",
            last_hours: 5,
            changed: 37,
            ahead: 0,
            behind: 14,
            merging: true,
            fsck: ok,
            leaks: 0,
            free_pct: 50,
        },
        Inst {
            id: "5e2b9a0c7d14f6a3",
            name: "Build agent",
            person: "",
            version: "0.4.0",
            os: "linux",
            last_hours: 2,
            changed: 0,
            ahead: 0,
            behind: 0,
            merging: false,
            fsck: ScCheck::Failed,
            leaks: 0,
            free_pct: 4,
        },
        Inst {
            id: "a7c3e58f1b096d24",
            name: "Docs copy",
            person: "Avery Stone",
            version: "0.3.0",
            os: "linux",
            last_hours: 24 * 9,
            changed: 2,
            ahead: 1,
            behind: 30,
            merging: false,
            fsck: ok,
            leaks: 1,
            free_pct: 70,
        },
    ];
    // A week of snapshots, oldest first, so each page has history.
    for step in 0..7u64 {
        let back = Duration::hours(24 * (6 - step as i64));
        for i in &insts {
            let at = now - Duration::hours(i.last_hours) - back;
            crate::sourcecontrol::store_snapshot(conn, p.id, None, &instance(i, at, step), at)?;
        }
        let at = now - Duration::minutes(20) - back;
        crate::sourcecontrol::store_snapshot(
            conn,
            p.id,
            None,
            &server("main", "Studio server", at, step, 38),
            at,
        )?;
        let at = now - Duration::hours(30) - back;
        crate::sourcecontrol::store_snapshot(
            conn,
            p.id,
            None,
            &server("backup", "Backup server", at, step, 9),
            at,
        )?;
    }
    Ok(())
}
