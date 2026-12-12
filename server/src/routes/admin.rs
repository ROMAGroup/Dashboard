//! Admin tools.

use axum::Json;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use rusqlite::Connection;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::auth::CurrentUser;
use crate::db::now;
use crate::error::AppResult;

/// Rows of a table as JSON objects, with the listed secret columns removed.
fn dump(conn: &Connection, table: &str, skip: &[&str]) -> AppResult<Vec<Value>> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table}"))?;
    let names: Vec<String> = stmt.column_names().map(str::to_string).collect();
    let rows = stmt
        .query_map([], |r| {
            let mut m = Map::new();
            for (i, n) in names.iter().enumerate() {
                if skip.contains(&n.as_str()) {
                    continue;
                }
                let v: rusqlite::types::Value = r.get(i)?;
                m.insert(
                    n.clone(),
                    match v {
                        rusqlite::types::Value::Null => Value::Null,
                        rusqlite::types::Value::Integer(i) => json!(i),
                        rusqlite::types::Value::Real(f) => json!(f),
                        rusqlite::types::Value::Text(t) => json!(t),
                        rusqlite::types::Value::Blob(_) => Value::Null,
                    },
                );
            }
            Ok(Value::Object(m))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// A JSON backup of everything people entered. Password hashes, session,
/// invite and feed tokens and the Google refresh token are left out.
pub async fn export(State(state): State<AppState>, user: CurrentUser) -> AppResult<Response> {
    user.require("data.export")?;
    let body = state
        .db
        .call(|conn| {
            Ok(json!({
                "exported_at": now(),
                "format": "roma-dashboard-export",
                "version": 1,
                "users": dump(conn, "users", &["password_hash", "calendar_token_hash"])?,
                "teams": dump(conn, "teams", &[])?,
                "team_members": dump(conn, "team_members", &[])?,
                "positions": dump(conn, "positions", &[])?,
                "position_terms": dump(conn, "position_terms", &[])?,
                "bodies": dump(conn, "bodies", &[])?,
                "motions": dump(conn, "motions", &[])?,
                "votes": dump(conn, "votes", &[])?,
                "regulations": dump(conn, "regulations", &[])?,
                "regulation_versions": dump(conn, "regulation_versions", &[])?,
                "info_types": dump(conn, "info_types", &[])?,
                "entries": dump(conn, "entries", &[])?,
                "entry_tags": dump(conn, "entry_tags", &[])?,
                "readings": dump(conn, "readings", &[])?,
                "comments": dump(conn, "comments", &[])?,
                "activity": dump(conn, "activity", &[])?,
            }))
        })
        .await?;
    let name = format!(
        "attachment; filename=\"dashboard-export-{}.json\"",
        &now()[..10]
    );
    Ok(([(header::CONTENT_DISPOSITION, name)], Json(body)).into_response())
}
