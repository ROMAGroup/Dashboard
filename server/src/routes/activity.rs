//! History feed. A row shows only if the reader could see it when it was
//! written *and* can still see the entry now.

use axum::Json;
use axum::extract::{Query, State};
use rusqlite::Connection;
use rusqlite::params_from_iter;
use rusqlite::types::Value as SqlValue;
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::auth::CurrentUser;
use crate::error::AppResult;
use crate::routes::teams::followed_tags;

#[derive(Deserialize, Default)]
pub struct ActivityQuery {
    pub entry: Option<i64>,
    pub actor: Option<i64>,
    /// Team lens, as for entries.
    pub team: Option<i64>,
    /// Return rows with id below this (pagination).
    pub before: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Serialize)]
pub struct ActivityRow {
    id: i64,
    at: String,
    actor_id: Option<i64>,
    actor_name: Option<String>,
    action: String,
    entry_id: Option<i64>,
    entry_kind: Option<String>,
    entry_title: String,
    team_id: Option<i64>,
    detail: String,
}

pub fn query(
    conn: &Connection,
    user: &CurrentUser,
    q: &ActivityQuery,
) -> AppResult<Vec<ActivityRow>> {
    // Rows the user may see as they were when written. `admin` rows (account,
    // invite, settings and project changes) are for people who manage people
    // only: seeing every team's entries does not include them.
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
        "SELECT a.id, a.at, a.actor_id, u.name, a.action, a.entry_id, a.entry_kind, a.entry_title, a.team_id, a.detail
         FROM activity a LEFT JOIN users u ON u.id = a.actor_id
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
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(params_from_iter(args.iter()), |r| {
            Ok(ActivityRow {
                id: r.get(0)?,
                at: r.get(1)?,
                actor_id: r.get(2)?,
                actor_name: r.get(3)?,
                action: r.get(4)?,
                entry_id: r.get(5)?,
                entry_kind: r.get(6)?,
                entry_title: r.get(7)?,
                team_id: r.get(8)?,
                detail: r.get(9)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(q): Query<ActivityQuery>,
) -> AppResult<Json<Vec<ActivityRow>>> {
    state
        .db
        .call(move |conn| Ok(Json(query(conn, &user, &q)?)))
        .await
}
