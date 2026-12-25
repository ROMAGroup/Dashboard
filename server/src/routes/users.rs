//! People: the directory everyone sees, and admin-only account management.

use axum::Json;
use axum::extract::{Path, State};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::{self, CurrentUser};
use crate::crypto;
use crate::db::{next_by_clock, now, ts};
use crate::error::{AppError, AppResult};
use crate::routes::account::{clean_name, normalize_email};
use crate::routes::positions::ensure_can_seat_all;
use crate::routes::{ensure_unchanged, version};

const INVITE_DAYS: i64 = 7;
const RESET_HOURS: i64 = 24;

#[derive(Serialize)]
pub struct UserOut {
    id: i64,
    name: String,
    email: String,
    title: String,
    role: String,
    disabled: bool,
    last_login_at: Option<String>,
    created_at: String,
    version: i64,
    /// Positions held now.
    positions: Vec<auth::HeldPosition>,
}

pub async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Vec<UserOut>>> {
    let admin = user.can("people.manage");
    state
        .db
        .read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, email, title, role, disabled, last_login_at, created_at, version FROM users ORDER BY name COLLATE NOCASE",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(UserOut {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        email: r.get(2)?,
                        title: r.get(3)?,
                        role: r.get(4)?,
                        disabled: r.get(5)?,
                        last_login_at: r.get(6)?,
                        created_at: r.get(7)?,
                        version: r.get(8)?,
                        positions: vec![],
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut held: std::collections::HashMap<i64, Vec<auth::HeldPosition>> =
                std::collections::HashMap::new();
            for (uid, p, _) in auth::held_positions(conn, None)? {
                held.entry(uid).or_default().push(p);
            }
            // Only admins see sign-in times.
            Ok(Json(
                rows.into_iter()
                    .map(|mut u| {
                        u.positions = held.remove(&u.id).unwrap_or_default();
                        if !admin {
                            u.last_login_at = None;
                        }
                        u
                    })
                    .collect(),
            ))
        })
        .await
}

#[derive(Deserialize)]
pub struct UpdateUser {
    name: String,
    #[serde(default)]
    title: String,
    role: String,
    disabled: bool,
    /// The `version` the editor started from.
    #[serde(default)]
    expected_version: Option<i64>,
}

pub async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Json(input): Json<UpdateUser>,
) -> AppResult<Json<Value>> {
    user.require("people.manage")?;
    let role = input.role.clone();
    let name = clean_name(&input.name)?;
    let title: String = input.title.trim().chars().take(80).collect();
    state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            let (old_role, old_disabled): (String, bool) = tx.query_row(
                "SELECT role, disabled FROM users WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            ensure_unchanged(&tx, "users", "id", id, input.expected_version)?;
            // Nobody can hand out, or take away, more power than they have.
            ensure_can_grant(&tx, &user, &role)?;
            ensure_can_grant(&tx, &user, &old_role)?;
            let losing_admin = old_role == auth::ADMIN_ROLE
                && !old_disabled
                && (role != auth::ADMIN_ROLE || input.disabled);
            if losing_admin {
                let admins: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM users WHERE role = 'admin' AND disabled = 0",
                    [],
                    |r| r.get(0),
                )?;
                if admins <= 1 {
                    return Err(AppError::bad("The studio needs at least one active admin."));
                }
            }
            tx.execute(
                "UPDATE users SET name = ?1, title = ?2, role = ?3, disabled = ?4 WHERE id = ?5",
                params![name, title, role, input.disabled, id],
            )?;
            if input.disabled {
                // It takes a voter off every body they sit on. Your own
                // seats are yours to leave.
                if id != user.id {
                    ensure_can_seat_all(&tx, &user, id)?;
                }
                auth::sign_out_everywhere(&tx, id)?;
                // For good: a reset link made before must not work again when
                // the account comes back.
                tx.execute(
                    "DELETE FROM invites WHERE reset_user_id = ?1 AND used_at IS NULL",
                    [id],
                )?;
                // A deactivated account frees its seats; the terms stay in
                // the record, each ended with the reason.
                let n = now();
                let ended: Vec<String> = {
                    let mut stmt = tx.prepare(
                        "SELECT p.name FROM position_terms t JOIN positions p ON p.key = t.position_key
                         WHERE t.user_id = ?1 AND t.ended_at IS NULL AND (t.ends_at IS NULL OR t.ends_at > ?2)",
                    )?;
                    stmt.query_map(params![id, n], |r| r.get(0))?
                        .collect::<Result<_, _>>()?
                };
                tx.execute(
                    "UPDATE position_terms SET ended_at = ?1, ended_by = ?2, end_reason = 'Account deactivated'
                     WHERE user_id = ?3 AND ended_at IS NULL AND (ends_at IS NULL OR ends_at > ?1)",
                    params![n, user.id, id],
                )?;
                for p in &ended {
                    activity::log(
                        &tx,
                        Some(user.id),
                        Act::studio("position.ended", p, format!("{name} (Account deactivated)")),
                    )?;
                }
            }
            let mut changes = vec![];
            if old_role != role {
                changes.push(format!("role {old_role} → {role}"));
            }
            if old_disabled != input.disabled {
                changes.push(if input.disabled {
                    "deactivated".into()
                } else {
                    "reactivated".into()
                });
            }
            if !changes.is_empty() {
                activity::log(
                    &tx,
                    Some(user.id),
                    Act::admin("account.updated", &name, changes.join(", ")),
                )?;
            }
            tx.commit()?;
            Ok(Json(json!({ "ok": true, "version": version(conn, "users", "id", id)? })))
        })
        .await
}

#[derive(Deserialize)]
pub struct InviteInput {
    #[serde(default)]
    email: Option<String>,
    role: String,
}

/// Returns the invite link once. Only its hash is stored.
pub async fn create_invite(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<InviteInput>,
) -> AppResult<Json<Value>> {
    user.require("people.manage")?;
    let role = input.role.clone();
    let email = match input
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        Some(e) => Some(normalize_email(e)?),
        None => None,
    };
    let token = crypto::random_token();
    let hash = crypto::hash_token(&token);
    let origin = state.config.public_origin.clone();
    state
        .db
        .write(move |conn| {
            ensure_can_grant(conn, &user, &role)?;
            if let Some(e) = &email {
                let taken: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE email = ?1)", [e], |r| r.get(0))?;
                if taken {
                    return Err(AppError::Conflict("Someone with that email already has an account.".into()));
                }
            }
            let expires = ts(chrono::Utc::now() + chrono::Duration::days(INVITE_DAYS));
            conn.execute(
                &format!("INSERT INTO invites (id, token_hash, email, role, created_by, created_at, expires_at) VALUES ({}, ?1, ?2, ?3, ?4, ?5, ?6)", next_by_clock("invites")),
                params![hash, email, role, user.id, now(), expires],
            )?;
            let label = email.clone().unwrap_or_else(|| "open invite".into());
            activity::log(conn, Some(user.id), Act::admin("invite.created", &label, format!("Invited as {role}")))?;
            Ok(Json(json!({ "url": format!("{origin}/invite#{token}"), "expires_at": expires })))
        })
        .await
}

pub async fn list_invites(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Vec<Value>>> {
    user.require("people.manage")?;
    state
        .db
        .read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT i.id, i.email, i.role, i.created_at, i.expires_at, u.name, r.name
                 FROM invites i JOIN users u ON u.id = i.created_by LEFT JOIN users r ON r.id = i.reset_user_id
                 WHERE i.used_at IS NULL AND i.expires_at > ?1 ORDER BY i.created_at DESC",
            )?;
            let rows = stmt
                .query_map([now()], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "email": r.get::<_, Option<String>>(1)?,
                        "role": r.get::<_, String>(2)?,
                        "created_at": r.get::<_, String>(3)?,
                        "expires_at": r.get::<_, String>(4)?,
                        "created_by_name": r.get::<_, String>(5)?,
                        "reset_for": r.get::<_, Option<String>>(6)?,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(rows))
        })
        .await
}

pub async fn revoke_invite(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    user.require("people.manage")?;
    state
        .db
        .write(move |conn| {
            let n = conn.execute(
                "DELETE FROM invites WHERE id = ?1 AND used_at IS NULL",
                [id],
            )?;
            if n == 0 {
                return Err(AppError::NotFound);
            }
            activity::log(
                conn,
                Some(user.id),
                Act::admin("invite.revoked", "invite", String::new()),
            )?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

/// A one-time link that lets someone set a new password. There is no email
/// sending, so the admin passes the link on directly.
pub async fn reset_link(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    user.require("people.manage")?;
    let token = crypto::random_token();
    let hash = crypto::hash_token(&token);
    let origin = state.config.public_origin.clone();
    state
        .db
        .write(move |conn| {
            let (name, role, disabled): (String, String, bool) = conn.query_row(
                "SELECT name, role, disabled FROM users WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            ensure_can_enter(conn, &user, id)?;
            if disabled {
                return Err(AppError::bad(
                    "That account is deactivated. Reactivate it first, then make a reset link.",
                ));
            }
            let expires = ts(chrono::Utc::now() + chrono::Duration::hours(RESET_HOURS));
            conn.execute(
                &format!("INSERT INTO invites (id, token_hash, role, created_by, created_at, expires_at, reset_user_id) VALUES ({}, ?1, ?2, ?3, ?4, ?5, ?6)", next_by_clock("invites")),
                params![hash, role, user.id, now(), expires, id],
            )?;
            activity::log(conn, Some(user.id), Act::admin("account.reset_link", &name, "Created a password reset link".into()))?;
            Ok(Json(json!({ "url": format!("{origin}/invite#{token}"), "expires_at": expires })))
        })
        .await
}

/// Resetting someone's password is a way into their account, so it hands
/// over everything the account can do: its role, its seats, and its votes on
/// the bodies it sits on. Checked when the link is made and when it is used.
pub fn ensure_can_enter(conn: &Connection, user: &CurrentUser, id: i64) -> AppResult<()> {
    let role: String =
        conn.query_row("SELECT role FROM users WHERE id = ?1", [id], |r| r.get(0))?;
    ensure_can_grant(conn, user, &role)?;
    let seats = auth::held_positions(conn, Some(id))?;
    if !seats
        .iter()
        .flat_map(|(_, _, p)| auth::position_permissions(p))
        .all(|p| user.can_pass_on(&p))
    {
        return Err(AppError::bad(
            "That person holds a position with permissions your role doesn't have, so you can't reset their password.",
        ));
    }
    ensure_can_seat_all(conn, user, id)
}

/// A role may be given (or taken away) only by someone whose own role has
/// every permission it grants. Stops "manage people" from becoming "admin",
/// and a term-limited seat from becoming a permanent role.
pub fn ensure_can_grant(conn: &Connection, user: &CurrentUser, role: &str) -> AppResult<()> {
    auth::check_role(conn, role)?;
    let stored: String = conn.query_row(
        "SELECT permissions FROM roles WHERE key = ?1",
        [role],
        |r| r.get(0),
    )?;
    let perms = auth::role_permissions(role, &stored);
    if perms.iter().all(|p| user.can_pass_on(p)) {
        Ok(())
    } else {
        Err(AppError::bad(
            "You can't give or take away a role with permissions your own role doesn't have.",
        ))
    }
}
