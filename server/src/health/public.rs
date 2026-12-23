//! What strangers may ask for without signing in, kept from slowing down
//! everyone who is: so many requests a minute from one network, one at a time
//! on the database, and the costly answers made once for all of them.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};

use super::engine::Evaluation;
use super::routes::RateLimiter;
use super::store::Project;
use crate::db::Db;
use crate::error::{AppError, AppResult};

const MINUTE: Duration = Duration::from_secs(60);
const PER_MINUTE: usize = 240;
/// Answers also depend on the time ("no report for a day"), so none is kept
/// long, even when nothing was written.
const KEEP: Duration = Duration::from_secs(5);
const MAX_WAIT: Duration = Duration::from_secs(5);

pub struct Strangers {
    asked: RateLimiter,
    turn: Arc<Semaphore>,
    /// Hashes of sessions and tokens that were right lately.
    good: std::sync::Mutex<HashSet<String>>,
    /// Hashes of the projects' tokens, revoked ones too: the database says
    /// whether one still counts.
    tokens: std::sync::Mutex<HashSet<String>>,
    /// The project list as sent, by whether it includes archived ones.
    pub lists: Kept<bool, String>,
    /// Public projects as judged, by slug.
    pub projects: Kept<String, Arc<(Project, Evaluation)>>,
}

impl Default for Strangers {
    fn default() -> Self {
        Strangers {
            asked: RateLimiter::default(),
            turn: Arc::new(Semaphore::new(1)),
            good: Default::default(),
            tokens: Default::default(),
            lists: Kept::default(),
            projects: Kept::default(),
        }
    }
}

impl Strangers {
    /// Counts a request from `network`, or refuses it.
    pub fn count(&self, network: &str) -> AppResult<()> {
        if self.asked.allow(network, PER_MINUTE, MINUTE) {
            Ok(())
        } else {
            Err(AppError::TooManyRequests)
        }
    }

    /// Refuses a network that is past its limit before anything is looked up,
    /// or made-up sessions and tokens would keep the database busy for free.
    /// One that was right before is looked up, as it always is.
    pub fn let_look(&self, network: &str, given: Option<&str>) -> AppResult<()> {
        let known = given.is_some_and(|g| self.good().contains(g) || self.has_token(g));
        if known || self.asked.count(network, MINUTE) < PER_MINUTE {
            Ok(())
        } else {
            Err(AppError::TooManyRequests)
        }
    }

    /// Notes a session or token that was just found to be right.
    pub fn is_good(&self, hash: &str) {
        let mut good = self.good();
        if !good.contains(hash) {
            // Only so many are right at once, but new ones keep coming.
            if good.len() >= 10_000 {
                good.clear();
            }
            good.insert(hash.to_string());
        }
    }

    /// Learns the tokens there are, at the start and as each is made. Then a
    /// right one is known as such before it is first used.
    pub fn has_tokens(&self, hashes: impl IntoIterator<Item = String>) {
        self.tokens().extend(hashes);
    }

    pub fn has_token(&self, hash: &str) -> bool {
        self.tokens().contains(hash)
    }

    fn tokens(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.tokens.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn good(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.good.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub async fn turn(&self) -> AppResult<OwnedSemaphorePermit> {
        tokio::time::timeout(MAX_WAIT, self.turn.clone().acquire_owned())
            .await
            .map_err(|_| AppError::Busy)?
            .map_err(AppError::internal)
    }
}

/// Answers that hold while nothing was written since.
pub struct Kept<K, V>(Mutex<Answers<K, V>>);

struct Answers<K, V> {
    version: u64,
    by_key: HashMap<K, (Instant, V)>,
}

impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        Kept(Mutex::new(Answers {
            version: 0,
            by_key: HashMap::new(),
        }))
    }
}

impl<K: std::hash::Hash + Eq, V: Clone> Kept<K, V> {
    /// The kept answer, or the one `make` works out. Whoever asks for the
    /// same meanwhile waits for it instead of working it out as well. `None`
    /// isn't kept, so made-up names take no memory.
    pub async fn get(
        &self,
        db: &Db,
        key: K,
        make: impl Future<Output = AppResult<Option<V>>>,
    ) -> AppResult<Option<V>> {
        let mut answers = tokio::time::timeout(MAX_WAIT, self.0.lock())
            .await
            .map_err(|_| AppError::Busy)?;
        // Before reading, so that a write in between makes this one stale.
        let version = db.version();
        if answers.version != version {
            answers.version = version;
            answers.by_key.clear();
        }
        if let Some((made, v)) = answers.by_key.get(&key)
            && made.elapsed() < KEEP
        {
            return Ok(Some(v.clone()));
        }
        let made = make.await?;
        if let Some(v) = &made {
            answers.by_key.insert(key, (Instant::now(), v.clone()));
        }
        Ok(made)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Also when nothing is written: answers depend on the time of day too.
    #[tokio::test]
    async fn a_kept_answer_ends_by_itself() {
        let db = Db::open(":memory:".as_ref()).unwrap();
        let kept = Kept::<&str, i64>::default();
        let get = async |n| {
            let made = async { Ok(Some(n)) };
            kept.get(&db, "list", made).await.unwrap().unwrap()
        };
        assert_eq!(get(1).await, 1);
        assert_eq!(get(2).await, 1, "worked out again");
        for (at, _) in kept.0.lock().await.by_key.values_mut() {
            *at -= KEEP;
        }
        assert_eq!(get(3).await, 3);
    }
}
