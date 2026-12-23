//! SQLite access. One connection behind a mutex is plenty for a studio-sized
//! team; work runs on the blocking pool so it never stalls the async runtime.

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension};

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
];

#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

impl Db {
    pub fn open(path: &Path) -> AppResult<Self> {
        let conn = if path.as_os_str() == ":memory:" {
            Connection::open_in_memory()?
        } else {
            Connection::open(path)?
        };
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        let db = Db(Arc::new(Mutex::new(conn)));
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> AppResult<()> {
        let mut conn = self.lock();
        let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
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
                tx.commit()?;
                tracing::info!(version, "applied database migration");
            }
        }
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Run `f` with the connection on the blocking thread pool.
    pub async fn call<F, R>(&self, f: F) -> AppResult<R>
    where
        F: FnOnce(&mut Connection) -> AppResult<R> + Send + 'static,
        R: Send + 'static,
    {
        let db = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = db.lock();
            f(&mut conn)
        })
        .await
        .map_err(|e| AppError::internal(format!("db task: {e}")))?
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
        let mut conn = self.lock();
        f(&mut conn)
    }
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

        let db = Db(Arc::new(Mutex::new(conn)));
        db.migrate().unwrap();
        let conn = db.lock();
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
        let db = Db(Arc::new(Mutex::new(conn)));
        assert!(db.migrate().is_err());
        let conn = db.lock();
        assert_eq!(rows(&conn, "PRAGMA user_version"), ["Integer(9)"]);
        assert_eq!(
            rows(
                &conn,
                "SELECT name FROM pragma_table_info('motions') WHERE name = 'target_body_id'"
            ),
            Vec::<String>::new()
        );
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
