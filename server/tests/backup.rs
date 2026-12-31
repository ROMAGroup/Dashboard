//! Copies of the database: whole, private, made before it is changed, and
//! good enough to start from.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use dashboard_server::backup::{backup, check, restore};
use dashboard_server::db::Db;
use dashboard_server::error::AppError;
use rusqlite::Connection;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("dash-backup-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn names(&self, sub: &str) -> Vec<String> {
        let Ok(dir) = std::fs::read_dir(self.0.join(sub)) else {
            return vec![];
        };
        let name = |e: std::io::Result<std::fs::DirEntry>| e.unwrap().file_name();
        dir.map(|e| name(e).to_string_lossy().into_owned())
            .collect()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn why<T: std::fmt::Debug>(r: Result<T, AppError>) -> String {
    format!("{:?}", r.expect_err("it was accepted"))
}

fn rows(path: &Path, sql: &str) -> Vec<(i64, String)> {
    let c = Connection::open(path).unwrap();
    let mut stmt = c.prepare(sql).unwrap();
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

/// Several people write big notes, each with its history row, while copies
/// are made. Each copy is exactly the state after one of those writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_made_under_heavy_writes_is_one_moment_and_restores() {
    let dir = Dir::new();
    let source = dir.file("t.sqlite3");
    let db = Db::open(&source).unwrap();
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let writers: Vec<_> = (0..4)
        .map(|w| {
            let (db, stop) = (db.clone(), stop.clone());
            tokio::spawn(async move {
                let mut n = 0;
                while !stop.load(Ordering::SeqCst) {
                    n += 1;
                    let text = format!("{w}-{n} ").repeat(4000);
                    let add = move |c: &Connection| {
                        c.execute(
                            "INSERT INTO entries (kind, title, body, visibility, created_at, updated_at)
                             VALUES ('note', 'n', ?1, 'studio', 'x', 'x')",
                            [&text],
                        )?;
                        c.execute(
                            "INSERT INTO activity (id, at, action, visibility) VALUES (?1, 'x', 'a', 'studio')",
                            [c.last_insert_rowid()],
                        )?;
                        Ok(())
                    };
                    db.write(add).await.unwrap();
                }
            })
        })
        .collect();
    let mut copies = vec![];
    for i in 0..12 {
        tokio::time::sleep(Duration::from_millis(60)).await;
        let (from, to) = (source.clone(), dir.file(&format!("copy{i}")));
        let made = tokio::task::spawn_blocking(move || backup(&from, &to).unwrap());
        copies.push(made.await.unwrap());
    }
    stop.store(true, Ordering::SeqCst);
    for w in writers {
        w.await.unwrap();
    }
    drop(db);
    let everything = rows(&source, "SELECT id, body FROM entries ORDER BY id");
    let mut last = 0;
    for (i, (copy, report)) in copies.iter().enumerate() {
        let n = report.entries as usize;
        assert!(n > last, "copy {i} holds nothing new");
        last = n;
        let restored = dir.file(&format!("restored{i}/t.sqlite3"));
        assert_eq!(restore(copy, &restored).unwrap(), *report);
        let entries = rows(&restored, "SELECT id, body FROM entries ORDER BY id");
        assert!(entries == everything[..n], "copy {i} differs");
        let history = rows(
            &restored,
            "SELECT id, action FROM activity WHERE action = 'a' ORDER BY id",
        );
        assert_eq!(history.len(), n, "copy {i} has half a change");
        // The app opens it and writes on.
        let db = Db::open(&restored).unwrap();
        db.with(|c| Ok(c.execute("DELETE FROM entries WHERE id = 1", [])?))
            .unwrap();
    }
    assert!(everything.len() > last);
}

#[test]
fn a_damaged_or_foreign_copy_is_refused() {
    let dir = Dir::new();
    let db = dir.file("t.sqlite3");
    drop(Db::open(&db).unwrap());
    let copy = |name: &str| backup(&db, &dir.file(name)).unwrap().0;
    let refused = |path: &Path, reason: &str| {
        let said = why(check(path));
        assert!(said.contains(reason), "{said}");
        let target = dir.file("restored/t.sqlite3");
        assert!(restore(path, &target).is_err());
        assert!(!target.exists());
    };
    let change = |path: &Path, sql: &str| {
        let c = Connection::open(path).unwrap();
        c.execute_batch(&format!("PRAGMA foreign_keys = OFF; {sql}"))
            .unwrap();
    };

    let damaged = copy("damaged");
    let mut bytes = std::fs::read(&damaged).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle..].fill(0);
    std::fs::write(&damaged, bytes).unwrap();
    refused(&damaged, "not a usable copy");

    // One letter, in an index: it opens and reads, and gives wrong answers.
    let quiet = copy("quiet");
    change(
        &quiet,
        "INSERT INTO entries (id, kind, title, visibility, created_at, updated_at)
         VALUES (1, 'note', 'n', 'studio', 'x', 'x');
         INSERT INTO entry_tags VALUES (1, 'findme')",
    );
    let mut bytes = std::fs::read(&quiet).unwrap();
    let at = bytes.windows(6).rposition(|w| w == b"findme").unwrap();
    bytes[at] = b'k';
    std::fs::write(&quiet, bytes).unwrap();
    refused(&quiet, "missing from index");

    let text = dir.file("text");
    std::fs::write(&text, "not a database, but long enough to look at").unwrap();
    refused(&text, "not a");
    let empty = dir.file("empty");
    std::fs::write(&empty, "").unwrap();
    refused(&empty, "holds no dashboard");
    refused(&dir.file("missing"), "can't open");

    let dangling = copy("dangling");
    change(&dangling, "INSERT INTO entry_tags VALUES (999, 'x')");
    refused(&dangling, "row of entry_tags");
    let newer = copy("newer");
    change(&newer, "PRAGMA user_version = 99");
    refused(&newer, "version 99");
    let other = copy("other");
    change(
        &other,
        "UPDATE schema_migrations SET sha256 = 'x' WHERE version = 5",
    );
    refused(&other, "migration 5");
}

#[test]
fn nothing_is_ever_overwritten() {
    let dir = Dir::new();
    let db = dir.file("t.sqlite3");
    drop(Db::open(&db).unwrap());
    let (copy, _) = backup(&db, &dir.file("copy")).unwrap();
    std::fs::write(dir.file("mine"), "mine").unwrap();
    for (done, kept) in [
        (backup(&db, &dir.file("mine")).err(), "mine"),
        (restore(&copy, &dir.file("mine")).err(), "mine"),
    ] {
        assert!(why(Err::<(), _>(done.unwrap())).contains("already exists"));
        assert_eq!(std::fs::read(dir.file(kept)).unwrap(), b"mine");
    }
    // The old database is gone, but its log is not.
    std::fs::write(dir.file("gone-wal"), "old").unwrap();
    assert!(why(restore(&copy, &dir.file("gone"))).contains("move this away"));
    // What a copy that was cut off left behind is no obstacle.
    std::fs::write(dir.file("next.partial"), "half").unwrap();
    backup(&db, &dir.file("next")).unwrap();
    assert!(!dir.file("next.partial").exists());
}

/// A database as an older version of the app left it.
fn at_version(path: &Path, version: i64) {
    let c = Connection::open(path).unwrap();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let files = std::fs::read_dir(folder).unwrap();
    let mut files: Vec<_> = files.map(|f| f.unwrap().path()).collect();
    files.sort();
    for f in &files[..version as usize] {
        c.execute_batch(&std::fs::read_to_string(f).unwrap())
            .unwrap();
    }
    c.pragma_update(None, "user_version", version).unwrap();
    let person = "INSERT INTO users (email, name, role, password_hash, created_at)
                  VALUES ('kit@studio.example', 'Kit', 'admin', 'x', 'x')";
    c.execute_batch(person).unwrap();
}

#[test]
fn an_old_database_is_copied_before_it_is_changed() {
    let dir = Dir::new();
    let path = dir.file("t.sqlite3");
    at_version(&path, 9);
    drop(Db::open(&path).unwrap());
    let copies = dir.names("backups");
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert!(copies[0].starts_with("version-9-"));
    let copy = dir.file("backups").join(&copies[0]);
    let was = check(&copy).unwrap();
    assert_eq!((was.version, was.users), (9, 1));
    // Every migration is on record, those from before it was kept too.
    let known = rows(
        &path,
        "SELECT version, COALESCE(applied_at, 'before') FROM schema_migrations",
    );
    assert_eq!(known.len(), check(&path).unwrap().version as usize);
    assert_eq!(known[8].1, "before");
    assert_ne!(known[9].1, "before");
    // Nothing to change, nothing to copy.
    drop(Db::open(&path).unwrap());
    drop(Db::open(&dir.file("new/t.sqlite3")).unwrap());
    assert_eq!(dir.names("backups").len(), 1);
    assert_eq!(dir.names("new").len(), 1);
}

#[test]
fn a_migration_that_cannot_run_does_not_pile_up_copies() {
    let dir = Dir::new();
    let path = dir.file("t.sqlite3");
    at_version(&path, 9);
    let c = Connection::open(&path).unwrap();
    c.execute_batch(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO votes (motion_id, user_id, choice, at) VALUES (999, 1, 'yes', 'x');",
    )
    .unwrap();
    drop(c);
    assert!(Db::open(&path).is_err());
    assert_eq!(dir.names("backups"), Vec::<String>::new());
    // And without room for a copy, nothing is changed at all.
    let path = dir.file("other/t.sqlite3");
    std::fs::create_dir(dir.file("other")).unwrap();
    at_version(&path, 9);
    std::fs::write(dir.file("other/backups"), "in the way").unwrap();
    assert!(Db::open(&path).is_err());
    assert_eq!(
        rows(&path, "SELECT user_version, 'x' FROM pragma_user_version")[0].0,
        9
    );
}

#[test]
fn a_database_from_a_newer_or_other_program_is_left_alone() {
    for (sql, reason) in [
        ("PRAGMA user_version = 99", "version 99"),
        (
            "UPDATE schema_migrations SET sha256 = 'x' WHERE version = 3",
            "migration 3",
        ),
    ] {
        let dir = Dir::new();
        let path = dir.file("t.sqlite3");
        drop(Db::open(&path).unwrap());
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        let before = std::fs::read(&path).unwrap();
        let said = why(Db::open(&path).map(|_| ()));
        assert!(said.contains(reason), "{said}");
        assert!(std::fs::read(&path).unwrap() == before);
    }
}

/// A shipped migration has run on real databases. Changing one changes
/// nothing there, and the app refuses to start on them. Add a new file, and
/// its line here.
#[test]
fn shipped_migrations_never_change() {
    let dir = Dir::new();
    let path = dir.file("t.sqlite3");
    drop(Db::open(&path).unwrap());
    let shipped = rows(
        &path,
        "SELECT version, substr(sha256, 1, 16) FROM schema_migrations",
    );
    let shipped: Vec<&str> = shipped.iter().map(|(_, sha)| sha.as_str()).collect();
    assert_eq!(
        shipped,
        [
            "53960bc7cef6f8be",
            "6d3ecaa86517bc82",
            "60b5793edc5af5ca",
            "0ee5dfb173db4e94",
            "6ffe3b88297a7a79",
            "ef9ce70a373e3436",
            "43de11b4e06ec889",
            "f93596d905243379",
            "7ec2bb6f4b056e63",
            "ad4489e9b443df4f",
            "4e94ceae1c6d2e45",
            "3eb2792f4be3d654",
            "62c1b534891e3f8c",
            "3d2cb24040dee0fc",
            "a454224f286955cf",
            "1e0763fb217f34b2",
            "c2d7684f5a551d51",
            "5f05fb10dd790ae8",
        ]
    );
}

#[cfg(unix)]
#[test]
fn other_accounts_on_the_machine_cannot_read_it() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let dir = Dir::new();
    let path = dir.file("data/t.sqlite3");
    let db = Db::open(&path).unwrap();
    assert_eq!(mode(&dir.file("data")), 0o700);
    for name in dir.names("data") {
        assert_eq!(mode(&dir.file("data").join(&name)), 0o600, "{name}");
    }
    let (copy, _) = backup(&path, &dir.0).unwrap();
    assert_eq!(mode(&copy), 0o600);
    drop(db);
    // One from before is closed to others; a group that had access keeps it.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    drop(Db::open(&path).unwrap());
    assert_eq!(mode(&path), 0o640);
}

/// The commands as the docs give them.
#[test]
fn the_commands_make_check_and_restore_a_copy() {
    let dir = Dir::new();
    let run = |db: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_dashboard-server"))
            .args(args)
            .env("DASHBOARD_DATABASE", dir.file(db))
            .output()
            .unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(text).unwrap())
    };
    let live = Db::open(&dir.file("live.sqlite3")).unwrap(); // the app is running
    std::fs::create_dir(dir.file("copies")).unwrap();
    let copies = dir.file("copies").to_string_lossy().into_owned();
    let (ok, text) = run("live.sqlite3", &["backup", &copies]);
    assert!(ok && text.contains("0 people, 0 entries"), "{text}");
    let name = &dir.names("copies")[0];
    assert!(name.starts_with("dashboard-") && name.ends_with(".sqlite3"));
    let copy = format!("{copies}/{name}");
    let (ok, text) = run("none", &["restore", "--check", &copy]);
    assert!(ok && text.contains("whole"), "{text}");
    assert!(!dir.file("none").exists());
    let (ok, text) = run("live.sqlite3", &["restore", &copy]);
    assert!(!ok && text.contains("already exists"), "{text}");
    let (ok, text) = run("new/t.sqlite3", &["restore", &copy]);
    assert!(ok && text.contains("Everyone is signed out"), "{text}");
    drop(Db::open(&dir.file("new/t.sqlite3")).unwrap());
    for wrong in [
        &["backup"][..],
        &["restore"],
        &["restore", "--chekc", &copy],
    ] {
        assert!(!run("live.sqlite3", wrong).0, "{wrong:?}");
    }
    drop(live);
}

/// The settings file named in docs/deploy.md decides where the database goes,
/// and then nothing is made beside the program: the service can't write there.
#[test]
fn a_settings_file_decides_where_a_copy_is_restored() {
    let dir = Dir::new();
    std::fs::create_dir_all(dir.file("opt/web")).unwrap();
    std::fs::write(dir.file("opt/web/index.html"), "").unwrap();
    let program = dir.file(&format!(
        "opt/dashboard-server{}",
        std::env::consts::EXE_SUFFIX
    ));
    let built = env!("CARGO_BIN_EXE_dashboard-server");
    if std::fs::hard_link(built, &program).is_err() {
        std::fs::copy(built, &program).unwrap();
    }
    let settings = dir.file("roma.env");
    let database = dir.file("var/dashboard.sqlite3");
    let named = format!("DASHBOARD_DATABASE={}\n", database.display());
    std::fs::write(&settings, named).unwrap();
    drop(Db::open(&dir.file("copy.sqlite3")).unwrap());
    let restore = |settings: Option<&Path>| {
        let mut run = Command::new(&program);
        run.arg("restore").arg(dir.file("copy.sqlite3"));
        run.env_remove("DASHBOARD_DATABASE");
        match settings {
            Some(file) => run.env("DASHBOARD_CONFIG", file),
            None => run.env_remove("DASHBOARD_CONFIG"),
        };
        let out = run.output().unwrap();
        let text = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        assert!(out.status.success(), "{text}");
        text
    };
    let said = restore(Some(&settings));
    let first = said.lines().next().unwrap();
    assert_eq!(first, format!("Restored {}", database.display()));
    assert!(database.exists() && !dir.file("opt/data").exists());
    // Without one it is the installed folder's own.
    restore(None);
    assert!(dir.file("opt/data/dashboard.sqlite3").exists());
}

/// A copy still holds what was signed out, used up or revoked after it was
/// made. None of it opens the restored studio; accounts and history stay.
#[test]
fn a_restore_ends_every_sign_in_link_and_token() {
    let dir = Dir::new();
    let live = dir.file("t.sqlite3");
    drop(Db::open(&live).unwrap());
    let conn = Connection::open(&live).unwrap();
    conn.execute_batch(
        "INSERT INTO users (id, email, name, role, password_hash, calendar_token_hash, created_at)
             VALUES (1, 'kit@studio.example', 'Kit', 'admin', 'pw', 'feed', '2026-01-01');
         INSERT INTO sessions VALUES ('s', 1, '2026-01-01', '2999-01-01', '2026-01-01', '');
         INSERT INTO known_places VALUES (1, 'p', '2999-01-01');
         INSERT INTO oauth_states VALUES ('o', 1, '2026-01-01');
         INSERT INTO invites (token_hash, role, created_by, created_at, expires_at)
             VALUES ('open', 'admin', 1, '2026-01-01', '2999-01-01');
         INSERT INTO invites (token_hash, role, created_by, created_at, expires_at, used_at, used_by)
             VALUES ('used', 'admin', 1, '2026-01-01', '2999-01-01', '2026-01-02', 1);
         INSERT INTO projects (id, slug, name, visibility, badge_key, created_at, updated_at)
             VALUES (1, 'k', 'K', 'studio', 'badge', '2026-01-01', '2026-01-01');
         INSERT INTO project_tokens (project_id, name, scope, token_hash, created_at, revoked_at)
             VALUES (1, 'on', 'ingest', 'a', '2026-01-01', NULL),
                    (1, 'off', 'read', 'b', '2026-01-01', '2026-01-03');",
    )
    .unwrap();
    let (made, _) = backup(&live, &dir.file("copy")).unwrap();
    let to = dir.file("back/t.sqlite3");
    restore(&made, &to).unwrap();

    // How many of each still open something, in the copy and once restored.
    let open = |path: &Path| {
        rows(
            path,
            "SELECT COUNT(*), 'sessions' FROM sessions
             UNION ALL SELECT COUNT(*), 'places' FROM known_places
             UNION ALL SELECT COUNT(*), 'oauth' FROM oauth_states
             UNION ALL SELECT COUNT(*), 'invites' FROM invites WHERE used_at IS NULL
             UNION ALL SELECT COUNT(*), 'feeds' FROM users WHERE calendar_token_hash IS NOT NULL
             UNION ALL SELECT COUNT(*), 'badges' FROM projects WHERE badge_key IS NOT NULL
             UNION ALL SELECT COUNT(*), 'tokens' FROM project_tokens WHERE revoked_at IS NULL",
        )
    };
    let all = |n: i64| {
        [
            "sessions", "places", "oauth", "invites", "feeds", "badges", "tokens",
        ]
        .map(|w| (n, w.to_string()))
    };
    assert_eq!(open(&made), all(1), "a backup itself is left as it is");
    assert_eq!(open(&to), all(0));
    let kept = "SELECT id, password_hash FROM users
                UNION ALL SELECT used_by, token_hash FROM invites
                UNION ALL SELECT project_id, revoked_at FROM project_tokens WHERE name = 'off'";
    let want = [(1, "pw"), (1, "used"), (1, "2026-01-03")].map(|(n, t)| (n, t.to_string()));
    assert_eq!(rows(&to, kept), want);
}

/// The clean-up may fail at its first step, its last or between. Then there
/// is no database to start, nothing half done beside it, and once the cause
/// is gone the same restore works.
#[test]
fn a_restore_that_stops_halfway_leaves_nothing_to_start() {
    let dir = Dir::new();
    let live = dir.file("t.sqlite3");
    drop(Db::open(&live).unwrap());
    let conn = Connection::open(&live).unwrap();
    conn.execute_batch(
        "INSERT INTO users (id, email, name, role, password_hash, created_at)
             VALUES (1, 'kit@studio.example', 'Kit', 'admin', 'pw', '2026-01-01');
         INSERT INTO sessions VALUES ('s', 1, '2026-01-01', '2999-01-01', '2026-01-01', '');
         INSERT INTO projects (id, slug, name, visibility, created_at, updated_at)
             VALUES (1, 'k', 'K', 'studio', '2026-01-01', '2026-01-01');
         INSERT INTO project_tokens (project_id, name, scope, token_hash, created_at)
             VALUES (1, 'on', 'ingest', 'a', '2026-01-01');",
    )
    .unwrap();
    let to = dir.file("back/t.sqlite3");
    for step in [
        "DELETE ON sessions",
        "UPDATE ON users",
        "UPDATE ON project_tokens",
    ] {
        conn.execute_batch(&format!(
            "CREATE TRIGGER stop BEFORE {step} BEGIN SELECT RAISE(ABORT, 'stopped'); END"
        ))
        .unwrap();
        let (made, _) = backup(&live, &dir.file(&step.replace(' ', "-"))).unwrap();
        assert!(restore(&made, &to).is_err(), "{step}");
        assert_eq!(dir.names("back"), Vec::<String>::new(), "{step}");
        conn.execute_batch("DROP TRIGGER stop").unwrap();
    }
    let (made, _) = backup(&live, &dir.file("whole")).unwrap();
    restore(&made, &to).unwrap();
    assert_eq!(dir.names("back"), ["t.sqlite3"]);
}

/// Going back a version restores a copy from before some tables existed.
#[test]
fn a_copy_from_an_old_version_restores_too() {
    let dir = Dir::new();
    let old = dir.file("old.sqlite3");
    at_version(&old, 1);
    let to = dir.file("back/t.sqlite3");
    assert_eq!(restore(&old, &to).unwrap().version, 1);
    drop(Db::open(&to).unwrap());
}

/// A start or a backup that is killed while it copies leaves a file as big as
/// the database. A host with a time limit for starting would fill the disk.
#[test]
fn what_a_killed_copy_left_is_cleared_by_the_next() {
    let dir = Dir::new();
    let db = dir.file("t.sqlite3");
    at_version(&db, 11);
    std::fs::create_dir_all(dir.file("backups")).unwrap();
    let left = |name: &str| std::fs::write(dir.file("backups").join(name), "half").unwrap();
    left("version-11-20260101-000000.sqlite3.partial");
    left("version-11-20260101-000000.sqlite3.partial-journal");
    left("dashboard-20260101-000000.sqlite3.partial");
    left("mine.partial");
    drop(Db::open(&db).unwrap());
    let partial = || {
        let mut names = dir.names("backups");
        names.retain(|n| n.contains(".partial"));
        names.sort();
        names
    };
    let going_on = "dashboard-20260101-000000.sqlite3.partial";
    assert_eq!(partial(), [going_on, "mine.partial"]);
    // A backup leaves one that may still be going on.
    backup(&db, &dir.file("backups")).unwrap();
    assert_eq!(partial(), [going_on, "mine.partial"]);
    let hours_ago = std::time::SystemTime::now() - Duration::from_secs(2 * 3600);
    let file = std::fs::File::options()
        .write(true)
        .open(dir.file("backups").join(going_on));
    file.unwrap().set_modified(hours_ago).unwrap();
    std::thread::sleep(Duration::from_millis(1100)); // a new dated name
    backup(&db, &dir.file("backups")).unwrap();
    assert_eq!(partial(), ["mine.partial"]);
}

/// The database may be a link to another disk, whose folder then has all that
/// belongs to it.
#[cfg(unix)]
#[test]
fn a_link_to_the_database_stays_a_link() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = Dir::new();
    std::fs::create_dir_all(dir.file("disk")).unwrap();
    let (link, real) = (dir.file("link.sqlite3"), dir.file("disk/real.sqlite3"));
    symlink("disk/real.sqlite3", &link).unwrap();
    let open = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;

    // A new one, where the link leads.
    let db = Db::open(&link).unwrap();
    assert_eq!(open(&real), 0o600);
    let copy = backup(&link, &dir.file("copy")).unwrap().0;
    drop(db);

    // An old log beside the real file would be played into the copy.
    std::fs::remove_file(&real).unwrap();
    let _ = std::fs::remove_file(dir.file("disk/real.sqlite3-shm"));
    std::fs::write(dir.file("disk/real.sqlite3-wal"), "old").unwrap();
    assert!(why(restore(&copy, &link)).contains("move this away"));
    std::fs::remove_file(dir.file("disk/real.sqlite3-wal")).unwrap();
    restore(&copy, &link).unwrap();
    assert!(link.is_symlink() && real.is_file());
    assert_eq!(open(&real), 0o600);
    assert!(why(restore(&copy, &link)).contains("already exists"));
}

/// SQLite copies pages, whatever they say. Only reading the copy tells.
#[test]
fn a_backup_counts_only_once_it_is_read_back() {
    let dir = Dir::new();
    let db = dir.file("t.sqlite3");
    drop(Db::open(&db).unwrap());
    let c = Connection::open(&db).unwrap();
    c.execute_batch(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO votes (motion_id, user_id, choice, at) VALUES (999, 1, 'yes', 'x')",
    )
    .unwrap();
    assert!(why(backup(&db, &dir.file("copy"))).contains("points at a missing row"));
}
