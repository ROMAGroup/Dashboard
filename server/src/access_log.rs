//! Wrong passwords in the history: counted, and written a few times an hour
//! as one line per account, so an attack can't bury the history.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::OptionalExtension;

use crate::AppState;
use crate::activity::{self, Act};
use crate::db::Db;
use crate::error::AppResult;
use crate::serve::Stopping;

const EVERY: Duration = Duration::from_secs(300);

/// Failures by account, and under `None` those for no account at all.
#[derive(Default)]
pub struct WrongPasswords(Mutex<HashMap<Option<i64>, u64>>);

impl WrongPasswords {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Option<i64>, u64>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `None` when the address has no active account. What was typed is not
    /// kept: people type passwords into the wrong box.
    pub fn add(&self, user: Option<i64>) {
        *self.lock().entry(user).or_default() += 1;
    }

    /// Writes what was counted since the last time.
    pub async fn write(&self, db: &Db) -> AppResult<()> {
        let counts = std::mem::take(&mut *self.lock());
        if counts.is_empty() {
            return Ok(());
        }
        let rows = counts.clone();
        let written = db.write(move |conn| {
            for (user, n) in rows {
                let times = if n == 1 {
                    "once".into()
                } else {
                    format!("{n} times")
                };
                let name: Option<String> = conn
                    .query_row("SELECT name FROM users WHERE id = ?1", [user], |r| r.get(0))
                    .optional()?;
                let (title, detail) = match name {
                    Some(name) => (name, format!("gave a wrong password {times}")),
                    None => (
                        "No such account".into(),
                        format!("tried addresses without an account {times}"),
                    ),
                };
                let act = Act::admin("access.failed", &title, detail);
                activity::log_about(conn, None, user, act)?;
            }
            Ok(())
        });
        let written = written.await;
        if written.is_err() {
            let mut now = self.lock();
            for (user, n) in counts {
                *now.entry(user).or_default() += n;
            }
        }
        written
    }
}

/// Writes them every few minutes, and once more when every request has been
/// `answered`: while the server stops, people may still get one wrong.
pub async fn background(state: AppState, answered: Stopping) {
    let mut tick = tokio::time::interval(EVERY);
    loop {
        let last = tokio::select! {
            () = answered.wait() => true,
            _ = tick.tick() => false,
        };
        if let Err(e) = state.wrong_passwords.write(&state.db).await {
            state.watch.worker_failed("writing failed sign-ins", e);
        }
        if last {
            return;
        }
    }
}
