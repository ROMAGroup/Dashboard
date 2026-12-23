//! How often uploads may come. Whoever proves who they are is counted by
//! that, everyone else by their network. So a token that is right gets
//! through whatever others do from the same address.

use std::net::SocketAddr;

use axum::http::HeaderMap;
use rusqlite::{OptionalExtension, params};

use super::routes::{TEN_MIN, bearer};
use crate::error::{AppError, AppResult};
use crate::{AppState, auth, crypto};

/// What one upload route allows in ten minutes.
pub struct Limits {
    /// Starts every key, so that no two routes share a count.
    pub route: &'static str,
    pub uploads: usize,
    pub refusals: usize,
}

/// One upload, from its arrival until its sender is known.
pub struct Upload<'a> {
    state: &'a AppState,
    limits: Limits,
    network: String,
}

/// A project's ingest token that is right.
pub struct IngestToken {
    pub id: i64,
    pub project_id: i64,
}

impl<'a> Upload<'a> {
    pub fn new(
        state: &'a AppState,
        limits: Limits,
        headers: &HeaderMap,
        peer: SocketAddr,
    ) -> Upload<'a> {
        Upload {
            state,
            limits,
            network: auth::client_network(headers, peer, state.config.trust_proxy),
        }
    }

    fn key(&self, what: &str, who: &str) -> String {
        format!("{}{what}:{who}", self.limits.route)
    }

    /// The answer to an upload that proved nothing. Past the network's limit
    /// it is the same whatever was wrong.
    pub fn refuse(&self, e: AppError) -> AppError {
        // That we can't tell right now is nobody's fault.
        if matches!(e, AppError::Unavailable(_)) {
            return e;
        }
        let limiter = &self.state.ingest_limiter;
        let over = self.is_over();
        limiter.allow(&self.key("ip", &self.network), self.limits.uploads, TEN_MIN);
        if matches!(
            e,
            AppError::Auth(_) | AppError::Denied(_) | AppError::Conflict(_)
        ) {
            let fails = self.key("authfail", &self.network);
            limiter.allow(&fails, self.limits.refusals, TEN_MIN);
        }
        if over { AppError::TooManyRequests } else { e }
    }

    fn is_over(&self) -> bool {
        let limiter = &self.state.ingest_limiter;
        limiter.count(&self.key("ip", &self.network), TEN_MIN) >= self.limits.uploads
            || limiter.count(&self.key("authfail", &self.network), TEN_MIN) >= self.limits.refusals
    }

    /// Counts an upload by who sent it: a token, or a repository.
    pub fn is_from(&self, who: &str) -> AppResult<()> {
        let key = self.key("from", who);
        if self
            .state
            .ingest_limiter
            .allow(&key, self.limits.uploads, TEN_MIN)
        {
            Ok(())
        } else {
            Err(AppError::TooManyRequests)
        }
    }

    /// The `Authorization: Bearer` token, or a refusal that says `missing`.
    pub fn bearer(&self, headers: &HeaderMap, missing: &str) -> AppResult<String> {
        bearer(headers).ok_or_else(|| self.refuse(AppError::Auth(missing.into())))
    }

    /// Looks an ingest token up. Past the network's limit a made-up one is
    /// refused from memory, so a flood of them costs the database nothing.
    pub async fn ingest_token(&self, token: &str) -> AppResult<IngestToken> {
        let wrong = || {
            self.refuse(AppError::Auth(
                "That ingest token isn't valid or was revoked.".into(),
            ))
        };
        let hash = crypto::hash_token(token);
        if self.is_over() && !self.state.strangers.has_token(&hash) {
            return Err(wrong());
        }
        let found = self
            .state
            .db
            .read(move |c| {
                Ok(c.query_row(
                    "SELECT id, project_id FROM project_tokens
                     WHERE token_hash = ?1 AND scope = 'ingest' AND revoked_at IS NULL",
                    params![hash],
                    |r| {
                        Ok(IngestToken {
                            id: r.get(0)?,
                            project_id: r.get(1)?,
                        })
                    },
                )
                .optional()?)
            })
            .await?;
        found.ok_or_else(wrong)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    fn status(e: AppError) -> StatusCode {
        e.into_response().status()
    }

    #[test]
    fn what_counts_against_a_network() {
        let state = AppState::new(crate::config::Config::for_tests()).unwrap();
        let from = |route, last: u8| {
            let limits = Limits {
                route,
                uploads: 6,
                refusals: 3,
            };
            let peer = SocketAddr::from(([192, 0, 2, last], 1));
            Upload::new(&state, limits, &HeaderMap::new(), peer)
        };
        // Three that prove nothing, whatever way.
        let one = from("a-", 1);
        assert_eq!(status(one.refuse(AppError::Auth("no".into()))), 401);
        assert_eq!(status(one.refuse(AppError::Denied("no".into()))), 403);
        assert_eq!(status(one.refuse(AppError::Conflict("used".into()))), 409);
        assert_eq!(status(one.refuse(AppError::Denied("no".into()))), 429);
        // Not having GitHub's keys is said as it is, and is nobody's fault.
        let two = from("a-", 2);
        for _ in 0..10 {
            let e = || AppError::Unavailable("no keys".into());
            assert_eq!(status(one.refuse(e())), 503);
            assert_eq!(status(two.refuse(e())), 503);
        }
        // One that is only too big counts as an upload.
        for _ in 0..6 {
            assert_eq!(status(two.refuse(AppError::bad("too big"))), 400);
        }
        assert_eq!(status(two.refuse(AppError::bad("too big"))), 429);
        // Another route has counts of its own.
        assert_eq!(
            status(from("b-", 1).refuse(AppError::Auth("no".into()))),
            401
        );
    }
}
