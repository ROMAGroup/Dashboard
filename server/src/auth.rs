//! Sessions, the signed-in user extractor, roles and login rate limiting.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::request::Parts;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::AppState;
use crate::crypto;
use crate::db::{now, ts};
use crate::error::{AppError, AppResult};
use crate::model::{TeamRole, Visibility};

pub const SESSION_DAYS: i64 = 14;

/// Every permission a role can grant: key, short label, what it allows.
/// The built-in `admin` role always has all of them.
pub const PERMISSIONS: &[(&str, &str, &str)] = &[
    (
        "entries.create",
        "Add entries",
        "Create notes, meetings, events, goals, milestones, monitors and info.",
    ),
    (
        "entries.edit",
        "Edit entries",
        "Change any entry they can see, not only their own.",
    ),
    (
        "entries.archive",
        "Archive entries",
        "Archive and restore entries they can see.",
    ),
    (
        "entries.view_all",
        "See every team's private entries",
        "See team-only entries of teams they are not in.",
    ),
    (
        "entries.delete",
        "Delete for good",
        "Permanently delete archived entries, and remove other people's comments and readings.",
    ),
    (
        "comments.add",
        "Comment",
        "Comment on entries they can see.",
    ),
    (
        "readings.log",
        "Log readings",
        "Log new values on monitors.",
    ),
    (
        "teams.manage",
        "Manage teams",
        "Create, edit and delete any team and its members.",
    ),
    (
        "people.manage",
        "Manage people and roles",
        "Invite people, change roles, deactivate accounts, make reset links, edit roles, and see account and settings history.",
    ),
    (
        "info_types.manage",
        "Manage info types",
        "Create and change info types and their fields.",
    ),
    (
        "integrations.manage",
        "Manage Google Calendar",
        "Connect, configure and disconnect Google Calendar sync.",
    ),
    (
        "projects.manage",
        "Manage software projects",
        "Add projects to software health, edit their policies, and create report and read tokens.",
    ),
    (
        "data.export",
        "Export data",
        "Download a JSON export of everything.",
    ),
    (
        "governance.manage",
        "Manage positions",
        "Create, edit and archive positions, and choose what each one allows.",
    ),
    (
        "governance.appoint",
        "Appoint to positions",
        "Put someone in a position or end their term directly, without a vote.",
    ),
    (
        "governance.propose",
        "Propose in any body",
        "Propose motions in any body, not only those they sit on.",
    ),
];

pub const ADMIN_ROLE: &str = "admin";

pub fn is_permission(key: &str) -> bool {
    PERMISSIONS.iter().any(|(k, _, _)| *k == key)
}

/// Parses a role's stored permission list, dropping unknown keys.
pub fn role_permissions(role_key: &str, stored: &str) -> Vec<String> {
    if role_key == ADMIN_ROLE {
        return PERMISSIONS.iter().map(|(k, _, _)| k.to_string()).collect();
    }
    let list: Vec<String> = serde_json::from_str(stored).unwrap_or_default();
    PERMISSIONS
        .iter()
        .map(|(k, _, _)| *k)
        .filter(|k| list.iter().any(|x| x == k))
        .map(String::from)
        .collect()
}

/// Checks a role key exists. Returns it on success.
pub fn check_role(conn: &Connection, key: &str) -> AppResult<String> {
    let found: Option<String> = conn
        .query_row("SELECT key FROM roles WHERE key = ?1", [key], |r| r.get(0))
        .optional()?;
    found.ok_or_else(|| AppError::bad("That role doesn't exist."))
}

/// A position a person holds right now.
#[derive(Clone, Debug, Serialize)]
pub struct HeldPosition {
    pub key: String,
    pub name: String,
}

/// Positions held now: terms not ended and not run out. `user_id` None
/// means everyone's, as (user_id, position) pairs.
pub fn held_positions(
    conn: &Connection,
    user_id: Option<i64>,
) -> AppResult<Vec<(i64, HeldPosition, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT t.user_id, p.key, p.name, p.permissions
         FROM position_terms t JOIN positions p ON p.key = t.position_key
         WHERE t.ended_at IS NULL AND (t.ends_at IS NULL OR t.ends_at > ?1)
           AND p.archived = 0 AND (?2 IS NULL OR t.user_id = ?2)
         ORDER BY p.name COLLATE NOCASE",
    )?;
    let rows = stmt
        .query_map(params![now(), user_id], |r| {
            Ok((
                r.get(0)?,
                HeldPosition {
                    key: r.get(1)?,
                    name: r.get(2)?,
                },
                r.get(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Permission keys stored on a position, in catalogue order, unknown keys
/// dropped.
pub fn position_permissions(stored: &str) -> Vec<String> {
    let list: Vec<String> = serde_json::from_str(stored).unwrap_or_default();
    PERMISSIONS
        .iter()
        .map(|(k, _, _)| *k)
        .filter(|k| list.iter().any(|x| x == k))
        .map(String::from)
        .collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct Membership {
    pub team_id: i64,
    pub role: TeamRole,
}

/// The signed-in user, loaded fresh from the database on every request so a
/// role change or disable takes effect immediately.
#[derive(Clone, Debug, Serialize)]
pub struct CurrentUser {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub title: String,
    /// Role key, e.g. "admin" or a custom role's key.
    pub role: String,
    pub role_name: String,
    /// The role's permissions plus those of every position held now.
    pub permissions: Vec<String>,
    /// Only the role's: what this person has without their positions, and
    /// so what they can pass on to others (`can_pass_on`).
    pub role_permissions: Vec<String>,
    pub teams: Vec<Membership>,
    pub positions: Vec<HeldPosition>,
}

impl CurrentUser {
    pub fn can(&self, permission: &str) -> bool {
        debug_assert!(is_permission(permission), "unknown permission {permission}");
        self.permissions.iter().any(|p| p == permission)
    }
    /// Whether this person may hand `permission` on, through a role, a
    /// position or an account. Only the role's permissions count: a seat's
    /// are lent for a term, so handing them on would let them outlive it.
    pub fn can_pass_on(&self, permission: &str) -> bool {
        debug_assert!(is_permission(permission), "unknown permission {permission}");
        self.role_permissions.iter().any(|p| p == permission)
    }
    pub fn require(&self, permission: &str) -> AppResult<()> {
        if self.can(permission) {
            Ok(())
        } else {
            Err(AppError::Forbidden)
        }
    }
    pub fn in_team(&self, team_id: i64) -> bool {
        self.teams.iter().any(|m| m.team_id == team_id)
    }
    pub fn leads(&self, team_id: i64) -> bool {
        self.teams
            .iter()
            .any(|m| m.team_id == team_id && m.role == TeamRole::Lead)
    }
    /// SQL condition selecting rows this user may see. `alias` is the table
    /// alias holding `visibility` and `team_id`. Team ids are integers read
    /// from the database, so inlining them is safe.
    pub fn visibility_sql(&self, alias: &str) -> String {
        if self.can("entries.view_all") {
            return "1=1".into();
        }
        let ids: Vec<String> = self.teams.iter().map(|m| m.team_id.to_string()).collect();
        if ids.is_empty() {
            format!("{alias}.visibility IN ('studio', 'public')")
        } else {
            format!(
                "({alias}.visibility IN ('studio', 'public') OR ({alias}.visibility = 'team' AND {alias}.team_id IN ({})))",
                ids.join(",")
            )
        }
    }

    pub fn can_view(&self, visibility: Visibility, team_id: Option<i64>) -> bool {
        match visibility {
            // `public` is only used by software-health projects.
            Visibility::Studio | Visibility::Public => true,
            Visibility::Team => {
                self.can("entries.view_all") || team_id.is_some_and(|t| self.in_team(t))
            }
        }
    }
}

pub fn load_user(conn: &Connection, user_id: i64) -> AppResult<Option<CurrentUser>> {
    let row = conn
        .query_row(
            "SELECT u.id, u.email, u.name, u.title, u.role, r.name, r.permissions
             FROM users u JOIN roles r ON r.key = u.role
             WHERE u.id = ?1 AND u.disabled = 0",
            [user_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .optional()?;
    let Some((id, email, name, title, role, role_name, stored)) = row else {
        return Ok(None);
    };
    let mut stmt = conn.prepare("SELECT team_id, role FROM team_members WHERE user_id = ?1")?;
    let teams = stmt
        .query_map([id], |r| {
            Ok(Membership {
                team_id: r.get(0)?,
                role: r.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let role_perms = role_permissions(&role, &stored);
    let held = held_positions(conn, Some(id))?;
    let mut extra: Vec<String> = held
        .iter()
        .flat_map(|(_, _, p)| position_permissions(p))
        .collect();
    extra.extend(role_perms.iter().cloned());
    // Catalogue order, no duplicates. Positions only ever add.
    let permissions = PERMISSIONS
        .iter()
        .map(|(k, _, _)| *k)
        .filter(|k| extra.iter().any(|x| x == k))
        .map(String::from)
        .collect();
    Ok(Some(CurrentUser {
        id,
        email,
        name,
        title,
        permissions,
        role_permissions: role_perms,
        role,
        role_name,
        teams,
        positions: held.into_iter().map(|(_, p, _)| p).collect(),
    }))
}

pub fn read_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = read_cookie(&parts.headers, state.config.session_cookie_name())
            .ok_or(AppError::Unauthorized)?;
        let hash = crypto::hash_token(&token);
        state
            .db
            .call(move |conn| {
                let found = conn
                    .query_row(
                        "SELECT user_id, expires_at FROM sessions WHERE token_hash = ?1",
                        [&hash],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                    )
                    .optional()?;
                let Some((user_id, expires_at)) = found else { return Err(AppError::Unauthorized) };
                let now_s = now();
                if expires_at <= now_s {
                    conn.execute("DELETE FROM sessions WHERE token_hash = ?1", [&hash])?;
                    return Err(AppError::Unauthorized);
                }
                // Slide the expiry when less than half the lifetime remains.
                let half = ts(chrono::Utc::now() + chrono::Duration::days(SESSION_DAYS / 2));
                if expires_at < half {
                    let new_exp = ts(chrono::Utc::now() + chrono::Duration::days(SESSION_DAYS));
                    conn.execute(
                        "UPDATE sessions SET expires_at = ?1, last_seen_at = ?2 WHERE token_hash = ?3",
                        params![new_exp, now_s, hash],
                    )?;
                }
                load_user(conn, user_id)?.ok_or(AppError::Unauthorized)
            })
            .await
    }
}

/// Creates a session row and returns the raw token for the cookie.
pub fn create_session(conn: &Connection, user_id: i64, user_agent: &str) -> AppResult<String> {
    let token = crypto::random_token();
    let n = now();
    let exp = ts(chrono::Utc::now() + chrono::Duration::days(SESSION_DAYS));
    let ua: String = user_agent.chars().take(200).collect();
    conn.execute(
        "INSERT INTO sessions (token_hash, user_id, created_at, expires_at, last_seen_at, user_agent)
         VALUES (?1, ?2, ?3, ?4, ?3, ?5)",
        params![crypto::hash_token(&token), user_id, n, exp, ua],
    )?;
    conn.execute(
        "UPDATE users SET last_login_at = ?1 WHERE id = ?2",
        params![n, user_id],
    )?;
    Ok(token)
}

pub fn session_cookie(state: &AppState, token: &str) -> String {
    let secure = if state.config.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{}={}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{}",
        state.config.session_cookie_name(),
        token,
        SESSION_DAYS * 86400,
        secure
    )
}

pub fn clear_cookie(state: &AppState) -> String {
    let secure = if state.config.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{}",
        state.config.session_cookie_name(),
        secure
    )
}

/// Counts failed sign-ins per IP and per email in a sliding window.
#[derive(Default)]
pub struct LoginLimiter {
    failures: Mutex<HashMap<String, Vec<Instant>>>,
}

const WINDOW: Duration = Duration::from_secs(15 * 60);
const MAX_PER_IP: usize = 20;
const MAX_PER_EMAIL: usize = 8;

/// What a failed sign-in is counted under. The address is hashed, so what
/// someone types takes the same little memory however long it is.
fn email_key(email: &str) -> String {
    format!("email:{}", crypto::hash_token(email))
}

impl LoginLimiter {
    fn count(&self, key: &str) -> usize {
        let mut map = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        let cutoff = Instant::now() - WINDOW;
        let entry = map.entry(key.to_string()).or_default();
        entry.retain(|t| *t > cutoff);
        entry.len()
    }

    pub fn check(&self, ip: Option<IpAddr>, email: &str) -> AppResult<()> {
        let ip_blocked = ip.is_some_and(|ip| self.count(&format!("ip:{ip}")) >= MAX_PER_IP);
        if ip_blocked || self.count(&email_key(email)) >= MAX_PER_EMAIL {
            return Err(AppError::TooManyRequests);
        }
        Ok(())
    }

    pub fn fail(&self, ip: Option<IpAddr>, email: &str) {
        let mut map = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        let n = Instant::now();
        if let Some(ip) = ip {
            map.entry(format!("ip:{ip}")).or_default().push(n);
        }
        map.entry(email_key(email)).or_default().push(n);
        // Keep memory bounded if someone sprays random emails.
        if map.len() > 10_000 {
            let cutoff = n - WINDOW;
            map.retain(|_, v| v.iter().any(|t| *t > cutoff));
        }
    }

    pub fn succeed(&self, email: &str) {
        let mut map = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        map.remove(&email_key(email));
    }
}

/// Client IP: the socket peer, or the first `X-Forwarded-For` hop when the
/// operator says a trusted proxy sits in front.
/// The client's IP for rate limiting. Behind a trusted proxy this is the
/// *last* `X-Forwarded-For` entry, the one our proxy added: earlier entries
/// come from the client and can be forged.
pub fn client_ip(headers: &HeaderMap, peer: Option<IpAddr>, trust_proxy: bool) -> Option<IpAddr> {
    if trust_proxy
        && let Some(ip) = headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .next_back()
            .and_then(|v| v.trim().parse().ok())
    {
        return Some(ip);
    }
    peer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_blocks_after_repeated_failures() {
        let l = LoginLimiter::default();
        let ip: Option<IpAddr> = Some("10.0.0.1".parse().unwrap());
        for _ in 0..MAX_PER_EMAIL {
            assert!(l.check(ip, "a@x").is_ok());
            l.fail(ip, "a@x");
        }
        assert!(l.check(ip, "a@x").is_err());
        assert!(l.check(ip, "b@x").is_ok());
        l.succeed("a@x");
        assert!(l.check(ip, "a@x").is_ok());
    }

    #[test]
    fn a_failed_sign_in_takes_the_same_memory_whatever_was_typed() {
        let l = LoginLimiter::default();
        for email in ["a@x".to_string(), "a".repeat(1_000_000)] {
            assert!(l.check(None, &email).is_ok());
            l.fail(None, &email);
        }
        let map = l.failures.lock().unwrap();
        assert_eq!(map.len(), 2);
        assert!(map.keys().all(|k| k.len() < 100));
    }

    #[test]
    fn visibility_sql_for_roles() {
        let mut u = CurrentUser {
            id: 1,
            email: "a@x".into(),
            name: "A".into(),
            title: String::new(),
            role: "member".into(),
            role_name: "Member".into(),
            permissions: role_permissions("member", r#"["entries.create"]"#),
            role_permissions: vec![],
            teams: vec![],
            positions: vec![],
        };
        assert_eq!(
            u.visibility_sql("e"),
            "e.visibility IN ('studio', 'public')"
        );
        assert!(u.can_view(Visibility::Public, None));
        u.teams.push(Membership {
            team_id: 3,
            role: TeamRole::Member,
        });
        assert!(u.visibility_sql("e").contains("IN (3)"));
        assert!(u.can_view(Visibility::Team, Some(3)));
        assert!(!u.can_view(Visibility::Team, Some(4)));
        // `admin` (activity-only) is not a record visibility, so it cannot
        // reach can_view at all.
        assert_eq!(Visibility::parse("admin"), None);
        u.permissions = role_permissions(ADMIN_ROLE, "[]");
        assert_eq!(u.visibility_sql("e"), "1=1");
    }

    #[test]
    fn role_permissions_ignore_unknown_keys_and_admin_has_all() {
        assert_eq!(
            role_permissions("custom", r#"["readings.log","nope","entries.create"]"#),
            vec!["entries.create".to_string(), "readings.log".to_string()]
        );
        assert_eq!(role_permissions("custom", "not json"), Vec::<String>::new());
        assert_eq!(role_permissions(ADMIN_ROLE, "[]").len(), PERMISSIONS.len());
    }

    #[test]
    fn forwarded_ip_uses_the_entry_our_proxy_added() {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", "1.2.3.4, 203.0.113.7".parse().unwrap());
        let peer = Some("127.0.0.1".parse().unwrap());
        assert_eq!(
            client_ip(&h, peer, true),
            Some("203.0.113.7".parse().unwrap())
        );
        assert_eq!(client_ip(&h, peer, false), peer);
    }

    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert("cookie", "a=1; roma_session=abc; b=2".parse().unwrap());
        assert_eq!(read_cookie(&h, "roma_session").as_deref(), Some("abc"));
        assert_eq!(read_cookie(&h, "missing"), None);
    }
}
