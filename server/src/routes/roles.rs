//! Roles: named sets of permissions. Admin, Member and Viewer are built in;
//! people who manage people can add more and choose what each may do.

use axum::Json;
use axum::extract::{Path, State};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::{self, ADMIN_ROLE, CurrentUser, PERMISSIONS};
use crate::db::now;
use crate::error::{AppError, AppResult};
use crate::routes::{ensure_unchanged, version};

#[derive(Serialize)]
pub struct RoleOut {
    key: String,
    name: String,
    description: String,
    permissions: Vec<String>,
    builtin: bool,
    /// The admin role always has every permission and can't be changed.
    locked: bool,
    user_count: i64,
    version: i64,
}

fn load_roles(conn: &Connection) -> AppResult<Vec<RoleOut>> {
    let mut stmt = conn.prepare(
        "SELECT r.key, r.name, r.description, r.permissions, r.builtin,
                (SELECT COUNT(*) FROM users u WHERE u.role = r.key AND u.disabled = 0), r.version
         FROM roles r
         ORDER BY r.builtin DESC, CASE r.key WHEN 'admin' THEN 0 WHEN 'member' THEN 1 ELSE 2 END, r.name COLLATE NOCASE",
    )?;
    let rows = stmt
        .query_map([], |r| {
            let key: String = r.get(0)?;
            let stored: String = r.get(3)?;
            Ok(RoleOut {
                permissions: auth::role_permissions(&key, &stored),
                locked: key == ADMIN_ROLE,
                name: r.get(1)?,
                description: r.get(2)?,
                builtin: r.get(4)?,
                user_count: r.get(5)?,
                version: r.get(6)?,
                key,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Roles and the permission catalogue. Every signed-in person may read it, so
/// the app can show what a role means.
pub async fn list(State(state): State<AppState>, _user: CurrentUser) -> AppResult<Json<Value>> {
    state
        .db
        .read(|conn| {
            let perms: Vec<Value> = PERMISSIONS
                .iter()
                .map(|(k, l, d)| json!({ "key": k, "label": l, "description": d }))
                .collect();
            Ok(Json(
                json!({ "roles": load_roles(conn)?, "permissions": perms }),
            ))
        })
        .await
}

#[derive(Deserialize)]
pub struct RoleInput {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    permissions: Vec<String>,
    /// The `version` the editor started from.
    #[serde(default)]
    expected_version: Option<i64>,
}

fn clean(input: &RoleInput) -> AppResult<(String, String, Vec<String>)> {
    let name = input.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 40 {
        return Err(AppError::bad(
            "Give the role a name of up to 40 characters.",
        ));
    }
    let description: String = input.description.trim().chars().take(200).collect();
    for p in &input.permissions {
        if !auth::is_permission(p) {
            return Err(AppError::bad(format!("Unknown permission: {p}")));
        }
    }
    // Store in catalogue order, without duplicates.
    let perms = PERMISSIONS
        .iter()
        .map(|(k, _, _)| *k)
        .filter(|k| input.permissions.iter().any(|p| p == k))
        .map(String::from)
        .collect();
    Ok((name, description, perms))
}

/// Only a role's own permissions count, not a position's (`can_pass_on`).
fn ensure_can_grant(user: &CurrentUser, perms: &[String]) -> AppResult<()> {
    if perms.iter().all(|p| user.can_pass_on(p)) {
        Ok(())
    } else {
        Err(AppError::bad(
            "You can only work with roles whose permissions your own role has. Ones you hold through a position don't count.",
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
    if s.is_empty() { "role".into() } else { s }
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<RoleInput>,
) -> AppResult<Json<Value>> {
    user.require("people.manage")?;
    let (name, description, perms) = clean(&input)?;
    ensure_can_grant(&user, &perms)?;
    state
        .db
        .call(move |conn| {
            let base = slug(&name);
            let mut key = base.clone();
            let mut n = 2;
            while conn
                .query_row("SELECT 1 FROM roles WHERE key = ?1", [&key], |_| Ok(()))
                .optional()?
                .is_some()
            {
                key = format!("{base}-{n}");
                n += 1;
            }
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO roles (key, name, description, permissions, builtin, created_at) VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                params![key, name, description, serde_json::to_string(&perms).unwrap_or_default(), now()],
            )
            .map_err(|e| match AppError::from(e) {
                AppError::Conflict(_) => AppError::Conflict("A role with that name already exists.".into()),
                other => other,
            })?;
            activity::log(&tx, Some(user.id), Act::admin("role.created", &name, perms.join(", ")))?;
            tx.commit()?;
            Ok(Json(json!({ "key": key })))
        })
        .await
}

pub async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(key): Path<String>,
    Json(input): Json<RoleInput>,
) -> AppResult<Json<Value>> {
    user.require("people.manage")?;
    if key == ADMIN_ROLE {
        return Err(AppError::bad("The Admin role always has every permission."));
    }
    let (name, description, perms) = clean(&input)?;
    ensure_can_grant(&user, &perms)?;
    state
        .db
        .call(move |conn| {
            let (old_name, stored, builtin): (String, String, bool) = conn
                .query_row(
                    "SELECT name, permissions, builtin FROM roles WHERE key = ?1",
                    [&key],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or(AppError::NotFound)?;
            // Can't weaken a role that is more powerful than you, either.
            ensure_can_grant(&user, &auth::role_permissions(&key, &stored))?;
            ensure_unchanged(conn, "roles", "key", &key, input.expected_version)?;
            let name = if builtin { old_name } else { name };
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE roles SET name = ?1, description = ?2, permissions = ?3 WHERE key = ?4",
                params![
                    name,
                    description,
                    serde_json::to_string(&perms).unwrap_or_default(),
                    key
                ],
            )
            .map_err(|e| match AppError::from(e) {
                AppError::Conflict(_) => {
                    AppError::Conflict("A role with that name already exists.".into())
                }
                other => other,
            })?;
            activity::log(
                &tx,
                Some(user.id),
                Act::admin("role.updated", &name, perms.join(", ")),
            )?;
            tx.commit()?;
            Ok(Json(
                json!({ "ok": true, "version": version(conn, "roles", "key", &key)? }),
            ))
        })
        .await
}

pub async fn remove(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(key): Path<String>,
) -> AppResult<Json<Value>> {
    user.require("people.manage")?;
    state
        .db
        .call(move |conn| {
            let (name, stored, builtin): (String, String, bool) = conn
                .query_row(
                    "SELECT name, permissions, builtin FROM roles WHERE key = ?1",
                    [&key],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or(AppError::NotFound)?;
            if builtin {
                return Err(AppError::bad("Built-in roles can't be deleted."));
            }
            ensure_can_grant(&user, &auth::role_permissions(&key, &stored))?;
            let users: i64 =
                conn.query_row("SELECT COUNT(*) FROM users WHERE role = ?1", [&key], |r| {
                    r.get(0)
                })?;
            if users > 0 {
                return Err(AppError::bad(format!(
                    "{users} {} still {} this role. Give them another role first.",
                    if users == 1 { "person" } else { "people" },
                    if users == 1 { "has" } else { "have" },
                )));
            }
            let tx = conn.transaction()?;
            // Unused invites for this role go with it (ON DELETE CASCADE).
            tx.execute("DELETE FROM roles WHERE key = ?1", [&key])?;
            activity::log(
                &tx,
                Some(user.id),
                Act::admin("role.deleted", &name, String::new()),
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}
