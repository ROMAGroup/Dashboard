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

/// Sign-ins, exports and the like (`access.*`) come only when asked for, and
/// then alone. There are many, and they would bury what people did.
#[derive(Deserialize, Default)]
pub struct AccessQuery {
    #[serde(default)]
    pub access: bool,
}

pub fn query(
    conn: &Connection,
    user: &CurrentUser,
    q: &ActivityQuery,
) -> AppResult<Vec<ActivityRow>> {
    query_where(conn, user, q, None)
}

fn query_where(
    conn: &Connection,
    user: &CurrentUser,
    q: &ActivityQuery,
    access: Option<bool>,
) -> AppResult<Vec<ActivityRow>> {
    let access_only = access == Some(true);
    let only = match access {
        None => "1=1",
        Some(true) => "a.action LIKE 'access.%'",
        Some(false) => "a.action NOT LIKE 'access.%'",
    };
    // Rows the user may see as they were when written. `admin` rows (account,
    // invite, settings and project changes) are for people who manage people
    // only: seeing every team's entries does not include them.
    let records = if user.can("entries.view_all") {
        "a.visibility != 'admin'".to_string()
    } else {
        // A team can have the number of one that was deleted before
        // `db::NEXT_TEAM`, and what is from before the team is the other's.
        // Of the second it was made in, only what follows the row that says
        // so; where there is none nobody can tell, so that stays hidden.
        format!(
            "({} AND (a.visibility != 'team' OR EXISTS (SELECT 1 FROM teams t WHERE t.id = a.team_id
                AND (a.at > t.created_at OR (a.at = t.created_at AND a.id > (SELECT MAX(c.id) FROM activity c
                    WHERE c.at = t.created_at AND c.team_id = t.id AND c.action = 'team.created'))))))",
            user.visibility_sql("a")
        )
    };
    let snapshot = if user.can("people.manage") {
        format!("({records} OR a.visibility = 'admin')")
    } else {
        records
    };
    // Every filter but the team lens, on `a`.
    let mut filters = format!(
        "{snapshot} AND {only}
           AND (a.entry_id IS NULL
                OR NOT EXISTS (SELECT 1 FROM entries x WHERE x.id = a.entry_id)
                OR a.entry_id IN (SELECT e.id FROM entries e WHERE {}))",
        user.visibility_sql("e")
    );
    let mut args: Vec<SqlValue> = vec![];
    if let Some(id) = q.entry {
        args.push(SqlValue::Integer(id));
        filters.push_str(&format!(" AND a.entry_id = ?{}", args.len()));
    }
    if let Some(id) = q.actor {
        args.push(SqlValue::Integer(id));
        // The `+` keeps SQLite off this column's index where a team or an
        // entry narrows it down more: it can't tell, and reads everything a
        // busy person did instead (109 ms, not 0.8, at 300,000 rows).
        let plus = if q.team.is_some() || q.entry.is_some() {
            "+"
        } else {
            ""
        };
        filters.push_str(&if access_only {
            format!(" AND (a.actor_id = ?{0} OR a.about_id = ?{0})", args.len())
        } else {
            format!(" AND {plus}a.actor_id = ?{}", args.len())
        });
    }
    if let Some(b) = q.before {
        args.push(SqlValue::Integer(b));
        filters.push_str(&format!(" AND a.id < ?{}", args.len()));
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let select = "SELECT a.id, a.at, a.actor_id, u.name, a.action, a.entry_id, a.entry_kind, a.entry_title, a.team_id, a.detail
         FROM activity a LEFT JOIN users u ON u.id = a.actor_id";
    let sql = match q.team {
        None => format!("{select} WHERE {filters} ORDER BY a.id DESC LIMIT {limit}"),
        Some(team) => {
            // A team's rows, plus rows about entries carrying a tag the team
            // follows. One `team_id = ? OR entry_id IN (...)` condition made
            // SQLite walk the whole table newest first, so a team with little
            // history read every row (10-15 ms at 150,000). Each side now
            // takes its newest `limit` rows through its own index, and the
            // two lists are merged.
            args.push(SqlValue::Integer(team));
            let mut parts = vec![format!(
                "SELECT id FROM (SELECT a.id FROM activity a
                   WHERE a.team_id = ?{} AND {filters} ORDER BY a.id DESC LIMIT {limit})",
                args.len()
            )];
            let tags = followed_tags(conn, team).unwrap_or_default();
            if !tags.is_empty() {
                let mut ph = vec![];
                for t in tags {
                    args.push(SqlValue::Text(t));
                    ph.push(format!("?{}", args.len()));
                }
                parts.push(format!(
                    "SELECT id FROM (SELECT a.id FROM activity a
                       WHERE a.entry_id IN (SELECT entry_id FROM entry_tags WHERE tag IN ({}))
                         AND {filters} ORDER BY a.id DESC LIMIT {limit})",
                    ph.join(",")
                ));
            }
            format!(
                "{select} WHERE a.id IN ({}) ORDER BY a.id DESC LIMIT {limit}",
                parts.join(" UNION ")
            )
        }
    };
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
    Query(which): Query<AccessQuery>,
) -> AppResult<Json<Vec<ActivityRow>>> {
    state
        .db
        .read(move |conn| Ok(Json(query_where(conn, &user, &q, Some(which.access))?)))
        .await
}
