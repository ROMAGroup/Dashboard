//! Runtime configuration. Everything comes from environment variables so that
//! no server detail or secret ever lives in the repository.
//! The full list with defaults is in `.env.example` at the repo root.

use std::net::SocketAddr;
use std::path::PathBuf;

use crate::health::store::MB;

/// Parses `KEY=value` lines. Blank lines and `#` comments are skipped;
/// matching single or double quotes around a value are removed.
pub fn parse_env_file(text: &str) -> std::collections::HashMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("export ").unwrap_or(l).split_once('='))
        .map(|(k, v)| {
            let v = v.trim();
            let v = if v.len() >= 2
                && ((v.starts_with('"') && v.ends_with('"'))
                    || (v.starts_with('\'') && v.ends_with('\'')))
            {
                &v[1..v.len() - 1]
            } else {
                v
            };
            (k.trim().to_string(), v.to_string())
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct Config {
    /// Address the HTTP server binds to.
    pub bind: SocketAddr,
    /// Path to the SQLite database file.
    pub database_path: PathBuf,
    /// Directory holding the built web app (`web/dist`). Optional so the API
    /// can run on its own in development.
    pub web_dir: Option<PathBuf>,
    /// Public origin users reach the app at, e.g. `https://dash.example.org`.
    /// Used for the Origin check on writes, OAuth redirects and feed links.
    pub public_origin: String,
    /// Mark the session cookie `Secure` and use the `__Host-` prefix.
    /// Only turn off for local development over plain HTTP.
    pub cookie_secure: bool,
    /// Trust `X-Forwarded-For` for the client IP (only behind your own proxy).
    pub trust_proxy: bool,
    /// Optional fixed first-run setup code. When unset a random one is
    /// generated and printed to the log while no account exists.
    pub setup_token: Option<String>,
    /// 32-byte key (hex or base64) used to encrypt stored OAuth tokens.
    pub secret_key: Option<[u8; 32]>,
    pub google: Option<GoogleConfig>,
    /// Name shown in the app header and page titles.
    pub studio_name: String,
    pub health: HealthConfig,
}

/// Software health: who may send CI reports and how long details are kept.
#[derive(Clone, Debug)]
pub struct HealthConfig {
    /// Audience GitHub Actions OIDC tokens must be issued for. Defaults to the
    /// public origin.
    pub oidc_audience: String,
    pub oidc_issuer: String,
    pub oidc_jwks_url: String,
    /// GitHub owners (organisations or users) allowed to send verified
    /// reports. Empty allows any owner whose repository a project names.
    pub github_owners: Vec<String>,
    /// Days to keep failure excerpts and diagnostic samples. Counts stay.
    pub detail_retention_days: u32,
    /// Bytes of reports a project may add a day. None is no limit.
    pub daily_bytes: Option<i64>,
    /// Days to keep whole reports. None, the default, keeps them for good.
    pub keep_days: Option<u32>,
    /// The one repository (`owner/name`) whose scheduled `main` workflow may
    /// send the agent scoreboard. None turns the upload off.
    pub agent_scores_repo: Option<String>,
}

#[derive(Clone, Debug)]
pub struct GoogleConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_url: String,
    /// Minutes between automatic syncs. 0 turns automatic sync off.
    pub sync_minutes: u64,
    /// Overridable endpoints so tests can point at a local fake.
    pub auth_url: String,
    pub token_url: String,
    pub api_base: String,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Configuration for the installed app: environment variables first, then
    /// `dashboard.env` next to the program (or the file `DASHBOARD_CONFIG`
    /// names), then defaults for the install folder layout
    /// (`web/` and `data/` beside the program).
    pub fn load() -> Result<Self, String> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(PathBuf::from));
        let file = std::env::var("DASHBOARD_CONFIG")
            .ok()
            .map(PathBuf::from)
            .or_else(|| exe_dir.as_ref().map(|d| d.join("dashboard.env")))
            .filter(|p| p.is_file());
        let from_file = match &file {
            Some(p) => {
                let text = std::fs::read_to_string(p)
                    .map_err(|e| format!("reading {}: {e}", p.display()))?;
                parse_env_file(&text)
            }
            None => Default::default(),
        };
        let mut defaults = std::collections::HashMap::new();
        if let Some(dir) = exe_dir.filter(|d| d.join("web").join("index.html").is_file()) {
            let data = dir.join("data");
            crate::backup::create_private_dir(&data)
                .map_err(|e| format!("creating {}: {e}", data.display()))?;
            defaults.insert("DASHBOARD_WEB_DIR", dir.join("web").display().to_string());
            defaults.insert(
                "DASHBOARD_DATABASE",
                data.join("dashboard.sqlite3").display().to_string(),
            );
        }
        Self::from_lookup(|k| {
            std::env::var(k)
                .ok()
                .or_else(|| from_file.get(k).cloned())
                .or_else(|| defaults.get(k).cloned())
        })
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let non_empty = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let bind = non_empty("DASHBOARD_BIND")
            .unwrap_or_else(|| "127.0.0.1:8080".into())
            .parse()
            .map_err(|e| format!("DASHBOARD_BIND: {e}"))?;
        let database_path = non_empty("DASHBOARD_DATABASE")
            .unwrap_or_else(|| "dashboard.sqlite3".into())
            .into();
        let web_dir = non_empty("DASHBOARD_WEB_DIR").map(PathBuf::from);
        let public_origin = non_empty("DASHBOARD_PUBLIC_ORIGIN")
            .unwrap_or_else(|| "http://localhost:8080".into())
            .trim_end_matches('/')
            .to_string();
        url::Url::parse(&public_origin).map_err(|e| format!("DASHBOARD_PUBLIC_ORIGIN: {e}"))?;
        let cookie_secure = parse_bool(non_empty("DASHBOARD_COOKIE_SECURE"), true)?;
        let trust_proxy = parse_bool(non_empty("DASHBOARD_TRUST_PROXY"), false)?;
        let setup_token = non_empty("DASHBOARD_SETUP_TOKEN");
        if let Some(t) = &setup_token
            && t.len() < 16
        {
            return Err("DASHBOARD_SETUP_TOKEN must be at least 16 characters".into());
        }
        let secret_key = match non_empty("DASHBOARD_SECRET_KEY") {
            Some(v) => Some(parse_key(&v)?),
            None => None,
        };

        let google = match (
            non_empty("GOOGLE_CLIENT_ID"),
            non_empty("GOOGLE_CLIENT_SECRET"),
        ) {
            (Some(client_id), Some(client_secret)) => {
                if secret_key.is_none() {
                    return Err(
                        "Google Calendar sync needs DASHBOARD_SECRET_KEY to encrypt its tokens"
                            .into(),
                    );
                }
                Some(GoogleConfig {
                    client_id,
                    client_secret,
                    redirect_url: non_empty("GOOGLE_REDIRECT_URL")
                        .unwrap_or_else(|| format!("{public_origin}/api/google/callback")),
                    sync_minutes: non_empty("GOOGLE_SYNC_MINUTES")
                        .map(|v| {
                            v.parse()
                                .map_err(|_| "GOOGLE_SYNC_MINUTES must be a number")
                        })
                        .transpose()?
                        .unwrap_or(15),
                    auth_url: non_empty("GOOGLE_AUTH_URL")
                        .unwrap_or_else(|| "https://accounts.google.com/o/oauth2/v2/auth".into()),
                    token_url: non_empty("GOOGLE_TOKEN_URL")
                        .unwrap_or_else(|| "https://oauth2.googleapis.com/token".into()),
                    api_base: non_empty("GOOGLE_API_BASE")
                        .unwrap_or_else(|| "https://www.googleapis.com/calendar/v3".into()),
                })
            }
            (None, None) => None,
            _ => {
                return Err(
                    "Set both GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET, or neither".into(),
                );
            }
        };

        let oidc_issuer = non_empty("HEALTH_OIDC_ISSUER")
            .unwrap_or_else(|| "https://token.actions.githubusercontent.com".into())
            .trim_end_matches('/')
            .to_string();
        let health = HealthConfig {
            oidc_audience: non_empty("HEALTH_OIDC_AUDIENCE")
                .unwrap_or_else(|| public_origin.clone()),
            oidc_jwks_url: non_empty("HEALTH_OIDC_JWKS_URL")
                .unwrap_or_else(|| format!("{oidc_issuer}/.well-known/jwks")),
            oidc_issuer,
            github_owners: non_empty("HEALTH_GITHUB_OWNERS")
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            detail_retention_days: non_empty("HEALTH_DETAIL_RETENTION_DAYS")
                .map(|v| {
                    v.parse()
                        .map_err(|_| "HEALTH_DETAIL_RETENTION_DAYS must be a number of days")
                })
                .transpose()?
                .unwrap_or(90),
            daily_bytes: match non_empty("HEALTH_DAILY_MB").map(|v| v.parse::<u32>()) {
                None => Some(200 * MB),
                Some(Ok(0)) => None,
                Some(Ok(mb)) => Some(i64::from(mb) * MB),
                Some(Err(_)) => return Err("HEALTH_DAILY_MB must be a number of MB".into()),
            },
            // It deletes, so a slip of the pen must not be an answer.
            keep_days: match non_empty("HEALTH_KEEP_DAYS").map(|v| v.parse::<u32>()) {
                None | Some(Ok(0)) => None,
                Some(Ok(days)) if days >= 30 => Some(days),
                Some(_) => {
                    return Err(
                        "HEALTH_KEEP_DAYS must be a number of days, 30 or more, or 0 to keep reports for good"
                            .into(),
                    );
                }
            },
            agent_scores_repo: non_empty("AGENT_SCORES_REPOSITORY"),
        };

        Ok(Config {
            bind,
            database_path,
            web_dir,
            public_origin,
            cookie_secure,
            trust_proxy,
            setup_token,
            secret_key,
            google,
            studio_name: non_empty("DASHBOARD_STUDIO_NAME").unwrap_or_else(|| "ROMA".into()),
            health,
        })
    }

    pub fn session_cookie_name(&self) -> &'static str {
        if self.cookie_secure {
            "__Host-roma_session"
        } else {
            "roma_session"
        }
    }

    pub fn device_cookie_name(&self) -> &'static str {
        if self.cookie_secure {
            "__Host-roma_device"
        } else {
            "roma_device"
        }
    }

    /// A config for tests: in-memory friendly, no Google, insecure cookies.
    pub fn for_tests() -> Self {
        Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            database_path: ":memory:".into(),
            web_dir: None,
            public_origin: "http://localhost:8080".into(),
            cookie_secure: false,
            trust_proxy: false,
            setup_token: Some("test-setup-token-123456".into()),
            secret_key: Some([7u8; 32]),
            google: None,
            studio_name: "ROMA".into(),
            health: HealthConfig {
                oidc_audience: "http://localhost:8080".into(),
                oidc_issuer: "https://token.actions.githubusercontent.com".into(),
                oidc_jwks_url: "http://127.0.0.1:9/jwks".into(),
                github_owners: vec![],
                detail_retention_days: 90,
                daily_bytes: None,
                keep_days: None,
                agent_scores_repo: None,
            },
        }
    }
}

fn parse_bool(v: Option<String>, default: bool) -> Result<bool, String> {
    match v.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None => Ok(default),
        Some("1" | "true" | "yes" | "on") => Ok(true),
        Some("0" | "false" | "no" | "off") => Ok(false),
        Some(other) => Err(format!("expected true or false, got {other:?}")),
    }
}

fn parse_key(v: &str) -> Result<[u8; 32], String> {
    use base64::Engine;
    let v = v.trim();
    let bytes = hex::decode(v)
        .ok()
        .or_else(|| base64::engine::general_purpose::STANDARD.decode(v).ok())
        .ok_or("DASHBOARD_SECRET_KEY must be 32 bytes as hex or base64")?;
    bytes
        .try_into()
        .map_err(|_| "DASHBOARD_SECRET_KEY must decode to exactly 32 bytes".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn env_file_parsing() {
        let m = parse_env_file(
            "# comment\n\nDASHBOARD_BIND=0.0.0.0:8080\nexport A = \"quoted value\"\nB='x=y'\nnot a pair\n",
        );
        assert_eq!(m["DASHBOARD_BIND"], "0.0.0.0:8080");
        assert_eq!(m["A"], "quoted value");
        assert_eq!(m["B"], "x=y");
        assert_eq!(m.len(), 3);
    }

    fn cfg(pairs: &[(&str, &str)]) -> Result<Config, String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn defaults_are_secure() {
        let c = cfg(&[]).unwrap();
        assert!(c.cookie_secure);
        assert!(!c.trust_proxy);
        assert!(c.google.is_none());
        assert_eq!(c.session_cookie_name(), "__Host-roma_session");
    }

    #[test]
    fn google_requires_both_ids_and_a_key() {
        assert!(cfg(&[("GOOGLE_CLIENT_ID", "x")]).is_err());
        assert!(cfg(&[("GOOGLE_CLIENT_ID", "x"), ("GOOGLE_CLIENT_SECRET", "y")]).is_err());
        let key = "00".repeat(32);
        let c = cfg(&[
            ("GOOGLE_CLIENT_ID", "x"),
            ("GOOGLE_CLIENT_SECRET", "y"),
            ("DASHBOARD_SECRET_KEY", &key),
        ])
        .unwrap();
        let g = c.google.unwrap();
        assert_eq!(g.redirect_url, "http://localhost:8080/api/google/callback");
        assert_eq!(g.sync_minutes, 15);
    }

    #[test]
    fn reports_are_kept_for_good_unless_asked() {
        assert_eq!(cfg(&[]).unwrap().health.keep_days, None);
        assert_eq!(cfg(&[]).unwrap().health.daily_bytes, Some(200 * MB));
        let keep = |v: &str| cfg(&[("HEALTH_KEEP_DAYS", v)]).map(|c| c.health.keep_days);
        assert_eq!(keep("0"), Ok(None));
        assert_eq!(keep("365"), Ok(Some(365)));
        for slip in ["3", "29", "-1", "1 year", "x"] {
            assert!(keep(slip).is_err(), "{slip}");
        }
        let daily = |v: &str| cfg(&[("HEALTH_DAILY_MB", v)]).map(|c| c.health.daily_bytes);
        assert_eq!(daily("0"), Ok(None));
        assert_eq!(daily("1"), Ok(Some(MB)));
        assert!(daily("lots").is_err());
    }

    #[test]
    fn rejects_short_setup_token_and_bad_key() {
        assert!(cfg(&[("DASHBOARD_SETUP_TOKEN", "short")]).is_err());
        assert!(cfg(&[("DASHBOARD_SECRET_KEY", "abcd")]).is_err());
    }
}
