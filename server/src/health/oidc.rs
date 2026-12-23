//! Verifies GitHub Actions OIDC tokens. A job with `id-token: write` can ask
//! GitHub for a short-lived JWT naming its repository, commit, ref and run.
//! GitHub signs it; we check the signature against GitHub's published keys,
//! so nobody can claim to be a repository they don't run workflows in.

use std::collections::HashMap;
use std::sync::Mutex;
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
    keys: Mutex<Keys>,
}

#[derive(Default)]
struct Keys {
    by_kid: HashMap<String, DecodingKey>,
    fetched: Option<Instant>,
}

/// Keys are refetched at most this often, even when a token names an unknown
/// key id, so bad tokens can't make us hammer GitHub.
const REFETCH_AFTER: Duration = Duration::from_secs(60);
const MAX_AGE: Duration = Duration::from_secs(3600);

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

impl OidcVerifier {
    pub fn new(issuer: &str, audience: &str, jwks_url: &str) -> Self {
        OidcVerifier {
            issuer: issuer.to_string(),
            audience: audience.to_string(),
            jwks_url: jwks_url.to_string(),
            keys: Mutex::new(Keys::default()),
        }
    }

    pub fn audience(&self) -> &str {
        &self.audience
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Keys> {
        self.keys.lock().unwrap_or_else(|p| p.into_inner())
    }

    async fn key(&self, http: &reqwest::Client, kid: &str) -> Result<DecodingKey, String> {
        {
            let k = self.lock();
            let fresh = k.fetched.is_some_and(|t| t.elapsed() < MAX_AGE);
            if fresh && let Some(key) = k.by_kid.get(kid) {
                return Ok(key.clone());
            }
            if k.fetched.is_some_and(|t| t.elapsed() < REFETCH_AFTER) {
                return k
                    .by_kid
                    .get(kid)
                    .cloned()
                    .ok_or_else(|| "The token is signed with an unknown key.".to_string());
            }
        }
        let jwks: Jwks = http
            .get(&self.jwks_url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("Couldn't fetch GitHub's signing keys: {e}"))?
            .json()
            .await
            .map_err(|e| format!("GitHub's signing keys didn't parse: {e}"))?;
        let mut by_kid = HashMap::new();
        for k in jwks.keys {
            if let (Some(kid), "RSA", Some(n), Some(e)) = (k.kid, k.kty.as_str(), k.n, k.e)
                && let Ok(key) = DecodingKey::from_rsa_components(&n, &e)
            {
                by_kid.insert(kid, key);
            }
        }
        let mut k = self.lock();
        k.by_kid = by_kid;
        k.fetched = Some(Instant::now());
        k.by_kid
            .get(kid)
            .cloned()
            .ok_or_else(|| "The token is signed with an unknown key.".to_string())
    }

    /// Checks signature, issuer, audience and expiry, and returns the claims.
    /// Binding the claims to a project and report is the caller's job.
    pub async fn verify(
        &self,
        http: &reqwest::Client,
        token: &str,
    ) -> Result<GithubClaims, String> {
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
