//! Verifies GitHub Actions OIDC tokens. A job with `id-token: write` can ask
//! GitHub for a short-lived JWT naming its repository, commit, ref and run.
//! GitHub signs it; we check the signature against GitHub's published keys,
//! so nobody can claim to be a repository they don't run workflows in.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;

/// Claims we use from a GitHub Actions token. GitHub sends more; they are
/// ignored.
#[derive(Clone, Debug, Deserialize)]
pub struct GithubClaims {
    pub jti: String,
    pub exp: i64,
    pub repository: String,
    pub repository_id: String,
    pub repository_owner: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub sha: String,
    pub run_id: String,
    pub run_attempt: String,
    #[serde(default)]
    pub workflow: String,
    #[serde(default)]
    pub event_name: String,
    #[serde(default)]
    pub actor: String,
    #[serde(default)]
    pub runner_environment: String,
}

impl GithubClaims {
    /// The branch the workflow ran for: `main` for `refs/heads/main`,
    /// `pull/12` for `refs/pull/12/merge`, `tag/v1` for tags.
    pub fn branch(&self) -> Option<String> {
        if let Some(b) = self.git_ref.strip_prefix("refs/heads/") {
            return Some(b.to_string());
        }
        if let Some(rest) = self.git_ref.strip_prefix("refs/pull/") {
            let n = rest.split('/').next()?;
            return Some(format!("pull/{n}"));
        }
        if let Some(t) = self.git_ref.strip_prefix("refs/tags/") {
            return Some(format!("tag/{t}"));
        }
        None
    }
}

pub struct OidcVerifier {
    issuer: String,
    audience: String,
    jwks_url: String,
    /// Held while the keys are fetched, so many tokens at once ask once.
    keys: tokio::sync::Mutex<Keys>,
}

#[derive(Default)]
struct Keys {
    by_kid: HashMap<String, DecodingKey>,
    fetched: Option<Instant>,
    /// Fetches that failed since the last good one, and when to try again.
    failures: u32,
    again: Option<Instant>,
}

/// Why a token wasn't accepted.
#[derive(Debug)]
pub enum Refusal {
    /// The token is no good.
    Token(String),
    /// We can't tell, because GitHub's keys can't be had right now. Not the
    /// sender's fault, and nothing to count against them.
    NoKeys,
}

impl From<String> for Refusal {
    fn from(m: String) -> Self {
        Refusal::Token(m)
    }
}

impl From<&str> for Refusal {
    fn from(m: &str) -> Self {
        Refusal::Token(m.into())
    }
}

/// Keys are refetched at most this often, even when a token names an unknown
/// key id, so bad tokens can't make us hammer GitHub.
const REFETCH_AFTER: Duration = Duration::from_secs(60);
const MAX_AGE: Duration = Duration::from_secs(3600);
const FETCH_TIME: Duration = Duration::from_secs(5);

/// The wait after failed fetches: 5, 10, 20... seconds, at most five minutes.
fn fetch_wait(failures: u32) -> Duration {
    Duration::from_secs((5 << failures.saturating_sub(1).min(6)).min(300))
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    kid: Option<String>,
    n: Option<String>,
    e: Option<String>,
}

fn usable(jwks: Jwks) -> HashMap<String, DecodingKey> {
    let key = |k: Jwk| match (k.kid, k.kty.as_str(), k.n, k.e) {
        (Some(kid), "RSA", Some(n), Some(e)) => {
            Some((kid, DecodingKey::from_rsa_components(&n, &e).ok()?))
        }
        _ => None,
    };
    jwks.keys.into_iter().filter_map(key).collect()
}

impl OidcVerifier {
    pub fn new(issuer: &str, audience: &str, jwks_url: &str) -> Self {
        OidcVerifier {
            issuer: issuer.to_string(),
            audience: audience.to_string(),
            jwks_url: jwks_url.to_string(),
            keys: Default::default(),
        }
    }

    pub fn audience(&self) -> &str {
        &self.audience
    }

    async fn key(&self, http: &reqwest::Client, kid: &str) -> Result<DecodingKey, Refusal> {
        let unknown = || Refusal::from("The token is signed with an unknown key.");
        let mut k = self.keys.lock().await;
        let age = k.fetched.map(|t| t.elapsed());
        if age.is_some_and(|a| a < MAX_AGE)
            && let Some(key) = k.by_kid.get(kid)
        {
            return Ok(key.clone());
        }
        if age.is_some_and(|a| a < REFETCH_AFTER) {
            return k.by_kid.get(kid).cloned().ok_or_else(unknown);
        }
        if k.again.is_some_and(|t| Instant::now() < t) {
            return Err(Refusal::NoKeys);
        }
        let fetched = async {
            let res = http.get(&self.jwks_url).timeout(FETCH_TIME).send().await?;
            res.error_for_status()?.json::<Jwks>().await
        };
        let (by_kid, why) = match fetched.await {
            Ok(jwks) => (usable(jwks), "it holds no key we can use".to_string()),
            Err(e) => (HashMap::new(), e.to_string()),
        };
        // An empty list is no more the sender's fault than no list.
        if by_kid.is_empty() {
            k.failures += 1;
            k.again = Some(Instant::now() + fetch_wait(k.failures));
            tracing::warn!(%why, failures = k.failures, "can't get GitHub's signing keys");
            return Err(Refusal::NoKeys);
        }
        *k = Keys {
            by_kid,
            fetched: Some(Instant::now()),
            failures: 0,
            again: None,
        };
        k.by_kid.get(kid).cloned().ok_or_else(unknown)
    }

    /// Checks signature, issuer, audience and expiry, and returns the claims.
    /// Binding the claims to a project and report is the caller's job.
    pub async fn verify(
        &self,
        http: &reqwest::Client,
        token: &str,
    ) -> Result<GithubClaims, Refusal> {
        let header =
            decode_header(token).map_err(|_| "The token isn't a valid JWT.".to_string())?;
        if header.alg != Algorithm::RS256 {
            return Err("The token must be signed with RS256.".into());
        }
        let kid = header.kid.ok_or("The token has no key id.")?;
        let key = self.key(http, &kid).await?;
        let mut v = Validation::new(Algorithm::RS256);
        v.set_issuer(&[&self.issuer]);
        v.set_audience(&[&self.audience]);
        v.set_required_spec_claims(&["exp", "iat", "iss", "aud"]);
        v.leeway = 60;
        let data = decode::<GithubClaims>(token, &key, &v).map_err(|e| {
            use jsonwebtoken::errors::ErrorKind;
            match e.kind() {
                ErrorKind::ExpiredSignature => "The token has expired.".to_string(),
                ErrorKind::InvalidAudience => format!(
                    "The token's audience must be {}. Request the token with that audience.",
                    self.audience
                ),
                ErrorKind::InvalidIssuer => "The token wasn't issued by GitHub Actions.".into(),
                ErrorKind::InvalidSignature => "The token's signature is invalid.".into(),
                _ => format!("The token is invalid: {e}"),
            }
        })?;
        Ok(data.claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims(r: &str) -> GithubClaims {
        GithubClaims {
            jti: "j".into(),
            exp: 0,
            repository: "ROMAGroup/Engine".into(),
            repository_id: "1".into(),
            repository_owner: "ROMAGroup".into(),
            git_ref: r.into(),
            sha: "a".repeat(40),
            run_id: "1".into(),
            run_attempt: "1".into(),
            workflow: String::new(),
            event_name: String::new(),
            actor: String::new(),
            runner_environment: String::new(),
        }
    }

    #[test]
    fn waits_for_keys_grow_and_have_an_end() {
        let waits = [1, 2, 3, 7, 8, 1000].map(|n| fetch_wait(n).as_secs());
        assert_eq!(waits, [5, 10, 20, 300, 300, 300]);
    }

    #[test]
    fn branch_from_ref() {
        assert_eq!(claims("refs/heads/main").branch().as_deref(), Some("main"));
        assert_eq!(
            claims("refs/heads/feature/x").branch().as_deref(),
            Some("feature/x")
        );
        assert_eq!(
            claims("refs/pull/12/merge").branch().as_deref(),
            Some("pull/12")
        );
        assert_eq!(claims("refs/tags/v1").branch().as_deref(), Some("tag/v1"));
        assert_eq!(claims("weird").branch(), None);
    }
}
