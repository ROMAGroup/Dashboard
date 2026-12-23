//! Sessions, the signed-in user extractor, roles and login rate limiting.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::header::SET_COOKIE;
use axum::http::request::Parts;
use axum::response::{AppendHeaders, IntoResponse, Response};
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
        "server.status",
        "See how the server is doing",
        "See how busy the server is, and what it refused or failed at.",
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
    /// Goes up with every change to their name, title or role.
    pub version: i64,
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
            "SELECT u.id, u.email, u.name, u.title, u.role, r.name, r.permissions, u.version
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
                    r.get::<_, i64>(7)?,
                ))
            },
        )
        .optional()?;
    let Some((id, email, name, title, role, role_name, stored, version)) = row else {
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
        version,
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

/// The session a request comes with, as the database names it.
pub fn session_hash(state: &AppState, headers: &HeaderMap) -> AppResult<String> {
    read_cookie(headers, state.config.session_cookie_name())
        .map(|token| crypto::hash_token(&token))
        .ok_or(AppError::Unauthorized)
}

/// For work that waited since `CurrentUser` was read: whether the session is
/// still there and its account still open.
pub fn still_signed_in(conn: &Connection, session: &str) -> AppResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ?1 AND u.disabled = 0)",
        [session],
        |r| r.get(0),
    )?)
}

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let hash = session_hash(state, &parts.headers)?;
        let session = hash.clone();
        let (user, expires_at) = state
            .db
            .read(move |conn| {
                let found = conn
                    .query_row(
                        "SELECT user_id, expires_at FROM sessions WHERE token_hash = ?1 AND expires_at > ?2",
                        [&session, &now()],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                    )
                    .optional()?;
                let Some((user_id, expires_at)) = found else {
                    return Err(AppError::Unauthorized);
                };
                let user = load_user(conn, user_id)?.ok_or(AppError::Unauthorized)?;
                Ok((user, expires_at))
            })
            .await?;
        state.strangers.is_good(&hash);
        // Slide the expiry when less than half the lifetime remains.
        let half = ts(chrono::Utc::now() + chrono::Duration::days(SESSION_DAYS / 2));
        if expires_at < half {
            let longer = state
                .db
                .call(move |conn| {
                    let until = ts(chrono::Utc::now() + chrono::Duration::days(SESSION_DAYS));
                    conn.execute(
                        "UPDATE sessions SET expires_at = ?1, last_seen_at = ?2 WHERE token_hash = ?3",
                        params![until, now(), hash],
                    )?;
                    Ok(())
                })
                .await;
            // The session is good for days: the next request tries again.
            if let Err(e) = longer {
                tracing::warn!(?e, "a session was not extended");
            }
        }
        Ok(user)
    }
}

/// The browser someone signs in with.
pub struct Visitor {
    user_agent: String,
    network: Option<String>,
    /// The cookie that says this browser signed in before.
    device: Option<String>,
}

impl Visitor {
    pub fn new(state: &AppState, headers: &HeaderMap, peer: SocketAddr) -> Self {
        let agent = headers.get(axum::http::header::USER_AGENT);
        let agent = agent.and_then(|v| v.to_str().ok()).unwrap_or("");
        Visitor {
            user_agent: agent.to_string(),
            network: client_ip(headers, Some(peer.ip()), state.config.trust_proxy).map(network),
            device: read_cookie(headers, state.config.device_cookie_name()),
        }
    }
}

/// How well an account knows the place a sign-in comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// A browser it signed in with, by the hash of its cookie.
    Device(String),
    Network,
    Unknown,
}

/// A browser that keeps its cookie stays known this long after a sign-in.
const DEVICE_DAYS: i64 = 180;
const NETWORK_DAYS: i64 = 14;

fn network_hash(user_id: i64, network: &str) -> String {
    crypto::hash_token(&format!("{user_id}@{network}"))
}

/// Whether `user_id` signed in from there lately.
pub fn find_place(conn: &Connection, user_id: i64, from: &Visitor) -> AppResult<Place> {
    let known = |place: &str| -> AppResult<bool> {
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM known_places
             WHERE user_id = ?1 AND place = ?2 AND expires_at > ?3)",
            params![user_id, place, now()],
            |r| r.get(0),
        )?)
    };
    if let Some(device) = from.device.as_deref().map(crypto::hash_token)
        && known(&device)?
    {
        return Ok(Place::Device(device));
    }
    match &from.network {
        Some(n) if known(&network_hash(user_id, n))? => Ok(Place::Network),
        _ => Ok(Place::Unknown),
    }
}

/// Ends every session and forgets every place: nothing left over from
/// before opens the account or its own count of tries.
pub fn sign_out_everywhere(conn: &Connection, user_id: i64) -> AppResult<()> {
    conn.execute("DELETE FROM sessions WHERE user_id = ?1", [user_id])?;
    conn.execute("DELETE FROM known_places WHERE user_id = ?1", [user_id])?;
    Ok(())
}

/// What a browser keeps after signing in.
pub struct SignedIn {
    session: String,
    device: String,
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

/// Starts a session, and makes the browser and its network known.
pub fn sign_in(conn: &Connection, user_id: i64, from: &Visitor) -> AppResult<SignedIn> {
    let after = |days| ts(chrono::Utc::now() + chrono::Duration::days(days));
    let device = match (find_place(conn, user_id, from)?, &from.device) {
        (Place::Device(_), Some(token)) => token.clone(),
        _ => crypto::random_token(),
    };
    let known = Some(crypto::hash_token(&device));
    let network = from.network.as_ref().map(|n| network_hash(user_id, n));
    for (place, days) in [(known, DEVICE_DAYS), (network, NETWORK_DAYS)] {
        conn.execute(
            "INSERT INTO known_places (user_id, place, expires_at)
             SELECT ?1, ?2, ?3 WHERE ?2 IS NOT NULL
             ON CONFLICT DO UPDATE SET expires_at = excluded.expires_at",
            params![user_id, place, after(days)],
        )?;
    }
    let session = create_session(conn, user_id, &from.user_agent)?;
    Ok(SignedIn { session, device })
}

fn cookie(state: &AppState, name: &str, value: &str, days: i64) -> String {
    let secure = if state.config.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{name}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{secure}",
        days * 86400
    )
}

/// The answer to a sign-in.
pub fn signed_in(state: &AppState, s: SignedIn) -> Response {
    let c = &state.config;
    let session = cookie(state, c.session_cookie_name(), &s.session, SESSION_DAYS);
    let device = cookie(state, c.device_cookie_name(), &s.device, DEVICE_DAYS);
    with_cookies([Some(session), Some(device)])
}

/// The answer to signing out, here or everywhere. Here, the browser stays a
/// known one: its cookie opens nothing.
pub fn signed_out(state: &AppState, everywhere: bool) -> Response {
    let c = &state.config;
    with_cookies([
        Some(cookie(state, c.session_cookie_name(), "", 0)),
        everywhere.then(|| cookie(state, c.device_cookie_name(), "", 0)),
    ])
}

fn with_cookies(cookies: [Option<String>; 2]) -> Response {
    let set = cookies.into_iter().flatten().map(|c| (SET_COOKIE, c));
    let body = Json(serde_json::json!({ "ok": true }));
    (AppendHeaders(set), body).into_response()
}

/// Counts sign-in attempts in a sliding window. An attempt is counted before
/// its password is checked and only a right password takes it back, so many
/// at once can't all pass before the first one is counted.
#[derive(Default)]
pub struct LoginLimiter {
    counts: Mutex<Counts>,
}

#[derive(Default)]
struct Counts {
    attempts: HashMap<String, Vec<Instant>>,
    /// Size at which to drop what is out of date next. It doubles with what
    /// is left, so a flood of names doesn't cost a full scan each.
    prune_at: usize,
}

const WINDOW: Duration = Duration::from_secs(15 * 60);
/// Per account from one network or known browser. Strict: this is where
/// guessing happens.
const MAX_PER_PAIR: usize = 8;
const MAX_PER_NETWORK: usize = 20;
/// The same two for an IPv6 /48, which one customer may have to themselves
/// (65,536 networks) and many may share.
const MAX_PER_PAIR_48: usize = 24;
const MAX_PER_48: usize = 60;
/// Per account from everywhere it isn't known. It bounds guessing from many
/// networks at once, and while it is used up a new place can't get in.
const MAX_PER_ACCOUNT: usize = 100;

/// The network an address belongs to, for counting. One IPv6 customer gets a
/// whole /64, so its addresses count as one.
pub fn network(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

/// The most one customer may have: an IPv6 /48, or an IPv4 address.
pub fn wide_network(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}::/48", s[0], s[1], s[2])
        }
        v4 => network(v4),
    }
}

/// One counted attempt. Dropping it keeps it counted.
#[must_use]
pub struct Attempt<'a> {
    limiter: &'a LoginLimiter,
    keys: Vec<String>,
    at: Instant,
}

impl Attempt<'_> {
    /// The password was never looked at, so nothing was learned about the
    /// account. A network still pays: asking is what keeps the hashes busy.
    pub fn not_checked(mut self) {
        self.keys.retain(|k| !k.starts_with("net:"));
        self.right();
    }

    /// The right password doesn't count.
    pub fn right(self) {
        let mut c = self.limiter.lock();
        for k in &self.keys {
            if let Some(v) = c.attempts.get_mut(k) {
                if let Some(i) = v.iter().position(|t| *t == self.at) {
                    v.swap_remove(i);
                }
                if v.is_empty() {
                    c.attempts.remove(k);
                }
            }
        }
    }

    /// The right password at a sign-in: this place starts afresh with this
    /// account.
    pub fn signed_in(self) {
        self.limiter.lock().attempts.remove(&self.keys[0]);
        self.right();
    }
}

impl LoginLimiter {
    fn lock(&self) -> std::sync::MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Counts an attempt, or refuses it if there were too many. The address
    /// typed is hashed, so it takes the same little memory however long it is.
    pub fn attempt(&self, ip: Option<IpAddr>, email: &str, from: &Place) -> AppResult<Attempt<'_>> {
        let account = crypto::hash_token(email);
        let limits = match (from, ip) {
            // Its own count and no other, so nobody else can use it up.
            (Place::Device(device), _) => vec![(format!("{account}@{device}"), MAX_PER_PAIR)],
            (_, None) => vec![
                (format!("{account}@?"), MAX_PER_PAIR),
                (account, MAX_PER_ACCOUNT),
            ],
            (_, Some(ip)) => {
                let net = network(ip);
                let mut limits = vec![
                    (format!("{account}@{net}"), MAX_PER_PAIR),
                    (format!("net:{net}"), MAX_PER_NETWORK),
                ];
                if *from == Place::Unknown {
                    if ip.to_canonical().is_ipv6() {
                        let wide = wide_network(ip);
                        limits.push((format!("{account}@{wide}"), MAX_PER_PAIR_48));
                        limits.push((format!("net:{wide}"), MAX_PER_48));
                    }
                    limits.push((account, MAX_PER_ACCOUNT));
                }
                limits
            }
        };
        self.count(limits)
    }

    /// Counts a check of a signed-in person's current password.
    pub fn attempt_current(&self, user_id: i64) -> AppResult<Attempt<'_>> {
        self.count(vec![(format!("user:{user_id}"), MAX_PER_PAIR)])
    }

    /// Checks every limit and counts under every key in one step.
    fn count(&self, limits: Vec<(String, usize)>) -> AppResult<Attempt<'_>> {
        let at = Instant::now();
        let mut c = self.lock();
        c.prune(at);
        for (key, max) in &limits {
            if let Some(v) = c.attempts.get_mut(key) {
                v.retain(|t| at.duration_since(*t) < WINDOW);
                if v.len() >= *max {
                    return Err(AppError::TooManyRequests);
                }
            }
        }
        let keys: Vec<String> = limits.into_iter().map(|(k, _)| k).collect();
        for key in &keys {
            c.attempts.entry(key.clone()).or_default().push(at);
        }
        Ok(Attempt {
            limiter: self,
            keys,
            at,
        })
    }
}

impl Counts {
    fn prune(&mut self, now: Instant) {
        if self.attempts.len() < self.prune_at.max(1024) {
            return;
        }
        self.attempts
            .retain(|_, v| v.iter().any(|t| now.duration_since(*t) < WINDOW));
        self.prune_at = self.attempts.len() * 2;
    }
}

/// The client's IP for rate limiting. Behind a trusted proxy this is the
/// *last* `X-Forwarded-For` entry, the one our proxy added: earlier entries
/// come from the client and can be forged. Some proxies add the port too.
pub fn client_ip(headers: &HeaderMap, peer: Option<IpAddr>, trust_proxy: bool) -> Option<IpAddr> {
    if trust_proxy
        && let Some(ip) = headers
            .get_all("x-forwarded-for")
            .iter()
            .next_back()
            // As bytes: what a client put first may not be text at all.
            .and_then(|v| v.as_bytes().rsplit(|b| *b == b',').next())
            .and_then(|v| {
                let v = std::str::from_utf8(v).ok()?.trim();
                v.parse::<SocketAddr>()
                    .map(|a| a.ip())
                    .or_else(|_| v.trim_matches(['[', ']']).parse())
                    .ok()
            })
    {
        return Some(ip);
    }
    peer
}

/// `client_ip` as the network that uploads are counted under. Not all that
/// one customer may have: refusals count here, and a neighbour's shouldn't.
pub fn client_network(headers: &HeaderMap, peer: SocketAddr, trust_proxy: bool) -> String {
    client_ip(headers, Some(peer.ip()), trust_proxy)
        .map(network)
        .unwrap_or_default()
}

/// The same for visitors who aren't signed in: all that one customer may
/// have, or changing addresses would get round their limit.
pub fn visitor_network(headers: &HeaderMap, peer: SocketAddr, trust_proxy: bool) -> String {
    client_ip(headers, Some(peer.ip()), trust_proxy)
        .map(wide_network)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Option<IpAddr> {
        Some(s.parse().unwrap())
    }

    /// From somewhere the account doesn't know.
    fn try_from<'a>(l: &'a LoginLimiter, from: &str, email: &str) -> AppResult<Attempt<'a>> {
        l.attempt(ip(from), email, &Place::Unknown)
    }

    #[test]
    fn limiter_blocks_after_repeated_failures() {
        let l = LoginLimiter::default();
        let from = "10.0.0.1";
        for _ in 0..MAX_PER_PAIR - 1 {
            assert!(try_from(&l, from, "a@x").is_ok());
        }
        try_from(&l, from, "a@x").unwrap().signed_in();
        // The right password starts afresh, and isn't itself a failure.
        for _ in 0..MAX_PER_PAIR {
            assert!(try_from(&l, from, "a@x").is_ok());
        }
        assert!(try_from(&l, from, "a@x").is_err());
        assert!(try_from(&l, from, "b@x").is_ok());
        for _ in 0..MAX_PER_PAIR * 2 {
            l.attempt_current(7).unwrap().right();
        }
    }

    /// One whose password was never looked at says nothing about the account,
    /// but the network that asked has used a turn.
    #[test]
    fn being_busy_is_paid_by_the_network_not_the_account() {
        let l = LoginLimiter::default();
        for i in 0..MAX_PER_NETWORK {
            let from = format!("2001:db8:1:1::{i:x}");
            try_from(&l, &from, "a@x").unwrap().not_checked();
        }
        assert!(try_from(&l, "2001:db8:1:1::1", "a@x").is_err());
        assert_eq!(l.lock().attempts.len(), 2, "the /64 and its /48");
        let own = Place::Device("d".into());
        for _ in 0..MAX_PER_NETWORK * 2 {
            l.attempt(ip("192.0.2.1"), "a@x", &own)
                .unwrap()
                .not_checked();
        }
    }

    #[test]
    fn a_stranger_cannot_lock_an_account_but_many_cannot_guess_it_either() {
        let l = LoginLimiter::default();
        let home = ip("192.0.2.55");
        for _ in 0..MAX_PER_PAIR {
            let _ = try_from(&l, "203.0.113.1", "a@x").unwrap();
        }
        assert!(try_from(&l, "203.0.113.1", "a@x").is_err());
        // From everywhere at once there is still an end to it...
        let tried = (0..100_u8)
            .flat_map(|n| std::iter::repeat_n(n, 3))
            .filter(|n| try_from(&l, &format!("198.51.100.{n}"), "a@x").is_ok())
            .count();
        assert_eq!(tried, MAX_PER_ACCOUNT - MAX_PER_PAIR);
        assert!(l.attempt(home, "a@x", &Place::Unknown).is_err());
        // ...which doesn't bind where the owner signs in from, except for
        // the strict count of that network.
        for _ in 0..MAX_PER_PAIR {
            assert!(l.attempt(home, "a@x", &Place::Network).is_ok());
        }
        assert!(l.attempt(home, "a@x", &Place::Network).is_err());
        // Nor a browser it signed in with, whoever shares its network.
        let own = Place::Device("d".into());
        for _ in 0..MAX_PER_PAIR {
            assert!(l.attempt(home, "a@x", &own).is_ok());
        }
        assert!(l.attempt(home, "a@x", &own).is_err());
    }

    /// A provider may hand one customer a whole /48: 65,536 networks.
    #[test]
    fn one_customers_many_networks_have_an_end_together() {
        let l = LoginLimiter::default();
        let tries = |account: &dyn Fn(usize) -> String| {
            (0..400)
                .filter(|i| try_from(&l, &format!("2001:db8:5:{i:x}::1"), &account(*i)).is_ok())
                .count()
        };
        assert_eq!(tries(&|_| "a@x".into()), MAX_PER_PAIR_48);
        let left = MAX_PER_48 - MAX_PER_PAIR_48;
        assert_eq!(tries(&|i| format!("{i}@x")), left);
        // Neighbours of the owner's network don't lock it.
        let home = ip("2001:db8:5:ffff::1");
        assert!(l.attempt(home, "a@x", &Place::Network).is_ok());
    }

    #[test]
    fn a_flood_of_names_stays_cheap_and_is_forgotten() {
        let l = LoginLimiter::default();
        for i in 0..5_000 {
            let _ = l
                .attempt(None, &format!("u{i}@x"), &Place::Unknown)
                .unwrap();
        }
        let mut c = l.lock();
        assert_eq!(c.attempts.len(), 10_000);
        // Doubling: the next full scan is far off, not on every attempt.
        assert!(c.prune_at >= 8192, "{}", c.prune_at);
        c.prune_at = 0;
        c.prune(Instant::now() + WINDOW);
        assert_eq!(c.attempts.len(), 0);
    }

    #[test]
    fn a_failed_sign_in_takes_the_same_memory_whatever_was_typed() {
        let l = LoginLimiter::default();
        for email in ["a@x".to_string(), "a".repeat(1_000_000)] {
            assert!(try_from(&l, "2001:db8::1", &email).is_ok());
        }
        assert!(l.lock().attempts.keys().all(|k| k.len() < 100));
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
            version: 1,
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
        for (sent, meant) in [
            ("198.51.100.7:41234", "198.51.100.7"),
            ("[2001:db8::7]:443", "2001:db8::7"),
            ("[2001:db8::7]", "2001:db8::7"),
            ("2001:db8::7", "2001:db8::7"),
            ("unknown", "127.0.0.1"),
        ] {
            h.insert("x-forwarded-for", sent.parse().unwrap());
            assert_eq!(client_ip(&h, peer, true), ip(meant), "{sent}");
        }
        // What a client put before it can't hide it, text or not.
        let odd = axum::http::HeaderValue::from_bytes(b"\xff, 203.0.113.7").unwrap();
        h.insert("x-forwarded-for", odd.clone());
        assert_eq!(client_ip(&h, peer, true), ip("203.0.113.7"));
        h.insert("x-forwarded-for", odd);
        h.append("x-forwarded-for", "203.0.113.8".parse().unwrap());
        assert_eq!(client_ip(&h, peer, true), ip("203.0.113.8"));
    }

    #[test]
    fn one_ipv6_customer_counts_as_one_network() {
        let net = |s: &str| network(s.parse().unwrap());
        assert_eq!(net("2001:db8:1:1::1"), net("2001:db8:1:1:ffff::9"));
        assert_ne!(net("2001:db8:1:1::1"), net("2001:db8:1:2::1"));
        assert_eq!(net("::ffff:192.0.2.1"), net("192.0.2.1"));
        assert_ne!(net("192.0.2.1"), net("192.0.2.2"));
        // For uploads too.
        let peer = "127.0.0.1:1".parse().unwrap();
        let [one, two] = ["2001:db8:1:1::1", "2001:db8:1:1:ffff::9"].map(|from| {
            let mut h = HeaderMap::new();
            h.insert("x-forwarded-for", from.parse().unwrap());
            client_network(&h, peer, true)
        });
        assert_eq!(one, two);
    }

    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert("cookie", "a=1; roma_session=abc; b=2".parse().unwrap());
        assert_eq!(read_cookie(&h, "roma_session").as_deref(), Some("abc"));
        assert_eq!(read_cookie(&h, "missing"), None);
    }
}
