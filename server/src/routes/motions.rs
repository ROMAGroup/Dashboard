//! Bodies, motions and votes (About org-model.md). A body, such as the
//! Board, decides together; its members are the people holding its
//! positions now, with one vote per person. A member proposes a motion, the
//! body votes within a window, and the result follows the rule copied onto
//! the motion when voting opened. A passed appoint, remove or move motion
//! changes the seat or the body's place in the same transaction as the
//! result. Nothing here is deleted.

use std::collections::BTreeSet;

use axum::Json;
use axum::extract::{Path, State};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::CurrentUser;
use crate::db::{Db, now, ts};
use crate::error::{AppError, AppResult};
use crate::routes::positions::ensure_can_seat;
use crate::routes::{ensure_unchanged, version};

/// Removals (and, later, regulations) need at least two thirds.
pub const TWO_THIRDS: i64 = 67;
/// The position whose holder breaks ties (studio lead's decision 6).
pub const TIE_BREAKER: &str = "studio-lead";

// ---------- the rule ----------

/// What the votes add up to. Pure, so the rule is easy to test.
#[derive(Debug, PartialEq, Eq)]
pub struct Tally {
    pub passed: bool,
    pub outcome: String,
}

/// `threshold_pct` 50 means more yes than no; 67 means at least two
/// thirds of yes and no; anything else is that share of yes and no. Quorum
/// counts everyone who voted, abstentions included. On an exact tie under
/// a simple majority, the tie-breaker's own vote decides; abstaining or
/// not voting leaves the tie, which fails.
pub fn decide(
    electorate: i64,
    yes: i64,
    no: i64,
    abstain: i64,
    quorum_pct: i64,
    threshold_pct: i64,
    tie_breaker: Option<&str>,
) -> Tally {
    let cast = yes + no + abstain;
    if electorate == 0 || cast * 100 < quorum_pct * electorate {
        return Tally {
            passed: false,
            outcome: format!("No quorum: {cast} of {electorate} voted, {quorum_pct}% needed."),
        };
    }
    if yes + no == 0 {
        return Tally {
            passed: false,
            outcome: "Everyone who voted abstained.".into(),
        };
    }
    let counts = format!("{yes} yes, {no} no, {abstain} abstained");
    let (passed, rule) = match threshold_pct {
        50 => (yes > no, "more yes than no"),
        TWO_THIRDS => (yes * 3 >= (yes + no) * 2, "two thirds yes"),
        p => (yes * 100 >= p * (yes + no), "the body's threshold"),
    };
    if threshold_pct == 50 && yes == no {
        return match tie_breaker {
            Some("yes") => Tally {
                passed: true,
                outcome: format!("Passed on the studio lead's casting vote ({counts})."),
            },
            Some("no") => Tally {
                passed: false,
                outcome: format!("Failed on the studio lead's casting vote ({counts})."),
            },
            _ => Tally {
                passed: false,
                outcome: format!("Tied ({counts}), so it failed."),
            },
        };
    }
    Tally {
        passed,
        outcome: format!(
            "{} ({counts}; needed {rule}).",
            if passed { "Passed" } else { "Failed" }
        ),
    }
}

// ---------- bodies ----------

/// The people holding a seat in a body now, by id.
pub fn members(conn: &Connection, body_id: i64) -> AppResult<Vec<i64>> {
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT t.user_id FROM position_terms t
         JOIN positions p ON p.key = t.position_key
         JOIN users u ON u.id = t.user_id
         WHERE p.body_id = ?1 AND p.archived = 0 AND u.disabled = 0
           AND t.ended_at IS NULL AND (t.ends_at IS NULL OR t.ends_at > ?2)
         ORDER BY t.user_id",
    )?;
    let ids = stmt
        .query_map(params![body_id, now()], |r| r.get(0))?
        .collect::<Result<Vec<i64>, _>>()?;
    Ok(ids)
}

/// The bodies this person holds a seat in now, by id.
pub fn seated_on(conn: &Connection, user_id: i64) -> AppResult<Vec<i64>> {
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT p.body_id FROM position_terms t
         JOIN positions p ON p.key = t.position_key
         WHERE t.user_id = ?1 AND p.body_id IS NOT NULL AND p.archived = 0
           AND t.ended_at IS NULL AND (t.ends_at IS NULL OR t.ends_at > ?2)
         ORDER BY p.body_id",
    )?;
    let ids = stmt
        .query_map(params![user_id, now()], |r| r.get(0))?
        .collect::<Result<Vec<i64>, _>>()?;
    Ok(ids)
}

#[derive(Serialize)]
pub struct BodyOut {
    id: i64,
    name: String,
    kind: String,
    description: String,
    quorum_pct: i64,
    threshold_pct: i64,
    window_days: i64,
    archived: bool,
    members: Vec<i64>,
    /// The body this one sits under, if any.
    parent_id: Option<i64>,
    /// It, or a body below it, has voted, so `parent_id` changes only by a
    /// motion (`ensure_direct_move`).
    parent_by_motion: bool,
    /// Share of yes votes its regulation motions need.
    reg_threshold_pct: i64,
    version: i64,
}

fn load_bodies(conn: &Connection) -> AppResult<Vec<BodyOut>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, kind, description, quorum_pct, threshold_pct, window_days, archived,
                parent_id, reg_threshold_pct, version
         FROM bodies ORDER BY archived, name COLLATE NOCASE",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(BodyOut {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                description: r.get(3)?,
                quorum_pct: r.get(4)?,
                threshold_pct: r.get(5)?,
                window_days: r.get(6)?,
                archived: r.get(7)?,
                members: vec![],
                parent_id: r.get(8)?,
                parent_by_motion: false,
                reg_threshold_pct: r.get(9)?,
                version: r.get(10)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|mut b| {
            b.members = members(conn, b.id)?;
            b.parent_by_motion = voted_at_or_below(conn, b.id)?.is_some();
            Ok(b)
        })
        .collect()
}

pub async fn list_bodies(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> AppResult<Json<Value>> {
    state
        .db
        .read(|conn| Ok(Json(json!({ "bodies": load_bodies(conn)? }))))
        .await
}

#[derive(Deserialize)]
pub struct BodyInput {
    name: String,
    kind: String,
    #[serde(default)]
    description: String,
    #[serde(default = "fifty")]
    quorum_pct: i64,
    #[serde(default = "fifty")]
    threshold_pct: i64,
    #[serde(default = "seven")]
    window_days: i64,
    #[serde(default)]
    parent_id: Option<i64>,
    #[serde(default = "two_thirds")]
    reg_threshold_pct: i64,
    /// The `version` the editor started from.
    #[serde(default)]
    expected_version: Option<i64>,
}

fn two_thirds() -> i64 {
    TWO_THIRDS
}

/// How deep bodies may nest.
const MAX_DEPTH: usize = 10;

/// The bodies above this one, nearest first.
pub fn ancestors(conn: &Connection, body_id: i64) -> AppResult<Vec<i64>> {
    let mut out = Vec::new();
    let mut at = body_id;
    while out.len() <= MAX_DEPTH {
        let parent: Option<i64> = conn
            .query_row("SELECT parent_id FROM bodies WHERE id = ?1", [at], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        match parent {
            Some(p) if p != body_id && !out.contains(&p) => {
                out.push(p);
                at = p;
            }
            _ => break,
        }
    }
    Ok(out)
}

/// Whether body `upper` is `lower` itself or above it.
pub fn at_or_above(conn: &Connection, upper: i64, lower: i64) -> AppResult<bool> {
    Ok(upper == lower || ancestors(conn, lower)?.contains(&upper))
}

/// The bodies below this one, each with how many levels down it is.
fn below(conn: &Connection, body_id: i64) -> AppResult<Vec<(i64, usize)>> {
    let mut stmt = conn.prepare_cached(
        "WITH RECURSIVE under(id, depth) AS (
           SELECT id, 1 FROM bodies WHERE parent_id = ?1
           UNION SELECT b.id, u.depth + 1 FROM bodies b JOIN under u ON b.parent_id = u.id
             WHERE u.depth < 50)
         SELECT id, depth FROM under ORDER BY depth, id",
    )?;
    let rows = stmt
        .query_map([body_id], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Whether a body has opened its first motion. From then on its seats, and
/// the bodies above it, change only by motion.
pub fn has_voted(conn: &Connection, body_id: i64) -> AppResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM motions WHERE body_id = ?1 AND opened_at IS NOT NULL)",
        [body_id],
        |r| r.get(0),
    )?)
}

fn body_name(conn: &Connection, id: i64) -> AppResult<String> {
    Ok(conn.query_row("SELECT name FROM bodies WHERE id = ?1", [id], |r| r.get(0))?)
}

/// The nearest body that has voted: this one, or one below it.
fn voted_at_or_below(conn: &Connection, id: i64) -> AppResult<Option<i64>> {
    if has_voted(conn, id)? {
        return Ok(Some(id));
    }
    for (b, _) in below(conn, id)? {
        if has_voted(conn, b)? {
            return Ok(Some(b));
        }
    }
    Ok(None)
}

/// A higher body can change a lower one's regulations, so nobody may put a
/// body that has voted under another, or take it out, without a motion.
/// Moving a body carries everything below it along, so the bodies below
/// count too. While a vote to put a body somewhere is open, that place can't
/// be moved directly either: whatever went above it would end up above the
/// body being moved by one person's act. A vote can still move it.
fn ensure_direct_move(conn: &Connection, id: i64) -> AppResult<()> {
    let Some(voted) = voted_at_or_below(conn, id)? else {
        let open_to: Vec<i64> = conn
            .prepare(
                "SELECT new_parent_id FROM motions
                 WHERE kind = 'move' AND status = 'open' AND new_parent_id IS NOT NULL",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for to in open_to {
            if at_or_above(conn, id, to)? {
                let name = body_name(conn, to)?;
                return Err(AppError::bad(format!(
                    "A vote on putting a body under {name} is open, so {name} and the bodies above it stay where they are until it ends."
                )));
            }
        }
        return Ok(());
    };
    let name = body_name(conn, voted)?;
    Err(AppError::bad(if voted == id {
        format!(
            "Which body {name} sits under changes by a motion now that it has started voting. Propose one under Motions."
        )
    } else {
        format!(
            "{name}, a body below this one, has started voting, so where this one sits changes by a motion. Propose one under Motions."
        )
    }))
}

/// Checks a motion of body `by` may put `target` under `parent` (None: at
/// the top). A body rules itself and the bodies below it, so it may place
/// those, but it can't take one away from a body above itself.
fn check_move(conn: &Connection, by: i64, target: i64, parent: Option<i64>) -> AppResult<()> {
    let now_under: Option<Option<i64>> = conn
        .query_row(
            "SELECT parent_id FROM bodies WHERE id = ?1 AND archived = 0",
            [target],
            |r| r.get(0),
        )
        .optional()?;
    let Some(now_under) = now_under else {
        return Err(AppError::bad("Choose the body to move."));
    };
    if !at_or_above(conn, by, target)? {
        return Err(AppError::bad(
            "A body's motions can only move the body itself or one below it.",
        ));
    }
    if now_under == parent {
        return Err(AppError::bad("It already sits there."));
    }
    check_parent(conn, Some(target), parent)?;
    let mut still_above = Vec::new();
    if let Some(p) = parent {
        still_above.push(p);
        still_above.extend(ancestors(conn, p)?);
    }
    // Nearest first, so the last one lost is the highest, and may agree.
    if let Some(lost) = ancestors(conn, by)?
        .into_iter()
        .rfind(|a| !still_above.contains(a))
    {
        let name = body_name(conn, lost)?;
        return Err(AppError::bad(format!(
            "That would take it out from under {name}, which only a motion of {name} can do."
        )));
    }
    Ok(())
}

/// Checks a body may sit under `parent`: it exists, is in use, isn't the
/// body itself or below it, and the chain, with everything below the body,
/// stays shallow.
fn check_parent(conn: &Connection, id: Option<i64>, parent: Option<i64>) -> AppResult<()> {
    let Some(p) = parent else { return Ok(()) };
    let ok: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM bodies WHERE id = ?1 AND archived = 0)",
        [p],
        |r| r.get(0),
    )?;
    if !ok {
        return Err(AppError::bad("The body it sits under doesn't exist."));
    }
    let above = ancestors(conn, p)?;
    if id.is_some_and(|me| me == p || above.contains(&me)) {
        return Err(AppError::bad(
            "A body can't sit under itself or a body below it.",
        ));
    }
    let deepest = match id {
        Some(me) => below(conn, me)?.last().map_or(0, |(_, d)| *d),
        None => 0,
    };
    if above.len() + 1 + deepest >= MAX_DEPTH {
        return Err(AppError::bad("Bodies can nest at most 10 deep."));
    }
    Ok(())
}

fn fifty() -> i64 {
    50
}
fn seven() -> i64 {
    7
}

fn clean_body(b: &BodyInput) -> AppResult<(String, String)> {
    let name = b.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err(AppError::bad(
            "Give the body a name of up to 60 characters.",
        ));
    }
    if !matches!(b.kind.as_str(), "board" | "council" | "committee") {
        return Err(AppError::bad(
            "A body is a board, a council or a committee.",
        ));
    }
    if !(1..=100).contains(&b.quorum_pct) {
        return Err(AppError::bad("Quorum is between 1% and 100% of members."));
    }
    if !(50..=100).contains(&b.threshold_pct) {
        return Err(AppError::bad(
            "The share of yes votes needed is between 50% and 100%.",
        ));
    }
    if !(50..=100).contains(&b.reg_threshold_pct) {
        return Err(AppError::bad(
            "The share of yes votes regulations need is between 50% and 100%.",
        ));
    }
    if !(1..=60).contains(&b.window_days) {
        return Err(AppError::bad("Voting stays open between 1 and 60 days."));
    }
    let description = b
        .description
        .trim()
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(500)
        .collect();
    Ok((name, description))
}

fn name_conflict(e: rusqlite::Error) -> AppError {
    match AppError::from(e) {
        AppError::Conflict(_) => AppError::Conflict("A body with that name already exists.".into()),
        other => other,
    }
}

pub async fn create_body(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<BodyInput>,
) -> AppResult<Json<Value>> {
    user.require("governance.manage")?;
    let (name, description) = clean_body(&input)?;
    state
        .db
        .call(move |conn| {
            check_parent(conn, None, input.parent_id)?;
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO bodies (name, kind, description, quorum_pct, threshold_pct, window_days, created_at,
                   parent_id, reg_threshold_pct)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![name, input.kind, description, input.quorum_pct, input.threshold_pct, input.window_days, now(),
                    input.parent_id, input.reg_threshold_pct],
            )
            .map_err(name_conflict)?;
            let id = tx.last_insert_rowid();
            activity::log(&tx, Some(user.id), Act::studio("body.created", &name, String::new()))?;
            tx.commit()?;
            Ok(Json(json!({ "id": id })))
        })
        .await
}

/// A body's quorum, yes share, days to vote, and yes share for regulations.
fn voting_rule(conn: &Connection, id: i64) -> AppResult<(i64, i64, i64, i64)> {
    conn.query_row(
        "SELECT quorum_pct, threshold_pct, window_days, reg_threshold_pct FROM bodies WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()?
    .ok_or(AppError::NotFound)
}

/// Changes a body. Motions already open keep the rule they opened with.
/// Its place under another body changes here only until it, or a body below
/// it, has voted.
pub async fn update_body(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Json(input): Json<BodyInput>,
) -> AppResult<Json<Value>> {
    user.require("governance.manage")?;
    let (name, description) = clean_body(&input)?;
    state
        .db
        .call(move |conn| {
            // A vote whose days have run out no longer holds anything still.
            settle(conn)?;
            ensure_unchanged(conn, "bodies", "id", id, input.expected_version)?;
            let parent: Option<i64> = conn
                .query_row("SELECT parent_id FROM bodies WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or(AppError::NotFound)?;
            if input.parent_id != parent {
                check_parent(conn, Some(id), input.parent_id)?;
                ensure_direct_move(conn, id)?;
            }
            // An easier rule can hand out the body's seats as surely as
            // filling them, so changing it needs the same.
            let rule = (
                input.quorum_pct,
                input.threshold_pct,
                input.window_days,
                input.reg_threshold_pct,
            );
            if voting_rule(conn, id)? != rule {
                ensure_can_seat(conn, &user, Some(id))?;
            }
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE bodies SET name = ?1, kind = ?2, description = ?3, quorum_pct = ?4,
                     threshold_pct = ?5, window_days = ?6, parent_id = ?8, reg_threshold_pct = ?9
                     WHERE id = ?7",
                params![
                    name,
                    input.kind,
                    description,
                    input.quorum_pct,
                    input.threshold_pct,
                    input.window_days,
                    id,
                    input.parent_id,
                    input.reg_threshold_pct
                ],
            )
            .map_err(name_conflict)?;
            activity::log(
                &tx,
                Some(user.id),
                Act::studio(
                    "body.updated",
                    &name,
                    format!(
                        "quorum {}%, yes {}%, regulations {}%, {} days",
                        input.quorum_pct,
                        input.threshold_pct,
                        input.reg_threshold_pct,
                        input.window_days
                    ),
                ),
            )?;
            tx.commit()?;
            Ok(Json(
                json!({ "ok": true, "version": version(conn, "bodies", "id", id)? }),
            ))
        })
        .await
}

// ---------- motions ----------

#[derive(Serialize)]
pub struct VoteOut {
    user_id: i64,
    choice: String,
    at: String,
}

#[derive(Serialize)]
pub struct MotionOut {
    id: i64,
    body_id: i64,
    title: String,
    text: String,
    kind: String,
    position_key: Option<String>,
    user_id: Option<i64>,
    term_id: Option<i64>,
    proposer_id: i64,
    visibility: String,
    status: String,
    created_at: String,
    opened_at: Option<String>,
    closes_at: Option<String>,
    decided_at: Option<String>,
    quorum_pct: Option<i64>,
    threshold_pct: Option<i64>,
    electorate: Vec<i64>,
    yes: i64,
    no: i64,
    abstain: i64,
    outcome: String,
    /// Open ballot: everyone who can see the motion sees who voted how.
    votes: Vec<VoteOut>,
    can_vote: bool,
    /// What an adopt, amend or repeal motion changes.
    regulation_id: Option<i64>,
    reg_title: Option<String>,
    reg_text: Option<String>,
    reg_base_version: Option<i64>,
    /// What a move motion changes: the body, and the one it goes under
    /// (null: none, a top body).
    target_body_id: Option<i64>,
    new_parent_id: Option<i64>,
}

struct Row {
    id: i64,
    body_id: i64,
    title: String,
    kind: String,
    position_key: Option<String>,
    user_id: Option<i64>,
    term_id: Option<i64>,
    proposer_id: i64,
    visibility: String,
    status: String,
    closes_at: Option<String>,
    quorum_pct: Option<i64>,
    threshold_pct: Option<i64>,
    electorate: Vec<i64>,
    regulation_id: Option<i64>,
    reg_title: Option<String>,
    reg_text: Option<String>,
    reg_base_version: Option<i64>,
    target_body_id: Option<i64>,
    new_parent_id: Option<i64>,
}

const ROW_COLS: &str = "id, body_id, title, kind, position_key, user_id, term_id, proposer_id,
     visibility, status, closes_at, quorum_pct, threshold_pct, electorate,
     regulation_id, reg_title, reg_text, reg_base_version, target_body_id, new_parent_id";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        body_id: r.get(1)?,
        title: r.get(2)?,
        kind: r.get(3)?,
        position_key: r.get(4)?,
        user_id: r.get(5)?,
        term_id: r.get(6)?,
        proposer_id: r.get(7)?,
        visibility: r.get(8)?,
        status: r.get(9)?,
        closes_at: r.get(10)?,
        quorum_pct: r.get(11)?,
        threshold_pct: r.get(12)?,
        electorate: serde_json::from_str(&r.get::<_, String>(13)?).unwrap_or_default(),
        regulation_id: r.get(14)?,
        reg_title: r.get(15)?,
        reg_text: r.get(16)?,
        reg_base_version: r.get(17)?,
        target_body_id: r.get(18)?,
        new_parent_id: r.get(19)?,
    })
}

fn load_row(conn: &Connection, id: i64) -> AppResult<Row> {
    conn.query_row(
        &format!("SELECT {ROW_COLS} FROM motions WHERE id = ?1"),
        [id],
        row,
    )
    .optional()?
    .ok_or(AppError::NotFound)
}

/// Who may see a motion: a draft only its proposer; a body-only motion its
/// proposer, the members who could vote on it and the body's members now;
/// anything else everyone signed in.
fn can_see(conn: &Connection, user: &CurrentUser, m: &Row) -> AppResult<bool> {
    if m.proposer_id == user.id {
        return Ok(true);
    }
    if m.status == "draft" {
        return Ok(false);
    }
    if m.visibility == "studio" {
        return Ok(true);
    }
    Ok(m.electorate.contains(&user.id) || members(conn, m.body_id)?.contains(&user.id))
}

/// What a history row may say about a motion: body-only motions are
/// named only generically, so their titles never reach the studio-wide
/// history.
fn public_title(m: &Row) -> String {
    if m.visibility == "body" {
        "A members-only motion".into()
    } else {
        m.title.clone()
    }
}

/// Closes every open motion whose window has ended or that everyone in its
/// electorate has voted on, and applies passed motions. Runs before every
/// motion read and write, so no background job is needed.
pub fn settle(conn: &mut Connection) -> AppResult<()> {
    for m in due(conn)? {
        let tx = conn.transaction()?;
        close(&tx, &m)?;
        tx.commit()?;
    }
    Ok(())
}

fn due(conn: &Connection) -> AppResult<Vec<Row>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {ROW_COLS} FROM motions m WHERE status = 'open' AND (closes_at <= ?1
           OR (SELECT COUNT(*) FROM votes v WHERE v.motion_id = m.id) >= json_array_length(m.electorate))"
    ))?;
    let due = stmt.query_map([now()], row)?.collect::<Result<_, _>>()?;
    Ok(due)
}

/// Before a read: writes only when a vote has really ended.
pub async fn settle_first(db: &Db) -> AppResult<()> {
    if db.read(|conn| Ok(due(conn)?.is_empty())).await? {
        return Ok(());
    }
    db.call(settle).await
}

fn close(tx: &Transaction, m: &Row) -> AppResult<()> {
    let (yes, no, abstain): (i64, i64, i64) = tx.query_row(
        "SELECT COALESCE(SUM(choice = 'yes'), 0), COALESCE(SUM(choice = 'no'), 0),
                COALESCE(SUM(choice = 'abstain'), 0) FROM votes WHERE motion_id = ?1",
        [m.id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let lead: Option<i64> = tx
        .query_row(
            "SELECT user_id FROM position_terms WHERE position_key = ?1
             AND ended_at IS NULL AND (ends_at IS NULL OR ends_at > ?2) LIMIT 1",
            params![TIE_BREAKER, now()],
            |r| r.get(0),
        )
        .optional()?;
    let lead_vote: Option<String> = match lead {
        Some(l) if m.electorate.contains(&l) => tx
            .query_row(
                "SELECT choice FROM votes WHERE motion_id = ?1 AND user_id = ?2",
                params![m.id, l],
                |r| r.get(0),
            )
            .optional()?,
        _ => None,
    };
    let mut t = decide(
        m.electorate.len() as i64,
        yes,
        no,
        abstain,
        m.quorum_pct.unwrap_or(50),
        m.threshold_pct.unwrap_or(50),
        lead_vote.as_deref(),
    );
    if t.passed
        && let Err(why) = apply(tx, m)?
    {
        t = Tally {
            passed: false,
            outcome: format!("{} But it couldn't take effect: {why}", t.outcome),
        };
    }
    let n = now();
    tx.execute(
        "UPDATE motions SET status = ?1, decided_at = ?2, yes = ?3, no = ?4, abstain = ?5, outcome = ?6
         WHERE id = ?7 AND status = 'open'",
        params![
            if t.passed { "passed" } else { "failed" },
            n,
            yes,
            no,
            abstain,
            t.outcome,
            m.id
        ],
    )?;
    let title = public_title(m);
    activity::log(
        tx,
        None,
        Act::studio(
            if t.passed {
                "motion.passed"
            } else {
                "motion.failed"
            },
            &title,
            if m.visibility == "body" {
                String::new()
            } else {
                t.outcome
            },
        ),
    )?;
    Ok(())
}

/// Applies a passed motion's effect. `Ok(Err(why))` when it can no longer
/// take effect (a seat filled meanwhile, a term already ended).
fn apply(tx: &Transaction, m: &Row) -> AppResult<Result<(), String>> {
    let n = now();
    match m.kind.as_str() {
        "appoint" => {
            let (Some(key), Some(uid)) = (&m.position_key, m.user_id) else {
                return Ok(Err("it names no seat or person".into()));
            };
            type Seat = (String, i64, Option<i64>, bool, Option<i64>);
            let pos: Option<Seat> = tx
                .query_row(
                    "SELECT name, seats, term_days, archived, body_id FROM positions WHERE key = ?1",
                    [key],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((pname, seats, term_days, archived, seat_body)) = pos else {
                return Ok(Err("the position is gone".into()));
            };
            // An empty seat can move while the vote is open. Filling it then
            // would put someone on a body that didn't vote for them.
            if seat_body != Some(m.body_id) {
                return Ok(Err("the seat moved to another body".into()));
            }
            if archived {
                return Ok(Err("the position was archived".into()));
            }
            let who: Option<String> = tx
                .query_row(
                    "SELECT name FROM users WHERE id = ?1 AND disabled = 0",
                    [uid],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(who) = who else {
                return Ok(Err("that account is deactivated".into()));
            };
            let (held, mine): (i64, bool) = tx.query_row(
                "SELECT COUNT(*), COALESCE(MAX(user_id = ?3), 0) FROM position_terms
                 WHERE position_key = ?1 AND ended_at IS NULL AND (ends_at IS NULL OR ends_at > ?2)",
                params![key, n, uid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if mine {
                return Ok(Err(format!("{who} already holds it")));
            }
            if held >= seats {
                return Ok(Err("every seat is taken".into()));
            }
            let start = chrono::Utc::now();
            let ends = term_days.map(|d| ts(start + chrono::Duration::days(d)));
            tx.execute(
                "INSERT INTO position_terms (position_key, user_id, started_at, ends_at, how)
                 VALUES (?1, ?2, ?3, ?4, 'motion')",
                params![key, uid, ts(start), ends],
            )?;
            activity::log(
                tx,
                None,
                Act::studio("position.appointed", &pname, format!("{who} (by motion)")),
            )?;
            Ok(Ok(()))
        }
        "remove" => {
            let Some(term) = m.term_id else {
                return Ok(Err("it names no term".into()));
            };
            let row: Option<(String, String, Option<i64>)> = tx
                .query_row(
                    "SELECT p.name, u.name, p.body_id FROM position_terms t
                     JOIN positions p ON p.key = t.position_key JOIN users u ON u.id = t.user_id
                     WHERE t.id = ?1 AND t.ended_at IS NULL AND (t.ends_at IS NULL OR t.ends_at > ?2)",
                    params![term, n],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((pname, who, seat_body)) = row else {
                return Ok(Err("the term had already ended".into()));
            };
            // A held seat can move while the removal is still a draft.
            // Ending the term then would take someone off a body that
            // didn't vote on it.
            if seat_body != Some(m.body_id) {
                return Ok(Err("the seat moved to another body".into()));
            }
            let reason: String = format!("Removed by motion: {}", public_title(m))
                .chars()
                .take(200)
                .collect();
            tx.execute(
                "UPDATE position_terms SET ended_at = ?1, end_reason = ?2 WHERE id = ?3",
                params![n, reason, term],
            )?;
            activity::log(
                tx,
                None,
                Act::studio("position.ended", &pname, format!("{who} (by motion)")),
            )?;
            Ok(Ok(()))
        }
        "move" => {
            let Some(target) = m.target_body_id else {
                return Ok(Err("it names no body".into()));
            };
            // The bodies may have been rearranged while the motion was open.
            match check_move(tx, m.body_id, target, m.new_parent_id) {
                Err(AppError::BadRequest(why)) => return Ok(Err(why)),
                other => other?,
            }
            tx.execute(
                "UPDATE bodies SET parent_id = ?1 WHERE id = ?2",
                params![m.new_parent_id, target],
            )?;
            let place = match m.new_parent_id {
                Some(p) => format!("under {}", body_name(tx, p)?),
                None => "to the top".into(),
            };
            activity::log(
                tx,
                None,
                Act::studio("body.moved", &body_name(tx, target)?, place),
            )?;
            Ok(Ok(()))
        }
        "adopt" | "amend" | "repeal" => crate::routes::regulations::apply(
            tx,
            m.id,
            m.body_id,
            &m.kind,
            m.regulation_id,
            m.reg_title.as_deref(),
            m.reg_text.as_deref(),
            m.reg_base_version,
        ),
        _ => Ok(Ok(())),
    }
}

/// (regulation_id, title, text, base version) an adopt, amend or repeal motion carries.
type RegChange = (Option<i64>, Option<String>, Option<String>, Option<i64>);

/// The longest regulation text, in characters.
pub const MAX_REG_TEXT: usize = 20_000;

fn clean_reg_title(t: &str) -> AppResult<String> {
    let t = t.trim().to_string();
    if t.is_empty() || t.chars().count() > 120 || t.chars().any(char::is_control) {
        return Err(AppError::bad(
            "Give the regulation a title of up to 120 characters.",
        ));
    }
    Ok(t)
}

fn clean_reg_text(t: Option<&str>) -> AppResult<String> {
    let t: String = t
        .unwrap_or("")
        .trim()
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    if t.is_empty() {
        return Err(AppError::bad("Write the regulation's text."));
    }
    if t.chars().count() > MAX_REG_TEXT {
        return Err(AppError::bad(
            "A regulation can be up to 20,000 characters.",
        ));
    }
    Ok(t)
}

/// Checks what an adopt, amend or repeal motion would change, as it is now.
fn regulation_change(conn: &Connection, input: &MotionInput) -> AppResult<RegChange> {
    if input.kind == "adopt" {
        let title = clean_reg_title(input.reg_title.as_deref().unwrap_or(""))?;
        let text = clean_reg_text(input.reg_text.as_deref())?;
        return Ok((None, Some(title), Some(text), None));
    }
    let Some(rid) = input.regulation_id else {
        return Err(AppError::bad("Choose the regulation."));
    };
    let found: Option<(String, String, i64, Option<i64>)> = conn
        .query_row(
            "SELECT r.title, r.status, (SELECT MAX(version) FROM regulation_versions WHERE regulation_id = r.id),
                    r.body_id
             FROM regulations r WHERE r.id = ?1",
            [rid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((title, status, version, owner)) = found else {
        return Err(AppError::bad("That regulation doesn't exist."));
    };
    if status != "in_force" {
        return Err(AppError::bad("That regulation has been repealed."));
    }
    // Only the body that made it, or one above that body, changes it.
    if let Some(owner) = owner
        && !at_or_above(conn, input.body_id, owner)?
    {
        return Err(AppError::bad(
            "Only the body that made this regulation, or a body above it, can change it.",
        ));
    }
    if input.reg_base_version.is_some_and(|b| b != version) {
        return Err(AppError::Conflict(format!(
            "That regulation has changed since you started (it is at version {version} now). Reload and try again."
        )));
    }
    if input.kind == "repeal" {
        return Ok((Some(rid), None, None, Some(version)));
    }
    let title = match input.reg_title.as_deref() {
        Some(t) if !t.trim().is_empty() => clean_reg_title(t)?,
        _ => title,
    };
    let text = clean_reg_text(input.reg_text.as_deref())?;
    Ok((Some(rid), Some(title), Some(text), Some(version)))
}

fn to_out(conn: &Connection, user: &CurrentUser, m: Row) -> AppResult<MotionOut> {
    let (text, created_at, opened_at, decided_at, yes, no, abstain, outcome): (
        String,
        String,
        Option<String>,
        Option<String>,
        i64,
        i64,
        i64,
        String,
    ) = conn.query_row(
        "SELECT text, created_at, opened_at, decided_at, yes, no, abstain, outcome FROM motions WHERE id = ?1",
        [m.id],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        },
    )?;
    let mut stmt = conn
        .prepare_cached("SELECT user_id, choice, at FROM votes WHERE motion_id = ?1 ORDER BY at")?;
    let votes = stmt
        .query_map([m.id], |r| {
            Ok(VoteOut {
                user_id: r.get(0)?,
                choice: r.get(1)?,
                at: r.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let can_vote = m.status == "open"
        && m.electorate.contains(&user.id)
        && members(conn, m.body_id)?.contains(&user.id);
    // While open, the live count comes from the votes.
    let (yes, no, abstain) = if m.status == "open" {
        let c = |x: &str| votes.iter().filter(|v| v.choice == x).count() as i64;
        (c("yes"), c("no"), c("abstain"))
    } else {
        (yes, no, abstain)
    };
    Ok(MotionOut {
        id: m.id,
        body_id: m.body_id,
        title: m.title,
        text,
        kind: m.kind,
        position_key: m.position_key,
        user_id: m.user_id,
        term_id: m.term_id,
        proposer_id: m.proposer_id,
        visibility: m.visibility,
        status: m.status,
        created_at,
        opened_at,
        closes_at: m.closes_at,
        decided_at,
        quorum_pct: m.quorum_pct,
        threshold_pct: m.threshold_pct,
        electorate: m.electorate,
        yes,
        no,
        abstain,
        outcome,
        votes,
        can_vote,
        regulation_id: m.regulation_id,
        reg_title: m.reg_title,
        reg_text: m.reg_text,
        reg_base_version: m.reg_base_version,
        target_body_id: m.target_body_id,
        new_parent_id: m.new_parent_id,
    })
}

/// Motions this person may see, newest first (the 200 most recent).
pub async fn list(State(state): State<AppState>, user: CurrentUser) -> AppResult<Json<Value>> {
    settle_first(&state.db).await?;
    state
        .db
        .read(move |conn| {
            let rows: Vec<Row> = {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {ROW_COLS} FROM motions ORDER BY COALESCE(opened_at, created_at) DESC, id DESC LIMIT 200"
                ))?;
                stmt.query_map([], row)?.collect::<Result<_, _>>()?
            };
            let mut out = Vec::new();
            for m in rows {
                if can_see(conn, &user, &m)? {
                    out.push(to_out(conn, &user, m)?);
                }
            }
            Ok(Json(json!({ "motions": out })))
        })
        .await
}

#[derive(Deserialize)]
pub struct MotionInput {
    body_id: i64,
    title: String,
    #[serde(default)]
    text: String,
    kind: String,
    #[serde(default)]
    position_key: Option<String>,
    #[serde(default)]
    user_id: Option<i64>,
    #[serde(default)]
    term_id: Option<i64>,
    #[serde(default)]
    regulation_id: Option<i64>,
    /// The regulation's title (adopt; optional for amend).
    #[serde(default)]
    reg_title: Option<String>,
    /// The regulation's full new text (adopt, amend).
    #[serde(default)]
    reg_text: Option<String>,
    /// The version the proposer read (amend, repeal). When given, the
    /// motion is refused if the regulation has changed since.
    #[serde(default)]
    reg_base_version: Option<i64>,
    /// The body to move, and the one to put it under (none: at the top).
    #[serde(default)]
    target_body_id: Option<i64>,
    #[serde(default)]
    new_parent_id: Option<i64>,
    #[serde(default = "studio")]
    visibility: String,
    /// Open voting at once instead of keeping a draft.
    #[serde(default)]
    open: bool,
}

fn studio() -> String {
    "studio".into()
}

/// Proposes a motion: a draft, or open at once. Members of the body may
/// propose there; `governance.propose` may propose in any body.
pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<MotionInput>,
) -> AppResult<Json<Value>> {
    let title = input.title.trim().to_string();
    if title.is_empty() || title.chars().count() > 120 || title.chars().any(char::is_control) {
        return Err(AppError::bad(
            "Give the motion a title of up to 120 characters.",
        ));
    }
    let text: String = input
        .text
        .trim()
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(5000)
        .collect();
    if !matches!(input.visibility.as_str(), "studio" | "body") {
        return Err(AppError::bad("Choose who can see the motion."));
    }
    state
        .db
        .call(move |conn| {
            let body: Option<(String, bool)> = conn
                .query_row(
                    "SELECT name, archived FROM bodies WHERE id = ?1",
                    [input.body_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((_, false)) = body else {
                return Err(AppError::bad("That body doesn't exist."));
            };
            let mem = members(conn, input.body_id)?;
            if !mem.contains(&user.id) && !user.can("governance.propose") {
                return Err(AppError::Forbidden);
            }
            // Only the body's own seats change by its motions.
            let body_seat = |key: &str| -> AppResult<bool> {
                Ok(conn
                    .query_row(
                        "SELECT body_id = ?2 AND archived = 0 FROM positions WHERE key = ?1",
                        params![key, input.body_id],
                        |r| r.get::<_, Option<bool>>(0),
                    )
                    .optional()?
                    .flatten()
                    .unwrap_or(false))
            };
            let mut reg: RegChange = (None, None, None, None);
            let mut moves: (Option<i64>, Option<i64>) = (None, None);
            let (position_key, user_id, term_id) = match input.kind.as_str() {
                "general" => (None, None, None),
                "appoint" => {
                    let (Some(key), Some(uid)) = (input.position_key.clone(), input.user_id) else {
                        return Err(AppError::bad("Choose the seat and the person to appoint."));
                    };
                    if !body_seat(&key)? {
                        return Err(AppError::bad("A body's motions can only fill its own seats."));
                    }
                    let active: bool = conn.query_row(
                        "SELECT EXISTS (SELECT 1 FROM users WHERE id = ?1 AND disabled = 0)",
                        [uid],
                        |r| r.get(0),
                    )?;
                    if !active {
                        return Err(AppError::bad("That person doesn't exist or is deactivated."));
                    }
                    (Some(key), Some(uid), None)
                }
                "remove" => {
                    let Some(term) = input.term_id else {
                        return Err(AppError::bad("Choose whose term to end."));
                    };
                    let found: Option<(String, i64)> = conn
                        .query_row(
                            "SELECT position_key, user_id FROM position_terms
                             WHERE id = ?1 AND ended_at IS NULL AND (ends_at IS NULL OR ends_at > ?2)",
                            params![term, now()],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((key, uid)) = found else {
                        return Err(AppError::bad("That term isn't current."));
                    };
                    if !body_seat(&key)? {
                        return Err(AppError::bad("A body's motions can only empty its own seats."));
                    }
                    (Some(key), Some(uid), Some(term))
                }
                "adopt" | "amend" | "repeal" => {
                    if input.visibility != "studio" {
                        return Err(AppError::bad(
                            "Regulations are for the whole studio, so motions about them are too.",
                        ));
                    }
                    reg = regulation_change(conn, &input)?;
                    (None, None, None)
                }
                "move" => {
                    if input.visibility != "studio" {
                        return Err(AppError::bad(
                            "Everyone can see how the bodies are arranged, so motions about it are for the whole studio too.",
                        ));
                    }
                    let Some(target) = input.target_body_id else {
                        return Err(AppError::bad("Choose the body to move."));
                    };
                    check_move(conn, input.body_id, target, input.new_parent_id)?;
                    moves = (Some(target), input.new_parent_id);
                    (None, None, None)
                }
                _ => return Err(AppError::bad("Unknown kind of motion.")),
            };
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO motions (body_id, title, text, kind, position_key, user_id, term_id, proposer_id, visibility, created_at,
                   regulation_id, reg_title, reg_text, reg_base_version, target_body_id, new_parent_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    input.body_id,
                    title,
                    text,
                    input.kind,
                    position_key,
                    user_id,
                    term_id,
                    user.id,
                    input.visibility,
                    now(),
                    reg.0,
                    reg.1,
                    reg.2,
                    reg.3,
                    moves.0,
                    moves.1
                ],
            )?;
            let id = tx.last_insert_rowid();
            if input.open {
                open_in(&tx, &user, id)?;
            }
            tx.commit()?;
            Ok(Json(json!({ "id": id })))
        })
        .await
}

/// Opens voting: copies the body's rule and members onto the motion.
fn open_in(tx: &Transaction, user: &CurrentUser, id: i64) -> AppResult<()> {
    let m = load_row(tx, id)?;
    if m.proposer_id != user.id {
        return Err(AppError::Forbidden);
    }
    if m.status != "draft" {
        return Err(AppError::bad("Voting has already opened."));
    }
    // The proposer must still be allowed to propose there: a draft made
    // while on the body can't be opened after leaving it.
    if !user.can("governance.propose") && !members(tx, m.body_id)?.contains(&user.id) {
        return Err(AppError::Forbidden);
    }
    let (quorum, threshold, window, reg_threshold) = voting_rule(tx, m.body_id)?;
    let electorate = members(tx, m.body_id)?;
    if electorate.is_empty() {
        return Err(AppError::bad(
            "This body has no members yet, so nobody can vote. Fill its seats first.",
        ));
    }
    // Removals need at least two thirds; regulations follow the body's own
    // rule for them. A move can put another body above this one, able to
    // change its regulations, so it needs as many votes as doing that here.
    let threshold = match m.kind.as_str() {
        "remove" => threshold.max(TWO_THIRDS),
        "adopt" | "amend" | "repeal" => reg_threshold,
        "move" => threshold.max(reg_threshold),
        _ => threshold,
    };
    let start = chrono::Utc::now();
    tx.execute(
        "UPDATE motions SET status = 'open', opened_at = ?1, closes_at = ?2, quorum_pct = ?3,
         threshold_pct = ?4, electorate = ?5 WHERE id = ?6",
        params![
            ts(start),
            ts(start + chrono::Duration::days(window)),
            quorum,
            threshold,
            serde_json::to_string(&electorate).unwrap_or_default(),
            id
        ],
    )?;
    activity::log(
        tx,
        Some(user.id),
        Act::studio("motion.opened", &public_title(&m), String::new()),
    )?;
    Ok(())
}

pub async fn open(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            open_in(&tx, &user, id)?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

/// The proposer withdraws a draft or an open motion. It stays in the record.
pub async fn withdraw(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    state
        .db
        .call(move |conn| {
            settle(conn)?;
            let m = load_row(conn, id)?;
            if !can_see(conn, &user, &m)? {
                return Err(AppError::NotFound);
            }
            if m.proposer_id != user.id {
                return Err(AppError::Forbidden);
            }
            if !matches!(m.status.as_str(), "draft" | "open") {
                return Err(AppError::bad("It has already been decided."));
            }
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE motions SET status = 'withdrawn', decided_at = ?1, outcome = 'Withdrawn by the proposer.'
                 WHERE id = ?2",
                params![now(), id],
            )?;
            if m.status == "open" {
                activity::log(
                    &tx,
                    Some(user.id),
                    Act::studio("motion.withdrawn", &public_title(&m), String::new()),
                )?;
            }
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

#[derive(Deserialize)]
pub struct VoteInput {
    choice: String,
}

/// Casts or changes a vote while the motion is open. Only members who
/// could vote when it opened and still hold a seat in the body vote; one
/// vote per person. Every vote and change goes into the history.
pub async fn vote(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Json(input): Json<VoteInput>,
) -> AppResult<Json<Value>> {
    if !matches!(input.choice.as_str(), "yes" | "no" | "abstain") {
        return Err(AppError::bad("Vote yes, no or abstain."));
    }
    state
        .db
        .call(move |conn| {
            settle(conn)?;
            let m = load_row(conn, id)?;
            if !can_see(conn, &user, &m)? {
                return Err(AppError::NotFound);
            }
            if m.status != "open" || m.closes_at.as_ref().is_some_and(|c| *c <= now()) {
                return Err(AppError::bad("Voting on this motion has closed."));
            }
            if !m.electorate.contains(&user.id) || !members(conn, m.body_id)?.contains(&user.id) {
                return Err(AppError::Forbidden);
            }
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO votes (motion_id, user_id, choice, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (motion_id, user_id) DO UPDATE SET choice = excluded.choice, at = excluded.at",
                params![id, user.id, input.choice, now()],
            )?;
            activity::log(
                &tx,
                Some(user.id),
                Act::studio(
                    "motion.voted",
                    &public_title(&m),
                    if m.visibility == "body" {
                        String::new()
                    } else {
                        input.choice.clone()
                    },
                ),
            )?;
            tx.commit()?;
            settle(conn)?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

/// Ids of open motions this person can vote on and hasn't, for the
/// overview's "Needs attention".
pub fn waiting_on(conn: &Connection, user_id: i64) -> AppResult<BTreeSet<i64>> {
    let mut stmt = conn.prepare_cached(
        "SELECT m.id, m.body_id, m.electorate FROM motions m
         WHERE m.status = 'open' AND m.closes_at > ?1
           AND NOT EXISTS (SELECT 1 FROM votes v WHERE v.motion_id = m.id AND v.user_id = ?2)",
    )?;
    let rows: Vec<(i64, i64, String)> = stmt
        .query_map(params![now(), user_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut out = BTreeSet::new();
    for (id, body, electorate) in rows {
        let e: Vec<i64> = serde_json::from_str(&electorate).unwrap_or_default();
        if e.contains(&user_id) && members(conn, body)?.contains(&user_id) {
            out.insert(id);
        }
    }
    Ok(out)
}

/// How many open motions are waiting for this person's vote.
pub async fn waiting(State(state): State<AppState>, user: CurrentUser) -> AppResult<Json<Value>> {
    settle_first(&state.db).await?;
    state
        .db
        .read(move |conn| Ok(Json(json!({ "ids": waiting_on(conn, user.id)? }))))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quorum_counts_abstentions() {
        assert!(!decide(4, 1, 0, 0, 50, 50, None).passed);
        assert!(decide(4, 1, 0, 1, 50, 50, None).passed);
        assert!(!decide(4, 0, 0, 2, 50, 50, None).passed);
        assert!(!decide(0, 0, 0, 0, 50, 50, None).passed);
    }

    #[test]
    fn majority_and_two_thirds() {
        assert!(decide(5, 3, 2, 0, 50, 50, None).passed);
        assert!(!decide(5, 2, 3, 0, 50, 50, None).passed);
        // Two thirds: exactly 2 of 3 passes, 3 of 5 does not.
        assert!(decide(3, 2, 1, 0, 50, TWO_THIRDS, None).passed);
        assert!(!decide(5, 3, 2, 0, 50, TWO_THIRDS, None).passed);
        assert!(decide(5, 4, 1, 0, 50, TWO_THIRDS, None).passed);
        // Abstentions don't count against.
        assert!(decide(5, 2, 1, 2, 50, TWO_THIRDS, None).passed);
    }

    #[test]
    fn ties_go_to_the_studio_leads_vote_only() {
        assert!(!decide(4, 2, 2, 0, 50, 50, None).passed);
        assert!(decide(4, 2, 2, 0, 50, 50, Some("yes")).passed);
        assert!(!decide(4, 2, 2, 0, 50, 50, Some("no")).passed);
        assert!(!decide(4, 2, 2, 0, 50, 50, Some("abstain")).passed);
        // No veto: a clear majority stands whatever the studio lead voted.
        assert!(decide(5, 3, 2, 0, 50, 50, Some("no")).passed);
        // No casting vote on a two-thirds motion.
        assert!(!decide(4, 2, 2, 0, 50, TWO_THIRDS, Some("yes")).passed);
    }
}
