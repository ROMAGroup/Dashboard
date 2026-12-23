//! The queues in front of the database, with a real file: who waits, for how
//! long, and what happens to work nobody waits for any more.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use dashboard_server::db::{Db, Queue};
use dashboard_server::error::AppError;

const SOON: Duration = Duration::from_secs(20);

/// A database file of its own that goes away with the test.
struct File(PathBuf);

impl File {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("dash-db-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        File(dir.join("t.sqlite3"))
    }
    fn open(&self, waiting: usize, wait: Duration) -> Db {
        let db = Db::open_with(&self.0, Queue { waiting, wait }).unwrap();
        db.with(|c| Ok(c.execute_batch("CREATE TABLE t (n INTEGER)")?))
            .unwrap();
        db
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn add(db: &Db, n: i64) -> impl Future<Output = Result<(), AppError>> + Send + 'static {
    let db = db.clone();
    async move {
        db.call(move |c| {
            c.execute("INSERT INTO t VALUES (?1)", [n])?;
            Ok(())
        })
        .await
    }
}

async fn sum(db: &Db) -> i64 {
    let sum = db.read(|c| Ok(c.query_row("SELECT TOTAL(n) FROM t", [], |r| r.get::<_, f64>(0))?));
    let sum = tokio::time::timeout(SOON, sum).await.expect("read hangs");
    sum.unwrap() as i64
}

/// Keeps the writing connection busy until told to stop.
async fn occupy(db: &Db) -> mpsc::Sender<()> {
    let (let_go, wait) = mpsc::channel();
    let (tell, started) = tokio::sync::oneshot::channel();
    let db = db.clone();
    tokio::spawn(async move {
        db.call(move |c| {
            let tx = c.transaction()?;
            tx.execute("INSERT INTO t VALUES (1000)", [])?;
            tell.send(()).unwrap();
            let _ = wait.recv();
            tx.commit()?;
            Ok(())
        })
        .await
    });
    started.await.unwrap();
    let_go
}

#[tokio::test]
async fn reading_goes_on_while_something_is_written() {
    let file = File::new();
    let db = file.open(10, SOON);
    add(&db, 1).await.unwrap();
    let let_go = occupy(&db).await;
    assert_eq!(sum(&db).await, 1);
    let_go.send(()).unwrap();
    add(&db, 1).await.unwrap(); // after the one before it
    assert_eq!(sum(&db).await, 1002);
}

#[tokio::test]
async fn a_full_queue_and_a_long_wait_say_busy() {
    let file = File::new();
    let db = file.open(2, SOON);
    let let_go = occupy(&db).await;
    let queued: Vec<_> = (0..2).map(|_| tokio::spawn(add(&db, 1))).collect();
    tokio::task::yield_now().await;
    let refused = tokio::time::timeout(Duration::from_secs(5), add(&db, 1)).await;
    assert!(matches!(refused.expect("waited"), Err(AppError::Busy)));
    let_go.send(()).unwrap();
    for q in queued {
        q.await.unwrap().unwrap();
    }
    assert_eq!(sum(&db).await, 1002);

    let file = File::new();
    let db = file.open(2, Duration::from_millis(50));
    let _let_go = occupy(&db).await;
    let late = tokio::time::timeout(SOON, add(&db, 1)).await;
    assert!(matches!(late.expect("waits for ever"), Err(AppError::Busy)));
}

#[tokio::test]
async fn what_was_queued_for_someone_who_left_never_runs() {
    let file = File::new();
    let db = file.open(100, SOON);
    let let_go = occupy(&db).await;
    let gone: Vec<_> = (0..50).map(|_| tokio::spawn(add(&db, 1))).collect();
    tokio::task::yield_now().await;
    for g in gone {
        g.abort();
        assert!(g.await.unwrap_err().is_cancelled());
    }
    let_go.send(()).unwrap();
    // Nor do they count as waiting: there is room for a hundred again.
    let more: Vec<_> = (0..100).map(|_| tokio::spawn(add(&db, 0))).collect();
    for m in more {
        m.await.unwrap().unwrap();
    }
    assert_eq!(sum(&db).await, 1000);
}

#[tokio::test]
async fn a_running_read_stops_when_its_request_does() {
    let file = File::new();
    for db in [file.open(10, SOON), Db::open(":memory:".as_ref()).unwrap()] {
        for _ in 0..8 {
            let (tell, started) = tokio::sync::oneshot::channel();
            let endless = db.clone();
            let read = tokio::spawn(async move {
                endless
                    .read(move |c| {
                        tell.send(()).unwrap();
                        let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
                                   SELECT COUNT(*) FROM n";
                        Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?)
                    })
                    .await
            });
            started.await.unwrap();
            read.abort();
        }
        // More were started than there are connections, and all are free.
        let next = db.read(|c| Ok(c.query_row("SELECT 7", [], |r| r.get::<_, i64>(0))?));
        let next = tokio::time::timeout(SOON, next).await.expect("still busy");
        assert_eq!(next.unwrap(), 7);
    }
}

#[tokio::test]
async fn reading_cannot_write_and_sees_one_moment() {
    let file = File::new();
    let in_file = file.open(10, SOON);
    let in_memory = Db::open(":memory:".as_ref()).unwrap();
    in_memory
        .with(|c| Ok(c.execute_batch("CREATE TABLE t (n INTEGER)")?))
        .unwrap();
    for db in [&in_file, &in_memory] {
        let before = db.version();
        let wrote = db.read(|c| Ok(c.execute("INSERT INTO t VALUES (1)", [])?));
        assert!(matches!(wrote.await, Err(AppError::Internal(_))));
        assert_eq!(db.version(), before);
        add(db, 5).await.unwrap(); // the next one can
        assert_eq!(sum(db).await, 5);
        assert!(db.version() > before);
    }
    let writer = in_file.clone();
    let (first, second) = in_file
        .read(move |c| {
            let n = || c.query_row("SELECT COUNT(*) FROM t", [], |r| r.get::<_, i64>(0));
            let first = n()?;
            writer.with(|w| Ok(w.execute("INSERT INTO t VALUES (1)", [])?))?;
            Ok((first, n()?))
        })
        .await
        .unwrap();
    assert_eq!((first, second), (1, 1));
}

/// Another program, such as `create-admin`, can't slip a change in between
/// what a transaction reads and what it then writes.
#[tokio::test]
async fn a_transaction_holds_the_write_lock_from_its_start() {
    let file = File::new();
    let db = file.open(10, SOON);
    let path = file.0.clone();
    let other = db
        .call(move |c| {
            let tx = c.transaction()?;
            let other = rusqlite::Connection::open(path)?;
            other.busy_timeout(Duration::ZERO)?;
            let slipped_in = other.execute("INSERT INTO t VALUES (1)", []).is_ok();
            tx.commit()?;
            Ok(slipped_in)
        })
        .await
        .unwrap();
    assert!(!other);
}

#[tokio::test]
async fn a_panic_gives_the_connection_back() {
    let file = File::new();
    let db = file.open(10, SOON);
    let _ = db.call(|_| -> Result<(), _> { panic!("on purpose") }).await;
    for _ in 0..8 {
        let _ = db.read(|_| -> Result<(), _> { panic!("on purpose") }).await;
    }
    add(&db, 3).await.unwrap();
    assert_eq!(sum(&db).await, 3);
}

/// With readers that overlap SQLite never finds a moment to start its log
/// again. The writer makes one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_write_ahead_log_has_an_end_while_people_read() {
    let file = File::new();
    let db = file.open(100, SOON);
    db.with(|c| {
        Ok(c.execute_batch(
            "CREATE TABLE big (t TEXT); CREATE TABLE w (t TEXT);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20000)
             INSERT INTO big SELECT hex(randomblob(50)) FROM n;",
        )?)
    })
    .unwrap();
    let log = file.0.with_file_name("t.sqlite3-wal");
    let size = || std::fs::metadata(&log).unwrap().len() >> 20;
    // About 3 MB, in pages of their own.
    let write = async || {
        db.call(|c| {
            Ok(c.execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000)
                 INSERT INTO w SELECT hex(randomblob(1500)) FROM n;",
            )?)
        })
        .await
        .unwrap();
    };
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let (db, stop) = (db.clone(), stop.clone());
            tokio::spawn(async move {
                while !stop.load(Ordering::SeqCst) {
                    let sum = "SELECT SUM(length(t)) FROM big";
                    db.read(|c| Ok(c.query_row(sum, [], |r| r.get::<_, i64>(0))?))
                        .await
                        .unwrap();
                }
            })
        })
        .collect();
    let mut most = 0;
    for _ in 0..40 {
        write().await;
        most = most.max(size());
    }
    stop.store(true, Ordering::SeqCst);
    for r in readers {
        r.await.unwrap();
    }
    assert!(most < 40, "{most} MB");

    // One long read can't be waited for. It doesn't cost every write a wait,
    // and once it ends the log does too.
    let (let_go, wait) = mpsc::channel::<()>();
    let (tell, started) = tokio::sync::oneshot::channel();
    let long = db.clone();
    let long = tokio::spawn(async move {
        long.read(move |c| {
            c.query_row("SELECT COUNT(*) FROM w", [], |r| r.get::<_, i64>(0))?;
            tell.send(()).unwrap();
            let _ = wait.recv();
            Ok(())
        })
        .await
    });
    started.await.unwrap();
    let begun = std::time::Instant::now();
    while size() < 40 {
        write().await;
    }
    for _ in 0..200 {
        add(&db, 1).await.unwrap();
    }
    assert!(begun.elapsed() < Duration::from_secs(15), "waits each time");
    let_go.send(()).unwrap();
    long.await.unwrap().unwrap();
    for _ in 0..8 {
        write().await;
    }
    assert!(size() < 40, "{} MB", size());
}

/// The planner uses each index of migrations 13 and 17 for the query it was
/// made for, without `ANALYZE`. (Shortened copies of the real queries.)
#[test]
fn pages_are_read_from_an_index() {
    let db = Db::open(":memory:".as_ref()).unwrap();
    for (index, sql) in [
        (
            "entries_recent",
            "SELECT e.title, u.name FROM entries e LEFT JOIN users u ON u.id = e.created_by
            WHERE (e.visibility = 'studio' OR e.team_id IN (1, 2)) AND e.archived_at IS NULL
            ORDER BY e.pinned DESC, e.updated_at DESC, e.id DESC LIMIT 500",
        ),
        (
            "entries_parent",
            "SELECT id FROM entries e WHERE e.archived_at IS NULL AND e.parent_id = ?1",
        ),
        (
            "entries_parent",
            "UPDATE entries SET parent_id = NULL WHERE parent_id = ?1",
        ),
        (
            "activity_actor",
            "SELECT a.id FROM activity a WHERE a.visibility = 'studio' AND a.actor_id = ?1
            ORDER BY a.id DESC LIMIT 50",
        ),
        (
            "activity_access",
            "SELECT a.id FROM activity a WHERE a.visibility = 'admin' AND a.action LIKE 'access.%'
            AND (a.actor_id = ?1 OR a.about_id = ?1) ORDER BY a.id DESC LIMIT 100",
        ),
        (
            "commits_order",
            "SELECT c.sha FROM commits c WHERE c.project_id = ?1
            AND EXISTS (SELECT 1 FROM runs r WHERE r.commit_id = c.id AND r.branch = ?2)
            ORDER BY c.order_at DESC, c.first_seen_at DESC, c.id DESC LIMIT 60",
        ),
        (
            "runs_details",
            "SELECT id, report FROM runs WHERE received_at < ?1 AND details_purged_at IS NULL LIMIT 1000",
        ),
        (
            "health_events_run",
            "UPDATE health_events SET run_id = NULL WHERE run_id = ?1",
        ),
    ] {
        let plan = |c: &mut rusqlite::Connection| {
            let mut stmt = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let nulls = vec![rusqlite::types::Null; stmt.parameter_count()];
            let rows =
                stmt.query_map(rusqlite::params_from_iter(nulls), |r| r.get::<_, String>(3))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?.join("; "))
        };
        let plan = db.with(plan).unwrap();
        assert!(plan.contains(index), "{sql}\n{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{sql}\n{plan}");
    }
}
