//! What waits to go to Google Calendar, one item at a time: each has its own
//! tries and waits longer after each failure, so that one bad event can't hold
//! up the others. One that Google keeps calling wrong is parked.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::auth::CurrentUser;
use crate::crypto;
use crate::db::{now, ts};
use crate::error::{AppError, AppResult};
use crate::routes::entries::load_entry;

/// Tries before an item that Google says is wrong is parked. One that failed
/// for any other reason never is: it would stay behind when that passes.
const TRIES_WRONG: i64 = 3;
const LONGEST_WAIT_MINUTES: i64 = 6 * 60;
/// Items in a row that failed with trouble at Google before a sync gives up.
pub const TROUBLE_IN_A_ROW: usize = 3;

/// Why something didn't go to Google.
#[derive(Debug)]
pub enum Fail {
    /// Google refuses this item. The rest can go on.
    Wrong(String),
    /// An error or no answer at Google's end, which may pass.
    Trouble(String),
    /// Google refuses, and doesn't say whether it means this item or all of
    /// them, as for a calendar shared for reading only. The sync stops, and
    /// this one waits, so that the next sync begins with another.
    Unsure(String),
    /// Nothing can go out now: signed out, unreachable, or asked to slow
    /// down, for this many seconds if Google said so.
    Stop(AppError, Option<i64>),
}

impl From<AppError> for Fail {
    fn from(e: AppError) -> Self {
        Fail::Stop(e, None)
    }
}

/// Google's own name for an answer that isn't a success.
pub async fn refused(what: &str, res: reqwest::Response) -> Fail {
    let status = res.status();
    let after = res
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok()?.parse().ok());
    let body: Value = res.json().await.unwrap_or_default();
    let error = &body["error"];
    let reason = error["errors"][0]["reason"].as_str().unwrap_or_default();
    // Google's names for a limit all end like this, the daily one too.
    let limit = reason.ends_with("LimitExceeded")
        || reason.ends_with("LimitsExceeded")
        || reason == "quotaExceeded";
    let slow = status == 429 || (status == 403 && limit);
    if slow {
        let e = AppError::Unavailable("Google asks us to slow down. It goes on by itself.".into());
        return Fail::Stop(e, after);
    }
    if status == 401 {
        return Fail::Stop(
            AppError::Unavailable(
                "Google refused the saved sign-in. An admin needs to reconnect Google Calendar."
                    .into(),
            ),
            None,
        );
    }
    // Google's words, short: people see them.
    let said: String = error["message"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect();
    let text = format!("Google rejected {what} ({status}). {said}");
    let text = text.trim().to_string();
    if status.is_server_error() || status == 408 {
        return Fail::Trouble(text);
    }
    match (status.as_u16(), reason) {
        // The one refusal of this kind that is about a single event.
        (403, "forbiddenForNonOrganizer") => Fail::Wrong(text),
        (403, "accessNotConfigured" | "insufficientPermissions" | "requiredAccessLevel") => {
            Fail::Stop(AppError::Unavailable(text), None)
        }
        (403, _) => Fail::Unsure(text),
        _ => Fail::Wrong(text),
    }
}

pub fn unanswered(e: reqwest::Error) -> Fail {
    let unreachable = e.is_connect();
    // Without the address: it names the calendar.
    let text = format!("Couldn't reach Google: {}", e.without_url());
    if unreachable {
        Fail::Stop(AppError::Unavailable(text), None)
    } else {
        Fail::Trouble(text)
    }
}

/// The wait after `failures` in a row, half to one and a half times 1, 2, 4,
/// 8... minutes, so that many waits don't all end at once.
pub fn next_try(failures: i64) -> String {
    let minutes = 1_i64 << (failures - 1).clamp(0, 20);
    let seconds = minutes.min(LONGEST_WAIT_MINUTES) * 60;
    let mut b = [0u8; 2];
    crypto::fill_random(&mut b);
    let jitter = i64::from(u16::from_le_bytes(b)) * seconds / i64::from(u16::MAX);
    ts(chrono::Utc::now() + chrono::Duration::seconds(seconds / 2 + jitter))
}

/// SQL that is true for an item that may go out now. `item` and `version`
/// are SQL too.
pub fn may_go(kind: &str, item: &str, version: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM google_failures f WHERE f.kind = '{kind}' AND f.item = CAST({item} AS TEXT)
            AND f.version = {version} AND (f.parked_at IS NOT NULL OR f.next_try_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now')))"
    )
}

/// Counts a failure, `wrong` if trying the same again can't help. Returns
/// whether the item is parked now.
pub fn failed(
    conn: &Connection,
    kind: &str,
    item: &str,
    version: i64,
    error: &str,
    wrong: bool,
) -> AppResult<bool> {
    let before: Option<i64> = conn
        .query_row(
            "SELECT attempts FROM google_failures WHERE kind = ?1 AND item = ?2 AND version = ?3",
            params![kind, item, version],
            |r| r.get(0),
        )
        .optional()?;
    let attempts = before.unwrap_or(0) + 1;
    let parked = wrong && attempts >= TRIES_WRONG;
    conn.execute(
        "INSERT OR REPLACE INTO google_failures (kind, item, version, attempts, next_try_at, error, parked_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![kind, item, version, attempts, next_try(attempts), error, parked.then(now)],
    )?;
    Ok(parked)
}

pub fn went(conn: &Connection, kind: &str, item: &str) -> AppResult<()> {
    conn.execute(
        "DELETE FROM google_failures WHERE kind = ?1 AND item = ?2",
        params![kind, item],
    )?;
    Ok(())
}

/// What is stuck, for those who manage the connection. An entry this person
/// can't see is counted without its title.
pub fn stuck(conn: &Connection, user: &CurrentUser) -> AppResult<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT f.kind, f.item, f.attempts, f.next_try_at, f.error, f.parked_at FROM google_failures f
         LEFT JOIN entries e ON f.kind = 'entry' AND e.id = CAST(f.item AS INTEGER)
         WHERE f.kind = 'removal' OR e.version = f.version
         ORDER BY f.parked_at IS NULL, f.next_try_at LIMIT 100",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let (kind, item): (String, String) = (r.get(0)?, r.get(1)?);
        let entry = match (kind.as_str(), item.parse()) {
            ("entry", Ok(id)) => load_entry(conn, user, id).ok(),
            _ => None,
        };
        out.push(json!({
            "removal": kind == "removal",
            "entry_id": entry.as_ref().map(|e| e.id),
            "title": entry.map(|e| e.title),
            "attempts": r.get::<_, i64>(2)?,
            "next_try_at": r.get::<_, String>(3)?,
            "error": r.get::<_, String>(4)?,
            "parked": r.get::<_, Option<String>>(5)?.is_some(),
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_differ_and_have_an_end() {
        let wait = |failures| {
            let next = chrono::DateTime::parse_from_rfc3339(&next_try(failures)).unwrap();
            (next.to_utc() - chrono::Utc::now()).num_seconds()
        };
        for (failures, minutes) in [(1, 1), (2, 2), (5, 16), (9, 256), (10, 360), (99, 360)] {
            let waits: Vec<i64> = (0..200).map(|_| wait(failures)).collect();
            let (least, most) = (waits.iter().min().unwrap(), waits.iter().max().unwrap());
            assert!(
                *least >= minutes * 30 - 2 && *most <= minutes * 90,
                "{failures}"
            );
            assert!(most - least > minutes * 30, "{failures}: all alike");
        }
    }
}
