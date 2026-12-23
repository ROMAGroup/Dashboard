//! The history log. Every change writes one row; nothing edits or removes rows.

use rusqlite::{Connection, params};

use crate::db::now;
use crate::error::AppResult;

pub struct Act<'a> {
    pub action: &'a str,
    pub entry_id: Option<i64>,
    pub entry_kind: Option<&'a str>,
    pub entry_title: &'a str,
    /// `studio`, `team` or `admin` (account and settings changes).
    pub visibility: &'a str,
    pub team_id: Option<i64>,
    pub detail: String,
}

impl<'a> Act<'a> {
    /// A row everyone signed in may read: studio-wide records such as who
    /// holds which position.
    pub fn studio(action: &'a str, title: &'a str, detail: String) -> Self {
        Act {
            action,
            entry_id: None,
            entry_kind: None,
            entry_title: title,
            visibility: "studio",
            team_id: None,
            detail,
        }
    }

    /// An admin-only row about accounts or settings.
    pub fn admin(action: &'a str, title: &'a str, detail: String) -> Self {
        Act {
            action,
            entry_id: None,
            entry_kind: None,
            entry_title: title,
            visibility: "admin",
            team_id: None,
            detail,
        }
    }
}

pub fn log(conn: &Connection, actor: Option<i64>, a: Act<'_>) -> AppResult<()> {
    log_about(conn, actor, None, a)
}

/// `about` is whose account something happened to that they didn't do.
pub fn log_about(
    conn: &Connection,
    actor: Option<i64>,
    about: Option<i64>,
    a: Act<'_>,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO activity (at, actor_id, about_id, action, entry_id, entry_kind, entry_title, visibility, team_id, detail)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            now(),
            actor,
            about,
            a.action,
            a.entry_id,
            a.entry_kind,
            a.entry_title,
            a.visibility,
            a.team_id,
            a.detail
        ],
    )?;
    Ok(())
}
