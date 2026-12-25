//! Entries: every note, info card, meeting, event, goal, monitor and
//! milestone is one row in `entries`, so the timeline, calendar, search and
//! team views can combine them without special cases.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::CurrentUser;
use crate::db::{NEXT_ENTRY, next_by_clock, now, ts};
use crate::error::{AppError, AppResult};
use crate::model::Visibility;
use crate::routes::info_types::{self, FieldDef};
use crate::routes::teams::followed_tags;

pub const KINDS: &[&str] = &[
    "note",
    "info",
    "meeting",
    "event",
    "goal",
    "monitor",
    "milestone",
];
const MAX_TAGS: usize = 20;

#[derive(Serialize, Clone, Debug)]
pub struct Reading {
    pub id: i64,
    pub value: f64,
    pub note: String,
    pub at: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Entry {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub body: String,
    /// Only the start of `body` is here: lists leave the rest out.
    pub body_cut: bool,
    pub date_start: Option<String>,
    pub date_end: Option<String>,
    pub all_day: bool,
    pub status: String,
    pub progress: Option<i64>,
    pub pinned: bool,
    pub visibility: Visibility,
    pub team_id: Option<i64>,
    pub info_type_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub data: Value,
    pub tags: Vec<String>,
    pub source: String,
    pub synced_to_google: bool,
    pub created_by: Option<i64>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_by_name: Option<String>,
    pub updated_at: String,
    /// Goes up with every change to what people see.
    pub version: i64,
    pub archived_at: Option<String>,
    pub readings: Vec<Reading>,
    pub comment_count: i64,
    pub can_edit: bool,
}

const SELECT: &str = "SELECT e.id, e.kind, e.title, e.body, e.date_start, e.date_end, e.all_day, e.status,
    e.progress, e.pinned, e.visibility, e.team_id, e.info_type_id, e.parent_id, e.data, e.source,
    CASE WHEN e.google_version IS NOT NULL THEN e.google_event_id END, e.created_by, cu.name, e.created_at, uu.name, e.updated_at, e.archived_at, e.version
    FROM entries e LEFT JOIN users cu ON cu.id = e.created_by LEFT JOIN users uu ON uu.id = e.updated_by";

/// How much of each text a list sends, and how much it sends in all.
const LIST_BODY_CHARS: usize = 2000;
const LIST_BYTES: usize = 4 * 1024 * 1024;
const ONLY_THE_START: &str =
    "That is only the start of the text. Open the entry and edit it there.";

/// What a list sends of a text.
fn start_of(body: &str) -> &str {
    let end = body.char_indices().nth(LIST_BODY_CHARS);
    &body[..end.map_or(body.len(), |(end, _)| end)]
}

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    let data: String = r.get(14)?;
    Ok(Entry {
        id: r.get(0)?,
        kind: r.get(1)?,
        title: r.get(2)?,
        body: String::from_utf8_lossy(r.get_ref(3)?.as_bytes()?).into_owned(),
        body_cut: false,
        date_start: r.get(4)?,
        date_end: r.get(5)?,
        all_day: r.get(6)?,
        status: r.get(7)?,
        progress: r.get(8)?,
        pinned: r.get(9)?,
        visibility: r.get(10)?,
        team_id: r.get(11)?,
        info_type_id: r.get(12)?,
        parent_id: r.get(13)?,
        data: serde_json::from_str(&data).unwrap_or_else(|_| json!({})),
        tags: vec![],
        source: r.get(15)?,
        synced_to_google: r.get::<_, Option<String>>(16)?.is_some(),
        created_by: r.get(17)?,
        created_by_name: r.get(18)?,
        created_at: r.get(19)?,
        updated_by_name: r.get(20)?,
        updated_at: r.get(21)?,
        archived_at: r.get(22)?,
        version: r.get(23)?,
        readings: vec![],
        comment_count: 0,
        can_edit: false,
    })
}

pub fn can_edit(user: &CurrentUser, e: &Entry) -> bool {
    e.source == "dashboard"
        && user.can_view(e.visibility, e.team_id)
        && (user.can("entries.edit")
            || (user.can("entries.create") && e.created_by == Some(user.id)))
}

fn id_list(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// Fills tags, readings, comment counts, edit rights and monitor status.
fn hydrate(
    conn: &Connection,
    user: &CurrentUser,
    entries: &mut [Entry],
    readings_limit: usize,
) -> AppResult<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = entries.iter().map(|e| e.id).collect();
    let list = id_list(&ids);
    let mut tags: HashMap<i64, Vec<String>> = HashMap::new();
    let mut stmt = conn.prepare(&format!(
        "SELECT entry_id, tag FROM entry_tags WHERE entry_id IN ({list}) ORDER BY tag"
    ))?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (id, t) = row?;
        tags.entry(id).or_default().push(t);
    }
    let mut counts: HashMap<i64, i64> = HashMap::new();
    let mut stmt = conn.prepare(&format!(
        "SELECT entry_id, COUNT(*) FROM comments WHERE entry_id IN ({list}) GROUP BY entry_id"
    ))?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
        let (id, c) = row?;
        counts.insert(id, c);
    }
    let monitor_ids: Vec<i64> = entries
        .iter()
        .filter(|e| e.kind == "monitor")
        .map(|e| e.id)
        .collect();
    let mut readings: HashMap<i64, Vec<Reading>> = HashMap::new();
    if !monitor_ids.is_empty() {
        // The newest `readings_limit` per monitor, one indexed lookup each
        // (`readings_entry` is ordered by entry and time, so SQLite stops
        // after the limit). A window over all of a monitor's readings read
        // every reading ever logged: 107 ms per request at three years of
        // readings every three hours, growing with age.
        let mut stmt = conn.prepare_cached(
            "SELECT id, value, note, at FROM readings
             WHERE entry_id = ?1 ORDER BY at DESC, id DESC LIMIT ?2",
        )?;
        for id in monitor_ids {
            let mut newest = stmt
                .query_map(rusqlite::params![id, readings_limit as i64], |r| {
                    Ok(Reading {
                        id: r.get(0)?,
                        value: r.get(1)?,
                        note: r.get(2)?,
                        at: r.get(3)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            newest.reverse();
            readings.insert(id, newest);
        }
    }
    for e in entries.iter_mut() {
        e.tags = tags.remove(&e.id).unwrap_or_default();
        e.comment_count = counts.get(&e.id).copied().unwrap_or(0);
        e.readings = readings.remove(&e.id).unwrap_or_default();
        e.can_edit = can_edit(user, e);
        if e.kind == "monitor" {
            e.status = monitor_status(&e.data, e.readings.last().map(|r| r.value)).into();
        }
    }
    Ok(())
}

pub fn monitor_status(data: &Value, latest: Option<f64>) -> &'static str {
    let Some(v) = latest else { return "no_data" };
    let below = data.get("warn_below").and_then(Value::as_f64);
    let above = data.get("warn_above").and_then(Value::as_f64);
    if below.is_some_and(|b| v < b) || above.is_some_and(|a| v > a) {
        "warn"
    } else {
        "ok"
    }
}

pub fn load_entry(conn: &Connection, user: &CurrentUser, id: i64) -> AppResult<Entry> {
    let mut e = conn.query_row(&format!("{SELECT} WHERE e.id = ?1"), [id], from_row)?;
    if !user.can_view(e.visibility, e.team_id) {
        // Same answer as a missing entry, so ids of private entries don't leak.
        return Err(AppError::NotFound);
    }
    hydrate(conn, user, std::slice::from_mut(&mut e), 500)?;
    Ok(e)
}

// ---------- listing ----------

#[derive(Deserialize, Default)]
pub struct ListQuery {
    /// Comma-separated kinds.
    pub kind: Option<String>,
    /// Team lens: entries assigned to the team or tagged with a tag it follows.
    pub team: Option<i64>,
    pub tag: Option<String>,
    pub q: Option<String>,
    /// Date range (inclusive, by calendar date). Entries without dates are excluded.
    pub from: Option<String>,
    pub to: Option<String>,
    pub status: Option<String>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
    pub parent: Option<i64>,
    pub info_type: Option<i64>,
    /// Only entries I created or that belong to one of my teams.
    pub mine: Option<bool>,
    /// `updated` (default), `date`, `-date`, `title`, `created`.
    pub sort: Option<String>,
    pub limit: Option<i64>,
}

/// Turns free text into a safe FTS5 prefix query: every word quoted.
pub fn fts_query(q: &str) -> Option<String> {
    let words: Vec<String> = q
        .split_whitespace()
        .take(8)
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"*", w.replace('"', "")))
        .collect();
    if words.is_empty() {
        None
    } else {
        Some(words.join(" "))
    }
}

pub fn query_entries(
    conn: &Connection,
    user: &CurrentUser,
    q: &ListQuery,
) -> AppResult<(Vec<Entry>, bool)> {
    query_within(conn, user, q, LIST_BYTES)
}

/// The entries, and whether there are more than `q.limit` or `max_bytes`
/// lets through.
fn query_within(
    conn: &Connection,
    user: &CurrentUser,
    q: &ListQuery,
    max_bytes: usize,
) -> AppResult<(Vec<Entry>, bool)> {
    // One character more than is sent, four bytes at most each, tells whether
    // there is more. As bytes, because on text SQLite stops at a NUL.
    let body = format!(
        "substr(CAST(e.body AS BLOB), 1, {})",
        (LIST_BODY_CHARS + 1) * 4
    );
    let select = SELECT.replace("e.body", &body);
    let mut sql = format!("{select} WHERE {}", user.visibility_sql("e"));
    let mut args: Vec<SqlValue> = vec![];
    fn push(sql: &mut String, args: &mut Vec<SqlValue>, cond: &str, v: SqlValue) {
        args.push(v);
        sql.push_str(&cond.replace('?', &format!("?{}", args.len())));
    }

    if q.archived.unwrap_or(false) {
        sql.push_str(" AND e.archived_at IS NOT NULL");
    } else {
        sql.push_str(" AND e.archived_at IS NULL");
    }
    if let Some(kinds) = &q.kind {
        let ks: Vec<&str> = kinds
            .split(',')
            .map(str::trim)
            .filter(|k| KINDS.contains(k))
            .collect();
        if ks.is_empty() {
            return Ok((vec![], false));
        }
        let quoted: Vec<String> = ks.iter().map(|k| format!("'{k}'")).collect();
        sql.push_str(&format!(" AND e.kind IN ({})", quoted.join(",")));
    }
    if let Some(team) = q.team {
        let tags = followed_tags(conn, team).unwrap_or_default();
        let mut cond = format!(" AND (e.team_id = {team}");
        if !tags.is_empty() {
            let mut placeholders = vec![];
            for t in tags {
                args.push(SqlValue::Text(t));
                placeholders.push(format!("?{}", args.len()));
            }
            cond.push_str(&format!(
                " OR e.id IN (SELECT entry_id FROM entry_tags WHERE tag IN ({}))",
                placeholders.join(",")
            ));
        }
        cond.push(')');
        sql.push_str(&cond);
    }
    if let Some(tag) = q.tag.as_deref().filter(|t| !t.is_empty()) {
        push(
            &mut sql,
            &mut args,
            " AND e.id IN (SELECT entry_id FROM entry_tags WHERE tag = ?)",
            SqlValue::Text(tag.to_lowercase()),
        );
    }
    if let Some(fq) = q.q.as_deref().and_then(fts_query) {
        push(
            &mut sql,
            &mut args,
            " AND e.id IN (SELECT rowid FROM entries_fts WHERE entries_fts MATCH ?)",
            SqlValue::Text(fq),
        );
    }
    if let Some(from) = &q.from {
        let d: String = from.chars().take(10).collect();
        push(
            &mut sql,
            &mut args,
            " AND substr(COALESCE(e.date_end, e.date_start), 1, 10) >= ?",
            SqlValue::Text(d),
        );
    }
    if let Some(to) = &q.to {
        let d: String = to.chars().take(10).collect();
        push(
            &mut sql,
            &mut args,
            " AND substr(COALESCE(e.date_start, e.date_end), 1, 10) <= ?",
            SqlValue::Text(d),
        );
    }
    if let Some(status) = q.status.as_deref().filter(|s| !s.is_empty()) {
        let ss: Vec<String> = status
            .split(',')
            .filter(|s| s.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
            .map(|s| format!("'{s}'"))
            .collect();
        if !ss.is_empty() {
            sql.push_str(&format!(" AND e.status IN ({})", ss.join(",")));
        }
    }
    if let Some(p) = q.pinned {
        sql.push_str(if p {
            " AND e.pinned = 1"
        } else {
            " AND e.pinned = 0"
        });
    }
    if let Some(parent) = q.parent {
        push(
            &mut sql,
            &mut args,
            " AND e.parent_id = ?",
            SqlValue::Integer(parent),
        );
    }
    if let Some(it) = q.info_type {
        push(
            &mut sql,
            &mut args,
            " AND e.info_type_id = ?",
            SqlValue::Integer(it),
        );
    }
    if q.mine.unwrap_or(false) {
        let teams: Vec<i64> = user.teams.iter().map(|m| m.team_id).collect();
        let team_cond = if teams.is_empty() {
            String::new()
        } else {
            format!(" OR e.team_id IN ({})", id_list(&teams))
        };
        sql.push_str(&format!(" AND (e.created_by = {}{team_cond})", user.id));
    }
    sql.push_str(match q.sort.as_deref() {
        Some("date") => " ORDER BY COALESCE(e.date_start, e.date_end) IS NULL, COALESCE(e.date_start, e.date_end) ASC, e.id",
        Some("-date") => " ORDER BY COALESCE(e.date_start, e.date_end) DESC, e.id DESC",
        Some("title") => " ORDER BY e.title COLLATE NOCASE",
        Some("created") => " ORDER BY e.created_at DESC, e.id DESC",
        _ => " ORDER BY e.pinned DESC, e.updated_at DESC, e.id DESC",
    });
    let limit = q.limit.unwrap_or(500).clamp(1, 2000);
    sql.push_str(&format!(" LIMIT {}", limit + 1));

    let mut stmt = conn.prepare(&sql)?;
    let mut entries = vec![];
    let (mut bytes, mut left_out) = (0, false);
    let mut rows = stmt.query(params_from_iter(args.iter()))?;
    while let Some(r) = rows.next()? {
        if entries.len() as i64 == limit {
            left_out = true;
            break;
        }
        let mut e = from_row(r)?;
        let end = start_of(&e.body).len();
        e.body_cut = end < e.body.len();
        e.body.truncate(end);
        bytes += e.title.len() + e.body.len() + r.get_ref(14)?.as_str().map_or(0, str::len);
        if bytes > max_bytes && !entries.is_empty() {
            left_out = true;
            break;
        }
        entries.push(e);
    }
    hydrate(conn, user, &mut entries, 60)?;
    Ok((entries, left_out))
}

pub async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(q): Query<ListQuery>,
) -> AppResult<Response> {
    let (entries, left_out) = state
        .db
        .read(move |conn| query_within(conn, &user, &q, LIST_BYTES))
        .await?;
    let mut res = Json(entries).into_response();
    if left_out {
        res.headers_mut()
            .insert("x-roma-left-out", HeaderValue::from_static("1"));
    }
    Ok(res)
}

pub async fn detail(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    state
        .db
        .read(move |conn| {
            let entry = load_entry(conn, &user, id)?;
            let mut stmt = conn.prepare(
                "SELECT c.id, c.body, c.created_at, c.user_id, u.name FROM comments c
                 LEFT JOIN users u ON u.id = c.user_id WHERE c.entry_id = ?1 ORDER BY c.created_at, c.id",
            )?;
            let comments = stmt
                .query_map([id], |r| {
                    let uid: Option<i64> = r.get(3)?;
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?,
                        "body": r.get::<_, String>(1)?,
                        "created_at": r.get::<_, String>(2)?,
                        "user_id": uid,
                        "user_name": r.get::<_, Option<String>>(4)?,
                        "can_delete": user.can("entries.delete") || uid == Some(user.id),
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let (children, more) = query_entries(conn, &user, &ListQuery { parent: Some(id), sort: Some("date".into()), ..Default::default() })?;
            let history = crate::routes::activity::query(conn, &user, &crate::routes::activity::ActivityQuery {
                entry: Some(id),
                limit: Some(100),
                ..Default::default()
            })?;
            Ok(Json(json!({ "entry": entry, "comments": comments, "children": children, "children_left_out": more, "history": history })))
        })
        .await
}

pub async fn tags(State(state): State<AppState>, user: CurrentUser) -> AppResult<Json<Vec<Value>>> {
    state
        .db
        .read(move |conn| {
            let sql = format!(
                "SELECT t.tag, COUNT(*) FROM entry_tags t JOIN entries e ON e.id = t.entry_id
                 WHERE e.archived_at IS NULL AND {} GROUP BY t.tag ORDER BY COUNT(*) DESC, t.tag LIMIT 500",
                user.visibility_sql("e")
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map([], |r| Ok(json!({ "tag": r.get::<_, String>(0)? , "count": r.get::<_, i64>(1)? })))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(rows))
        })
        .await
}

// ---------- validation ----------

#[derive(Deserialize, Clone)]
pub struct EntryInput {
    #[serde(default)]
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// Sent back from a list, which held only the start of the text.
    #[serde(default)]
    pub body_cut: bool,
    #[serde(default)]
    pub date_start: Option<String>,
    #[serde(default)]
    pub date_end: Option<String>,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub progress: Option<i64>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "studio")]
    pub visibility: String,
    #[serde(default)]
    pub team_id: Option<i64>,
    #[serde(default)]
    pub info_type_id: Option<i64>,
    #[serde(default)]
    pub parent_id: Option<i64>,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub tags: Vec<String>,
    /// The `version` the editor started from: a save over a newer one is
    /// refused.
    #[serde(default)]
    pub expected_version: Option<i64>,
    /// The same by `updated_at`, for pages opened before there were versions.
    #[serde(default)]
    pub expected_updated_at: Option<String>,
}

fn studio() -> String {
    "studio".into()
}

pub struct Clean {
    pub title: String,
    pub body: String,
    pub date_start: Option<String>,
    pub date_end: Option<String>,
    pub all_day: bool,
    pub status: String,
    pub progress: Option<i64>,
    pub pinned: bool,
    pub visibility: Visibility,
    pub team_id: Option<i64>,
    pub info_type_id: Option<i64>,
    pub parent_id: Option<i64>,
    pub data: Value,
    pub tags: Vec<String>,
}

pub fn clean_tags(tags: &[String]) -> AppResult<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for t in tags {
        let t: String = t
            .trim()
            .trim_start_matches('#')
            .to_lowercase()
            .chars()
            .map(|c| if c.is_whitespace() { '-' } else { c })
            .collect();
        if t.is_empty() {
            continue;
        }
        if t.chars().count() > 32
            || !t
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        {
            return Err(AppError::bad(format!(
                "Tags use letters, numbers, - and _ only, up to 32 characters: {t:?}"
            )));
        }
        if !out.contains(&t) {
            out.push(t);
        }
    }
    if out.len() > MAX_TAGS {
        return Err(AppError::bad(format!("Use at most {MAX_TAGS} tags.")));
    }
    Ok(out)
}

pub fn clean_date(s: &str, all_day: bool) -> AppResult<String> {
    let s = s.trim();
    if all_day {
        let d: String = s.chars().take(10).collect();
        NaiveDate::parse_from_str(&d, "%Y-%m-%d")
            .map(|d| d.format("%Y-%m-%d").to_string())
            .map_err(|_| AppError::bad(format!("{s:?} is not a date like 2026-03-14.")))
    } else {
        DateTime::parse_from_rfc3339(s)
            .map(|d| ts(d.with_timezone(&Utc)))
            .map_err(|_| AppError::bad(format!("{s:?} is not a date and time.")))
    }
}

pub fn clean_url(s: &str) -> AppResult<String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    match url::Url::parse(s) {
        Ok(u) if ["http", "https", "mailto"].contains(&u.scheme()) && s.len() <= 2000 => {
            Ok(u.to_string())
        }
        _ => Err(AppError::bad(
            "Links must start with http://, https:// or mailto:.",
        )),
    }
}

fn text(v: Option<&Value>, max: usize) -> String {
    v.and_then(Value::as_str)
        .map(|s| s.trim().chars().take(max).collect())
        .unwrap_or_default()
}

fn num(v: Option<&Value>) -> Value {
    v.and_then(Value::as_f64)
        .filter(|f| f.is_finite())
        .map(Value::from)
        .unwrap_or(Value::Null)
}

fn checklist(v: Option<&Value>) -> AppResult<Value> {
    let Some(items) = v.and_then(Value::as_array) else {
        return Ok(json!([]));
    };
    if items.len() > 100 {
        return Err(AppError::bad("Use at most 100 checklist items."));
    }
    let out: Vec<Value> = items
        .iter()
        .filter_map(|it| {
            let t = text(it.get("text"), 300);
            if t.is_empty() {
                return None;
            }
            Some(json!({
                "text": t,
                "done": it.get("done").and_then(Value::as_bool).unwrap_or(false),
                "owner": it.get("owner").and_then(Value::as_i64),
            }))
        })
        .collect();
    Ok(Value::Array(out))
}

fn people(v: Option<&Value>) -> Value {
    let ids: Vec<i64> = v
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_i64).take(100).collect())
        .unwrap_or_default();
    json!(ids)
}

/// Keeps only the fields each kind understands, with types checked.
fn clean_data(
    conn: &Connection,
    kind: &str,
    data: &Value,
    info_fields: Option<&[FieldDef]>,
) -> AppResult<Value> {
    let d = data.as_object().cloned().unwrap_or_default();
    let mut out = Map::new();
    match kind {
        "meeting" | "event" => {
            out.insert("location".into(), json!(text(d.get("location"), 200)));
            out.insert("link".into(), json!(clean_url(&text(d.get("link"), 2000))?));
            out.insert("attendees".into(), people(d.get("attendees")));
            out.insert("action_items".into(), checklist(d.get("action_items"))?);
            out.insert("outcome".into(), json!(text(d.get("outcome"), 20_000)));
        }
        "goal" => {
            out.insert("key_results".into(), checklist(d.get("key_results"))?);
            out.insert(
                "owner".into(),
                d.get("owner")
                    .and_then(Value::as_i64)
                    .map(Value::from)
                    .unwrap_or(Value::Null),
            );
        }
        "monitor" => {
            out.insert("unit".into(), json!(text(d.get("unit"), 24)));
            out.insert("target".into(), num(d.get("target")));
            out.insert("warn_below".into(), num(d.get("warn_below")));
            out.insert("warn_above".into(), num(d.get("warn_above")));
            out.insert(
                "source_url".into(),
                json!(clean_url(&text(d.get("source_url"), 2000))?),
            );
        }
        "milestone" => {
            out.insert(
                "owner".into(),
                d.get("owner")
                    .and_then(Value::as_i64)
                    .map(Value::from)
                    .unwrap_or(Value::Null),
            );
        }
        "info" => {
            let fields = info_fields.unwrap_or(&[]);
            let values = d
                .get("values")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            out.insert(
                "values".into(),
                info_types::clean_values(conn, fields, &values)?,
            );
        }
        _ => {}
    }
    let v = Value::Object(out);
    if serde_json::to_string(&v)?.len() > 64 * 1024 {
        return Err(AppError::bad("That entry has too much data."));
    }
    Ok(v)
}

fn allowed_statuses(kind: &str) -> &'static [&'static str] {
    match kind {
        "goal" => &["not_started", "on_track", "at_risk", "off_track", "done"],
        "meeting" | "event" => &["scheduled", "cancelled"],
        "milestone" => &["planned", "done", "missed"],
        _ => &[""],
    }
}

pub fn validate(
    conn: &Connection,
    user: &CurrentUser,
    kind: &str,
    input: &EntryInput,
) -> AppResult<Clean> {
    if !KINDS.contains(&kind) {
        return Err(AppError::bad("Unknown entry type."));
    }
    let title = input.title.trim().to_string();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(AppError::bad("Give it a title up to 200 characters."));
    }
    if input.body_cut {
        return Err(AppError::bad(ONLY_THE_START));
    }
    if input.body.len() > 100_000 {
        return Err(AppError::bad("That text is too long (100 KB max)."));
    }

    let all_day = input.all_day;
    let opt = |v: &Option<String>| -> AppResult<Option<String>> {
        match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => clean_date(s, all_day).map(Some),
            None => Ok(None),
        }
    };
    let date_start = opt(&input.date_start)?;
    let date_end = opt(&input.date_end)?;
    if let (Some(s), Some(e)) = (&date_start, &date_end)
        && e < s
    {
        return Err(AppError::bad("The end is before the start."));
    }
    if matches!(kind, "meeting" | "event" | "milestone") && date_start.is_none() {
        return Err(AppError::bad("Pick a date."));
    }

    let statuses = allowed_statuses(kind);
    let status = if input.status.is_empty() {
        statuses[0].to_string()
    } else {
        input.status.clone()
    };
    if kind != "monitor" && !statuses.contains(&status.as_str()) {
        return Err(AppError::bad(format!(
            "Status must be one of: {}.",
            statuses.join(", ")
        )));
    }

    let visibility = match Visibility::parse(&input.visibility) {
        Some(v @ (Visibility::Studio | Visibility::Team)) => v,
        _ => return Err(AppError::bad("Visibility must be studio or team.")),
    };
    if let Some(t) = input.team_id {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM teams WHERE id = ?1)",
            [t],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(AppError::bad("That team doesn't exist."));
        }
    }
    if visibility == Visibility::Team {
        let t = input
            .team_id
            .ok_or_else(|| AppError::bad("Pick which team can see this."))?;
        if !user.can("entries.view_all") && !user.in_team(t) {
            return Err(AppError::bad(
                "You can only make entries private to teams you're in.",
            ));
        }
    }

    let mut info_fields = None;
    let info_type_id = if kind == "info" {
        let id = input
            .info_type_id
            .ok_or_else(|| AppError::bad("Pick an info type."))?;
        info_fields = Some(info_types::fields(conn, id)?);
        Some(id)
    } else {
        None
    };
    if let Some(p) = input.parent_id {
        let (pv, pt): (Visibility, Option<i64>) = conn
            .query_row(
                "SELECT visibility, team_id FROM entries WHERE id = ?1",
                [p],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| AppError::bad("The parent entry doesn't exist."))?;
        if !user.can_view(pv, pt) {
            return Err(AppError::bad("The parent entry doesn't exist."));
        }
    }

    let data = clean_data(conn, kind, &input.data, info_fields.as_deref())?;
    let progress = if kind == "goal" {
        let krs = data["key_results"].as_array().cloned().unwrap_or_default();
        if !krs.is_empty() {
            let done = krs
                .iter()
                .filter(|k| k["done"].as_bool().unwrap_or(false))
                .count();
            Some(((done * 100) as f64 / krs.len() as f64).round() as i64)
        } else if status == "done" {
            Some(100)
        } else {
            Some(input.progress.unwrap_or(0).clamp(0, 100))
        }
    } else {
        None
    };

    Ok(Clean {
        title,
        body: input.body.clone(),
        date_start,
        date_end,
        all_day,
        status: if kind == "monitor" {
            String::new()
        } else {
            status
        },
        progress,
        pinned: input.pinned,
        visibility,
        team_id: input.team_id,
        info_type_id,
        parent_id: input.parent_id,
        data,
        tags: clean_tags(&input.tags)?,
    })
}

/// Whether `id` is `top` or somewhere below it.
fn is_under(conn: &Connection, id: i64, top: i64) -> AppResult<bool> {
    Ok(conn.query_row(
        "WITH RECURSIVE up(id) AS (SELECT ?1 UNION SELECT e.parent_id FROM entries e JOIN up ON e.id = up.id)
         SELECT EXISTS(SELECT 1 FROM up WHERE id = ?2)",
        params![id, top],
        |r| r.get(0),
    )?)
}

fn write_tags(conn: &Connection, id: i64, tags: &[String]) -> AppResult<()> {
    conn.execute("DELETE FROM entry_tags WHERE entry_id = ?1", [id])?;
    for t in tags {
        conn.execute(
            "INSERT INTO entry_tags (entry_id, tag) VALUES (?1, ?2)",
            params![id, t],
        )?;
    }
    Ok(())
}

fn label(kind: &str) -> &'static str {
    match kind {
        "note" => "note",
        "info" => "info card",
        "meeting" => "meeting",
        "event" => "event",
        "goal" => "goal",
        "monitor" => "monitor",
        _ => "milestone",
    }
}

fn describe_changes(old: &Entry, new: &Clean) -> String {
    let mut out = vec![];
    if old.title != new.title {
        out.push("renamed".to_string());
    }
    if old.body != new.body {
        out.push("edited the text".into());
    }
    if old.date_start != new.date_start
        || old.date_end != new.date_end
        || old.all_day != new.all_day
    {
        out.push("changed the dates".into());
    }
    if old.kind != "monitor" && old.status != new.status {
        out.push(format!(
            "status {} → {}",
            old.status.replace('_', " "),
            new.status.replace('_', " ")
        ));
    }
    if old.progress != new.progress
        && let (Some(a), Some(b)) = (old.progress, new.progress)
    {
        out.push(format!("progress {a}% → {b}%"));
    }
    if old.visibility != new.visibility || old.team_id != new.team_id {
        out.push("changed who can see it".into());
    }
    if old.pinned != new.pinned {
        out.push(if new.pinned {
            "pinned".into()
        } else {
            "unpinned".into()
        });
    }
    if old.tags != new.tags {
        out.push("changed tags".into());
    }
    if old.data != new.data {
        out.push("updated details".into());
    }
    out.join(", ")
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(input): Json<EntryInput>,
) -> AppResult<Json<Entry>> {
    user.require("entries.create")?;
    state
        .db
        .call(move |conn| {
            let kind = input.kind.clone();
            let c = validate(conn, &user, &kind, &input)?;
            let n = now();
            let tx = conn.transaction()?;
            tx.execute(
                &format!("INSERT INTO entries (id, kind, title, body, date_start, date_end, all_day, status, progress, pinned,
                    visibility, team_id, info_type_id, parent_id, data, created_by, created_at, updated_by, updated_at)
                 VALUES ({NEXT_ENTRY}, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?15, ?16)"),
                params![
                    kind, c.title, c.body, c.date_start, c.date_end, c.all_day, c.status, c.progress, c.pinned,
                    c.visibility, c.team_id, c.info_type_id, c.parent_id, serde_json::to_string(&c.data)?, user.id, n
                ],
            )?;
            let id = tx.last_insert_rowid();
            write_tags(&tx, id, &c.tags)?;
            activity::log(&tx, Some(user.id), Act {
                action: "entry.created",
                entry_id: Some(id),
                entry_kind: Some(&kind),
                entry_title: &c.title,
                visibility: c.visibility.as_str(),
                team_id: c.team_id,
                detail: format!("Added a {}", label(&kind)),
            })?;
            tx.commit()?;
            Ok(Json(load_entry(conn, &user, id)?))
        })
        .await
}

pub async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Json(input): Json<EntryInput>,
) -> AppResult<Json<Entry>> {
    state
        .db
        .call(move |conn| {
            let old = load_entry(conn, &user, id)?;
            if !old.can_edit {
                return Err(AppError::Forbidden);
            }
            let stale = input.expected_version.is_some_and(|v| v != old.version)
                || input
                    .expected_updated_at
                    .as_ref()
                    .is_some_and(|t| *t != old.updated_at);
            if stale {
                    return Err(AppError::Conflict(format!(
                        "{} changed this while you were editing. Reload to see their version.",
                        old.updated_by_name.clone().unwrap_or_else(|| "Someone".into())
                    )));
                }
            // Whoever took it from a list, and lost `body_cut` on the way.
            let start = start_of(&old.body);
            if start.len() < old.body.len() && input.body.trim() == start.trim() {
                return Err(AppError::bad(ONLY_THE_START));
            }
            let c = validate(conn, &user, &old.kind, &input)?;
            // Goals from before this check can already be in a circle: those
            // can still be edited.
            if c.parent_id != old.parent_id
                && let Some(p) = c.parent_id
                && is_under(conn, p, id)?
            {
                return Err(AppError::bad("This can't be part of something that is part of it."));
            }
            let changes = describe_changes(&old, &c);
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE entries SET title = ?1, body = ?2, date_start = ?3, date_end = ?4, all_day = ?5, status = ?6,
                    progress = ?7, pinned = ?8, visibility = ?9, team_id = ?10, info_type_id = ?11, parent_id = ?12,
                    data = ?13, updated_by = ?14, updated_at = ?15 WHERE id = ?16",
                params![
                    c.title, c.body, c.date_start, c.date_end, c.all_day, c.status, c.progress, c.pinned,
                    c.visibility, c.team_id, c.info_type_id, c.parent_id, serde_json::to_string(&c.data)?, user.id, now(), id
                ],
            )?;
            write_tags(&tx, id, &c.tags)?;
            if !changes.is_empty() {
                activity::log(&tx, Some(user.id), Act {
                    action: "entry.updated",
                    entry_id: Some(id),
                    entry_kind: Some(&old.kind),
                    entry_title: &c.title,
                    visibility: c.visibility.as_str(),
                    team_id: c.team_id,
                    detail: changes,
                })?;
            }
            tx.commit()?;
            Ok(Json(load_entry(conn, &user, id)?))
        })
        .await
}

fn set_archived(
    conn: &mut Connection,
    user: &CurrentUser,
    id: i64,
    archive: bool,
) -> AppResult<Entry> {
    let old = load_entry(conn, user, id)?;
    if !user.can("entries.archive") || !user.can_view(old.visibility, old.team_id) {
        return Err(AppError::Forbidden);
    }
    if old.source != "dashboard" && !user.can("integrations.manage") {
        return Err(AppError::Forbidden);
    }
    let tx = conn.transaction()?;
    let n = now();
    tx.execute(
        "UPDATE entries SET archived_at = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
        params![if archive { Some(n.clone()) } else { None }, user.id, n, id],
    )?;
    activity::log(
        &tx,
        Some(user.id),
        Act {
            action: if archive {
                "entry.archived"
            } else {
                "entry.restored"
            },
            entry_id: Some(id),
            entry_kind: Some(&old.kind),
            entry_title: &old.title,
            visibility: old.visibility.as_str(),
            team_id: old.team_id,
            detail: String::new(),
        },
    )?;
    tx.commit()?;
    load_entry(conn, user, id)
}

pub async fn archive(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Entry>> {
    state
        .db
        .call(move |conn| Ok(Json(set_archived(conn, &user, id, true)?)))
        .await
}

pub async fn restore(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Entry>> {
    state
        .db
        .call(move |conn| Ok(Json(set_archived(conn, &user, id, false)?)))
        .await
}

/// Permanent delete for admins, for things that should never have been
/// entered. History rows keep the fact that something was removed but lose
/// its title.
pub async fn purge(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    user.require("entries.delete")?;
    state
        .db
        .call(move |conn| {
            let old = load_entry(conn, &user, id)?;
            if old.archived_at.is_none() {
                return Err(AppError::bad(
                    "Archive it first, then delete it permanently.",
                ));
            }
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE entries SET parent_id = NULL WHERE parent_id = ?1",
                [id],
            )?;
            // Its event may still be in Google, where only the next sync can
            // remove it.
            tx.execute(
                "INSERT OR IGNORE INTO google_removals (event_id)
                 SELECT google_event_id FROM entries WHERE id = ?1 AND google_event_id IS NOT NULL",
                [id],
            )?;
            tx.execute("DELETE FROM entries WHERE id = ?1", [id])?;
            tx.execute(
                "UPDATE activity SET entry_title = '(deleted)', detail = '' WHERE entry_id = ?1",
                [id],
            )?;
            activity::log(
                &tx,
                Some(user.id),
                Act {
                    // So that no later entry gets its number: db::NEXT_ENTRY.
                    entry_id: Some(id),
                    ..Act::admin(
                        "entry.purged",
                        "(deleted)",
                        format!("Permanently deleted a {}", label(&old.kind)),
                    )
                },
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

// ---------- readings and comments ----------

#[derive(Deserialize)]
pub struct ReadingInput {
    value: f64,
    #[serde(default)]
    note: String,
    #[serde(default)]
    at: Option<String>,
}

pub async fn add_reading(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Json(input): Json<ReadingInput>,
) -> AppResult<Json<Entry>> {
    user.require("readings.log")?;
    if !input.value.is_finite() {
        return Err(AppError::bad("Enter a number."));
    }
    state
        .db
        .call(move |conn| {
            let e = load_entry(conn, &user, id)?;
            if e.kind != "monitor" || e.archived_at.is_some() {
                return Err(AppError::bad("Readings can only be added to an active monitor."));
            }
            let at = match input.at.as_deref().filter(|s| !s.is_empty()) {
                Some(s) => clean_date(s, false)?,
                None => now(),
            };
            let note: String = input.note.trim().chars().take(500).collect();
            let tx = conn.transaction()?;
            tx.execute(
                &format!("INSERT INTO readings (id, entry_id, value, note, at, created_by) VALUES ({}, ?1, ?2, ?3, ?4, ?5)", next_by_clock("readings")),
                params![id, input.value, note, at, user.id],
            )?;
            tx.execute("UPDATE entries SET updated_at = ?1, updated_by = ?2 WHERE id = ?3", params![now(), user.id, id])?;
            let unit = e.data["unit"].as_str().unwrap_or("");
            activity::log(&tx, Some(user.id), Act {
                action: "entry.reading",
                entry_id: Some(id),
                entry_kind: Some("monitor"),
                entry_title: &e.title,
                visibility: e.visibility.as_str(),
                team_id: e.team_id,
                detail: format!("Logged {}{}{}", fmt_num(input.value), if unit.is_empty() { "" } else { " " }, unit),
            })?;
            tx.commit()?;
            Ok(Json(load_entry(conn, &user, id)?))
        })
        .await
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// A reading or a comment that is gone, on the entry it was on.
fn log_removal(
    conn: &Connection,
    user: &CurrentUser,
    entry: &Entry,
    action: &str,
    detail: String,
) -> AppResult<()> {
    let row = Act {
        action,
        entry_id: Some(entry.id),
        entry_kind: Some(&entry.kind),
        entry_title: &entry.title,
        visibility: entry.visibility.as_str(),
        team_id: entry.team_id,
        detail,
    };
    activity::log(conn, Some(user.id), row)
}

pub async fn delete_reading(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    state
        .db
        .write(move |conn| {
            let (entry_id, by, value): (i64, Option<i64>, f64) = conn.query_row(
                "SELECT entry_id, created_by, value FROM readings WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let entry = load_entry(conn, &user, entry_id)?;
            if !(user.can("entries.delete") || by == Some(user.id)) {
                return Err(AppError::Forbidden);
            }
            conn.execute("DELETE FROM readings WHERE id = ?1", [id])?;
            log_removal(
                conn,
                &user,
                &entry,
                "entry.reading_removed",
                value.to_string(),
            )?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

#[derive(Deserialize)]
pub struct CommentInput {
    body: String,
}

pub async fn add_comment(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Json(input): Json<CommentInput>,
) -> AppResult<Json<Value>> {
    user.require("comments.add")?;
    let body = input.body.trim().to_string();
    if body.is_empty() || body.len() > 10_000 {
        return Err(AppError::bad("Write a comment up to 10,000 characters."));
    }
    state
        .db
        .call(move |conn| {
            let e = load_entry(conn, &user, id)?;
            let tx = conn.transaction()?;
            tx.execute(
                &format!("INSERT INTO comments (id, entry_id, user_id, body, created_at) VALUES ({}, ?1, ?2, ?3, ?4)", next_by_clock("comments")),
                params![id, user.id, body, now()],
            )?;
            let cid = tx.last_insert_rowid();
            let preview: String = body.chars().take(140).collect();
            activity::log(&tx, Some(user.id), Act {
                action: "entry.commented",
                entry_id: Some(id),
                entry_kind: Some(&e.kind),
                entry_title: &e.title,
                visibility: e.visibility.as_str(),
                team_id: e.team_id,
                detail: preview,
            })?;
            tx.commit()?;
            Ok(Json(json!({ "id": cid })))
        })
        .await
}

pub async fn delete_comment(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    state
        .db
        .write(move |conn| {
            let (entry_id, by): (i64, Option<i64>) = conn.query_row(
                "SELECT entry_id, user_id FROM comments WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let entry = load_entry(conn, &user, entry_id)?;
            if !(user.can("entries.delete") || by == Some(user.id)) {
                return Err(AppError::Forbidden);
            }
            conn.execute("DELETE FROM comments WHERE id = ?1", [id])?;
            // Not what it said: it was removed for a reason.
            log_removal(conn, &user, &entry, "entry.comment_removed", String::new())?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_query_quotes_every_word() {
        assert_eq!(fts_query("boss fight").unwrap(), "\"boss\"* \"fight\"*");
        assert_eq!(
            fts_query("\"); DROP TABLE x; --").unwrap(),
            "\"DROP\"* \"TABLE\"* \"x\"* \"--\"*"
        );
        assert!(fts_query("  ").is_none());
    }

    #[test]
    fn tags_are_normalized() {
        let t = clean_tags(&["#Art".into(), "level design".into(), "art".into()]).unwrap();
        assert_eq!(t, vec!["art", "level-design"]);
        assert!(clean_tags(&["no/slash".into()]).is_err());
    }

    #[test]
    fn urls_must_be_web_links() {
        assert!(clean_url("javascript:alert(1)").is_err());
        assert!(clean_url("data:text/html,hi").is_err());
        assert_eq!(
            clean_url("https://meet.example/abc").unwrap(),
            "https://meet.example/abc"
        );
        assert_eq!(clean_url("").unwrap(), "");
    }

    #[test]
    fn dates_normalize_to_utc() {
        assert_eq!(
            clean_date("2026-03-14T09:30:00-05:00", false).unwrap(),
            "2026-03-14T14:30:00Z"
        );
        assert_eq!(clean_date("2026-03-14", true).unwrap(), "2026-03-14");
        assert!(clean_date("tomorrow", true).is_err());
    }

    #[test]
    fn monitor_thresholds() {
        let d = json!({ "warn_below": 10.0, "warn_above": 50.0 });
        assert_eq!(monitor_status(&d, None), "no_data");
        assert_eq!(monitor_status(&d, Some(5.0)), "warn");
        assert_eq!(monitor_status(&d, Some(20.0)), "ok");
        assert_eq!(monitor_status(&d, Some(60.0)), "warn");
    }
}
