//! Password hashing, a few at a time. One hash takes about 20 MB and 20 ms of
//! a core on purpose, so a burst of guesses must neither fill the machine nor
//! hold the database while it waits.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::Semaphore;

use crate::crypto;
use crate::error::{AppError, AppResult};

/// Whose password it is, as far as the place it comes from says.
#[derive(Clone, Copy)]
pub enum Who {
    /// Signed in, holding a working link, or somewhere the account knows.
    Known,
    Stranger,
}

pub struct PasswordWork {
    /// One permit per hash that may run now.
    pub slots: Arc<Semaphore>,
    /// Counted apart, so strangers can't take every place in the queue.
    waiting: [AtomicUsize; 2],
    max_waiting: usize,
    max_wait: Duration,
}

impl Default for PasswordWork {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        PasswordWork::new((cores / 2).clamp(1, 4), 32, Duration::from_secs(5))
    }
}

impl PasswordWork {
    /// `max_waiting` holds for known people and for strangers, each.
    pub fn new(at_once: usize, max_waiting: usize, max_wait: Duration) -> Self {
        PasswordWork {
            slots: Arc::new(Semaphore::new(at_once)),
            waiting: Default::default(),
            max_waiting,
            max_wait,
        }
    }

    /// How many wait for a slot.
    pub fn waiting(&self) -> usize {
        self.waiting.iter().map(|w| w.load(Ordering::SeqCst)).sum()
    }

    /// Runs `f` when a slot is free, or answers "busy" rather than wait long.
    async fn run<R: Send + 'static>(
        &self,
        who: Who,
        f: impl FnOnce() -> R + Send + 'static,
    ) -> AppResult<R> {
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let queue = &self.waiting[who as usize];
        let ahead = queue.fetch_add(1, Ordering::SeqCst);
        let waiting = Waiting(queue); // also when the request is cut off
        if ahead >= self.max_waiting {
            return Err(AppError::Busy);
        }
        let slot = tokio::time::timeout(self.max_wait, self.slots.clone().acquire_owned())
            .await
            .map_err(|_| AppError::Busy)?
            .map_err(AppError::internal)?;
        drop(waiting);
        tokio::task::spawn_blocking(move || {
            // Held until the hash is done, even if nobody waits for it.
            let _slot = slot;
            f()
        })
        .await
        .map_err(|e| AppError::internal(format!("password task: {e}")))
    }

    pub async fn hash(&self, password: String) -> AppResult<String> {
        self.run(Who::Known, move || crypto::hash_password(&password))
            .await?
    }

    /// Checks against `hash`, or spends the same time when there is none.
    pub async fn verify(
        &self,
        who: Who,
        password: String,
        hash: Option<String>,
    ) -> AppResult<bool> {
        self.run(who, move || check(&password, hash.as_deref()))
            .await
    }
}

fn check(password: &str, hash: Option<&str>) -> bool {
    match hash {
        Some(h) => crypto::verify_password(password, h),
        None => {
            crypto::burn_password_check(password);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_full_house_says_busy_and_never_runs_more_at_once() {
        let work = Arc::new(PasswordWork::new(2, 3, Duration::from_secs(20)));
        let (running, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let jobs: Vec<_> = (0..40)
            .map(|_| {
                let (work, running, most) = (work.clone(), running.clone(), most.clone());
                tokio::spawn(async move {
                    work.run(Who::Stranger, move || {
                        let n = running.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(n, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(50));
                        running.fetch_sub(1, Ordering::SeqCst);
                    })
                    .await
                })
            })
            .collect();
        let mut done = 0;
        for j in jobs {
            match j.await.unwrap() {
                Ok(()) => done += 1,
                Err(e) => assert!(matches!(e, AppError::Busy)),
            }
        }
        assert!((2..=8).contains(&done), "{done} ran of 40");
        assert_eq!(most.load(Ordering::SeqCst), 2);
        // Nothing is left counted as waiting.
        assert_eq!(work.waiting(), 0);
        assert!(work.run(Who::Stranger, || ()).await.is_ok());
    }

    #[tokio::test]
    async fn waiting_ends() {
        let work = PasswordWork::new(0, 3, Duration::from_millis(20));
        let answer =
            tokio::time::timeout(Duration::from_secs(10), work.run(Who::Stranger, || ())).await;
        assert!(matches!(answer, Ok(Err(AppError::Busy))));
    }

    #[tokio::test]
    async fn strangers_leave_room_in_the_queue() {
        let work = Arc::new(PasswordWork::new(1, 3, Duration::from_secs(20)));
        let busy = work.slots.clone().acquire_owned().await.unwrap();
        let ask = |who| {
            let work = work.clone();
            tokio::spawn(async move { work.run(who, || ()).await })
        };
        let strangers: Vec<_> = (0..3).map(|_| ask(Who::Stranger)).collect();
        while work.waiting() < 3 {
            tokio::task::yield_now().await;
        }
        let refused = ask(Who::Stranger).await.unwrap();
        assert!(matches!(refused, Err(AppError::Busy)));
        let known = ask(Who::Known);
        while work.waiting() < 4 {
            assert!(!known.is_finished(), "turned away");
            tokio::task::yield_now().await;
        }
        drop(busy);
        for asked in strangers.into_iter().chain([known]) {
            assert!(asked.await.unwrap().is_ok());
        }
    }

    /// Counted, not timed: a wrong password and an account that isn't there
    /// cost the same, so the answer's time doesn't say which it was.
    #[test]
    fn an_unknown_account_costs_a_hash_too() {
        let hash = crypto::hash_password("a long enough password").unwrap();
        for stored in [Some(hash.as_str()), None] {
            check("warm up", stored);
            let before = crypto::CHECKS.get();
            assert!(!check("not the password", stored));
            assert_eq!(crypto::CHECKS.get() - before, 1, "{stored:?}");
        }
    }
}
