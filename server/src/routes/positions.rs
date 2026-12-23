//! Positions: named seats people hold for a term (About org-model.md). A
//! position's permissions add to its holders' role while they hold it. Who
//! holds what is studio information, so everyone signed in can read it;
//! changing positions needs `governance.manage`, and putting people in or
//! out needs `governance.appoint`. Terms are never deleted or rewritten.

use axum::Json;
use axum::extract::{Path, State};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::{self, CurrentUser, PERMISSIONS};
use crate::db::{now, ts};
use crate::error::{AppError, AppResult};
use crate::routes::motions::{TIE_BREAKER, has_voted, seated_on};
use crate::routes::{ensure_unchanged, version};

/// Most terms shown per position (newest first); older ones stay in the
/// database and the history.
const PAST_SHOWN: i64 = 20;

#[derive(Serialize)]
pub struct TermOut {
    id: i64,
    user_id: i64,
    started_at: String,
    ends_at: Option<String>,
    ended_at: Option<String>,
    how: String,
    end_reason: String,
}

#[derive(Serialize)]
pub struct PositionOut {
    key: String,
    name: String,
    description: String,
    seats: i64,
    permissions: Vec<String>,
    term_days: Option<i64>,
    /// The body whose seat this is, if any.
    body_id: Option<i64>,
    archived: bool,
    version: i64,
    /// Terms held now.
    holders: Vec<TermOut>,
    /// Ended or run-out terms, newest first.
    past: Vec<TermOut>,
}

fn load_terms(conn: &Connection, key: &str) -> AppResult<(Vec<TermOut>, Vec<TermOut>)> {
    let n = now();
    let mut stmt = conn.prepare_cached(
        "SELECT id, user_id, started_at, ends_at, ended_at, how, end_reason
         FROM position_terms WHERE position_key = ?1
         ORDER BY started_at DESC, id DESC",
    )?;
    let rows = stmt
        .query_map([key], |r| {
            Ok(TermOut {
                id: r.get(0)?,
                user_id: r.get(1)?,
                started_at: r.get(2)?,
                ends_at: r.get(3)?,
                ended_at: r.get(4)?,
                how: r.get(5)?,
                end_reason: r.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let (holders, mut past): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|t| t.ended_at.is_none() && t.ends_at.as_ref().is_none_or(|e| *e > n));
    past.truncate(PAST_SHOWN as usize);
    Ok((holders, past))
}

fn load_positions(conn: &Connection) -> AppResult<Vec<PositionOut>> {
    let mut stmt = conn.prepare(
        "SELECT key, name, description, seats, permissions, term_days, archived, body_id, version
         FROM positions ORDER BY archived, key != 'studio-lead', name COLLATE NOCASE",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, bool>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(
            |(key, name, description, seats, perms, term_days, archived, body_id, version)| {
                let (holders, past) = load_terms(conn, &key)?;
                Ok(PositionOut {
                    permissions: auth::position_permissions(&perms),
                    key,
                    name,
                    description,
                    seats,
                    term_days,
                    body_id,
                    archived,
                    version,
                    holders,
                    past,
                })
            },
        )
        .collect()
}

/// Every position with its holders. Every signed-in person may read it.
pub async fn list(State(state): State<AppState>, _user: CurrentUser) -> AppResult<Json<Value>> {
    state
        .db
        .read(|conn| Ok(Json(json!({ "positions": load_positions(conn)? }))))
        .await
}

#[derive(Deserialize)]
pub struct PositionInput {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default = "one")]
    seats: i64,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    term_days: Option<i64>,
    #[serde(default)]
    body_id: Option<i64>,
    /// The `version` the editor started from.
    #[serde(default)]
    expected_version: Option<i64>,
}

fn one() -> i64 {
    1
}

struct Clean {
    name: String,
    description: String,
    seats: i64,
    perms: Vec<String>,
    term_days: Option<i64>,
    body_id: Option<i64>,
}

fn clean(input: &PositionInput) -> AppResult<Clean> {
    let name = input.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err(AppError::bad(
            "Give the position a name of up to 60 characters.",
        ));
    }
    let description: String = input
        .description
        .trim()
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(500)
        .collect();
    if !(1..=50).contains(&input.seats) {
        return Err(AppError::bad("A position has between 1 and 50 seats."));
    }
    if let Some(d) = input.term_days
        && !(1..=3650).contains(&d)
    {
        return Err(AppError::bad(
            "A term is between 1 and 3,650 days, or leave it empty for no end.",
        ));
    }
    for p in &input.permissions {
        if !auth::is_permission(p) {
            return Err(AppError::bad(format!("Unknown permission: {p}")));
        }
    }
    let perms = PERMISSIONS
        .iter()
        .map(|(k, _, _)| *k)
        .filter(|k| input.permissions.iter().any(|p| p == k))
        .map(String::from)
        .collect();
    Ok(Clean {
        name,
        description,
        seats: input.seats,
        perms,
        term_days: input.term_days,
        body_id: input.body_id,
    })
}

/// Nobody can make a position grant, or put someone into a position that
/// grants, a permission their role doesn't give them. A permission held
/// through a position ends with the term, so it can be used but not passed on.
fn ensure_can_grant(user: &CurrentUser, perms: &[String]) -> AppResult<()> {
    if perms.iter().all(|p| user.can_pass_on(p)) {
        Ok(())
    } else {
        Err(AppError::bad(
            "You can only give out permissions your role has, not ones you hold through a position.",
        ))
    }
}

/// A body's members can vote anyone into its seats, so directly deciding who
/// votes there, or how votes count, amounts to handing out everything its
/// seats grant, archived ones included because they can be restored. Covers
/// putting someone on or taking them off, getting into a member's account,
/// and the body's voting rule.
pub fn ensure_can_seat(
    conn: &Connection,
    user: &CurrentUser,
    body_id: Option<i64>,
) -> AppResult<()> {
    let Some(id) = body_id else { return Ok(()) };
    let mut stmt = conn.prepare("SELECT permissions FROM positions WHERE body_id = ?1")?;
    let stored = stmt
        .query_map([id], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let perms: Vec<String> = stored
        .iter()
        .flat_map(|p| auth::position_permissions(p))
        .collect();
    if perms.iter().all(|p| user.can_pass_on(p)) {
        Ok(())
    } else {
        let name: String =
            conn.query_row("SELECT name FROM bodies WHERE id = ?1", [id], |r| r.get(0))?;
        Err(AppError::bad(format!(
            "Seats on {name} come with permissions your role doesn't have, so someone whose role has them must do this."
        )))
    }
}

/// `ensure_can_seat` for every body this person sits on now.
pub fn ensure_can_seat_all(conn: &Connection, user: &CurrentUser, member: i64) -> AppResult<()> {
    for body in seated_on(conn, member)? {
        ensure_can_seat(conn, user, Some(body))?;
    }
    Ok(())
}

/// `ensure_can_seat` for every body. The studio lead's vote breaks a tie on
/// any body they sit on, now or later, so directly choosing the lead, or the
/// body that elects them, needs a role that could fill all of them.
fn ensure_can_choose_lead(conn: &Connection, user: &CurrentUser) -> AppResult<()> {
    let bodies = conn
        .prepare("SELECT id FROM bodies")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<Vec<i64>, _>>()?;
    for body in bodies {
        ensure_can_seat(conn, user, Some(body))?;
    }
    Ok(())
}

/// Nobody can change, archive or end a term in a position that grants a
/// permission they don't hold themselves, by role or position.
fn ensure_holds(user: &CurrentUser, perms: &[String]) -> AppResult<()> {
    if perms.iter().all(|p| user.can(p)) {
        Ok(())
    } else {
        Err(AppError::bad(
            "You can only work with positions that grant permissions you have yourself.",
        ))
    }
}

fn slug(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if s.is_empty() { "position".into() } else { s }
}

fn name_conflict(e: rusqlite::Error) -> AppError {
    match AppError::from(e) {
        AppError::Conflict(_) => {
            AppError::Conflict("A position with that name already exists.".into())
        }
        other => other,
    }
}

/// A stored position, as the write handlers need it.
struct Pos {
    name: String,
    perms: Vec<String>,
    seats: i64,
    term_days: Option<i64>,
    archived: bool,
    body_id: Option<i64>,
}

/// A position, or 404.
fn position(conn: &Connection, key: &str) -> AppResult<Pos> {
    conn.query_row(
        "SELECT name, permissions, seats, term_days, archived, body_id FROM positions WHERE key = ?1",
        [key],
        |r| {
            Ok(Pos {
                name: r.get(0)?,
                perms: auth::position_permissions(&r.get::<_, String>(1)?),
                seats: r.get(2)?,
                term_days: r.get(3)?,
                archived: r.get(4)?,
                body_id: r.get(5)?,
            })
        },
    )
    .optional()?
    .ok_or(AppError::NotFound)
}

/// Checks a body exists and is in use.
fn check_body(conn: &Connection, body_id: Option<i64>) -> AppResult<()> {
    if let Some(id) = body_id {
        let ok: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM bodies WHERE id = ?1 AND archived = 0)",
            [id],
            |r| r.get(0),
        )?;
        if !ok {
            return Err(AppError::bad("That body doesn't exist."));
        }
    }
    Ok(())
}

/// A body's founding members are appointed directly; once it has opened
/// its first motion, its seats change only by motion (studio lead's
/// decision 1).
fn ensure_direct_allowed(conn: &Connection, body_id: Option<i64>) -> AppResult<()> {
    let Some(id) = body_id else { return Ok(()) };
    if has_voted(conn, id)? {
        let name: String =
            conn.query_row("SELECT name FROM bodies WHERE id = ?1", [id], |r| r.get(0))?;
        return Err(AppError::bad(format!(
            "Seats on {name} change by a motion now that it has started voting. Propose one under Motions."
        )));
    }
    Ok(())
}

fn held_count(conn: &Connection, key: &str) -> AppResult<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM position_terms
         WHERE position_key = ?1 AND ended_at IS NULL AND (ends_at IS NULL OR ends_at > ?2)",
        params![key, now()],
        |r| r.get(0),
    )?)
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<PositionInput>,
) -> AppResult<Json<Value>> {
    user.require("governance.manage")?;
    let c = clean(&input)?;
    ensure_can_grant(&user, &c.perms)?;
    state
        .db
        .call(move |conn| {
            let base = slug(&c.name);
            let mut key = base.clone();
            let mut n = 2;
            while conn
                .query_row("SELECT 1 FROM positions WHERE key = ?1", [&key], |_| Ok(()))
                .optional()?
                .is_some()
            {
                key = format!("{base}-{n}");
                n += 1;
            }
            check_body(conn, c.body_id)?;
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO positions (key, name, description, seats, permissions, term_days, created_at, body_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    key,
                    c.name,
                    c.description,
                    c.seats,
                    serde_json::to_string(&c.perms).unwrap_or_default(),
                    c.term_days,
                    now(),
                    c.body_id
                ],
            )
            .map_err(name_conflict)?;
            activity::log(
                &tx,
                Some(user.id),
                Act::studio("position.created", &c.name, c.perms.join(", ")),
            )?;
            tx.commit()?;
            Ok(Json(json!({ "key": key })))
        })
        .await
}

pub async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(key): Path<String>,
    Json(input): Json<PositionInput>,
) -> AppResult<Json<Value>> {
    user.require("governance.manage")?;
    let c = clean(&input)?;
    ensure_can_grant(&user, &c.perms)?;
    state
        .db
        .call(move |conn| {
            let Pos {
                perms: old_perms,
                archived,
                body_id: old_body,
                ..
            } = position(conn, &key)?;
            ensure_unchanged(conn, "positions", "key", &key, input.expected_version)?;
            if archived {
                return Err(AppError::bad("Restore the position before changing it."));
            }
            // Can't weaken a position that is more powerful than you, either.
            ensure_holds(&user, &old_perms)?;
            check_body(conn, c.body_id)?;
            // Moving a held seat into or out of a body changes its members,
            // which after its first motion only a motion may do.
            if old_body != c.body_id && held_count(conn, &key)? > 0 {
                ensure_direct_allowed(conn, old_body)?;
                ensure_direct_allowed(conn, c.body_id)?;
                ensure_can_seat(conn, &user, old_body)?;
                ensure_can_seat(conn, &user, c.body_id)?;
            }
            if key == TIE_BREAKER && old_body != c.body_id {
                ensure_can_choose_lead(conn, &user)?;
            }
            if c.seats < held_count(conn, &key)? {
                return Err(AppError::bad(
                    "More people hold it than that. End someone's term first.",
                ));
            }
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE positions SET name = ?1, description = ?2, seats = ?3, permissions = ?4, term_days = ?5,
                 body_id = ?7 WHERE key = ?6",
                params![
                    c.name,
                    c.description,
                    c.seats,
                    serde_json::to_string(&c.perms).unwrap_or_default(),
                    c.term_days,
                    key,
                    c.body_id
                ],
            )
            .map_err(name_conflict)?;
            activity::log(
                &tx,
                Some(user.id),
                Act::studio("position.updated", &c.name, c.perms.join(", ")),
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true, "version": version(conn, "positions", "key", &key)? })))
        })
        .await
}

#[derive(Deserialize)]
pub struct ArchiveInput {
    archived: bool,
}

/// Archives or restores a position. Positions are never deleted, so their
/// terms stay readable. Only an empty position can be archived.
pub async fn archive(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(key): Path<String>,
    Json(input): Json<ArchiveInput>,
) -> AppResult<Json<Value>> {
    user.require("governance.manage")?;
    state
        .db
        .call(move |conn| {
            let Pos { name, perms, .. } = position(conn, &key)?;
            ensure_holds(&user, &perms)?;
            if input.archived && held_count(conn, &key)? > 0 {
                return Err(AppError::bad(
                    "Someone still holds this position. End their term first.",
                ));
            }
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE positions SET archived = ?1 WHERE key = ?2",
                params![input.archived, key],
            )?;
            activity::log(
                &tx,
                Some(user.id),
                Act::studio(
                    if input.archived {
                        "position.archived"
                    } else {
                        "position.restored"
                    },
                    &name,
                    String::new(),
                ),
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

#[derive(Deserialize)]
pub struct AppointInput {
    user_id: i64,
}

/// Puts someone in a position directly, without a vote.
pub async fn appoint(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(key): Path<String>,
    Json(input): Json<AppointInput>,
) -> AppResult<Json<Value>> {
    user.require("governance.appoint")?;
    state
        .db
        .call(move |conn| {
            let Pos {
                name,
                perms,
                seats,
                term_days,
                archived,
                body_id,
            } = position(conn, &key)?;
            if archived {
                return Err(AppError::bad("This position is archived."));
            }
            ensure_can_grant(&user, &perms)?;
            ensure_direct_allowed(conn, body_id)?;
            ensure_can_seat(conn, &user, body_id)?;
            if key == TIE_BREAKER {
                ensure_can_choose_lead(conn, &user)?;
            }
            let who: Option<String> = conn
                .query_row(
                    "SELECT name FROM users WHERE id = ?1 AND disabled = 0",
                    [input.user_id],
                    |r| r.get(0),
                )
                .optional()?;
            let who = who.ok_or_else(|| AppError::bad("That person doesn't exist or is deactivated."))?;
            let already: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM position_terms
                   WHERE position_key = ?1 AND user_id = ?2 AND ended_at IS NULL
                     AND (ends_at IS NULL OR ends_at > ?3))",
                params![key, input.user_id, now()],
                |r| r.get(0),
            )?;
            if already {
                return Err(AppError::bad(format!("{who} already holds this position.")));
            }
            if held_count(conn, &key)? >= seats {
                return Err(AppError::bad(if seats == 1 {
                    "Someone already holds this position. End their term first.".to_string()
                } else {
                    format!("All {seats} seats are taken. End someone's term first.")
                }));
            }
            let start = chrono::Utc::now();
            let ends = term_days.map(|d| ts(start + chrono::Duration::days(d)));
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO position_terms (position_key, user_id, started_at, ends_at, how, appointed_by)
                 VALUES (?1, ?2, ?3, ?4, 'appointed', ?5)",
                params![key, input.user_id, ts(start), ends, user.id],
            )?;
            let id = tx.last_insert_rowid();
            activity::log(
                &tx,
                Some(user.id),
                Act::studio("position.appointed", &name, who),
            )?;
            tx.commit()?;
            Ok(Json(json!({ "id": id })))
        })
        .await
}

#[derive(Deserialize)]
pub struct EndInput {
    #[serde(default)]
    reason: String,
}

/// Ends someone's term now. The term stays in the record with who ended it
/// and why.
pub async fn end_term(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((key, id)): Path<(String, i64)>,
    Json(input): Json<EndInput>,
) -> AppResult<Json<Value>> {
    let reason: String = input
        .reason
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    state
        .db
        .call(move |conn| {
            let Pos {
                name,
                perms,
                body_id,
                ..
            } = position(conn, &key)?;
            let term: Option<(String, i64, Option<String>, Option<String>)> = conn
                .query_row(
                    "SELECT u.name, t.user_id, t.ends_at, t.ended_at FROM position_terms t
                     JOIN users u ON u.id = t.user_id
                     WHERE t.id = ?1 AND t.position_key = ?2",
                    params![id, key],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let (who, holder, ends_at, ended_at) = term.ok_or(AppError::NotFound)?;
            // Anyone may step down from their own seat. Ending someone
            // else's needs governance.appoint and every permission the
            // seat grants. It also takes away a voter: on a body that has
            // voted that needs a motion, and before then a role that has
            // every permission the body's seats grant.
            if holder != user.id {
                user.require("governance.appoint")?;
                ensure_holds(&user, &perms)?;
                ensure_direct_allowed(conn, body_id)?;
                ensure_can_seat(conn, &user, body_id)?;
            }
            let n = now();
            if ended_at.is_some() || ends_at.is_some_and(|e| e <= n) {
                return Err(AppError::bad("That term has already ended."));
            }
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE position_terms SET ended_at = ?1, ended_by = ?2, end_reason = ?3
                 WHERE id = ?4 AND ended_at IS NULL",
                params![n, user.id, reason, id],
            )?;
            activity::log(
                &tx,
                Some(user.id),
                Act::studio(
                    "position.ended",
                    &name,
                    if reason.is_empty() {
                        who
                    } else {
                        format!("{who} ({reason})")
                    },
                ),
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}
