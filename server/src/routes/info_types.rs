//! Info types: admin-defined shapes for "just info" the studio wants to keep,
//! such as tools and licences, contacts, or asset sources. Each info entry
//! fills the fields its type defines.

use axum::Json;
use axum::extract::{Path, State};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::CurrentUser;
use crate::db::{NEXT_INFO_TYPE, now};
use crate::error::{AppError, AppResult};
use crate::routes::entries::{clean_date, clean_url};
use crate::routes::{ensure_unchanged, version};

pub const FIELD_TYPES: &[&str] = &[
    "text", "longtext", "number", "date", "url", "select", "checkbox", "person",
];

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FieldDef {
    #[serde(default)]
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub required: bool,
}

#[derive(Serialize)]
pub struct InfoType {
    id: i64,
    name: String,
    description: String,
    fields: Vec<FieldDef>,
    entry_count: i64,
    version: i64,
}

pub fn fields(conn: &Connection, id: i64) -> AppResult<Vec<FieldDef>> {
    let raw: String = conn
        .query_row("SELECT fields FROM info_types WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .map_err(|e| match AppError::from(e) {
            AppError::NotFound => AppError::bad("That info type doesn't exist."),
            other => other,
        })?;
    Ok(serde_json::from_str(&raw).unwrap_or_default())
}

/// Checks each value against its field and drops keys the type doesn't define.
pub fn clean_values(
    conn: &Connection,
    fields: &[FieldDef],
    values: &Map<String, Value>,
) -> AppResult<Value> {
    let mut out = Map::new();
    for f in fields {
        let v = values.get(&f.key).cloned().unwrap_or(Value::Null);
        let empty = v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty());
        if empty {
            if f.required {
                return Err(AppError::bad(format!("Fill in {}.", f.label)));
            }
            continue;
        }
        let bad = || AppError::bad(format!("{} has the wrong kind of value.", f.label));
        let cleaned = match f.kind.as_str() {
            "text" => json!(
                v.as_str()
                    .ok_or_else(bad)?
                    .trim()
                    .chars()
                    .take(2000)
                    .collect::<String>()
            ),
            "longtext" => json!(
                v.as_str()
                    .ok_or_else(bad)?
                    .chars()
                    .take(20_000)
                    .collect::<String>()
            ),
            "number" => {
                let n = v
                    .as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                    .ok_or_else(bad)?;
                if !n.is_finite() {
                    return Err(bad());
                }
                json!(n)
            }
            "date" => json!(clean_date(v.as_str().ok_or_else(bad)?, true)?),
            "url" => json!(clean_url(v.as_str().ok_or_else(bad)?)?),
            "select" => {
                let s = v.as_str().ok_or_else(bad)?;
                if !f.options.iter().any(|o| o == s) {
                    return Err(AppError::bad(format!(
                        "{} must be one of its options.",
                        f.label
                    )));
                }
                json!(s)
            }
            "checkbox" => json!(v.as_bool().ok_or_else(bad)?),
            "person" => {
                let id = v.as_i64().ok_or_else(bad)?;
                let exists: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM users WHERE id = ?1)",
                    [id],
                    |r| r.get(0),
                )?;
                if !exists {
                    return Err(bad());
                }
                json!(id)
            }
            _ => continue,
        };
        out.insert(f.key.clone(), cleaned);
    }
    Ok(Value::Object(out))
}

pub async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Vec<InfoType>>> {
    state
        .db
        .read(move |conn| {
            let sql = format!(
                "SELECT t.id, t.name, t.description, t.fields,
                    (SELECT COUNT(*) FROM entries e WHERE e.info_type_id = t.id AND e.archived_at IS NULL AND {}),
                    t.version
                 FROM info_types t ORDER BY t.name COLLATE NOCASE",
                user.visibility_sql("e")
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map([], |r| {
                    let f: String = r.get(3)?;
                    Ok(InfoType {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        description: r.get(2)?,
                        fields: serde_json::from_str(&f).unwrap_or_default(),
                        entry_count: r.get(4)?,
                        version: r.get(5)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(rows))
        })
        .await
}

#[derive(Deserialize)]
pub struct InfoTypeInput {
    name: String,
    #[serde(default)]
    description: String,
    fields: Vec<FieldDef>,
    /// The `version` the editor started from.
    #[serde(default)]
    expected_version: Option<i64>,
}

fn clean(input: InfoTypeInput) -> AppResult<(String, String, String)> {
    let name = input.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(AppError::bad(
            "Give the info type a name up to 60 characters.",
        ));
    }
    if input.fields.len() > 40 {
        return Err(AppError::bad("Use at most 40 fields."));
    }
    let mut seen = vec![];
    let mut fields = vec![];
    for mut f in input.fields {
        f.label = f.label.trim().chars().take(60).collect();
        if f.label.is_empty() {
            return Err(AppError::bad("Every field needs a label."));
        }
        if f.key.is_empty() {
            f.key = f
                .label
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
        }
        if !f
            .key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            || f.key.len() > 40
        {
            return Err(AppError::bad(format!(
                "Field key {:?} must be lowercase letters, numbers and _.",
                f.key
            )));
        }
        if seen.contains(&f.key) {
            return Err(AppError::bad(format!(
                "Two fields share the key {:?}.",
                f.key
            )));
        }
        if !FIELD_TYPES.contains(&f.kind.as_str()) {
            return Err(AppError::bad(format!("Unknown field type {:?}.", f.kind)));
        }
        f.options = f
            .options
            .iter()
            .map(|o| o.trim().chars().take(60).collect::<String>())
            .filter(|o| !o.is_empty())
            .take(50)
            .collect();
        if f.kind == "select" && f.options.is_empty() {
            return Err(AppError::bad(format!(
                "{} needs at least one option.",
                f.label
            )));
        }
        seen.push(f.key.clone());
        fields.push(f);
    }
    let description = input.description.trim().chars().take(1000).collect();
    Ok((name, description, serde_json::to_string(&fields)?))
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<InfoTypeInput>,
) -> AppResult<Json<Value>> {
    user.require("info_types.manage")?;
    let (name, description, fields) = clean(input)?;
    state
        .db
        .write(move |conn| {
            conn.execute(
                &format!("INSERT INTO info_types (id, name, description, fields, created_at) VALUES ({NEXT_INFO_TYPE}, ?1, ?2, ?3, ?4)"),
                params![name, description, fields, now()],
            )?;
            let id = conn.last_insert_rowid();
            activity::log(conn, Some(user.id), Act::admin("info_type.created", &name, String::new()))?;
            Ok(Json(json!({ "id": id })))
        })
        .await
}

/// Existing entries keep values for removed fields in the database until
/// they are next saved; they are simply not shown.
pub async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Json(input): Json<InfoTypeInput>,
) -> AppResult<Json<Value>> {
    user.require("info_types.manage")?;
    let expected = input.expected_version;
    let (name, description, fields) = clean(input)?;
    state
        .db
        .write(move |conn| {
            ensure_unchanged(conn, "info_types", "id", id, expected)?;
            let n = conn.execute(
                "UPDATE info_types SET name = ?1, description = ?2, fields = ?3 WHERE id = ?4",
                params![name, description, fields, id],
            )?;
            if n == 0 {
                return Err(AppError::NotFound);
            }
            activity::log(
                conn,
                Some(user.id),
                Act::admin("info_type.updated", &name, String::new()),
            )?;
            Ok(Json(
                json!({ "ok": true, "version": version(conn, "info_types", "id", id)? }),
            ))
        })
        .await
}

pub async fn remove(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    user.require("info_types.manage")?;
    state
        .db
        .write(move |conn| {
            let used: i64 = conn.query_row(
                "SELECT COUNT(*) FROM entries WHERE info_type_id = ?1",
                [id],
                |r| r.get(0),
            )?;
            if used > 0 {
                return Err(AppError::Conflict(format!(
                    "{used} entries use this type. Archive and delete them first, or keep the type."
                )));
            }
            let name: String =
                conn.query_row("SELECT name FROM info_types WHERE id = ?1", [id], |r| {
                    r.get(0)
                })?;
            conn.execute("DELETE FROM info_types WHERE id = ?1", [id])?;
            activity::log(
                conn,
                Some(user.id),
                Act::admin("info_type.deleted", &name, String::new()),
            )?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}
