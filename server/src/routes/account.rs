//! First-run setup, sign-in, sign-out, invites and the signed-in user's account.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::Response;
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::{self, CurrentUser, Place};
use crate::crypto;
use crate::db::now;
use crate::error::{AppError, AppResult};
use crate::passwords::Who;
use crate::routes::{ensure_unchanged, users, version};

pub fn normalize_email(email: &str) -> AppResult<String> {
    let e = email.trim().to_lowercase();
    let valid = e.len() <= 254
        && e.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        })
        && !e.chars().any(char::is_whitespace);
    if valid {
        Ok(e)
    } else {
        Err(AppError::bad("Enter a valid email address."))
    }
}

pub fn clean_name(name: &str) -> AppResult<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 80 {
        return Err(AppError::bad("Enter a name between 1 and 80 characters."));
    }
    Ok(n.to_string())
}

pub async fn setup_status(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({ "needs_setup": state.current_setup_code().is_some() }))
}

#[derive(Deserialize)]
pub struct SetupInput {
    code: String,
    name: String,
    email: String,
    password: String,
}

/// Creates the first admin. Needs the setup code printed in the server log,
/// so whoever can reach the page first cannot claim the studio.
pub async fn setup(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<SetupInput>,
) -> AppResult<Response> {
    let expected = state.current_setup_code().ok_or(AppError::Forbidden)?;
    let given = input.code.trim().to_uppercase();
    if !crypto::constant_time_eq(&given, &expected.to_uppercase()) {
        return Err(AppError::bad(
            "That setup code is not right. Check the server log.",
        ));
    }
    let email = normalize_email(&input.email)?;
    let name = clean_name(&input.name)?;
    crypto::validate_password(&input.password)?;
    let hash = state.passwords.hash(input.password).await?;
    let from = auth::Visitor::new(&state, &headers, peer);
    let session = state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM users)", [], |r| r.get(0))?;
            if exists {
                return Err(AppError::Forbidden);
            }
            tx.execute(
                "INSERT INTO users (email, name, role, password_hash, created_at) VALUES (?1, ?2, 'admin', ?3, ?4)",
                params![email, name, hash, now()],
            )?;
            let id = tx.last_insert_rowid();
            activity::log(&tx, Some(id), Act::admin("account.created", &name, "First admin set up the dashboard".into()))?;
            let session = auth::sign_in(&tx, id, &from)?;
            tx.commit()?;
            Ok(session)
        })
        .await?;
    *state.setup_code.lock().unwrap_or_else(|p| p.into_inner()) = None;
    Ok(auth::signed_in(&state, session))
}

#[derive(Deserialize)]
pub struct LoginInput {
    email: String,
    password: String,
}

pub async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<LoginInput>,
) -> AppResult<Response> {
    let email = input.email.trim().to_lowercase();
    let ip = auth::client_ip(&headers, Some(peer.ip()), state.config.trust_proxy);
    let from = Arc::new(auth::Visitor::new(&state, &headers, peer));
    let (typed, visitor) = (email.clone(), from.clone());
    let (account, place) = state
        .db
        .read(move |conn| {
            let account: Option<(i64, String)> = conn
                .query_row(
                    "SELECT id, password_hash FROM users WHERE email = ?1 AND disabled = 0",
                    [&typed],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let place = match &account {
                Some((id, _)) => auth::find_place(conn, *id, &visitor)?,
                None => Place::Unknown,
            };
            Ok((account, place))
        })
        .await?;
    // Before the password is looked at, or many at once would all be let
    // through before the first one counts.
    let attempt = state.limiter.attempt(ip, &email, &place)?;
    let who = match place {
        Place::Unknown => Who::Stranger,
        _ => Who::Known,
    };
    // Not on the database connection: everyone else would wait for the hash.
    let stored = account.as_ref().map(|(_, hash)| hash.clone());
    let right = match state.passwords.verify(who, input.password, stored).await {
        Err(AppError::Busy) => {
            attempt.not_checked();
            return Err(AppError::Busy);
        }
        other => other?,
    };
    let wrong =
        || AppError::BadRequest("That email and password don't match an active account.".into());
    if !right {
        state.wrong_passwords.add(account.map(|(id, _)| id));
        return Err(wrong());
    }
    let (id, hash) = account.ok_or_else(wrong)?;
    let session = state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            // The account may have changed while the password was checked.
            let name: Option<String> = tx
                .query_row(
                    "SELECT name FROM users WHERE id = ?1 AND password_hash = ?2 AND disabled = 0",
                    params![id, hash],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(name) = name else {
                return Ok(None);
            };
            let row = Act::admin("access.signed_in", &name, String::new());
            activity::log(&tx, Some(id), row)?;
            let session = auth::sign_in(&tx, id, &from)?;
            tx.commit()?;
            Ok(Some(session))
        })
        .await?
        .ok_or_else(wrong)?;
    attempt.signed_in();
    Ok(auth::signed_in(&state, session))
}

pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Response> {
    if let Some(token) = auth::read_cookie(&headers, state.config.session_cookie_name()) {
        let hash = crypto::hash_token(&token);
        state
            .db
            .call(move |conn| {
                conn.execute("DELETE FROM sessions WHERE token_hash = ?1", [hash])?;
                Ok(())
            })
            .await?;
    }
    Ok(auth::signed_out(&state, false))
}

pub async fn me(user: CurrentUser) -> Json<CurrentUser> {
    Json(user)
}

#[derive(Deserialize)]
pub struct UpdateMe {
    name: String,
    #[serde(default)]
    title: String,
    /// The `version` the editor started from.
    #[serde(default)]
    expected_version: Option<i64>,
}

pub async fn update_me(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<UpdateMe>,
) -> AppResult<Json<serde_json::Value>> {
    let name = clean_name(&input.name)?;
    let title: String = input.title.trim().chars().take(80).collect();
    state
        .db
        .call(move |conn| {
            ensure_unchanged(conn, "users", "id", user.id, input.expected_version)?;
            conn.execute(
                "UPDATE users SET name = ?1, title = ?2 WHERE id = ?3",
                params![name, title, user.id],
            )?;
            Ok(Json(
                json!({ "ok": true, "version": version(conn, "users", "id", user.id)? }),
            ))
        })
        .await
}

#[derive(Deserialize)]
pub struct ChangePassword {
    current: String,
    new: String,
}

/// Changing the password signs out every other session.
pub async fn change_password(
    State(state): State<AppState>,
    user: CurrentUser,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<ChangePassword>,
) -> AppResult<Response> {
    crypto::validate_password(&input.new)?;
    let from = auth::Visitor::new(&state, &headers, peer);
    let own_session = auth::session_hash(&state, &headers)?;
    // A stolen session must not be a way to guess the password.
    let attempt = state.limiter.attempt_current(user.id)?;
    let wrong = || AppError::bad("Your current password is not right.");
    let old_hash: String = state
        .db
        .read(move |conn| {
            Ok(conn.query_row(
                "SELECT password_hash FROM users WHERE id = ?1",
                [user.id],
                |r| r.get(0),
            )?)
        })
        .await?;
    let checked = state
        .passwords
        .verify(Who::Known, input.current, Some(old_hash.clone()))
        .await;
    match checked {
        Ok(true) => attempt.right(),
        Ok(false) => {
            state.wrong_passwords.add(Some(user.id));
            return Err(wrong());
        }
        Err(e) => {
            attempt.not_checked();
            return Err(e);
        }
    }
    let new_hash = state.passwords.hash(input.new).await?;
    let session = state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            // The hashing can wait its turn for seconds. An account closed or
            // signed out everywhere meanwhile stays that way.
            if !auth::still_signed_in(&tx, &own_session)? {
                return Err(AppError::Unauthorized);
            }
            // Only over the password that was checked.
            let changed = tx.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2 AND password_hash = ?3",
                params![new_hash, user.id, old_hash],
            )?;
            if changed == 0 {
                return Err(wrong());
            }
            auth::sign_out_everywhere(&tx, user.id)?;
            activity::log(
                &tx,
                Some(user.id),
                Act::admin(
                    "account.password",
                    &user.name,
                    "Changed their password".into(),
                ),
            )?;
            let session = auth::sign_in(&tx, user.id, &from)?;
            tx.commit()?;
            Ok(session)
        })
        .await?;
    Ok(auth::signed_in(&state, session))
}

pub async fn sign_out_everywhere(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Response> {
    state
        .db
        .write(move |conn| {
            auth::sign_out_everywhere(conn, user.id)?;
            let row = Act::admin("access.signed_out_everywhere", &user.name, String::new());
            activity::log(conn, Some(user.id), row)
        })
        .await?;
    Ok(auth::signed_out(&state, true))
}

#[derive(Deserialize)]
pub struct TokenInput {
    token: String,
}

struct InviteRow {
    id: i64,
    email: Option<String>,
    role: String,
    reset_user_id: Option<i64>,
    created_by: i64,
}

fn find_invite(conn: &rusqlite::Connection, token: &str) -> AppResult<Option<InviteRow>> {
    Ok(conn
        .query_row(
            "SELECT id, email, role, reset_user_id, created_by FROM invites
             WHERE token_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
            params![crypto::hash_token(token), now()],
            |r| {
                Ok(InviteRow {
                    id: r.get(0)?,
                    email: r.get(1)?,
                    role: r.get(2)?,
                    reset_user_id: r.get(3)?,
                    created_by: r.get(4)?,
                })
            },
        )
        .optional()?)
}

/// The invite or reset link behind `token`, if it still works. A link passes
/// on its maker's right to manage people, so it ends with that right: when
/// they are deactivated, or can no longer give the role or (for a reset) enter
/// the account, which may have been given a seat since. A reset link also ends
/// when the account it is for is deactivated.
fn usable_invite(conn: &rusqlite::Connection, token: &str) -> AppResult<InviteRow> {
    let inv = find_invite(conn, token)?.ok_or_else(|| {
        AppError::bad("This link has expired or was already used. Ask an admin for a new one.")
    })?;
    let gone = || AppError::bad("This link no longer works. Ask an admin for a new one.");
    let maker = auth::load_user(conn, inv.created_by)?
        .filter(|m| m.can("people.manage"))
        .ok_or_else(gone)?;
    match inv.reset_user_id {
        Some(uid) => {
            auth::load_user(conn, uid)?.ok_or_else(gone)?;
            users::ensure_can_enter(conn, &maker, uid)
        }
        None => users::ensure_can_grant(conn, &maker, &inv.role),
    }
    .map_err(|e| match e {
        AppError::BadRequest(_) => gone(),
        other => other,
    })?;
    Ok(inv)
}

/// Tells the invite page what kind of link it is. POST so the token never
/// lands in access logs as a query string.
pub async fn lookup_invite(
    State(state): State<AppState>,
    Json(input): Json<TokenInput>,
) -> AppResult<Json<serde_json::Value>> {
    state
        .db
        .read(move |conn| {
            let inv = match usable_invite(conn, &input.token) {
                Ok(inv) => inv,
                Err(AppError::BadRequest(_)) => return Ok(Json(json!({ "valid": false }))),
                Err(e) => return Err(e),
            };
            let reset_for = match inv.reset_user_id {
                Some(uid) => Some(conn.query_row(
                    "SELECT name, email FROM users WHERE id = ?1",
                    [uid],
                    |r| Ok(json!({ "name": r.get::<_, String>(0)?, "email": r.get::<_, String>(1)? })),
                )?),
                None => None,
            };
            let role_name: String = conn
                .query_row("SELECT name FROM roles WHERE key = ?1", [&inv.role], |r| r.get(0))
                .unwrap_or_else(|_| inv.role.clone());
            Ok(Json(json!({ "valid": true, "email": inv.email, "role": inv.role, "role_name": role_name, "reset_for": reset_for })))
        })
        .await
}

#[derive(Deserialize)]
pub struct AcceptInput {
    token: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    password: String,
}

pub async fn accept_invite(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<AcceptInput>,
) -> AppResult<Response> {
    // Hashing a password is slow on purpose, so a stranger without a working
    // link doesn't get that far.
    let token = input.token.clone();
    state
        .db
        .read(move |conn| usable_invite(conn, &token).map(|_| ()))
        .await?;
    crypto::validate_password(&input.password)?;
    let hash = state.passwords.hash(input.password).await?;
    let from = auth::Visitor::new(&state, &headers, peer);
    let session = state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            let inv = usable_invite(&tx, &input.token)?;
            let n = now();
            let user_id = if let Some(uid) = inv.reset_user_id {
                tx.execute("UPDATE users SET password_hash = ?1 WHERE id = ?2", params![hash, uid])?;
                auth::sign_out_everywhere(&tx, uid)?;
                let name: String = tx.query_row("SELECT name FROM users WHERE id = ?1", [uid], |r| r.get(0))?;
                activity::log(&tx, Some(uid), Act::admin("account.reset", &name, "Reset their password from a reset link".into()))?;
                uid
            } else {
                let email = match &inv.email {
                    Some(e) => e.clone(),
                    None => normalize_email(&input.email)?,
                };
                let name = clean_name(&input.name)?;
                let role = inv.role.clone();
                tx.execute(
                    "INSERT INTO users (email, name, role, password_hash, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![email, name, role, hash, n],
                )
                .map_err(|e| match AppError::from(e) {
                    AppError::Conflict(_) => AppError::Conflict("An account with that email already exists.".into()),
                    other => other,
                })?;
                let uid = tx.last_insert_rowid();
                activity::log(&tx, Some(uid), Act::admin("account.joined", &name, format!("Joined as {}", role.as_str())))?;
                uid
            };
            tx.execute("UPDATE invites SET used_at = ?1, used_by = ?2 WHERE id = ?3", params![n, user_id, inv.id])?;
            let session = auth::sign_in(&tx, user_id, &from)?;
            tx.commit()?;
            Ok(session)
        })
        .await?;
    Ok(auth::signed_in(&state, session))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_validation() {
        assert_eq!(
            normalize_email("  Ana@Studio.Example ").unwrap(),
            "ana@studio.example"
        );
        for bad in ["", "no-at", "@x.com", "a@nodot", "a b@x.com", "a@.com"] {
            assert!(normalize_email(bad).is_err(), "{bad}");
        }
    }
}
