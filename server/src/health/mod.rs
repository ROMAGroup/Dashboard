//! Software health: CI reports from every ROMA repository, a policy engine
//! that turns them into a status, status badges, and the `/v1` API.
//!
//! - `engine` and `policy` decide (pure, no I/O).
//! - `badge` draws (pure, deterministic SVG).
//! - `store` reads and writes the database.
//! - `oidc` verifies GitHub Actions identity tokens.
//! - `uploads` limits how often reports come, by who sends them.
//! - `routes` is the HTTP surface: `/v1`, the badge paths, and `/api/projects`.

pub mod badge;
pub mod engine;
pub mod oidc;
pub mod policy;
pub mod public;
pub mod routes;
pub mod seed;
pub mod store;
pub mod uploads;
