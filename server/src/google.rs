//! Two-way Google Calendar sync for one studio calendar.
//!
//! * Push: studio-visible meetings, events and milestones go to the calendar.
//!   Team-only entries never leave the dashboard; an entry made team-only
//!   later is removed from Google on the next sync.
//! * Pull: events created in Google show up as read-only `event` entries.
//!
//! Credentials come from `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET`; the
//! refresh token is stored encrypted with `DASHBOARD_SECRET_KEY`.
//! Setup: docs/google-calendar.md.

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Json;
use axum::extract::{Query, State};
use axum::response::Redirect;
use base64::Engine;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::{CurrentUser, load_user};
use crate::config::GoogleConfig;
use crate::crypto;
use crate::db::{NEXT_ENTRY, now, ts};
use crate::error::{AppError, AppResult};
use crate::google_queue::{self as queue, Fail};
use crate::model::Visibility;

const SCOPES: &str = "openid email https://www.googleapis.com/auth/calendar.events";
const STATE_MINUTES: i64 = 10;
const INITIAL_PULL_DAYS: i64 = 30;
const MAX_PAGES: usize = 20;
/// Presses of "Sync now" by one person.
const SYNCS_PER_HOUR: usize = 120;
const ENTRY_KEY: &str = "roma_entry_id";

/// Syncing, connecting and disconnecting take turns: two syncs at once would
/// each create the same event. A sync can last minutes, and requests are cut
/// off after 30 seconds, so it stops early for whoever waits.
#[derive(Default)]
pub struct Turns {
    lock: tokio::sync::Mutex<()>,
    waiting: AtomicUsize,
    /// The sync that waits for its turn. Whoever asks meanwhile gets its
    /// answer: a hundred presses of the button are two syncs, not a hundred.
    next: std::sync::Mutex<Option<watch::Receiver<Answer>>>,
}

/// `None` until the sync has ended.
type Answer = Option<AppResult<Value>>;

impl Turns {
    async fn turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let _waiting = Waiting(&self.waiting); // also when the request is cut off
        self.lock.lock().await
    }

    /// Waits for a running sync, which stops after the event it is on.
    pub async fn finish(&self) {
        drop(self.turn().await);
    }

    fn wanted(&self) -> bool {
        self.waiting.load(Ordering::SeqCst) > 0
    }
}

fn google(state: &AppState) -> AppResult<&GoogleConfig> {
    state.config.google.as_ref().ok_or_else(|| {
        AppError::Unavailable(
            "Google Calendar is not configured on this server. See docs/google-calendar.md.".into(),
        )
    })
}

fn key(state: &AppState) -> AppResult<[u8; 32]> {
    state
        .config
        .secret_key
        .ok_or_else(|| AppError::Unavailable("DASHBOARD_SECRET_KEY is not set.".into()))
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

pub async fn status(State(state): State<AppState>, user: CurrentUser) -> AppResult<Json<Value>> {
    let configured = state.config.google.is_some();
    let manages = user.can("integrations.manage");
    let (row, stuck) = state
        .db
        .read(move |conn| {
            let stuck = if manages {
                queue::stuck(conn, &user)?
            } else {
                vec![]
            };
            let row = conn
                .query_row(
                    "SELECT account_email, calendar_id, last_sync_at, last_error, connected_at, next_try_at FROM google_sync WHERE id = 1",
                    [],
                    |r| {
                        Ok(json!({
                            "account_email": r.get::<_, String>(0)?,
                            "calendar_id": r.get::<_, String>(1)?,
                            "last_sync_at": r.get::<_, Option<String>>(2)?,
                            "last_error": r.get::<_, Option<String>>(3)?,
                            "connected_at": r.get::<_, String>(4)?,
                            "next_try_at": r.get::<_, Option<String>>(5)?,
                        }))
                    },
                )
                .optional()?;
            Ok((row, stuck))
        })
        .await?;
    let mut out = json!({ "configured": configured, "connected": row.is_some() });
    if let Some(r) = row {
        let obj = out.as_object_mut().unwrap();
        obj.insert("calendar_id".into(), r["calendar_id"].clone());
        obj.insert("last_sync_at".into(), r["last_sync_at"].clone());
        if manages {
            for k in ["account_email", "last_error", "connected_at", "next_try_at"] {
                obj.insert(k.into(), r[k].clone());
            }
            obj.insert("stuck".into(), json!(stuck));
        }
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct SettingsInput {
    calendar_id: String,
}

/// Changing the calendar resets the pull position so it starts fresh.
pub async fn settings(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<SettingsInput>,
) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    let cal = input.calendar_id.trim().to_string();
    if cal.is_empty() || cal.len() > 300 || cal.chars().any(char::is_whitespace) {
        return Err(AppError::bad("Enter a calendar ID, or \"primary\"."));
    }
    let _turn = state.google.turn().await;
    state
        .db
        .write(move |conn| {
            let n = conn.execute(
                "UPDATE google_sync SET calendar_id = ?1, sync_token = NULL, failures = 0, next_try_at = NULL
                 WHERE id = 1 AND calendar_id != ?1",
                [&cal],
            )?;
            if n > 0 {
                // Entries pushed to the old calendar get pushed again to the new one.
                forget_events(conn)?;
                activity::log(conn, Some(user.id), Act::admin("google.calendar", "Google Calendar", format!("Now syncing calendar {cal}")))?;
            }
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

pub async fn connect(State(state): State<AppState>, user: CurrentUser) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    let g = google(&state)?.clone();
    let st = crypto::random_token();
    let hash = crypto::hash_token(&st);
    state
        .db
        .call(move |conn| {
            let cutoff = ts(chrono::Utc::now() - chrono::Duration::minutes(STATE_MINUTES));
            conn.execute("DELETE FROM oauth_states WHERE created_at < ?1", [cutoff])?;
            conn.execute(
                "INSERT INTO oauth_states (state_hash, user_id, created_at) VALUES (?1, ?2, ?3)",
                params![hash, user.id, now()],
            )?;
            Ok(())
        })
        .await?;
    let url = format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&include_granted_scopes=true&state={}",
        g.auth_url,
        enc(&g.client_id),
        enc(&g.redirect_url),
        enc(SCOPES),
        enc(&st)
    );
    Ok(Json(json!({ "url": url })))
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
}

/// Reads the email claim for display. The token came straight from Google's
/// token endpoint over TLS, so it is not re-verified here.
fn email_from_id_token(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    v.get("email")?.as_str().map(str::to_string)
}

/// Google redirects here after consent. The browser's SameSite=Strict
/// session cookie is not sent on that cross-site redirect, so the one-time
/// `state` value is what proves the request belongs to the admin who started
/// it.
pub async fn callback(State(state): State<AppState>, Query(q): Query<CallbackQuery>) -> Redirect {
    match finish_connect(&state, q).await {
        Ok(()) => Redirect::to("/settings/integrations?google=connected"),
        Err(e) => {
            let msg = match e {
                AppError::BadRequest(m) | AppError::Unavailable(m) => m,
                other => {
                    tracing::warn!(?other, "google connect failed");
                    "Connecting Google Calendar failed. Check the server log.".into()
                }
            };
            Redirect::to(&format!(
                "/settings/integrations?google_error={}",
                enc(&msg)
            ))
        }
    }
}

async fn finish_connect(state: &AppState, q: CallbackQuery) -> AppResult<()> {
    if let Some(err) = q.error {
        return Err(AppError::bad(format!("Google said: {err}")));
    }
    let (code, st) = match (q.code, q.state) {
        (Some(c), Some(s)) => (c, s),
        _ => return Err(AppError::bad("Google sent back an incomplete answer.")),
    };
    let g = google(state)?.clone();
    let key = key(state)?;
    let hash = crypto::hash_token(&st);
    let user_id = state
        .db
        .call(move |conn| {
            let row: Option<(i64, String)> = conn
                .query_row(
                    "SELECT user_id, created_at FROM oauth_states WHERE state_hash = ?1",
                    [&hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            conn.execute("DELETE FROM oauth_states WHERE state_hash = ?1", [&hash])?;
            let cutoff = ts(chrono::Utc::now() - chrono::Duration::minutes(STATE_MINUTES));
            match row {
                Some((uid, at)) if at >= cutoff => {
                    let u = load_user(conn, uid)?.ok_or(AppError::Forbidden)?;
                    u.require("integrations.manage")?;
                    Ok(uid)
                }
                _ => Err(AppError::bad(
                    "That sign-in link expired. Start again from Settings.",
                )),
            }
        })
        .await?;

    let res = state
        .http
        .post(&g.token_url)
        .form(&[
            ("code", code.as_str()),
            ("client_id", g.client_id.as_str()),
            ("client_secret", g.client_secret.as_str()),
            ("redirect_uri", g.redirect_url.as_str()),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await
        .map_err(|e| AppError::internal(format!("google token request: {e}")))?;
    if !res.status().is_success() {
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        return Err(AppError::internal(format!(
            "google token exchange {status}: {body}"
        )));
    }
    let tok: TokenResponse = res
        .json()
        .await
        .map_err(|e| AppError::internal(format!("google token json: {e}")))?;
    let refresh = tok.refresh_token.ok_or_else(|| {
        AppError::bad("Google did not grant offline access. Remove the app's access in your Google account and connect again.")
    })?;
    let _ = tok.access_token;
    let email = tok
        .id_token
        .as_deref()
        .and_then(email_from_id_token)
        .unwrap_or_default();
    let encrypted = crypto::encrypt(&key, &refresh)?;
    let _turn = state.google.turn().await;
    state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            // The event ids on entries belong to one calendar. A shared one is
            // the same for every account; "primary" is each account's own.
            let last: Option<(String, String)> = tx
                .query_row(
                    "SELECT account_email, calendar_id FROM google_sync
                     UNION ALL SELECT account_email, calendar_id FROM google_last LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let same_account =
                last.as_ref().is_some_and(|(a, _)| *a == email && !email.is_empty());
            let calendar = match last {
                Some((_, cal)) if cal != "primary" || same_account => cal,
                _ => {
                    forget_events(&tx)?;
                    "primary".to_string()
                }
            };
            tx.execute(
                "INSERT INTO google_sync (id, account_email, refresh_token, calendar_id, connected_by, connected_at)
                 VALUES (1, ?1, ?2, ?5, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET refresh_token = excluded.refresh_token,
                    sync_token = CASE WHEN ?6 THEN sync_token END,
                    account_email = excluded.account_email,
                    connected_by = excluded.connected_by, connected_at = excluded.connected_at, last_error = NULL,
                    failures = 0, next_try_at = NULL",
                params![email, encrypted, user_id, now(), calendar, same_account],
            )?;
            activity::log(&tx, Some(user_id), Act::admin("google.connected", "Google Calendar", format!("Connected {email}")))?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    Ok(())
}

pub async fn disconnect(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    let _turn = state.google.turn().await;
    state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            // Entries keep their event ids: without them, connecting again
            // would put every event in the calendar a second time.
            tx.execute(
                "INSERT OR REPLACE INTO google_last (id, account_email, calendar_id)
                 SELECT 1, account_email, calendar_id FROM google_sync",
                [],
            )?;
            tx.execute("DELETE FROM google_sync WHERE id = 1", [])?;
            activity::log(
                &tx,
                Some(user.id),
                Act::admin(
                    "google.disconnected",
                    "Google Calendar",
                    "Disconnected. Events already in Google stay there.".into(),
                ),
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

/// Gives everything that is stuck a fresh start, now.
pub async fn retry(State(state): State<AppState>, user: CurrentUser) -> AppResult<Json<Value>> {
    user.require("integrations.manage")?;
    state
        .db
        .write(|conn| {
            conn.execute("DELETE FROM google_failures", [])?;
            conn.execute(
                "UPDATE google_sync SET failures = 0, next_try_at = NULL",
                [],
            )?;
            Ok(())
        })
        .await?;
    Ok(Json(run_sync(&state).await?))
}

/// For a calendar that holds none of the events sent so far: entries are
/// sent again as new ones.
fn forget_events(conn: &Connection) -> AppResult<()> {
    conn.execute(
        "UPDATE entries SET google_event_id = NULL, google_version = NULL WHERE source = 'dashboard'",
        [],
    )?;
    conn.execute("DELETE FROM google_removals", [])?;
    conn.execute("DELETE FROM google_failures", [])?;
    Ok(())
}

pub async fn sync_now(State(state): State<AppState>, user: CurrentUser) -> AppResult<Json<Value>> {
    if !(user.can("integrations.manage") || user.can("entries.create")) {
        return Err(crate::error::AppError::Forbidden);
    }
    let hour = std::time::Duration::from_secs(3600);
    let key = format!("google-sync:{}", user.id);
    if !state.ingest_limiter.allow(&key, SYNCS_PER_HOUR, hour) {
        return Err(AppError::TooManyRequests);
    }
    let summary = run_sync(&state).await?;
    Ok(Json(summary))
}

// ---------- the sync itself ----------

struct Conn {
    refresh_token: String,
    calendar_id: String,
    sync_token: Option<String>,
}

async fn access_token(state: &AppState, g: &GoogleConfig, refresh: &str) -> AppResult<String> {
    let res = state
        .http
        .post(&g.token_url)
        .form(&[
            ("client_id", g.client_id.as_str()),
            ("client_secret", g.client_secret.as_str()),
            ("refresh_token", refresh),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await
        .map_err(|e| AppError::Unavailable(format!("Couldn't reach Google: {e}")))?;
    let status = res.status();
    if status.is_server_error() || status == 429 {
        return Err(AppError::Unavailable(format!(
            "Google can't sign us in right now ({status})."
        )));
    }
    if !status.is_success() {
        return Err(AppError::Unavailable(
            "Google refused the saved sign-in. An admin needs to reconnect Google Calendar.".into(),
        ));
    }
    let tok: TokenResponse = res
        .json()
        .await
        .map_err(|e| AppError::internal(format!("token json: {e}")))?;
    Ok(tok.access_token)
}

struct PushRow {
    id: i64,
    kind: String,
    title: String,
    body: String,
    date_start: String,
    date_end: Option<String>,
    all_day: bool,
    status: String,
    visibility: Visibility,
    archived: bool,
    google_event_id: Option<String>,
    location: String,
    created_at: String,
    version: i64,
}

fn next_date(d: &str) -> String {
    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
        .map(|d| {
            (d + chrono::Duration::days(1))
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_else(|_| d.to_string())
}

pub fn event_body(p: &PushRowView<'_>) -> Value {
    let (start, end) = if p.all_day || p.kind == "milestone" {
        let s: String = p.date_start.chars().take(10).collect();
        let e = p
            .date_end
            .map(|d| d.chars().take(10).collect::<String>())
            .unwrap_or_else(|| s.clone());
        (json!({ "date": s }), json!({ "date": next_date(&e) }))
    } else {
        let end = p.date_end.map(str::to_string).unwrap_or_else(|| {
            chrono::DateTime::parse_from_rfc3339(p.date_start)
                .map(|d| ts((d + chrono::Duration::hours(1)).with_timezone(&chrono::Utc)))
                .unwrap_or_else(|_| p.date_start.to_string())
        });
        (
            json!({ "dateTime": p.date_start }),
            json!({ "dateTime": end }),
        )
    };
    let summary = if p.kind == "milestone" {
        format!("Milestone: {}", p.title)
    } else {
        p.title.to_string()
    };
    let mut desc: String = p.body.chars().take(6000).collect();
    if !desc.is_empty() {
        desc.push_str("\n\n");
    }
    desc.push_str("From the studio dashboard.");
    json!({
        // A change alone doesn't bring back an event someone deleted in Google:
        // it says yes, and the event stays cancelled.
        "status": "confirmed",
        "summary": summary,
        "description": desc,
        "location": p.location,
        "start": start,
        "end": end,
        "extendedProperties": { "private": { ENTRY_KEY: p.id.to_string() } },
    })
}

impl PushRow {
    fn should_exist(&self) -> bool {
        self.visibility == Visibility::Studio && !self.archived && self.status != "cancelled"
    }
}

pub struct PushRowView<'a> {
    pub id: i64,
    pub kind: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub date_start: &'a str,
    pub date_end: Option<&'a str>,
    pub all_day: bool,
    pub location: &'a str,
}

fn load_push_rows(conn: &Connection) -> AppResult<Vec<PushRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, kind, title, body, date_start, date_end, all_day, status, visibility, archived_at IS NOT NULL,
                google_event_id, json_extract(data, '$.location'), version, created_at
         FROM entries
         WHERE source = 'dashboard' AND kind IN ('meeting', 'event', 'milestone') AND date_start IS NOT NULL
           AND (google_event_id IS NOT NULL OR (visibility = 'studio' AND archived_at IS NULL AND status != 'cancelled'))
           AND (google_version IS NULL OR google_version != version
                OR (google_event_id IS NOT NULL AND (visibility != 'studio' OR archived_at IS NOT NULL OR status = 'cancelled')))
           AND {}
         ORDER BY id LIMIT 500",
        queue::may_go("entry", "entries.id", "entries.version")
    ))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(PushRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                title: r.get(2)?,
                body: r.get(3)?,
                date_start: r.get(4)?,
                date_end: r.get(5)?,
                all_day: r.get(6)?,
                status: r.get(7)?,
                visibility: r.get(8)?,
                archived: r.get(9)?,
                google_event_id: r.get(10)?,
                location: r.get::<_, Option<String>>(11)?.unwrap_or_default(),
                version: r.get(12)?,
                created_at: r.get(13)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[derive(Default, serde::Serialize)]
struct Summary {
    pushed: usize,
    removed: usize,
    pulled: usize,
    pull_removed: usize,
    /// Didn't go this time, and those of them that wait for a person now.
    failed: usize,
    parked: usize,
}

/// Syncs once, or waits for the sync that is about to start. It runs on when
/// the request that asked for it is cut off.
pub async fn run_sync(state: &AppState) -> AppResult<Value> {
    let (mut answer, joined) = {
        let mut next = state.google.next.lock().unwrap_or_else(|p| p.into_inner());
        match &*next {
            Some(answer) => (answer.clone(), true),
            None => {
                let (tell, answer) = watch::channel(None);
                *next = Some(answer.clone());
                let state = state.clone();
                tokio::spawn(async move { tell.send(Some(sync(&state).await)) });
                (answer, false)
            }
        }
    };
    let done = answer.wait_for(Option::is_some).await;
    let done = done.map_err(|_| AppError::internal("the sync broke off"))?;
    let mut done = done.clone().unwrap_or(Err(AppError::Busy))?;
    if joined {
        done["joined"] = json!(true);
    }
    Ok(done)
}

async fn sync(state: &AppState) -> AppResult<Value> {
    let _turn = state.google.lock.lock().await;
    // From here on what someone changes may be missed, so they need another.
    *state.google.next.lock().unwrap_or_else(|p| p.into_inner()) = None;
    let g = google(state)?.clone();
    let key = key(state)?;
    let conn_row = state
        .db
        .read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT refresh_token, calendar_id, sync_token FROM google_sync WHERE id = 1",
                    [],
                    |r| {
                        Ok(Conn {
                            refresh_token: r.get(0)?,
                            calendar_id: r.get(1)?,
                            sync_token: r.get(2)?,
                        })
                    },
                )
                .optional()?)
        })
        .await?
        .ok_or_else(|| AppError::bad("Google Calendar is not connected."))?;

    let mut s = Summary::default();
    let result = sync_inner(state, &g, &key, conn_row, &mut s).await;
    let (err, wait) = match &result {
        Ok(()) => (None, None),
        Err(Fail::Wrong(m) | Fail::Trouble(m) | Fail::Unsure(m)) => (Some(m.clone()), None),
        Err(Fail::Stop(AppError::Unavailable(m) | AppError::BadRequest(m), wait)) => {
            (Some(m.clone()), *wait)
        }
        Err(Fail::Stop(e, wait)) => (Some(format!("{e:?}")), *wait),
    };
    let detail = format!(
        "{} sent, {} removed from Google, {} received, {} cancelled in Google",
        s.pushed, s.removed, s.pulled, s.pull_removed
    );
    let changed = s.pushed + s.removed + s.pulled + s.pull_removed > 0;
    state
        .db
        .write(move |conn| {
            let failures: i64 = match &err {
                None => 0,
                Some(_) => conn
                    .query_row("SELECT failures + 1 FROM google_sync WHERE id = 1", [], |r| {
                        r.get(0)
                    })
                    .optional()?
                    .unwrap_or(1),
            };
            // The later of our own wait and the one Google asked for.
            let next = err.as_ref().map(|_| {
                let asked = ts(chrono::Utc::now()
                    + chrono::Duration::seconds(wait.unwrap_or(0).clamp(0, 86_400)));
                queue::next_try(failures).max(asked)
            });
            conn.execute(
                "UPDATE google_sync SET last_sync_at = ?1, last_error = ?2, failures = ?3, next_try_at = ?4
                 WHERE id = 1",
                params![now(), err, failures, next],
            )?;
            if changed {
                activity::log(
                    conn,
                    None,
                    Act {
                        action: "google.sync",
                        entry_id: None,
                        entry_kind: None,
                        entry_title: "Google Calendar",
                        visibility: "studio",
                        team_id: None,
                        detail,
                    },
                )?;
            }
            Ok(())
        })
        .await?;
    match result {
        Ok(()) => Ok(json!(s)),
        Err(Fail::Stop(e, _)) => Err(e),
        Err(Fail::Wrong(m) | Fail::Trouble(m) | Fail::Unsure(m)) => Err(AppError::Unavailable(m)),
    }
}

fn no_calendar() -> AppError {
    AppError::Unavailable("Google doesn't show this calendar to the connected account.".into())
}

/// Google says "not found" for an event that is gone, and for every event of
/// a calendar this account can't see just now. `Ok` if it does see it.
async fn sees_calendar(state: &AppState, events_url: &str, token: &str) -> Result<(), Fail> {
    let res = state
        .http
        .get(events_url)
        .query(&[("maxResults", "1")])
        .bearer_auth(token)
        .send()
        .await
        .map_err(queue::unanswered)?;
    if res.status().is_success() {
        return Ok(());
    }
    Err(match queue::refused("a look at the calendar", res).await {
        Fail::Wrong(_) => Fail::Stop(no_calendar(), None),
        other => other,
    })
}

/// Deletes one event. One that is already gone counts as deleted.
async fn delete_event(
    state: &AppState,
    events_url: &str,
    token: &str,
    gid: &str,
) -> Result<(), Fail> {
    let delete = async || {
        let url = format!("{events_url}/{}", enc(gid));
        let req = state.http.delete(url).bearer_auth(token);
        let res = req.send().await.map_err(queue::unanswered)?;
        match res.status().as_u16() {
            200..=299 | 410 => Ok(true),
            404 => Ok(false),
            _ => Err(queue::refused("a delete", res).await),
        }
    };
    if !delete().await? {
        sees_calendar(state, events_url, token).await?;
        // Once more: the calendar may have come back between the two.
        delete().await?;
    }
    Ok(())
}

/// An id for a new event, in the letters Google allows. We choose it and
/// write it down before sending, so an event whose answer never came is
/// found again and not made twice.
fn new_event_id() -> String {
    let mut b = [0u8; 16];
    crypto::fill_random(&mut b);
    hex::encode(b)
}

/// Notes which event an entry is about to become. `false` when the entry
/// has gone or changed hands since it was read. The event it was before is
/// removed with the next sync, should it still be there after all: nothing
/// else would know of it any more.
async fn claim_event(state: &AppState, row: &PushRow, gid: &str) -> AppResult<bool> {
    let (id, created, old, gid) = (
        row.id,
        row.created_at.clone(),
        row.google_event_id.clone(),
        gid.to_string(),
    );
    state
        .db
        .call(move |conn| {
            let tx = conn.transaction()?;
            let n = tx.execute(
                "UPDATE entries SET google_event_id = ?1, google_version = NULL
                 WHERE id = ?2 AND created_at = ?3 AND google_event_id IS ?4",
                params![gid, id, created, old],
            )?;
            if n > 0 {
                tx.execute(
                    "INSERT OR IGNORE INTO google_removals (event_id) SELECT ?1 WHERE ?1 IS NOT NULL",
                    [old],
                )?;
            }
            tx.commit()?;
            Ok(n > 0)
        })
        .await
}

/// Makes Google match one entry. Returns the id of its event, if it has one.
async fn push(
    state: &AppState,
    events_url: &str,
    token: &str,
    row: &PushRow,
    summary: &mut Summary,
) -> Result<Option<String>, Fail> {
    if !row.should_exist() {
        if let Some(gid) = &row.google_event_id {
            delete_event(state, events_url, token, gid).await?;
            summary.removed += 1;
        }
        return Ok(None);
    }
    let mut body = event_body(&PushRowView {
        id: row.id,
        kind: &row.kind,
        title: &row.title,
        body: &row.body,
        date_start: &row.date_start,
        date_end: row.date_end.as_deref(),
        all_day: row.all_day,
        location: &row.location,
    });
    let patch = async |gid: &str, body: &Value| {
        let url = format!("{events_url}/{}", enc(gid));
        let req = state.http.patch(url).bearer_auth(token).json(body);
        let res = req.send().await.map_err(queue::unanswered)?;
        match res.status().as_u16() {
            200..=299 => Ok(true),
            404 | 410 => Ok(false),
            _ => Err(queue::refused("an update", res).await),
        }
    };
    if let Some(gid) = &row.google_event_id {
        if patch(gid, &body).await? {
            summary.pushed += 1;
            return Ok(Some(gid.clone()));
        }
        sees_calendar(state, events_url, token).await?;
    }
    // New, or deleted in Google. A deleted event's id can't be used again.
    let gid = new_event_id();
    if !claim_event(state, row, &gid).await? {
        return Ok(None);
    }
    body["id"] = json!(gid);
    let req = state.http.post(events_url).bearer_auth(token).json(&body);
    let res = req.send().await.map_err(queue::unanswered)?;
    match res.status().as_u16() {
        200..=299 => {}
        // About the calendar, not this event: nothing new can go out.
        s @ (403 | 404) => {
            let e = match queue::refused("a new event", res).await {
                Fail::Wrong(m) | Fail::Unsure(m) if s == 403 => AppError::Unavailable(m),
                Fail::Wrong(_) => no_calendar(),
                stop => return Err(stop),
            };
            return Err(Fail::Stop(e, None));
        }
        _ => return Err(queue::refused("a new event", res).await),
    }
    summary.pushed += 1;
    Ok(Some(gid))
}

/// One thing that didn't go.
struct Item {
    kind: &'static str,
    id: String,
    version: i64,
    /// It has to leave Google. That is tried for ever: parked, it could stay
    /// readable there for good.
    leaves: bool,
}

/// Writes a failure down. `Err` when the whole sync has to stop.
async fn put_back(
    state: &AppState,
    item: Item,
    fail: Fail,
    summary: &mut Summary,
    trouble: &mut usize,
) -> Result<(), Fail> {
    let unsure = matches!(fail, Fail::Unsure(_));
    let (error, wrong) = match fail {
        Fail::Wrong(e) => (e, true),
        Fail::Trouble(e) | Fail::Unsure(e) => (e, false),
        stop => return Err(stop),
    };
    tracing::warn!(item.kind, item.id, %error, "Google didn't take an item");
    *trouble = if wrong { 0 } else { *trouble + 1 };
    let said = error.clone();
    let parked = state
        .db
        .call(move |conn| {
            let wrong = wrong && !item.leaves;
            queue::failed(conn, item.kind, &item.id, item.version, &said, wrong)
        })
        .await?;
    summary.failed += 1;
    summary.parked += usize::from(parked);
    if unsure || *trouble >= queue::TROUBLE_IN_A_ROW {
        return Err(Fail::Stop(AppError::Unavailable(error), None));
    }
    Ok(())
}

async fn sync_inner(
    state: &AppState,
    g: &GoogleConfig,
    key: &[u8; 32],
    c: Conn,
    summary: &mut Summary,
) -> Result<(), Fail> {
    let refresh = crypto::decrypt(key, &c.refresh_token)?;
    let token = access_token(state, g, &refresh).await?;
    let events_url = format!("{}/calendars/{}/events", g.api_base, enc(&c.calendar_id));
    let mut trouble = 0;

    // Events of entries that were deleted permanently.
    let gone: Vec<String> = state
        .db
        .read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT event_id FROM google_removals WHERE {} LIMIT 500",
                queue::may_go("removal", "event_id", "0")
            ))?;
            Ok(stmt
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?)
        })
        .await?;
    for gid in gone {
        if state.google.wanted() {
            return Ok(());
        }
        if let Err(fail) = delete_event(state, &events_url, &token, &gid).await {
            let item = Item {
                kind: "removal",
                id: gid,
                version: 0,
                leaves: true,
            };
            put_back(state, item, fail, summary, &mut trouble).await?;
            continue;
        }
        trouble = 0;
        summary.removed += 1;
        state
            .db
            .write(move |conn| {
                conn.execute("DELETE FROM google_removals WHERE event_id = ?1", [&gid])?;
                queue::went(conn, "removal", &gid)
            })
            .await?;
    }

    // Push.
    let rows = state.db.read(load_push_rows).await?;
    for row in rows {
        if state.google.wanted() {
            return Ok(()); // the rest goes out next time
        }
        let event = match push(state, &events_url, &token, &row, summary).await {
            Ok(event) => event,
            Err(fail) => {
                let item = Item {
                    kind: "entry",
                    id: row.id.to_string(),
                    version: row.version,
                    leaves: !row.should_exist(),
                };
                put_back(state, item, fail, summary, &mut trouble).await?;
                continue;
            }
        };
        trouble = 0;
        state
            .db
            .write(move |conn| {
                // The version that was sent: an edit made while Google
                // answered is newer, and goes out next time.
                let n = conn.execute(
                    "UPDATE entries SET google_event_id = ?1, google_version = ?2 WHERE id = ?3 AND created_at = ?4",
                    params![event, row.version, row.id, row.created_at],
                )?;
                if n == 0 {
                    // Deleted permanently while Google answered.
                    conn.execute(
                        "INSERT OR IGNORE INTO google_removals (event_id) SELECT ?1 WHERE ?1 IS NOT NULL",
                        [event],
                    )?;
                    return Ok(());
                }
                queue::went(conn, "entry", &row.id.to_string())
            })
            .await?;
    }

    // Pull.
    let mut sync_token = c.sync_token.clone();
    let mut page_token: Option<String> = None;
    let mut next_sync: Option<String> = None;
    for _ in 0..MAX_PAGES {
        if state.google.wanted() {
            return Ok(()); // the next sync starts at the first page again
        }
        let mut req = state
            .http
            .get(&events_url)
            .bearer_auth(&token)
            .query(&[("singleEvents", "true"), ("maxResults", "250")]);
        if let Some(st) = &sync_token {
            req = req.query(&[("syncToken", st.as_str())]);
        } else {
            let min = ts(chrono::Utc::now() - chrono::Duration::days(INITIAL_PULL_DAYS));
            req = req.query(&[("timeMin", min.as_str()), ("showDeleted", "true")]);
        }
        if let Some(pt) = &page_token {
            req = req.query(&[("pageToken", pt.as_str())]);
        }
        let res = req.send().await.map_err(queue::unanswered)?;
        if res.status().as_u16() == 410 {
            // Sync token expired: start over from a full listing.
            sync_token = None;
            page_token = None;
            continue;
        }
        if !res.status().is_success() {
            return Err(queue::refused("listing events", res).await);
        }
        let page: Value = res
            .json()
            .await
            .map_err(|e| AppError::internal(format!("list json: {e}")))?;
        let items = page["items"].as_array().cloned().unwrap_or_default();
        let (added, removed) = state
            .db
            .call(move |conn| apply_pulled(conn, &items))
            .await?;
        summary.pulled += added;
        summary.pull_removed += removed;
        page_token = page["nextPageToken"].as_str().map(str::to_string);
        if page_token.is_none() {
            next_sync = page["nextSyncToken"].as_str().map(str::to_string);
            break;
        }
    }
    if let Some(ns) = next_sync {
        state
            .db
            .call(move |conn| {
                conn.execute("UPDATE google_sync SET sync_token = ?1 WHERE id = 1", [ns])?;
                Ok(())
            })
            .await?;
    }
    Ok(())
}

/// Upserts events that started in Google. Returns (added or updated, removed).
pub fn apply_pulled(conn: &mut Connection, items: &[Value]) -> AppResult<(usize, usize)> {
    let tx = conn.transaction()?;
    let (mut added, mut removed) = (0, 0);
    let n = now();
    for ev in items {
        if ev["extendedProperties"]["private"][ENTRY_KEY].is_string() {
            continue; // one of ours
        }
        let Some(gid) = ev["id"].as_str() else {
            continue;
        };
        let ext = format!("google:{gid}");
        if ev["status"].as_str() == Some("cancelled") {
            removed += tx.execute(
                "UPDATE entries SET archived_at = ?1, updated_at = ?1 WHERE external_id = ?2 AND archived_at IS NULL",
                params![n, ext],
            )?;
            continue;
        }
        let (start, end, all_day) = match (
            ev["start"]["date"].as_str(),
            ev["start"]["dateTime"].as_str(),
        ) {
            (Some(d), _) => {
                // Google all-day end dates are exclusive.
                let end = ev["end"]["date"].as_str().and_then(|e| {
                    chrono::NaiveDate::parse_from_str(e, "%Y-%m-%d")
                        .ok()
                        .map(|x| {
                            (x - chrono::Duration::days(1))
                                .format("%Y-%m-%d")
                                .to_string()
                        })
                });
                (d.to_string(), end.filter(|e| e.as_str() > d), true)
            }
            (None, Some(dt)) => {
                let s = crate::routes::entries::clean_date(dt, false)
                    .unwrap_or_else(|_| dt.to_string());
                let e = ev["end"]["dateTime"]
                    .as_str()
                    .and_then(|x| crate::routes::entries::clean_date(x, false).ok());
                (s, e, false)
            }
            _ => continue,
        };
        let title: String = ev["summary"]
            .as_str()
            .unwrap_or("(No title)")
            .chars()
            .take(200)
            .collect();
        let body: String = ev["description"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(20_000)
            .collect();
        let location: String = ev["location"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(200)
            .collect();
        let link = ev["hangoutLink"]
            .as_str()
            .and_then(|l| crate::routes::entries::clean_url(l).ok())
            .unwrap_or_default();
        let data = json!({ "location": location, "link": link, "attendees": [], "action_items": [], "outcome": "" });
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM entries WHERE external_id = ?1",
                [&ext],
                |r| r.get(0),
            )
            .optional()?;
        match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE entries SET title = ?1, body = ?2, date_start = ?3, date_end = ?4, all_day = ?5, data = ?6,
                        archived_at = NULL, updated_at = ?7, updated_by = NULL WHERE id = ?8",
                    params![title, body, start, end, all_day, data.to_string(), n, id],
                )?;
            }
            None => {
                tx.execute(
                    &format!("INSERT INTO entries (id, kind, title, body, date_start, date_end, all_day, status, visibility, data,
                        source, external_id, created_at, updated_at)
                     VALUES ({NEXT_ENTRY}, 'event', ?1, ?2, ?3, ?4, ?5, 'scheduled', 'studio', ?6, 'google', ?7, ?8, ?8)"),
                    params![title, body, start, end, all_day, data.to_string(), ext, n],
                )?;
            }
        }
        added += 1;
    }
    tx.commit()?;
    Ok((added, removed))
}

/// Whether a scheduled sync may start: Google is connected, and the wait
/// after a failure is over.
pub async fn is_due(state: &AppState) -> AppResult<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM google_sync
               WHERE next_try_at IS NULL OR next_try_at <= ?1)";
    let due = |c: &Connection| Ok(c.query_row(sql, [now()], |r| r.get(0))?);
    state.db.read(due).await
}

/// Background loop: sync every `GOOGLE_SYNC_MINUTES` while connected.
pub async fn background(state: AppState) {
    let Some(g) = state.config.google.clone() else {
        return;
    };
    if g.sync_minutes == 0 {
        return;
    }
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(g.sync_minutes * 60));
    tick.tick().await;
    loop {
        tokio::select! {
            () = state.stopping.wait() => return,
            _ = tick.tick() => {}
        }
        let done = match is_due(&state).await {
            Ok(true) => run_sync(&state).await.map(|_| ()),
            other => other.map(|_| ()),
        };
        if let Err(e) = done {
            state
                .watch
                .worker_failed("the scheduled Google Calendar sync", e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_body_all_day_end_is_exclusive() {
        let v = event_body(&PushRowView {
            id: 5,
            kind: "event",
            title: "Jam",
            body: "",
            date_start: "2026-03-14",
            date_end: Some("2026-03-15"),
            all_day: true,
            location: "",
        });
        assert_eq!(v["start"]["date"], "2026-03-14");
        assert_eq!(v["end"]["date"], "2026-03-16");
        assert_eq!(v["extendedProperties"]["private"][ENTRY_KEY], "5");
    }

    #[test]
    fn event_body_timed_defaults_to_an_hour() {
        let v = event_body(&PushRowView {
            id: 1,
            kind: "meeting",
            title: "Standup",
            body: "x",
            date_start: "2026-03-14T15:00:00Z",
            date_end: None,
            all_day: false,
            location: "Discord",
        });
        assert_eq!(v["end"]["dateTime"], "2026-03-14T16:00:00Z");
        assert_eq!(v["location"], "Discord");
    }

    #[test]
    fn id_token_email() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"email":"cal@studio.example"}"#);
        assert_eq!(
            email_from_id_token(&format!("h.{payload}.s")).as_deref(),
            Some("cal@studio.example")
        );
        assert_eq!(email_from_id_token("garbage"), None);
    }
}
