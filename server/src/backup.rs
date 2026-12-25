//! Copies of the database that are whole, and a check that one is. A plain
//! copy of the files while the app runs is not: most came out damaged.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::db;
use crate::error::{AppError, AppResult};

fn failed(what: &str, path: &Path, e: impl std::fmt::Display) -> AppError {
    AppError::internal(format!("{what} {}: {e}", path.display()))
}

/// Makes a file that only this account can read, or fails if it exists.
fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

/// Makes a folder that only this account can open. One that exists stays as
/// it is, because other things may live there.
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(path)
}

/// Where a path leads through links, also when nothing is there yet. The
/// database may be a link to another disk: SQLite keeps its log beside the
/// real file, and whatever is made or replaced must be that one.
pub fn real_path(path: &Path) -> PathBuf {
    let mut real = path.to_path_buf();
    for _ in 0..40 {
        let Ok(to) = std::fs::read_link(&real) else {
            break;
        };
        real = real.parent().unwrap_or(Path::new("")).join(to);
    }
    real
}

/// Takes away what copies that were killed left in `dir`: each has a dated
/// name, so no later one would write over it, and they are as big as the
/// database. One that was written to within `lately` may still be going on.
pub(crate) fn clear_partials(dir: &Path, prefix: &str, lately: Duration) {
    let Ok(files) = std::fs::read_dir(dir) else {
        return;
    };
    for file in files.flatten() {
        let name = file.file_name();
        let name = name.to_string_lossy();
        let old = || {
            let written = file.metadata().and_then(|m| m.modified()).ok()?;
            Some(written.elapsed().unwrap_or_default() >= lately)
        };
        if name.starts_with(prefix)
            && name.contains(".sqlite3.partial") // and its journal
            && old().unwrap_or_default()
        {
            match std::fs::remove_file(file.path()) {
                Ok(()) => tracing::info!("removed {name}, left by a copy that was cut off"),
                Err(e) => tracing::warn!("can't remove {name}: {e}"),
            }
        }
    }
}

/// Sees to it that nobody else on the machine can read the database: a new
/// one is made that way, and one from before loses the access of others.
pub fn make_private(path: &Path) -> AppResult<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        create_private_dir(dir).map_err(|e| failed("can't create", dir, e))?;
    }
    match create_private(path) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => close_to_others(path)?,
        Err(e) => return Err(failed("can't create", path, e)),
    }
    Ok(())
}

#[cfg(unix)]
fn close_to_others(path: &Path) -> AppResult<()> {
    use std::os::unix::fs::PermissionsExt;
    for end in ["", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        let file = PathBuf::from(name);
        let Ok(meta) = std::fs::metadata(&file) else {
            continue; // the other two come and go
        };
        let mode = meta.permissions().mode();
        if mode & 0o007 != 0 {
            let private = std::fs::Permissions::from_mode(mode & 0o770);
            match std::fs::set_permissions(&file, private) {
                Ok(()) => tracing::info!("{} is now closed to other accounts", file.display()),
                Err(e) => tracing::warn!("{} is open to every account: {e}", file.display()),
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn close_to_others(_path: &Path) -> AppResult<()> {
    Ok(())
}

fn open_existing(path: &Path) -> AppResult<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| failed("can't open", path, e))?;
    conn.busy_timeout(Duration::from_secs(10))?;
    Ok(conn)
}

/// Copies the database at `from` into `to`, which may be a folder and must
/// not be a file that exists. The app may be running: the copy is from one
/// moment and holds nobody up. Returns the file and what it holds.
pub fn backup(from: &Path, to: &Path) -> AppResult<(PathBuf, Report)> {
    let source = open_existing(from)?;
    let to = if to.is_dir() {
        clear_partials(to, "dashboard-", Duration::from_secs(3600));
        let at = chrono::Utc::now().format("%Y%m%d-%H%M%S");
        to.join(format!("dashboard-{at}.sqlite3"))
    } else {
        to.to_path_buf()
    };
    copy(&source, &to)?;
    // It counts once it has been read back.
    let report = check(&to)?;
    Ok((to, report))
}

fn ensure_free(path: &Path) -> AppResult<()> {
    if path.exists() {
        return Err(failed("won't overwrite", path, "it already exists"));
    }
    Ok(())
}

/// Writes beside the final name first, so that whatever has that name is
/// whole.
pub(crate) fn copy(source: &Connection, to: &Path) -> AppResult<()> {
    copy_and(source, to, |_| Ok(()))
}

/// As `copy`, with a `change` to the new file before it has its name.
fn copy_and(
    source: &Connection,
    to: &Path,
    change: impl FnOnce(&Connection) -> AppResult<()>,
) -> AppResult<()> {
    let to = &real_path(to);
    ensure_free(to)?;
    let mut partial = to.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    // From one that was cut off. Its journal would be played into this one.
    let mut journal = partial.as_os_str().to_owned();
    journal.push("-journal");
    for left in [Path::new(&journal), &partial] {
        let _ = std::fs::remove_file(left);
    }
    let file = create_private(&partial).map_err(|e| failed("can't create", &partial, e))?;
    let copied = (|| {
        let mut target = Connection::open(&partial)?;
        // All pages in one step: one moment, however much is being written.
        let step = Backup::new(source, &mut target)?.step(-1)?;
        if step != StepResult::Done {
            return Err(AppError::internal("the database is locked; try again"));
        }
        // One file on its own, with no write-ahead log beside it.
        target.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))?;
        change(&target)?;
        drop(target);
        file.sync_all()
            .map_err(|e| failed("can't write", &partial, e))?;
        std::fs::rename(&partial, to).map_err(|e| failed("can't name", to, e))?;
        // The name too, in case the power goes now.
        #[cfg(unix)]
        if let Some(dir) = to.parent().filter(|d| !d.as_os_str().is_empty())
            && let Ok(dir) = std::fs::File::open(dir)
        {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    copied
}

/// What a checked copy holds.
#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    pub version: i64,
    pub users: i64,
    pub entries: i64,
    pub last_change: Option<String>,
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let last = self.last_change.as_deref().unwrap_or("none");
        write!(
            f,
            "{} people, {} entries, last change {last}, database version {}",
            self.users, self.entries, self.version
        )
    }
}

/// Reads all of a copy: every page and index, every link between tables, and
/// that this program knows its version.
pub fn check(path: &Path) -> AppResult<Report> {
    let conn = open_existing(path)?;
    let problem = |what: String| failed("not a usable copy:", path, what);
    let state: String = conn
        .query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))
        .map_err(|e| problem(e.to_string()))?;
    if state != "ok" {
        return Err(problem(state));
    }
    let dangling: Option<String> = conn
        .query_row("PRAGMA foreign_key_check", [], |r| r.get(0))
        .optional()?;
    if let Some(table) = dangling {
        return Err(problem(format!("a row of {table} points at a missing row")));
    }
    let version = db::known_version(&conn)?;
    if version == 0 {
        return Err(problem("it holds no dashboard".into()));
    }
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get(0));
    Ok(Report {
        version,
        users: count("SELECT COUNT(*) FROM users")?,
        entries: count("SELECT COUNT(*) FROM entries")?,
        last_change: conn.query_row("SELECT MAX(at) FROM activity", [], |r| r.get(0))?,
    })
}

/// Ends whatever opens the studio without a password. An older copy still
/// holds what was signed out, used up or revoked after it was made, and
/// nothing in it tells which. A copy from an older version may lack a table.
fn end_access(conn: &Connection) -> AppResult<()> {
    let at = db::now();
    for (table, end) in [
        ("sessions", "DELETE FROM sessions"),
        ("known_places", "DELETE FROM known_places"),
        ("oauth_states", "DELETE FROM oauth_states"),
        ("invites", "DELETE FROM invites WHERE used_at IS NULL"),
        ("users", "UPDATE users SET calendar_token_hash = NULL"),
        ("projects", "UPDATE projects SET badge_key = NULL"),
        (
            "project_tokens",
            "UPDATE project_tokens SET revoked_at = ?1 WHERE revoked_at IS NULL",
        ),
    ] {
        if conn.table_exists(None, table)? {
            let mut stmt = conn.prepare(end)?;
            match stmt.parameter_count() {
                0 => stmt.execute([])?,
                _ => stmt.execute([&at])?,
            };
        }
    }
    Ok(())
}

/// Entries and teams made after the copy have numbers it can't know, and
/// links to them are still about, so new ones start this much further on: more
/// than are made between two copies.
const SKIPPED: i64 = 10_000;

/// A row of history that says so, and that the next numbers go by
/// (`db::NEXT_ENTRY`). It is titled like a deleted entry, which nothing links
/// to. A copy from any version has these columns.
fn skip_numbers(conn: &Connection) -> AppResult<()> {
    let last = |next: &str| {
        let sql = format!("SELECT {next} - 1 + {SKIPPED}");
        conn.query_row(&sql, [], |r| r.get::<_, i64>(0))
    };
    let (entry, team) = (last(db::NEXT_ENTRY)?, last(db::NEXT_TEAM)?);
    let detail = format!(
        "put back a copy of the database; new entries start at number {}",
        entry + 1
    );
    conn.execute(
        "INSERT INTO activity (at, action, entry_id, team_id, entry_title, visibility, detail)
         VALUES (?1, 'entry.copy_restored', ?2, ?3, '(deleted)', 'admin', ?4)",
        rusqlite::params![db::now(), entry, team, detail],
    )?;
    Ok(())
}

/// Puts a checked copy where the database belongs, with every sign-in, link
/// and token in it ended, and the numbers given out since left out. It never
/// replaces a database: moving the old one away is for whoever owns it.
pub fn restore(copy_of: &Path, database: &Path) -> AppResult<Report> {
    let report = check(copy_of)?;
    let database = &real_path(database);
    if let Some(dir) = database.parent().filter(|d| !d.as_os_str().is_empty()) {
        create_private_dir(dir).map_err(|e| failed("can't create", dir, e))?;
    }
    ensure_free(database)?;
    for left in ["-wal", "-shm"] {
        let mut name = database.as_os_str().to_owned();
        name.push(left);
        if Path::new(&name).exists() {
            // SQLite would play the old database's log into the new one.
            return Err(failed(
                "move this away with the old database first:",
                Path::new(&name),
                "it belongs to it",
            ));
        }
    }
    copy_and(&open_existing(copy_of)?, database, |conn| {
        end_access(conn)?;
        skip_numbers(conn)
    })?;
    Ok(report)
}
