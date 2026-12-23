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

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::{CurrentUser, load_user};
use crate::config::GoogleConfig;
use crate::crypto;
use crate::db::{now, ts};
use crate::error::{AppError, AppResult};
use crate::model::Visibility;

const SCOPES: &str = "openid email https://www.googleapis.com/auth/calendar.events";
const STATE_MINUTES: i64 = 10;
const INITIAL_PULL_DAYS: i64 = 30;
const MAX_PAGES: usize = 20;
const ENTRY_KEY: &str = "roma_entry_id";

/// Syncing, connecting and disconnecting take turns: two syncs at once would
/// each create the same event. A sync can last minutes, and requests are cut
/// off after 30 seconds, so it stops early for whoever waits.
#[derive(Default)]
pub struct Turns {
    lock: tokio::sync::Mutex<()>,
    waiting: AtomicUsize,
}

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
    let row = state
        .db
        .call(|conn| {
            Ok(conn
                .query_row(
                    "SELECT account_email, calendar_id, last_sync_at, last_error, connected_at FROM google_sync WHERE id = 1",
                    [],
                    |r| {
                        Ok(json!({
                            "account_email": r.get::<_, String>(0)?,
                            "calendar_id": r.get::<_, String>(1)?,
                            "last_sync_at": r.get::<_, Option<String>>(2)?,
                            "last_error": r.get::<_, Option<String>>(3)?,
                            "connected_at": r.get::<_, String>(4)?,
                        }))
                    },
                )
                .optional()?)
        })
        .await?;
    let mut out = json!({ "configured": configured, "connected": row.is_some() });
    if let Some(r) = row {
        let obj = out.as_object_mut().unwrap();
        obj.insert("calendar_id".into(), r["calendar_id"].clone());
        obj.insert("last_sync_at".into(), r["last_sync_at"].clone());
        if user.can("integrations.manage") {
            for k in ["account_email", "last_error", "connected_at"] {
                obj.insert(k.into(), r[k].clone());
            }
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
        .call(move |conn| {
            let n = conn.execute(
                "UPDATE google_sync SET calendar_id = ?1, sync_token = NULL WHERE id = 1 AND calendar_id != ?1",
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
                    connected_by = excluded.connected_by, connected_at = excluded.connected_at, last_error = NULL",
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

/// For a calendar that holds none of the events sent so far: entries are
/// sent again as new ones.
fn forget_events(conn: &Connection) -> AppResult<()> {
    conn.execute(
        "UPDATE entries SET google_event_id = NULL, google_synced_at = NULL WHERE source = 'dashboard'",
        [],
    )?;
    conn.execute("DELETE FROM google_removals", [])?;
    Ok(())
}

pub async fn sync_now(State(state): State<AppState>, user: CurrentUser) -> AppResult<Json<Value>> {
    if !(user.can("integrations.manage") || user.can("entries.create")) {
        return Err(crate::error::AppError::Forbidden);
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
    if !res.status().is_success() {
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
    updated_at: String,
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
        "summary": summary,
        "description": desc,
        "location": p.location,
        "start": start,
        "end": end,
        "extendedProperties": { "private": { ENTRY_KEY: p.id.to_string() } },
    })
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
    let mut stmt = conn.prepare(
        "SELECT id, kind, title, body, date_start, date_end, all_day, status, visibility, archived_at IS NOT NULL,
                google_event_id, json_extract(data, '$.location'), updated_at, created_at
         FROM entries
         WHERE source = 'dashboard' AND kind IN ('meeting', 'event', 'milestone') AND date_start IS NOT NULL
           AND (google_event_id IS NOT NULL OR (visibility = 'studio' AND archived_at IS NULL AND status != 'cancelled'))
           AND (google_synced_at IS NULL OR updated_at > google_synced_at
                OR (google_event_id IS NOT NULL AND (visibility != 'studio' OR archived_at IS NOT NULL OR status = 'cancelled')))
         LIMIT 500",
    )?;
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
                updated_at: r.get(12)?,
                created_at: r.get(13)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[derive(Default, serde::Serialize)]
pub struct Summary {
    pushed: usize,
    removed: usize,
    pulled: usize,
    pull_removed: usize,
}

/// Syncs once. It runs on when the request that asked for it is cut off: an
/// event that Google has and the database doesn't know would be sent again.
pub async fn run_sync(state: &AppState) -> AppResult<Value> {
    let state = state.clone();
    tokio::spawn(async move { sync(&state).await })
        .await
        .map_err(|e| AppError::internal(format!("google sync: {e}")))?
}

async fn sync(state: &AppState) -> AppResult<Value> {
    let g = google(state)?.clone();
    let key = key(state)?;
    let _turn = state.google.lock.lock().await;
    let conn_row = state
        .db
        .call(|conn| {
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

    let result = sync_inner(state, &g, &key, conn_row).await;
    let (err, summary) = match &result {
        Ok(s) => (None, Some(s)),
        Err(AppError::Unavailable(m)) | Err(AppError::BadRequest(m)) => (Some(m.clone()), None),
        Err(e) => (Some(format!("{e:?}")), None),
    };
    let detail = summary
        .map(|s| {
            format!(
                "{} sent, {} removed from Google, {} received, {} cancelled in Google",
                s.pushed, s.removed, s.pulled, s.pull_removed
            )
        })
        .unwrap_or_default();
    let changed = summary.is_some_and(|s| s.pushed + s.removed + s.pulled + s.pull_removed > 0);
    state
        .db
        .call(move |conn| {
            conn.execute(
                "UPDATE google_sync SET last_sync_at = ?1, last_error = ?2 WHERE id = 1",
                params![now(), err],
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
    result.map(|s| json!(s))
}

/// Deletes one event. One that is already gone counts as deleted.
async fn delete_event(state: &AppState, events_url: &str, token: &str, gid: &str) -> AppResult<()> {
    let res = state
        .http
        .delete(format!("{events_url}/{}", enc(gid)))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| AppError::Unavailable(format!("Couldn't reach Google: {e}")))?;
    let status = res.status();
    if status.is_success() || status.as_u16() == 410 {
        return Ok(());
    }
    if status.as_u16() == 404 {
        // The event is gone, or this account can't see the calendar at all.
        let calendar = state
            .http
            .get(events_url)
            .query(&[("maxResults", "1")])
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| AppError::Unavailable(format!("Couldn't reach Google: {e}")))?;
        if calendar.status().is_success() {
            return Ok(());
        }
        return Err(AppError::Unavailable(
            "Google doesn't show this calendar to the connected account.".into(),
        ));
    }
    Err(AppError::Unavailable(format!(
        "Google rejected a delete ({status})."
    )))
}

async fn sync_inner(
    state: &AppState,
    g: &GoogleConfig,
    key: &[u8; 32],
    c: Conn,
) -> AppResult<Summary> {
    let refresh = crypto::decrypt(key, &c.refresh_token)?;
    let token = access_token(state, g, &refresh).await?;
    let events_url = format!("{}/calendars/{}/events", g.api_base, enc(&c.calendar_id));
    let mut summary = Summary::default();

    // Events of entries that were deleted permanently.
    let gone: Vec<String> = state
        .db
        .call(|conn| {
            let mut stmt = conn.prepare("SELECT event_id FROM google_removals LIMIT 500")?;
            Ok(stmt
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?)
        })
        .await?;
    for gid in gone {
        if state.google.wanted() {
            return Ok(summary);
        }
        delete_event(state, &events_url, &token, &gid).await?;
        summary.removed += 1;
        state
            .db
            .call(move |conn| {
                conn.execute("DELETE FROM google_removals WHERE event_id = ?1", [gid])?;
                Ok(())
            })
            .await?;
    }

    // Push.
    let rows = state.db.call(|conn| load_push_rows(conn)).await?;
    for row in rows {
        if state.google.wanted() {
            return Ok(summary); // the rest goes out next time
        }
        let should_exist =
            row.visibility == Visibility::Studio && !row.archived && row.status != "cancelled";
        let synced_id: Option<String> = if !should_exist {
            if let Some(gid) = &row.google_event_id {
                delete_event(state, &events_url, &token, gid).await?;
                summary.removed += 1;
            }
            None
        } else {
            let body = event_body(&PushRowView {
                id: row.id,
                kind: &row.kind,
                title: &row.title,
                body: &row.body,
                date_start: &row.date_start,
                date_end: row.date_end.as_deref(),
                all_day: row.all_day,
                location: &row.location,
            });
            let mut created = None;
            if let Some(gid) = &row.google_event_id {
                let res = state
                    .http
                    .patch(format!("{events_url}/{}", enc(gid)))
                    .bearer_auth(&token)
                    .json(&body)
                    .send()
                    .await
                    .map_err(|e| AppError::Unavailable(format!("Couldn't reach Google: {e}")))?;
                match res.status().as_u16() {
                    200..=299 => created = Some(gid.clone()),
                    404 | 410 => {} // deleted in Google: create it again below
                    s => {
                        return Err(AppError::Unavailable(format!(
                            "Google rejected an update ({s})."
                        )));
                    }
                }
            }
            if created.is_none() {
                let res = state
                    .http
                    .post(&events_url)
                    .bearer_auth(&token)
                    .json(&body)
                    .send()
                    .await
                    .map_err(|e| AppError::Unavailable(format!("Couldn't reach Google: {e}")))?;
                if !res.status().is_success() {
                    return Err(AppError::Unavailable(format!(
                        "Google rejected a new event ({}).",
                        res.status()
                    )));
                }
                let v: Value = res
                    .json()
                    .await
                    .map_err(|e| AppError::internal(format!("insert json: {e}")))?;
                created = v["id"].as_str().map(str::to_string);
            }
            summary.pushed += 1;
            created
        };
        let (id, created, version) = (row.id, row.created_at, row.updated_at);
        state
            .db
            .call(move |conn| {
                // The version that was sent, not the time: an edit made while
                // Google answered is newer, and goes out next time.
                let n = conn.execute(
                    "UPDATE entries SET google_event_id = ?1, google_synced_at = ?2 WHERE id = ?3 AND created_at = ?4",
                    params![synced_id, version, id, created],
                )?;
                if n == 0 {
                    // Deleted permanently while Google answered. A new entry
                    // can already have its number.
                    conn.execute(
                        "INSERT OR IGNORE INTO google_removals (event_id) SELECT ?1 WHERE ?1 IS NOT NULL",
                        [synced_id],
                    )?;
                }
                Ok(())
            })
            .await?;
    }

    // Pull.
    let mut sync_token = c.sync_token.clone();
    let mut page_token: Option<String> = None;
    let mut next_sync: Option<String> = None;
    for _ in 0..MAX_PAGES {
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
        let res = req
            .send()
            .await
            .map_err(|e| AppError::Unavailable(format!("Couldn't reach Google: {e}")))?;
        if res.status().as_u16() == 410 {
            // Sync token expired: start over from a full listing.
            sync_token = None;
            page_token = None;
            continue;
        }
        if !res.status().is_success() {
            return Err(AppError::Unavailable(format!(
                "Google refused to list events ({}).",
                res.status()
            )));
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
    Ok(summary)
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
                    "INSERT INTO entries (kind, title, body, date_start, date_end, all_day, status, visibility, data,
                        source, external_id, created_at, updated_at)
                     VALUES ('event', ?1, ?2, ?3, ?4, ?5, 'scheduled', 'studio', ?6, 'google', ?7, ?8, ?8)",
                    params![title, body, start, end, all_day, data.to_string(), ext, n],
                )?;
            }
        }
        added += 1;
    }
    tx.commit()?;
    Ok((added, removed))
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
        let connected = state
            .db
            .call(|c| {
                Ok(
                    c.query_row("SELECT EXISTS(SELECT 1 FROM google_sync)", [], |r| {
                        r.get::<_, bool>(0)
                    })?,
                )
            })
            .await
            .unwrap_or(false);
        if connected && let Err(e) = run_sync(&state).await {
            tracing::warn!(?e, "scheduled Google Calendar sync failed");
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
