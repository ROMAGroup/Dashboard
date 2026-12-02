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

pub const SESSION_DAYS: i64 = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Member,
    Viewer,
}

impl Role {
    pub fn parse(s: &str) -> AppResult<Role> {
        match s {
            "admin" => Ok(Role::Admin),
            "member" => Ok(Role::Member),
            "viewer" => Ok(Role::Viewer),
            _ => Err(AppError::bad("Role must be admin, member or viewer.")),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Member => "member",
            Role::Viewer => "viewer",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Membership {
    pub team_id: i64,
    pub role: String,
}

/// The signed-in user, loaded fresh from the database on every request so a
/// role change or disable takes effect immediately.
#[derive(Clone, Debug, Serialize)]
pub struct CurrentUser {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub title: String,
    pub role: Role,
    pub teams: Vec<Membership>,
}

impl CurrentUser {
    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }
    pub fn can_write(&self) -> bool {
        self.role != Role::Viewer
    }
    pub fn in_team(&self, team_id: i64) -> bool {
        self.teams.iter().any(|m| m.team_id == team_id)
    }
    pub fn leads(&self, team_id: i64) -> bool {
        self.teams
            .iter()
            .any(|m| m.team_id == team_id && m.role == "lead")
    }
    pub fn require_admin(&self) -> AppResult<()> {
        if self.is_admin() {
            Ok(())
        } else {
            Err(AppError::Forbidden)
        }
    }
    pub fn require_write(&self) -> AppResult<()> {
        if self.can_write() {
            Ok(())
        } else {
            Err(AppError::Forbidden)
        }
    }

    /// SQL condition selecting rows this user may see. `alias` is the table
    /// alias holding `visibility` and `team_id`. Team ids are integers read
    /// from the database, so inlining them is safe.
    pub fn visibility_sql(&self, alias: &str) -> String {
        if self.is_admin() {
            return "1=1".into();
        }
        let ids: Vec<String> = self.teams.iter().map(|m| m.team_id.to_string()).collect();
        if ids.is_empty() {
            format!("{alias}.visibility = 'studio'")
        } else {
            format!(
                "({alias}.visibility = 'studio' OR ({alias}.visibility = 'team' AND {alias}.team_id IN ({})))",
                ids.join(",")
            )
        }
    }

    pub fn can_view(&self, visibility: &str, team_id: Option<i64>) -> bool {
        match visibility {
            "studio" => true,
            "team" => self.is_admin() || team_id.is_some_and(|t| self.in_team(t)),
            _ => self.is_admin(),
        }
    }
}

pub fn load_user(conn: &Connection, user_id: i64) -> AppResult<Option<CurrentUser>> {
    let row = conn
        .query_row(
            "SELECT id, email, name, title, role FROM users WHERE id = ?1 AND disabled = 0",
            [user_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((id, email, name, title, role)) = row else {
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
    Ok(Some(CurrentUser {
        id,
        email,
        name,
        title,
        role: Role::parse(&role)?,
        teams,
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
        if ip_blocked || self.count(&format!("email:{email}")) >= MAX_PER_EMAIL {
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
        map.entry(format!("email:{email}")).or_default().push(n);
        // Keep memory bounded if someone sprays random emails.
        if map.len() > 10_000 {
            let cutoff = n - WINDOW;
            map.retain(|_, v| v.iter().any(|t| *t > cutoff));
        }
    }

    pub fn succeed(&self, email: &str) {
        let mut map = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        map.remove(&format!("email:{email}"));
    }
}

/// Client IP: the socket peer, or the first `X-Forwarded-For` hop when the
/// operator says a trusted proxy sits in front.
pub fn client_ip(headers: &HeaderMap, peer: Option<IpAddr>, trust_proxy: bool) -> Option<IpAddr> {
    if trust_proxy
        && let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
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
    fn visibility_sql_for_roles() {
        let mut u = CurrentUser {
            id: 1,
            email: "a@x".into(),
            name: "A".into(),
            title: String::new(),
            role: Role::Member,
            teams: vec![],
        };
        assert_eq!(u.visibility_sql("e"), "e.visibility = 'studio'");
        u.teams.push(Membership {
            team_id: 3,
            role: "member".into(),
        });
        assert!(u.visibility_sql("e").contains("IN (3)"));
        assert!(u.can_view("team", Some(3)));
        assert!(!u.can_view("team", Some(4)));
        assert!(!u.can_view("admin", None));
        u.role = Role::Admin;
        assert_eq!(u.visibility_sql("e"), "1=1");
    }

    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert("cookie", "a=1; roma_session=abc; b=2".parse().unwrap());
        assert_eq!(read_cookie(&h, "roma_session").as_deref(), Some("abc"));
        assert_eq!(read_cookie(&h, "missing"), None);
    }
}
