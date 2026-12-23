pub mod account;
pub mod activity;
pub mod admin;
pub mod calendar;
pub mod entries;
pub mod info_types;
pub mod motions;
pub mod positions;
pub mod regulations;
pub mod roles;
pub mod teams;
pub mod users;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::routing::{delete, get, post, put};
use rusqlite::{Connection, ToSql};
use serde_json::{Value, json};

use crate::AppState;
use crate::error::{AppError, AppResult};

pub fn api() -> Router<AppState> {
    Router::new()
        .route("/health", get(|| async { Json(json!({ "ok": true })) }))
        .route("/ready", get(crate::watch::ready))
        .route("/meta", get(meta))
        // First run, sign-in, own account
        .route("/setup", get(account::setup_status).post(account::setup))
        .route("/auth/login", post(account::login))
        .route("/auth/logout", post(account::logout))
        .route("/auth/me", get(account::me))
        .route("/me", put(account::update_me))
        .route("/me/password", post(account::change_password))
        .route(
            "/me/sign-out-everywhere",
            post(account::sign_out_everywhere),
        )
        .route(
            "/me/calendar-feed",
            get(calendar::feed_status)
                .post(calendar::rotate_feed)
                .delete(calendar::delete_feed),
        )
        // Invites and password resets
        .route(
            "/invites",
            get(users::list_invites).post(users::create_invite),
        )
        .route("/invites/{id}", delete(users::revoke_invite))
        .route("/invites/lookup", post(account::lookup_invite))
        .route("/invites/accept", post(account::accept_invite))
        // People and teams
        .route("/users", get(users::list))
        .route("/users/{id}", put(users::update))
        .route("/users/{id}/reset-link", post(users::reset_link))
        .route("/roles", get(roles::list).post(roles::create))
        .route("/roles/{key}", put(roles::update).delete(roles::remove))
        .route("/positions", get(positions::list).post(positions::create))
        .route("/positions/{key}", put(positions::update))
        .route("/positions/{key}/archive", post(positions::archive))
        .route("/positions/{key}/terms", post(positions::appoint))
        .route("/positions/{key}/terms/{id}/end", post(positions::end_term))
        .route(
            "/bodies",
            get(motions::list_bodies).post(motions::create_body),
        )
        .route("/bodies/{id}", put(motions::update_body))
        .route("/motions", get(motions::list).post(motions::create))
        .route("/motions/waiting", get(motions::waiting))
        .route("/motions/{id}/open", post(motions::open))
        .route("/motions/{id}/withdraw", post(motions::withdraw))
        .route("/motions/{id}/vote", post(motions::vote))
        .route("/regulations", get(regulations::list))
        .route("/teams", get(teams::list).post(teams::create))
        .route("/teams/{id}", put(teams::update).delete(teams::remove))
        .route("/teams/{id}/members", put(teams::set_member))
        .route(
            "/teams/{id}/members/{user_id}",
            delete(teams::remove_member),
        )
        // Everything people enter
        .route("/entries", get(entries::list).post(entries::create))
        .route(
            "/entries/{id}",
            get(entries::detail)
                .put(entries::update)
                .delete(entries::archive),
        )
        .route("/entries/{id}/calendar.ics", get(calendar::entry_ics))
        .route("/entries/{id}/restore", post(entries::restore))
        .route("/entries/{id}/purge", post(entries::purge))
        .route("/entries/{id}/readings", post(entries::add_reading))
        .route("/readings/{id}", delete(entries::delete_reading))
        .route("/entries/{id}/comments", post(entries::add_comment))
        .route("/comments/{id}", delete(entries::delete_comment))
        .route("/tags", get(entries::tags))
        .route(
            "/info-types",
            get(info_types::list).post(info_types::create),
        )
        .route(
            "/info-types/{id}",
            put(info_types::update).delete(info_types::remove),
        )
        .route("/activity", get(activity::list))
        // Google Calendar
        .route(
            "/google",
            get(crate::google::status)
                .put(crate::google::settings)
                .delete(crate::google::disconnect),
        )
        .route("/google/connect", post(crate::google::connect))
        .route("/google/callback", get(crate::google::callback))
        .route("/google/sync", post(crate::google::sync_now))
        .route("/google/retry", post(crate::google::retry))
        // Admin
        .route("/admin/export", get(admin::export))
        .route("/admin/server", get(crate::watch::status))
        // Software health (reads shared with /v1, plus management)
        .merge(crate::health::routes::api())
        // Agent scoreboard (read only; AgentEvals sends it to /v1)
        .merge(crate::agents::api())
        .merge(crate::sourcecontrol::api())
}

/// Refuses to save over a change the editor hasn't seen. `expected` is the
/// `version` their copy came with; without one, the last save wins.
pub(crate) fn ensure_unchanged(
    conn: &Connection,
    table: &'static str,
    key: &'static str,
    id: impl ToSql,
    expected: Option<i64>,
) -> AppResult<()> {
    match expected {
        Some(v) if v != version(conn, table, key, id)? => Err(AppError::Conflict(
            "Someone changed this while you were editing. Reload to see their version.".into(),
        )),
        _ => Ok(()),
    }
}

/// The version after a save, for whoever keeps the form open.
pub(crate) fn version(
    conn: &Connection,
    table: &'static str,
    key: &'static str,
    id: impl ToSql,
) -> AppResult<i64> {
    let sql = format!("SELECT version FROM {table} WHERE {key} = ?1");
    Ok(conn.query_row(&sql, [id], |r| r.get(0))?)
}

async fn meta(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "studio_name": state.config.studio_name,
        "version": env!("CARGO_PKG_VERSION"),
        "google_configured": state.config.google.is_some(),
        "needs_setup": state.current_setup_code().is_some(),
    }))
}
