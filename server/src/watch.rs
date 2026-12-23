//! Whether the server can do its work, and how hard it finds it: for the
//! machine that watches it (`/api/ready`) and for admins.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::AppState;
use crate::auth::CurrentUser;
use crate::db::now;
use crate::error::AppResult;

/// Whoever asks more often gets the last answer.
const KEEP: Duration = Duration::from_secs(5);
const MAX_TIME: Duration = Duration::from_secs(3);

pub struct Watch {
    started_at: String,
    requests: AtomicU64,
    /// Answers by what they mean: 429, 503, and other 5xx.
    limited: AtomicU64,
    busy: AtomicU64,
    failed: AtomicU64,
    /// Background work that ended in an error.
    worker_errors: AtomicU64,
    ready: Mutex<Option<(Instant, bool)>>,
}

impl Default for Watch {
    fn default() -> Self {
        Watch {
            started_at: now(),
            requests: AtomicU64::new(0),
            limited: AtomicU64::new(0),
            busy: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            worker_errors: AtomicU64::new(0),
            ready: Mutex::new(None),
        }
    }
}

impl Watch {
    /// Logs and counts an error nobody is there to be told.
    pub fn worker_failed(&self, what: &str, e: impl std::fmt::Debug) {
        self.worker_errors.fetch_add(1, Ordering::Relaxed);
        tracing::error!(?e, "{what} failed");
    }
}

pub async fn count(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let res = next.run(req).await;
    let w = &state.watch;
    w.requests.fetch_add(1, Ordering::Relaxed);
    let kind = match res.status().as_u16() {
        429 => &w.limited,
        503 => &w.busy,
        500..=599 => &w.failed,
        _ => return res,
    };
    kind.fetch_add(1, Ordering::Relaxed);
    res
}

/// Really reads and really writes, through the same queues as everyone.
async fn works(state: &AppState) -> bool {
    let read = state.db.read(|c| {
        // From the tables people miss first, not only from the schema.
        for sql in [
            "SELECT MAX(id) FROM users",
            "SELECT MAX(id) FROM entries",
            "SELECT MAX(id) FROM activity",
        ] {
            c.query_row(sql, [], |r| r.get::<_, Option<i64>>(0))?;
        }
        Ok(())
    });
    let write = state.db.call(|c| {
        c.execute(
            "INSERT INTO probe (id, at) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET at = excluded.at",
            [now()],
        )?;
        Ok(())
    });
    let both = async {
        read.await?;
        write.await
    };
    match tokio::time::timeout(MAX_TIME, both).await {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            tracing::error!(?e, "not ready: the database doesn't work");
            false
        }
        Err(_) => {
            tracing::error!("not ready: the database took over {MAX_TIME:?}");
            false
        }
    }
}

/// 200 when a request would get what it needs, else 503. Open to everyone, so
/// it says no more than that, and does the work at most every few seconds.
pub async fn ready(State(state): State<AppState>) -> Response {
    let mut last = state.watch.ready.lock().await;
    let ok = match *last {
        _ if state.stopping.started() => false,
        Some((at, ok)) if at.elapsed() < KEEP => ok,
        _ => {
            let ok = works(&state).await;
            *last = Some((Instant::now(), ok));
            ok
        }
    };
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (status, Json(json!({ "ok": ok }))).into_response()
}

/// Counts since the server started.
pub async fn status(State(state): State<AppState>, user: CurrentUser) -> AppResult<Json<Value>> {
    user.require("server.status")?;
    let w = &state.watch;
    let n = |c: &AtomicU64| c.load(Ordering::Relaxed);
    Ok(Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "started_at": w.started_at,
        "requests": n(&w.requests),
        "refused_over_limit": n(&w.limited),
        "refused_busy": n(&w.busy),
        "errors": n(&w.failed),
        "worker_errors": n(&w.worker_errors),
        "passwords_waiting": state.passwords.waiting(),
        "database": state.db.load(),
    })))
}
