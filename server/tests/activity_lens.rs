//! The history feed's team lens returns exactly what the original single
//! query returned, on random data, for every user, team and page.
//!
//! The lens was rewritten for speed (two index walks merged instead of one
//! `team_id = ? OR entry_id IN (...)` scan). `reference` below is the
//! query as it was before; the two must agree row for row.

use dashboard_server::auth::{CurrentUser, load_user};
use dashboard_server::db::Db;
use dashboard_server::routes::activity::{ActivityQuery, query};
use dashboard_server::routes::teams::followed_tags;
use dashboard_server::seed::seed_demo;
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, params, params_from_iter};

/// Small deterministic generator, so a failure replays.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len() as u64) as usize]
    }
}

/// The history query exactly as it was before the rewrite.
fn reference(conn: &Connection, user: &CurrentUser, q: &ActivityQuery) -> Vec<i64> {
    let records = if user.can("entries.view_all") {
        "a.visibility != 'admin'".to_string()
    } else {
        user.visibility_sql("a")
    };
    let snapshot = if user.can("people.manage") {
        format!("({records} OR a.visibility = 'admin')")
    } else {
        records
    };
    let mut sql = format!(
        "SELECT a.id FROM activity a LEFT JOIN users u ON u.id = a.actor_id
         WHERE {snapshot}
           AND (a.entry_id IS NULL
                OR NOT EXISTS (SELECT 1 FROM entries x WHERE x.id = a.entry_id)
                OR a.entry_id IN (SELECT e.id FROM entries e WHERE {}))",
        user.visibility_sql("e")
    );
    let mut args: Vec<SqlValue> = vec![];
    if let Some(id) = q.entry {
        args.push(SqlValue::Integer(id));
        sql.push_str(&format!(" AND a.entry_id = ?{}", args.len()));
    }
    if let Some(id) = q.actor {
        args.push(SqlValue::Integer(id));
        sql.push_str(&format!(" AND a.actor_id = ?{}", args.len()));
    }
    if let Some(team) = q.team {
        let tags = followed_tags(conn, team).unwrap_or_default();
        let mut cond = format!(" AND (a.team_id = {team}");
        if !tags.is_empty() {
            let mut ph = vec![];
            for t in tags {
                args.push(SqlValue::Text(t));
                ph.push(format!("?{}", args.len()));
            }
            cond.push_str(&format!(
                " OR a.entry_id IN (SELECT entry_id FROM entry_tags WHERE tag IN ({}))",
                ph.join(",")
            ));
        }
        cond.push(')');
        sql.push_str(&cond);
    }
    if let Some(b) = q.before {
        args.push(SqlValue::Integer(b));
        sql.push_str(&format!(" AND a.id < ?{}", args.len()));
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    sql.push_str(&format!(" ORDER BY a.id DESC LIMIT {limit}"));
    let mut stmt = conn.prepare(&sql).unwrap();
    stmt.query_map(params_from_iter(args.iter()), |r| r.get(0))
        .unwrap()
        .collect::<Result<Vec<i64>, _>>()
        .unwrap()
}

fn ids(rows: Vec<serde_json::Value>) -> Vec<i64> {
    rows.iter().map(|r| r["id"].as_i64().unwrap()).collect()
}

#[test]
fn team_lens_matches_the_original_query() {
    let db = Db::open(std::path::Path::new(":memory:")).unwrap();
    db.with(|c| {
        seed_demo(c)?;
        // Before all of their history, which is compared here.
        c.execute("UPDATE teams SET created_at = '2020-01-01T00:00:00Z'", [])?;
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let teams: Vec<i64> = c
            .prepare("SELECT id FROM teams")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let users: Vec<i64> = c
            .prepare("SELECT id FROM users")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let tags = ["art", "audio", "build", "ship"];

        // Extra entries in random teams, with random tags; some deleted
        // later so their history rows point at nothing.
        let mut entries = vec![];
        for i in 0..60 {
            let vis = rng.pick(&["studio", "team"]);
            let team = rng.pick(&teams);
            c.execute(
                "INSERT INTO entries (kind, title, visibility, team_id, created_by, created_at, updated_by, updated_at)
                 VALUES ('note', ?1, ?2, ?3, ?4, '2026-01-01T00:00:00Z', ?4, '2026-01-01T00:00:00Z')",
                params![format!("lens test {i}"), vis, team, users[0]],
            )?;
            let id = c.last_insert_rowid();
            for t in tags {
                if rng.below(3) == 0 {
                    c.execute(
                        "INSERT INTO entry_tags (entry_id, tag) VALUES (?1, ?2)",
                        params![id, t],
                    )?;
                }
            }
            entries.push(id);
        }
        for t in &teams {
            let follows: Vec<&str> = tags.iter().copied().filter(|_| rng.below(2) == 0).collect();
            c.execute(
                "UPDATE teams SET followed_tags = ?1 WHERE id = ?2",
                params![serde_json::to_string(&follows).unwrap(), t],
            )?;
        }
        for _ in 0..3000 {
            let entry = match rng.below(4) {
                0 => None,
                _ => Some(rng.pick(&entries)),
            };
            let team = match rng.below(5) {
                0 => None,
                _ => Some(rng.pick(&teams)),
            };
            c.execute(
                "INSERT INTO activity (at, actor_id, action, entry_id, entry_kind, visibility, team_id)
                 VALUES ('2026-01-01T00:00:00Z', ?1, 'edited', ?2, 'note', ?3, ?4)",
                params![rng.pick(&users), entry, rng.pick(&["studio", "team", "admin"]), team],
            )?;
        }
        for e in entries.iter().step_by(7) {
            c.execute("DELETE FROM entries WHERE id = ?1", [e])?;
        }
        Ok(())
    })
    .unwrap();

    let mut rng = Rng(42);
    let mut compared = 0;
    let mut nonempty = 0;
    db.with(|c| {
        let users: Vec<i64> = c
            .prepare("SELECT id FROM users")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let teams: Vec<i64> = c
            .prepare("SELECT id FROM teams")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let max_id: i64 = c.query_row("SELECT max(id) FROM activity", [], |r| r.get(0))?;
        let entry_ids: Vec<i64> = c
            .prepare("SELECT DISTINCT entry_id FROM activity WHERE entry_id IS NOT NULL")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for &uid in &users {
            let user = load_user(c, uid)?.unwrap();
            // The lens off as well as on: the plain feed keeps its query.
            let lenses: Vec<Option<i64>> = std::iter::once(None)
                .chain(teams.iter().copied().map(Some))
                .collect();
            for team in lenses {
                for _ in 0..12 {
                    let q = ActivityQuery {
                        team,
                        before: (rng.below(2) == 0).then(|| 1 + rng.below(max_id as u64) as i64),
                        limit: rng.pick(&[None, Some(1), Some(7), Some(200), Some(0)]),
                        entry: (rng.below(5) == 0).then(|| rng.pick(&entry_ids)),
                        actor: (rng.below(5) == 0).then(|| rng.pick(&users)),
                    };
                    let want = reference(c, &user, &q);
                    let got = ids(query(c, &user, &q)?
                        .into_iter()
                        .map(|r| serde_json::to_value(r).unwrap())
                        .collect());
                    assert_eq!(
                        got, want,
                        "user {uid} team {team:?} before {:?} limit {:?} entry {:?} actor {:?}",
                        q.before, q.limit, q.entry, q.actor
                    );
                    compared += 1;
                    nonempty += usize::from(!want.is_empty());
                }
            }
        }
        Ok(())
    })
    .unwrap();
    // The comparison means something only if most queries found rows.
    assert!(compared > 100, "{compared} comparisons");
    assert!(
        nonempty * 2 > compared,
        "{nonempty} of {compared} non-empty"
    );
}

#[test]
fn history_index_exists() {
    let db = Db::open(std::path::Path::new(":memory:")).unwrap();
    let n: i64 = db
        .with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'activity_team'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(n, 1);
}

/// Each part of a history page walks the index of what narrows it down most.
/// Picking a busy person as well must not make SQLite read all they ever did.
#[test]
fn a_person_with_a_team_or_an_entry_is_read_by_the_team_or_the_entry() {
    let db = Db::open(":memory:".as_ref()).unwrap();
    db.with(|c| {
        seed_demo(c)?;
        c.execute_batch(
            "INSERT INTO teams (id, name, kind, created_at) VALUES (900, 'Quiet', 'team', 'x');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 50000)
             INSERT INTO activity (at, actor_id, action, entry_title, visibility)
                SELECT 'x', 1, 'entry.updated', 't', 'studio' FROM n;
             INSERT INTO activity (at, actor_id, action, entry_title, visibility, team_id)
                VALUES ('x', 1, 'team.updated', 'Quiet', 'studio', 900);",
        )?;
        let user = load_user(c, 1)?.unwrap();
        // Counted, not timed: how often SQLite had to go a step further.
        let mut steps = |q: &ActivityQuery| -> usize {
            let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = n.clone();
            c.progress_handler(
                100,
                Some(move || {
                    count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    false
                }),
            )
            .unwrap();
            query(c, &user, q).unwrap();
            c.progress_handler(0, None::<fn() -> bool>).unwrap();
            n.load(std::sync::atomic::Ordering::Relaxed) * 100
        };
        let busy = Some(1);
        for (team, entry) in [(Some(900), None), (None, Some(1))] {
            let q = ActivityQuery {
                team,
                entry,
                actor: busy,
                limit: Some(100),
                ..Default::default()
            };
            let took = steps(&q);
            assert!(took < 20_000, "{team:?} {entry:?}: {took} steps");
        }
        // The index is for someone with little of it all.
        let quiet = ActivityQuery {
            actor: Some(2),
            ..Default::default()
        };
        let took = steps(&quiet);
        assert!(took < 20_000, "{took} steps");
        Ok(())
    })
    .unwrap();
}
