//! A private iCalendar feed per person, so the studio calendar shows up in
//! any calendar app. The link is a secret: anyone holding it can read the
//! entries that person can see, so it can be rotated or turned off.

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::{CurrentUser, load_user, visitor_network};
use crate::crypto;
use crate::db::now;
use crate::error::AppResult;
use crate::routes::entries::{ListQuery, load_entry, query_entries};

fn feed_url(state: &AppState, token: &str) -> String {
    format!("{}/feed/{token}.ics", state.config.public_origin)
}

pub async fn feed_status(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Value>> {
    state
        .db
        .read(move |conn| {
            let has: bool = conn.query_row(
                "SELECT calendar_token_hash IS NOT NULL FROM users WHERE id = ?1",
                [user.id],
                |r| r.get(0),
            )?;
            Ok(Json(json!({ "enabled": has })))
        })
        .await
}

/// Creates or replaces the feed link. The old link stops working.
pub async fn rotate_feed(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Value>> {
    let token = crypto::random_token();
    let hash = crypto::hash_token(&token);
    state
        .db
        .write(move |conn| {
            conn.execute(
                "UPDATE users SET calendar_token_hash = ?1 WHERE id = ?2",
                params![hash, user.id],
            )?;
            let row = Act::admin("access.feed_made", &user.name, String::new());
            activity::log(conn, Some(user.id), row)
        })
        .await?;
    Ok(Json(
        json!({ "enabled": true, "url": feed_url(&state, &token) }),
    ))
}

pub async fn delete_feed(
    State(state): State<AppState>,
    user: CurrentUser,
) -> AppResult<Json<Value>> {
    state
        .db
        .write(move |conn| {
            let had_one = conn.execute(
                "UPDATE users SET calendar_token_hash = NULL WHERE id = ?1 AND calendar_token_hash IS NOT NULL",
                [user.id],
            )?;
            if had_one > 0 {
                let row = Act::admin("access.feed_ended", &user.name, String::new());
                activity::log(conn, Some(user.id), row)?;
            }
            Ok(Json(json!({ "enabled": false })))
        })
        .await
}

fn host(state: &AppState) -> String {
    url::Url::parse(&state.config.public_origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "dashboard".into())
}

/// One dated entry as an .ics file, for "Add to my calendar". Opening it on a
/// phone offers to add it to the phone's calendar. Same access rules as
/// reading the entry; undated or hidden entries are 404.
pub async fn entry_ics(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let name = format!("{} Dashboard", state.config.studio_name);
    let host = host(&state);
    let body = state
        .db
        .read(move |conn| {
            let e = load_entry(conn, &user, id)?;
            if e.date_start.is_none() && e.date_end.is_none() {
                return Ok(None);
            }
            Ok(Some(crate::ics::calendar(
                &name,
                &host,
                std::slice::from_ref(&e),
                false,
                &now(),
            )))
        })
        .await?;
    Ok(match body {
        Some(b) => (
            [
                (header::CONTENT_TYPE, "text/calendar; charset=utf-8"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"dashboard-entry.ics\"",
                ),
            ],
            b,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

pub async fn feed(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(file): Path<String>,
) -> AppResult<Response> {
    let network = visitor_network(&headers, peer, state.config.trust_proxy);
    state.strangers.count(&network)?;
    let Some(token) = file.strip_suffix(".ics") else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let hash = crypto::hash_token(token);
    let name = format!("{} Dashboard", state.config.studio_name);
    let host = host(&state);
    let body = state
        .db
        .read(move |conn| {
            let uid: Option<i64> = conn
                .query_row(
                    "SELECT id FROM users WHERE calendar_token_hash = ?1 AND disabled = 0",
                    [hash],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(user) = uid.map(|id| load_user(conn, id)).transpose()?.flatten() else {
                return Ok(None);
            };
            let from = (chrono::Utc::now() - chrono::Duration::days(90))
                .format("%Y-%m-%d")
                .to_string();
            let (entries, more) = query_entries(
                conn,
                &user,
                &ListQuery {
                    kind: Some("meeting,event,goal,milestone".into()),
                    from: Some(from),
                    sort: Some("date".into()),
                    limit: Some(2000),
                    ..Default::default()
                },
            )?;
            Ok(Some(crate::ics::calendar(
                &name,
                &host,
                &entries,
                more,
                &now(),
            )))
        })
        .await?;
    Ok(match body {
        Some(b) => ([(header::CONTENT_TYPE, "text/calendar; charset=utf-8")], b).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}
