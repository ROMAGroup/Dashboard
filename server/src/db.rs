//! SQLite access. One connection writes and a few only read, which the
//! write-ahead log lets them do at the same time. Each has a queue with an
//! end: past it, or after a few seconds in it, the answer is "busy" instead
//! of an ever longer wait. Work runs on the blocking pool so it never stalls
//! the async runtime.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use tokio::sync::Semaphore;

use crate::backup;
use crate::crypto;
use crate::error::{AppError, AppResult};

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_software_health.sql")),
    (3, include_str!("../migrations/0003_positions.sql")),
    (4, include_str!("../migrations/0004_agent_scores.sql")),
    (5, include_str!("../migrations/0005_bodies_motions.sql")),
    (6, include_str!("../migrations/0006_regulations.sql")),
    (7, include_str!("../migrations/0007_body_hierarchy.sql")),
    (8, include_str!("../migrations/0008_activity_team.sql")),
    (9, include_str!("../migrations/0009_sourcecontrol.sql")),
    (10, include_str!("../migrations/0010_move_motions.sql")),
    (11, include_str!("../migrations/0011_google_events.sql")),
    (12, include_str!("../migrations/0012_known_places.sql")),
    (13, include_str!("../migrations/0013_indexes.sql")),
    (
        14,
        include_str!("../migrations/0014_versions_and_google_queue.sql"),
    ),
    (15, include_str!("../migrations/0015_report_usage.sql")),
    (16, include_str!("../migrations/0016_probe.sql")),
    (17, include_str!("../migrations/0017_access_rows.sql")),
    (18, include_str!("../migrations/0018_versions.sql")),
];

/// What a migration says. Line ends don't count: Git may change them.
fn checksum(sql: &str) -> String {
    crypto::hash_token(&sql.replace('\r', ""))
}

/// The version of a database, 0 for an empty one. Fails when this program
/// doesn't know it: opening it anyway could lose what a newer one wrote.
pub fn known_version(conn: &Connection) -> AppResult<i64> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let newest = MIGRATIONS.last().map_or(0, |(v, _)| *v);
    if version > newest {
        return Err(AppError::internal(format!(
            "the database is version {version} and this program knows only up to {newest}. Use the newer program, or a copy from before it"
        )));
    }
    let recorded: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'schema_migrations')",
        [],
        |r| r.get(0),
    )?;
    if recorded {
        let mut stmt = conn.prepare("SELECT version, sha256 FROM schema_migrations")?;
        let applied = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in applied {
            let (v, sha) = row?;
            let ours = MIGRATIONS.iter().find(|(m, _)| *m == v);
            if ours.is_none_or(|(_, sql)| checksum(sql) != sha) {
                return Err(AppError::internal(format!(
                    "migration {v} of this database isn't the one this program has, so its tables may differ. Use the program that made it"
                )));
            }
        }
    }
    Ok(version)
}

/// How many may wait for a connection, and how long.
#[derive(Clone, Copy)]
pub struct Queue {
    pub waiting: usize,
    pub wait: Duration,
}

impl Default for Queue {
    fn default() -> Self {
        Queue {
            waiting: 256,
            wait: Duration::from_secs(5),
        }
    }
}

/// Some connections and the queue for them.
struct Lane {
    free: Mutex<Vec<Connection>>,
    freed: Condvar,
    slots: Arc<Semaphore>,
    waiting: AtomicUsize,
    queue: Queue,
    load: Load,
}

/// What a lane has done since the start. Times in microseconds.
#[derive(Default)]
struct Load {
    done: AtomicU64,
    refused: AtomicU64,
    waited: AtomicU64,
    longest_wait: AtomicU64,
    longest_run: AtomicU64,
}

impl Load {
    fn json(&self, waiting: usize) -> serde_json::Value {
        let n = |c: &AtomicU64| c.load(Ordering::Relaxed);
        let ms = |micros: u64| (micros as f64 / 100.0).round() / 10.0;
        serde_json::json!({
            "done": n(&self.done),
            "refused": n(&self.refused),
            "waiting": waiting,
            "average_wait_ms": ms(n(&self.waited) / n(&self.done).max(1)),
            "longest_wait_ms": ms(n(&self.longest_wait)),
            "longest_run_ms": ms(n(&self.longest_run)),
        })
    }
}

/// A connection in use. It goes back however the work ends.
struct Lent<'a>(&'a Lane, Option<Connection>);

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.1.take() {
            self.0.free().push(conn);
            self.0.freed.notify_one();
        }
    }
}

impl Lane {
    fn new(conns: Vec<Connection>, queue: Queue) -> Arc<Self> {
        Arc::new(Lane {
            slots: Arc::new(Semaphore::new(conns.len())),
            free: Mutex::new(conns),
            freed: Condvar::new(),
            waiting: AtomicUsize::new(0),
            queue,
            load: Load::default(),
        })
    }

    fn free(&self) -> std::sync::MutexGuard<'_, Vec<Connection>> {
        self.free.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Blocks until a connection is free, then runs `f` with it.
    fn with<R>(&self, f: impl FnOnce(&mut Connection) -> AppResult<R>) -> AppResult<R> {
        let mut free = self.free();
        let conn = loop {
            match free.pop() {
                Some(c) => break c,
                None => free = self.freed.wait(free).unwrap_or_else(|p| p.into_inner()),
            }
        };
        drop(free);
        let mut lent = Lent(self, Some(conn));
        match &mut lent.1 {
            Some(conn) => f(conn),
            None => Err(AppError::internal("no database connection")),
        }
    }

    /// Waits in the queue, then runs `f` on the blocking pool. When the
    /// request is dropped, work still queued never runs, and `gone` is set
    /// for work that is running.
    async fn run<R: Send + 'static>(
        self: &Arc<Self>,
        gone: Arc<AtomicBool>,
        f: impl FnOnce(&mut Connection) -> AppResult<R> + Send + 'static,
    ) -> AppResult<R> {
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        struct Gone(Arc<AtomicBool>);
        impl Drop for Gone {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let busy = || {
            self.load.refused.fetch_add(1, Ordering::Relaxed);
            AppError::Busy
        };
        let ahead = self.waiting.fetch_add(1, Ordering::SeqCst);
        let waiting = Waiting(&self.waiting);
        if ahead >= self.queue.waiting {
            return Err(busy());
        }
        let asked = Instant::now();
        let slot = tokio::time::timeout(self.queue.wait, self.slots.clone().acquire_owned())
            .await
            .map_err(|_| busy())?
            .map_err(AppError::internal)?;
        drop(waiting);
        let waited = asked.elapsed().as_micros() as u64;
        self.load.waited.fetch_add(waited, Ordering::Relaxed);
        self.load.longest_wait.fetch_max(waited, Ordering::Relaxed);
        let lane = self.clone();
        let _gone = Gone(gone);
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let start = Instant::now();
            let done = lane.with(f);
            let ran = start.elapsed().as_micros() as u64;
            lane.load.done.fetch_add(1, Ordering::Relaxed);
            lane.load.longest_run.fetch_max(ran, Ordering::Relaxed);
            done
        })
        .await
        .map_err(|e| AppError::internal(format!("db task: {e}")))?
    }
}

struct Inner {
    writer: Arc<Lane>,
    /// `None` for an in-memory database, which only one connection can see.
    readers: Option<Arc<Lane>>,
    /// The file, and who may read all of it now: one long read at a time.
    path: PathBuf,
    extra: Arc<Semaphore>,
    /// Goes up after everything that may have changed something.
    writes: AtomicU64,
    /// Size of the write-ahead log at which to empty it next.
    empty_at: AtomicU64,
}

/// SQLite starts its log again at the front only at a moment when nobody
/// reads from it. With readers that overlap there is none, and it would grow
/// for as long as they do, so past this size the writer waits for one.
const LOG_BYTES: u64 = 16 << 20;
/// How long it waits, with everyone who wants to write. Reads take a few
/// milliseconds, hundreds on a busy machine, and it waits for two in a row.
const LOG_WAIT: Duration = Duration::from_secs(1);
/// How long a connection waits for another program's lock.
const BUSY: Duration = Duration::from_secs(5);

impl Inner {
    fn bound_log(&self, conn: &Connection) -> AppResult<()> {
        let mut log = self.path.clone().into_os_string();
        log.push("-wal");
        // An in-memory database has none.
        let size = std::fs::metadata(log).map_or(0, |m| m.len());
        if size < LOG_BYTES {
            self.empty_at.store(LOG_BYTES, Ordering::Relaxed);
            return Ok(());
        }
        if size < self.empty_at.load(Ordering::Relaxed) {
            return Ok(());
        }
        conn.busy_timeout(LOG_WAIT)?;
        let blocked = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0));
        conn.busy_timeout(BUSY)?;
        if blocked? {
            tracing::warn!(
                bytes = size,
                "a long read, such as an export, keeps the write-ahead log from being emptied"
            );
            // Not a wait for every write from now on.
            self.empty_at.store(size + LOG_BYTES, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct Db(Arc<Inner>);

fn open_reader(path: &Path) -> AppResult<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(BUSY)?;
    conn.pragma_update(None, "query_only", true)?;
    Ok(conn)
}

/// See `Db::extra_reader`.
pub struct ExtraReader {
    conn: Connection,
    _slot: tokio::sync::OwnedSemaphorePermit,
}

impl ExtraReader {
    /// Blocks. All that `f` reads is from one moment.
    pub fn read<R>(&self, f: impl FnOnce(&Connection) -> AppResult<R>) -> AppResult<R> {
        f(&*self.conn.unchecked_transaction()?)
    }
}

impl Db {
    pub fn open(path: &Path) -> AppResult<Self> {
        Self::open_with(path, Queue::default())
    }

    pub fn open_with(path: &Path, queue: Queue) -> AppResult<Self> {
        let in_memory = path.as_os_str() == ":memory:";
        let path = &backup::real_path(path);
        let mut conn = if in_memory {
            Connection::open_in_memory()?
        } else {
            backup::make_private(path)?;
            Connection::open(path)?
        };
        let version = known_version(&conn)?;
        let newest = MIGRATIONS.last().map_or(0, |(v, _)| *v);
        let mut before = None;
        if !in_memory && version > 0 && version < newest {
            // Without the copy there would be no way back.
            let dir = path.with_file_name("backups");
            // Only a start makes these, and this is one.
            backup::clear_partials(&dir, "version-", Duration::ZERO);
            backup::create_private_dir(&dir)
                .map_err(|e| AppError::internal(format!("can't create {}: {e}", dir.display())))?;
            let at = chrono::Utc::now().format("%Y%m%d-%H%M%S");
            let copy = dir.join(format!("version-{version}-{at}.sqlite3"));
            backup::copy(&conn, &copy)?;
            tracing::info!(
                "copied the database to {} before changing it",
                copy.display()
            );
            before = Some(copy);
        }
        // Takes the write lock at the start of a transaction, so one that
        // reads first can't find at its first write that another program
        // changed what it read.
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        conn.busy_timeout(BUSY)?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;",
        )?;
        // What is left of a large one, once it has started again.
        conn.pragma_update(None, "journal_size_limit", LOG_BYTES as i64 / 2)?;
        let mut db = Self::from_writer(conn, queue);
        if let Err(e) = db.migrate() {
            // Nothing changed, so the copy is one too many. A host that
            // starts the app over and over would fill the disk with them.
            if let Some(copy) = before
                && db.with(|c| known_version(c)).is_ok_and(|v| v == version)
            {
                let _ = std::fs::remove_file(copy);
            }
            return Err(e);
        }
        if !in_memory {
            let cores = std::thread::available_parallelism().map_or(2, usize::from);
            let readers = (0..cores.clamp(2, 4))
                .map(|_| open_reader(path))
                .collect::<AppResult<Vec<_>>>()?;
            if let Some(inner) = Arc::get_mut(&mut db.0) {
                inner.path = path.to_path_buf();
                inner.readers = Some(Lane::new(readers, queue));
            }
        }
        Ok(db)
    }

    fn from_writer(conn: Connection, queue: Queue) -> Self {
        Db(Arc::new(Inner {
            writer: Lane::new(vec![conn], queue),
            readers: None,
            path: PathBuf::new(),
            extra: Arc::new(Semaphore::new(1)),
            writes: AtomicU64::new(0),
            empty_at: AtomicU64::new(LOG_BYTES),
        }))
    }

    fn migrate(&self) -> AppResult<()> {
        self.with(Self::migrate_conn)
    }

    fn migrate_conn(conn: &mut Connection) -> AppResult<()> {
        let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        // What was applied, so that a changed migration is noticed. Databases
        // from before this table get what they must have been made with.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                 version INTEGER PRIMARY KEY, sha256 TEXT NOT NULL, applied_at TEXT)",
        )?;
        for (version, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= current) {
            conn.execute(
                "INSERT OR IGNORE INTO schema_migrations (version, sha256) VALUES (?1, ?2)",
                rusqlite::params![version, checksum(sql)],
            )?;
        }
        // Rebuilding a table other tables point at needs foreign keys off,
        // which SQLite allows only outside a transaction. Each migration is
        // checked before it commits instead, so none can leave a dangling row.
        conn.pragma_update(None, "foreign_keys", false)?;
        for (version, sql) in MIGRATIONS {
            if *version > current {
                let tx = conn.transaction()?;
                tx.execute_batch(sql)?;
                let dangling = tx
                    .query_row("PRAGMA foreign_key_check", [], |r| {
                        let row: Option<i64> = r.get(1)?;
                        Ok((r.get::<_, String>(0)?, row, r.get::<_, String>(2)?))
                    })
                    .optional()?;
                if let Some((table, row, parent)) = dangling {
                    // The row may be older than the migration, so name it.
                    let row = row.map_or("?".into(), |r| r.to_string());
                    return Err(AppError::internal(format!(
                        "migration {version} was not applied: row {row} of {table} points at a missing row of {parent}"
                    )));
                }
                tx.pragma_update(None, "user_version", version)?;
                tx.execute(
                    "INSERT INTO schema_migrations (version, sha256, applied_at) VALUES (?1, ?2, ?3)",
                    rusqlite::params![version, checksum(sql), now()],
                )?;
                tx.commit()?;
                tracing::info!(version, "applied database migration");
            }
        }
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(())
    }

    /// Runs `f` with the connection that writes. What only reads belongs in
    /// `read`, where it holds nobody up.
    pub async fn call<F, R>(&self, f: F) -> AppResult<R>
    where
        F: FnOnce(&mut Connection) -> AppResult<R> + Send + 'static,
        R: Send + 'static,
    {
        let inner = self.0.clone();
        self.0
            .writer
            .run(Arc::default(), move |conn| {
                let done = f(conn);
                inner.writes.fetch_add(1, Ordering::SeqCst);
                if let Err(e) = inner.bound_log(conn) {
                    tracing::warn!(?e, "can't empty the write-ahead log");
                }
                done
            })
            .await
    }

    /// `call` in one transaction: all that `f` writes stays, its history row
    /// included, or none of it.
    pub async fn write<F, R>(&self, f: F) -> AppResult<R>
    where
        F: FnOnce(&Connection) -> AppResult<R> + Send + 'static,
        R: Send + 'static,
    {
        self.call(move |conn| {
            let tx = conn.transaction()?;
            let done = f(&tx)?;
            tx.commit()?;
            Ok(done)
        })
        .await
    }

    /// Runs `f` with a connection that can't write. All it reads is from one
    /// moment, whatever is written meanwhile. It stops when the request does.
    pub async fn read<F, R>(&self, f: F) -> AppResult<R>
    where
        F: FnOnce(&Connection) -> AppResult<R> + Send + 'static,
        R: Send + 'static,
    {
        let gone = Arc::<AtomicBool>::default();
        let stop = gone.clone();
        let snapshot = move |conn: &mut Connection| {
            conn.progress_handler(10_000, Some(move || stop.load(Ordering::Relaxed)))?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let done = f(&tx);
            drop(tx);
            conn.progress_handler(0, None::<fn() -> bool>)?;
            done
        };
        match &self.0.readers {
            Some(readers) => readers.run(gone, snapshot).await,
            None => {
                let only_read = move |conn: &mut Connection| {
                    conn.pragma_update(None, "query_only", true)?;
                    let done = snapshot(conn);
                    conn.pragma_update(None, "query_only", false)?;
                    done
                };
                self.0.writer.run(gone, only_read).await
            }
        }
    }

    /// How busy each side is and was, for admins.
    pub fn load(&self) -> serde_json::Value {
        let of = |l: &Lane| l.load.json(l.waiting.load(Ordering::SeqCst));
        serde_json::json!({
            "write": of(&self.0.writer),
            "read": self.0.readers.as_deref().map(of),
        })
    }

    /// A connection of its own for one long read, so that it holds none of the
    /// others while a client takes its time. `None` for an in-memory database.
    pub async fn extra_reader(&self) -> AppResult<Option<ExtraReader>> {
        if self.0.readers.is_none() {
            return Ok(None);
        }
        let slot = self.0.extra.clone().try_acquire_owned();
        let _slot = slot.map_err(|_| AppError::Busy)?;
        let path = self.0.path.clone();
        let conn = tokio::task::spawn_blocking(move || open_reader(&path)).await;
        let conn = conn.map_err(|e| AppError::internal(format!("db task: {e}")))??;
        Ok(Some(ExtraReader { conn, _slot }))
    }

    /// Changes whenever the data may have: what was worked out from it before
    /// is good as long as this stays the same.
    pub fn version(&self) -> u64 {
        self.0.writes.load(Ordering::SeqCst)
    }

    /// Moves everything out of the write-ahead log into the database file, so
    /// that a stopped server leaves one complete file.
    pub fn checkpoint(&self) -> AppResult<()> {
        self.with(|c| {
            let blocked: bool = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
            if blocked {
                return Err(AppError::internal("another program is using the database"));
            }
            Ok(())
        })
    }

    /// Synchronous access for CLI commands and tests.
    pub fn with<R>(&self, f: impl FnOnce(&mut Connection) -> AppResult<R>) -> AppResult<R> {
        let done = self.0.writer.with(f);
        self.0.writes.fetch_add(1, Ordering::SeqCst);
        done
    }
}

/// The number of a new entry, in SQL: past every one there is, and every one
/// the history names. SQLite on its own gives the highest number again once
/// its row is gone, and an old link would then open something else. The
/// history is never deleted, so whatever deletes a row for good has to name
/// its number there.
pub const NEXT_ENTRY: &str = "(SELECT 1 + MAX(COALESCE((SELECT MAX(id) FROM entries), 0),
    COALESCE((SELECT MAX(entry_id) FROM activity), 0)))";
/// The same for a team. History that only the old team may read would open to
/// the members of a new one with its number.
pub const NEXT_TEAM: &str = "(SELECT 1 + MAX(COALESCE((SELECT MAX(id) FROM teams), 0),
    COALESCE((SELECT MAX(team_id) FROM activity), 0)))";
/// The same for an info type, whose number the history doesn't hold: past as
/// many as were ever made, those there are and those that were deleted.
pub const NEXT_INFO_TYPE: &str = "(SELECT 1 + MAX(COALESCE((SELECT MAX(id) FROM info_types), 0),
    (SELECT COUNT(*) FROM info_types)
    + (SELECT COUNT(*) FROM activity WHERE action = 'info_type.deleted')))";

/// The number of a new comment, reading, invite or project (`table`), in SQL.
/// Nothing remembers those that were deleted, so a new one goes by the clock,
/// in milliseconds, and past every one there is.
pub fn next_by_clock(table: &str) -> String {
    format!(
        "(SELECT MAX(COALESCE((SELECT MAX(id) FROM {table}), 0) + 1,
            CAST(unixepoch('subsec') * 1000 AS INTEGER)))"
    )
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn ts(t: chrono::DateTime<chrono::Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(conn: &Connection, sql: &str) -> Vec<String> {
        let mut stmt = conn.prepare(sql).unwrap();
        let n = stmt.column_count();
        stmt.query_map([], |r| {
            (0..n)
                .map(|i| Ok(format!("{:?}", r.get::<_, rusqlite::types::Value>(i)?)))
                .collect::<Result<Vec<_>, _>>()
        })
        .unwrap()
        .map(|r| r.unwrap().join("|"))
        .collect()
    }

    /// An in-memory database as version 9 left it, with the demo's data.
    fn version_9() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        for (v, sql) in MIGRATIONS.iter().filter(|(v, _)| *v < 10) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", v).unwrap();
        }
        crate::seed::seed_demo(&mut conn).unwrap();
        conn
    }

    /// 0010 rebuilds `motions`, which votes and regulations point at. A
    /// database from before it keeps every row, and its foreign keys.
    #[test]
    fn rebuilding_motions_keeps_every_row_and_link() {
        let conn = version_9();
        // The demo repeals nothing and removes nobody, so add those links too.
        conn.execute_batch(
            "UPDATE regulations SET status = 'repealed', repealed_by = 5 WHERE id = 2;
             UPDATE motions SET term_id = (SELECT MIN(id) FROM position_terms) WHERE id = 1",
        )
        .unwrap();
        let motions = "SELECT id, body_id, title, text, kind, position_key, user_id, term_id, proposer_id,
            visibility, status, created_at, opened_at, closes_at, decided_at, quorum_pct, threshold_pct,
            electorate, yes, no, abstain, outcome, regulation_id, reg_title, reg_text, reg_base_version
            FROM motions ORDER BY id";
        let others = [
            "SELECT * FROM votes ORDER BY motion_id, user_id",
            "SELECT * FROM regulations ORDER BY id",
            "SELECT * FROM regulation_versions ORDER BY id",
        ];
        let before = rows(&conn, motions);
        let before_others = others.map(|q| rows(&conn, q));
        assert!(before.len() >= 6 && before_others.iter().all(|r| !r.is_empty()));

        let db = Db::from_writer(conn, Queue::default());
        db.migrate().unwrap();
        let conn = db.0.writer.free().pop().unwrap();
        assert_eq!(rows(&conn, motions), before);
        assert_eq!(others.map(|q| rows(&conn, q)), before_others);
        let newest = MIGRATIONS.last().unwrap().0;
        assert_eq!(
            rows(&conn, "PRAGMA user_version"),
            [format!("Integer({newest})")]
        );
        assert_eq!(
            rows(
                &conn,
                "SELECT name FROM sqlite_master WHERE tbl_name = 'motions' AND type = 'index' ORDER BY name"
            ),
            [r#"Text("motions_body")"#, r#"Text("motions_open")"#]
        );
        // Links are enforced again, to the rebuilt table.
        for bad in [
            "INSERT INTO votes (motion_id, user_id, choice, at) VALUES (999, 1, 'yes', 'x')",
            "DELETE FROM motions WHERE id = 1",
            "UPDATE motions SET kind = 'nope' WHERE id = 1",
            "UPDATE motions SET kind = 'move', target_body_id = 999 WHERE id = 1",
        ] {
            assert!(conn.execute(bad, []).is_err(), "{bad}");
        }
        conn.execute(
            "UPDATE motions SET kind = 'move', target_body_id = 2 WHERE id = 1",
            [],
        )
        .unwrap();
    }

    /// A migration that would leave a row pointing at nothing changes nothing.
    #[test]
    fn a_migration_that_breaks_a_link_is_undone() {
        let conn = version_9();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO votes (motion_id, user_id, choice, at) VALUES (999, 1, 'yes', 'x');",
        )
        .unwrap();
        let db = Db::from_writer(conn, Queue::default());
        assert!(db.migrate().is_err());
        let conn = db.0.writer.free().pop().unwrap();
        assert_eq!(rows(&conn, "PRAGMA user_version"), ["Integer(9)"]);
        assert_eq!(
            rows(
                &conn,
                "SELECT name FROM pragma_table_info('motions') WHERE name = 'target_body_id'"
            ),
            Vec::<String>::new()
        );
    }

    /// SQLite keeps the log beside the real file, so its size is there too.
    #[cfg(unix)]
    #[test]
    fn a_linked_databases_log_is_found() {
        let dir = std::env::temp_dir().join(format!("dash-link-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("disk")).unwrap();
        let (link, real) = (dir.join("link"), dir.join("disk/real"));
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let db = Db::open(&link).unwrap();
        assert_eq!(db.0.path, real);
        assert!(dir.join("disk/real-wal").exists());
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Git writes them on Windows; the migration is the same.
    #[test]
    fn line_ends_do_not_change_a_migration() {
        assert_eq!(checksum("a;\r\nb;\r\n"), checksum("a;\nb;\n"));
        assert_ne!(checksum("a;\nb;\n"), checksum("a; b;\n"));
    }

    /// 0014 counts versions. What Google had stays sent, what it hadn't goes.
    #[test]
    fn counting_versions_sends_nothing_again() {
        let conn = Connection::open_in_memory().unwrap();
        for (v, sql) in MIGRATIONS.iter().filter(|(v, _)| *v < 14) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", v).unwrap();
        }
        for (synced, updated) in [("'b'", "a"), ("'b'", "b"), ("'b'", "c"), ("NULL", "a")] {
            conn.execute_batch(&format!(
                "INSERT INTO entries (kind, title, visibility, created_at, updated_at, google_synced_at)
                 VALUES ('event', 'x', 'studio', 'a', '{updated}', {synced})"
            ))
            .unwrap();
        }
        let db = Db::from_writer(conn, Queue::default());
        db.migrate().unwrap();
        db.with(|c| {
            let sent = "SELECT google_version IS version FROM entries ORDER BY id";
            assert_eq!(
                rows(c, sent),
                ["Integer(1)", "Integer(1)", "Integer(0)", "Integer(0)"]
            );
            // Every way of changing an entry counts, except what isn't shown.
            c.execute_batch(
                "UPDATE entries SET title = title WHERE id = 1;
                 UPDATE entries SET archived_at = 'x' WHERE id = 1;
                 UPDATE entries SET google_event_id = 'x', google_version = 1 WHERE id = 1;",
            )?;
            assert_eq!(
                rows(c, "SELECT version FROM entries WHERE id = 1"),
                ["Integer(3)"]
            );
            Ok(())
        })
        .unwrap();
    }

    /// Even while another handle keeps the database open.
    #[test]
    fn a_checkpoint_leaves_everything_in_one_file() {
        let dir = std::env::temp_dir().join(format!("dash-checkpoint-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sqlite3");
        let wal = || std::fs::metadata(dir.join("t.sqlite3-wal")).unwrap().len();
        let db = Db::open(&path).unwrap();
        assert!(wal() > 0);
        db.clone().checkpoint().unwrap();
        assert_eq!(wal(), 0);
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
