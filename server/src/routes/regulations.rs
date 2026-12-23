//! Regulations: the studio's own numbered rules (About org-model.md). Every
//! signed-in person reads them. Nobody edits them directly: only a passed
//! adopt, amend or repeal motion changes one, through [`apply`], inside the
//! transaction that records the motion's result.

use axum::Json;
use axum::extract::State;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::CurrentUser;
use crate::db::now;
use crate::error::AppResult;

#[derive(Serialize)]
pub struct VersionOut {
    version: i64,
    title: String,
    text: String,
    motion_id: i64,
    motion_title: String,
    effective_at: String,
}

#[derive(Serialize)]
pub struct RegulationOut {
    id: i64,
    number: i64,
    /// The body that made it; it binds that body and every body below.
    body_id: Option<i64>,
    title: String,
    status: String,
    adopted_at: String,
    repealed_at: Option<String>,
    repealed_by: Option<i64>,
    /// Newest first.
    versions: Vec<VersionOut>,
}

/// Every regulation with every version, lowest number first.
pub async fn list(State(state): State<AppState>, _user: CurrentUser) -> AppResult<Json<Value>> {
    crate::routes::motions::settle_first(&state.db).await?;
    state
        .db
        .read(|conn| {
            let mut regs: Vec<RegulationOut> = {
                let mut stmt = conn.prepare(
                    "SELECT id, number, title, status, adopted_at, repealed_at, repealed_by, body_id
                     FROM regulations ORDER BY number",
                )?;
                stmt.query_map([], |r| {
                    Ok(RegulationOut {
                        id: r.get(0)?,
                        number: r.get(1)?,
                        title: r.get(2)?,
                        status: r.get(3)?,
                        adopted_at: r.get(4)?,
                        repealed_at: r.get(5)?,
                        repealed_by: r.get(6)?,
                        body_id: r.get(7)?,
                        versions: Vec::new(),
                    })
                })?
                .collect::<Result<_, _>>()?
            };
            let mut stmt = conn.prepare(
                "SELECT v.regulation_id, v.version, v.title, v.text, v.motion_id, m.title, v.effective_at
                 FROM regulation_versions v JOIN motions m ON m.id = v.motion_id
                 ORDER BY v.regulation_id, v.version DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    VersionOut {
                        version: r.get(1)?,
                        title: r.get(2)?,
                        text: r.get(3)?,
                        motion_id: r.get(4)?,
                        motion_title: r.get(5)?,
                        effective_at: r.get(6)?,
                    },
                ))
            })?;
            for row in rows {
                let (rid, v) = row?;
                if let Some(reg) = regs.iter_mut().find(|x| x.id == rid) {
                    reg.versions.push(v);
                }
            }
            Ok(Json(json!({ "regulations": regs })))
        })
        .await
}

/// Applies a passed adopt, amend or repeal motion. `Ok(Err(why))` when it
/// can no longer take effect, such as an amendment written against an
/// older version, or a rule repealed meanwhile.
#[allow(clippy::too_many_arguments)]
pub fn apply(
    tx: &Transaction,
    motion_id: i64,
    body_id: i64,
    kind: &str,
    regulation_id: Option<i64>,
    title: Option<&str>,
    text: Option<&str>,
    base_version: Option<i64>,
) -> AppResult<Result<(), String>> {
    let n = now();
    if kind == "adopt" {
        let (Some(title), Some(text)) = (title, text) else {
            return Ok(Err("it has no title or text".into()));
        };
        let number: i64 = tx.query_row(
            "SELECT COALESCE(MAX(number), 0) + 1 FROM regulations",
            [],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO regulations (number, title, adopted_at, body_id) VALUES (?1, ?2, ?3, ?4)",
            params![number, title, n, body_id],
        )?;
        let rid = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO regulation_versions (regulation_id, version, title, text, motion_id, effective_at)
             VALUES (?1, 1, ?2, ?3, ?4, ?5)",
            params![rid, title, text, motion_id, n],
        )?;
        activity::log(
            tx,
            None,
            Act::studio(
                "regulation.adopted",
                &format!("R-{number} {title}"),
                String::new(),
            ),
        )?;
        return Ok(Ok(()));
    }
    let Some(rid) = regulation_id else {
        return Ok(Err("it names no regulation".into()));
    };
    let found: Option<(i64, String, String, i64, Option<i64>)> = tx
        .query_row(
            "SELECT r.number, r.title, r.status,
               (SELECT MAX(version) FROM regulation_versions WHERE regulation_id = r.id), r.body_id
             FROM regulations r WHERE r.id = ?1",
            [rid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((number, old_title, status, version, owner)) = found else {
        return Ok(Err("the regulation is gone".into()));
    };
    // The bodies may have been rearranged while the motion was open.
    if let Some(owner) = owner
        && !crate::routes::motions::at_or_above(tx, body_id, owner)?
    {
        return Ok(Err(format!(
            "R-{number} belongs to a body this one is no longer above"
        )));
    }
    if status != "in_force" {
        return Ok(Err(format!("R-{number} was repealed meanwhile")));
    }
    if base_version != Some(version) {
        return Ok(Err(format!(
            "R-{number} changed after this motion was written (it is at version {version} now)"
        )));
    }
    if kind == "repeal" {
        tx.execute(
            "UPDATE regulations SET status = 'repealed', repealed_at = ?1, repealed_by = ?2 WHERE id = ?3",
            params![n, motion_id, rid],
        )?;
        activity::log(
            tx,
            None,
            Act::studio(
                "regulation.repealed",
                &format!("R-{number} {old_title}"),
                String::new(),
            ),
        )?;
        return Ok(Ok(()));
    }
    let (Some(title), Some(text)) = (title, text) else {
        return Ok(Err("it has no title or text".into()));
    };
    let next = version + 1;
    tx.execute(
        "INSERT INTO regulation_versions (regulation_id, version, title, text, motion_id, effective_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![rid, next, title, text, motion_id, n],
    )?;
    tx.execute(
        "UPDATE regulations SET title = ?1 WHERE id = ?2",
        params![title, rid],
    )?;
    activity::log(
        tx,
        None,
        Act::studio(
            "regulation.amended",
            &format!("R-{number} {title}"),
            format!("version {next}"),
        ),
    )?;
    Ok(Ok(()))
}
