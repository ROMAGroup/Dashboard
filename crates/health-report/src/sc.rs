//! The snapshot a SourceControl installation sends to the ROMA Dashboard.
//!
//! Two kinds share one format: an `instance` (one developer's or agent's
//! working copy, made with `sc init` or `sc clone`) and a `server` (the
//! machine that hosts the shared repositories every clone pushes to).
//! Both carry counts and check results only: never paths, file names,
//! commit messages or file contents. Unknown fields are rejected.

use serde::{Deserialize, Serialize};

use crate::{clean, is_slug, looks_like_rfc3339};

pub const SC_SCHEMA: &str = "roma.sc-snapshot/1";

pub mod sc_limits {
    /// Repositories one server may report.
    pub const MAX_REPOS: usize = 500;
    pub const MAX_NOT_MEASURED: usize = 20;
    pub const LABEL_CHARS: usize = 80;
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ScKind {
    Instance,
    Server,
}

/// Result of one of `sc`'s own checks (`sc fsck`, `sc audit`).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScCheck {
    Ok,
    Failed,
    #[default]
    NotRun,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScSnapshot {
    pub schema: String,
    /// Dashboard project the installation belongs to (SourceControl's own).
    pub project: String,
    pub kind: ScKind,
    /// Stable id of the installation: the repository id in `.sc/config.json`
    /// for an instance, a name the operator picks for a server.
    pub id: String,
    /// Name people see. Defaults to the id.
    #[serde(default)]
    pub name: String,
    /// Person responsible (SC_PERSON), if given.
    #[serde(default)]
    pub person: String,
    /// `sc --version`, e.g. `0.1.0`.
    pub sc_version: String,
    /// Operating system family: `linux`, `windows`, `macos`.
    pub os: String,
    pub generated_at: String,
    /// An instance reports exactly one repository; a server, each it hosts.
    pub repos: Vec<ScRepo>,
    /// Disk the repositories live on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<ScDisk>,
    /// Network service numbers. Only a networked server has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<ScService>,
    /// What the sender could not measure, in words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_measured: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScRepo {
    /// Hosted repository's name on a server; empty for an instance.
    #[serde(default)]
    pub name: String,
    pub branches: u32,
    /// Commits reachable from the current (instance) or main (server) branch.
    pub commits: u64,
    pub objects: u64,
    pub store_bytes: u64,
    /// Newest commit time on that branch (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_commit_at: Option<String>,
    #[serde(default)]
    pub fsck: ScCheck,
    #[serde(default)]
    pub journal: ScCheck,
    /// Public files in history that today's secret rules flag (`sc leaks`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaks: Option<u32>,
    /// Instance only: files changed since the last commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_files: Option<u32>,
    /// Instance only: a merge is in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merging: Option<bool>,
    /// Instance only: whether a remote is set, and commits ahead and behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_remote: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<u32>,
    /// File locks held in this repository (`sc locks`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locks: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScDisk {
    pub total_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScService {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uptime_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clients: Option<u32>,
    /// Requests and failed requests over the last `window_seconds`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p95_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_expires_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_backup_at: Option<String>,
}

/// Ids and versions: short, printable, no spaces or path separators.
pub fn is_sc_token(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

fn time_ok(t: &Option<String>, what: &str) -> Result<(), String> {
    match t {
        Some(s) if !looks_like_rfc3339(s) => Err(format!("{what} must be an RFC 3339 time")),
        _ => Ok(()),
    }
}

impl ScSnapshot {
    /// Shortens and redacts free text. Run before `validate`.
    pub fn sanitize(&mut self) {
        use sc_limits::*;
        self.name = clean(&self.name, LABEL_CHARS).replace(['\n', '\t'], " ");
        self.person = clean(&self.person, LABEL_CHARS).replace(['\n', '\t'], " ");
        if self.name.is_empty() {
            self.name = self.id.chars().take(LABEL_CHARS).collect();
        }
        self.not_measured.truncate(MAX_NOT_MEASURED);
        for n in &mut self.not_measured {
            *n = clean(n, 200);
        }
        for r in &mut self.repos {
            r.name = clean(&r.name, LABEL_CHARS).replace(['\n', '\t'], " ");
        }
        if let Some(t) = &mut self.tool {
            *t = clean(t, 60);
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != SC_SCHEMA {
            return Err(format!("schema must be {SC_SCHEMA:?}"));
        }
        if !is_slug(&self.project) {
            return Err("project must be a project short name".into());
        }
        if !is_sc_token(&self.id, 64) {
            return Err("id must be 1-64 letters, digits or ._-+".into());
        }
        if !is_sc_token(&self.sc_version, 40) {
            return Err("sc_version must be a version like 0.1.0".into());
        }
        if !matches!(self.os.as_str(), "linux" | "windows" | "macos" | "other") {
            return Err("os must be linux, windows, macos or other".into());
        }
        if !looks_like_rfc3339(&self.generated_at) {
            return Err("generated_at must be an RFC 3339 time".into());
        }
        match (self.kind, self.repos.len()) {
            (ScKind::Instance, 1) => {}
            (ScKind::Instance, _) => {
                return Err("an instance reports exactly one repository".into());
            }
            (ScKind::Server, n) if n > sc_limits::MAX_REPOS => {
                return Err(format!("at most {} repositories", sc_limits::MAX_REPOS));
            }
            (ScKind::Server, _) => {}
        }
        if self.kind == ScKind::Instance && self.service.is_some() {
            return Err("only a server reports service numbers".into());
        }
        for r in &self.repos {
            time_ok(&r.last_commit_at, "last_commit_at")?;
            if r.branches == 0 && r.commits > 0 {
                return Err("a repository with commits has at least one branch".into());
            }
        }
        if let Some(d) = &self.disk
            && (d.total_bytes == 0 || d.free_bytes > d.total_bytes)
        {
            return Err("disk.free_bytes must be at most disk.total_bytes".into());
        }
        if let Some(s) = &self.service {
            time_ok(&s.tls_expires_at, "service.tls_expires_at")?;
            time_ok(&s.last_backup_at, "service.last_backup_at")?;
            if s.errors.unwrap_or(0) > s.requests.unwrap_or(0) {
                return Err("service.errors must be at most service.requests".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn instance() -> ScSnapshot {
        ScSnapshot {
            schema: SC_SCHEMA.into(),
            project: "sourcecontrol".into(),
            kind: ScKind::Instance,
            id: "c0f133403dda1b3cfa365270c32d86c6".into(),
            name: "laptop".into(),
            person: "Sam".into(),
            sc_version: "0.1.0".into(),
            os: "linux".into(),
            generated_at: "2026-12-18T10:00:00Z".into(),
            repos: vec![ScRepo {
                branches: 2,
                commits: 10,
                objects: 40,
                store_bytes: 4096,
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

    #[test]
    fn valid_instance_passes() {
        instance().validate().unwrap();
    }

    #[test]
    fn rejects_bad_snapshots() {
        type Edit = fn(&mut ScSnapshot);
        let bad: Vec<(&str, Edit)> = vec![
            ("schema", |s| s.schema = "roma.sc-snapshot/2".into()),
            ("project", |s| s.project = "Bad Slug".into()),
            ("id", |s| s.id = "../etc".into()),
            ("id", |s| s.id = "a".repeat(65)),
            ("sc_version", |s| s.sc_version = "0.1 beta".into()),
            ("os", |s| s.os = "BeOS".into()),
            ("generated_at", |s| s.generated_at = "yesterday".into()),
            ("exactly one", |s| s.repos.push(ScRepo::default())),
            ("exactly one", |s| s.repos.clear()),
            ("service", |s| s.service = Some(ScService::default())),
            ("last_commit_at", |s| {
                s.repos[0].last_commit_at = Some("soon".into())
            }),
            ("at least one branch", |s| s.repos[0].branches = 0),
            ("disk", |s| {
                s.disk = Some(ScDisk {
                    total_bytes: 10,
                    free_bytes: 11,
                })
            }),
            ("disk", |s| {
                s.disk = Some(ScDisk {
                    total_bytes: 0,
                    free_bytes: 0,
                })
            }),
        ];
        for (want, f) in bad {
            let mut s = instance();
            f(&mut s);
            let e = s.validate().expect_err(want);
            assert!(e.contains(want), "{want}: {e}");
        }
    }

    #[test]
    fn server_limits() {
        let mut s = instance();
        s.kind = ScKind::Server;
        s.repos = vec![];
        s.validate().unwrap();
        s.service = Some(ScService {
            requests: Some(5),
            errors: Some(6),
            ..Default::default()
        });
        assert!(s.validate().unwrap_err().contains("errors"));
        s.service = Some(ScService {
            tls_expires_at: Some("never".into()),
            ..Default::default()
        });
        assert!(s.validate().unwrap_err().contains("tls_expires_at"));
        s.service = None;
        s.repos = vec![ScRepo::default(); sc_limits::MAX_REPOS + 1];
        assert!(s.validate().unwrap_err().contains("at most"));
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let mut v = serde_json::to_value(instance()).unwrap();
        v["repos"][0]["path"] = "/home/sam/secret".into();
        assert!(serde_json::from_value::<ScSnapshot>(v).is_err());
        let mut v = serde_json::to_value(instance()).unwrap();
        v["cwd"] = "/home/sam".into();
        assert!(serde_json::from_value::<ScSnapshot>(v).is_err());
    }

    #[test]
    fn sanitize_redacts_and_defaults_the_name() {
        let mut s = instance();
        s.name = String::new();
        s.person = "Sam\ntoken=abcdefghijklmnop".into();
        s.sanitize();
        assert_eq!(s.name, s.id);
        assert!(!s.person.contains('\n') && s.person.contains("[REDACTED]"));
    }

    /// Every text field an installation sends, as `sanitize` must leave it.
    #[test]
    fn sanitize_covers_every_text_field() {
        let secret = format!("a\u{7}b\nghp_{} c", "Zq7".repeat(12));
        let t = || secret.clone();
        let mut s = instance();
        s.name = t();
        s.person = t();
        s.repos[0].name = t();
        s.not_measured = vec![t(); sc_limits::MAX_NOT_MEASURED + 5];
        s.tool = Some(t());
        s.sanitize();
        let out = serde_json::to_string(&s).unwrap();
        assert!(!out.contains("Zq7") && !out.contains("\\u00"), "{out}");
        assert_eq!(s.not_measured.len(), sc_limits::MAX_NOT_MEASURED);
        for name in [&s.name, &s.person, &s.repos[0].name] {
            assert_eq!(name, "ab [REDACTED] c");
        }
    }
}
