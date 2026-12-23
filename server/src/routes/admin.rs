//! Admin tools.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use hyper::body::Frame;
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::AppState;
use crate::activity::{self, Act};
use crate::auth::CurrentUser;
use crate::db::{ExtraReader, now};
use crate::error::{AppError, AppResult};

/// What an export holds, with the secret columns it leaves out.
const TABLES: &[(&str, &[&str])] = &[
    ("users", &["password_hash", "calendar_token_hash"]),
    ("teams", &[]),
    ("team_members", &[]),
    ("positions", &[]),
    ("position_terms", &[]),
    ("bodies", &[]),
    ("motions", &[]),
    ("votes", &[]),
    ("regulations", &[]),
    ("regulation_versions", &[]),
    ("info_types", &[]),
    ("entries", &[]),
    ("entry_tags", &[]),
    ("readings", &[]),
    ("comments", &[]),
    ("activity", &[]),
];
const CHUNK: usize = 64 * 1024;
/// While an export reads, the write-ahead log can't be emptied.
const LONGEST: Duration = Duration::from_secs(600);

/// Writes the export as JSON, handing it on a piece at a time.
fn write_export(
    conn: &Connection,
    mut send: impl FnMut(Vec<u8>) -> AppResult<()>,
) -> AppResult<()> {
    let mut out = Vec::with_capacity(CHUNK * 2);
    let head = json!({ "exported_at": now(), "format": "roma-dashboard-export", "version": 1 })
        .to_string();
    out.extend_from_slice(head.trim_end_matches('}').as_bytes());
    for (table, skip) in TABLES {
        out.extend_from_slice(format!(",\"{table}\":[").as_bytes());
        let mut stmt = conn.prepare(&format!("SELECT * FROM {table}"))?;
        let names: Vec<String> = stmt.column_names().map(str::to_string).collect();
        let mut rows = stmt.query([])?;
        let mut first = true;
        while let Some(r) = rows.next()? {
            let mut m = Map::new();
            for (i, n) in names.iter().enumerate() {
                if skip.contains(&n.as_str()) {
                    continue;
                }
                let v = match r.get_ref(i)? {
                    ValueRef::Null | ValueRef::Blob(_) => Value::Null,
                    ValueRef::Integer(i) => json!(i),
                    ValueRef::Real(f) => json!(f),
                    ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                };
                m.insert(n.clone(), v);
            }
            if !first {
                out.push(b',');
            }
            first = false;
            serde_json::to_writer(&mut out, &m)?;
            if out.len() >= CHUNK {
                send(std::mem::replace(&mut out, Vec::with_capacity(CHUNK * 2)))?;
            }
        }
        out.push(b']');
    }
    out.push(b'}');
    send(out)
}

/// Blocks until all of it is taken, or `longest` has passed.
fn send_export(reader: &ExtraReader, tx: &mpsc::Sender<io::Result<Bytes>>, longest: Duration) {
    let start = Instant::now();
    let done = reader.read(|conn| {
        write_export(conn, |piece| {
            if start.elapsed() >= longest {
                return Err(AppError::internal("the download took too long"));
            }
            tx.blocking_send(Ok(piece.into()))
                .map_err(|_| AppError::internal("the client left"))
        })
    });
    if let Err(e) = done {
        tracing::warn!(?e, "an export ended early");
        // Cuts the answer off, so half a file can't pass for one.
        let _ = tx.blocking_send(Err(io::Error::other("export failed")));
    }
}

/// An answer written while it is being sent.
struct Pieces(mpsc::Receiver<io::Result<Bytes>>);

impl hyper::body::Body for Pieces {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        let piece = self.0.poll_recv(cx);
        piece.map(|p| p.map(|bytes| bytes.map(Frame::data)))
    }
}

/// A JSON copy of everything people entered. Password hashes, session,
/// invite and feed tokens and the Google refresh token are left out.
pub async fn export(State(state): State<AppState>, user: CurrentUser) -> AppResult<Response> {
    user.require("data.export")?;
    let (tx, rx) = mpsc::channel(4);
    let reader = state.db.extra_reader().await?;
    // Before anything leaves, and whether or not all of it arrives.
    state
        .db
        .write(move |conn| {
            let row = Act::admin("access.exported", "Full export", String::new());
            activity::log(conn, Some(user.id), row)
        })
        .await?;
    match reader {
        Some(reader) => {
            tokio::task::spawn_blocking(move || send_export(&reader, &tx, LONGEST));
        }
        None => {
            // In memory: only the one connection sees it, so all at once.
            let whole = state.db.read(|conn| {
                let mut all = vec![];
                write_export(conn, |mut piece| {
                    all.append(&mut piece);
                    Ok(())
                })?;
                Ok(all)
            });
            let _ = tx.send(Ok(whole.await?.into())).await;
        }
    }
    let name = format!(
        "attachment; filename=\"dashboard-export-{}.json\"",
        &now()[..10]
    );
    let headers = [
        (header::CONTENT_DISPOSITION, name.as_str()),
        (header::CONTENT_TYPE, "application/json"),
    ];
    Ok((headers, Body::new(Pieces(rx))).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    /// The log can't be emptied while an export reads, so it has an end, and
    /// what was sent by then doesn't look finished.
    #[tokio::test]
    async fn an_export_that_takes_too_long_is_cut_off() {
        let dir = std::env::temp_dir().join(format!("dash-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("t.sqlite3")).unwrap();
        for (longest, whole) in [(LONGEST, true), (Duration::ZERO, false)] {
            let reader = db.extra_reader().await.unwrap().unwrap();
            let (tx, mut rx) = mpsc::channel(4);
            tokio::task::spawn_blocking(move || send_export(&reader, &tx, longest));
            let mut last = None;
            while let Some(piece) = rx.recv().await {
                last = Some(piece.is_ok());
            }
            assert_eq!(last, Some(whole), "{longest:?}");
        }
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
