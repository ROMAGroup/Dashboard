//! Response hardening and cross-site request protection.

use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::error::AppError;

/// Header the web app sends on every write. Browsers cannot attach a custom
/// header to a cross-site request without a CORS preflight, and this server
/// answers no preflights, so a forged form post or fetch from another site
/// is rejected. Together with `SameSite=Strict` cookies and the Origin check
/// this is the CSRF defence.
pub const REQUEST_HEADER: &str = "x-roma-request";

pub async fn csrf_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe && req.uri().path().starts_with("/api/") {
        if req
            .headers()
            .get(REQUEST_HEADER)
            .and_then(|v| v.to_str().ok())
            != Some("1")
        {
            return AppError::Forbidden.into_response();
        }
        if let Some(origin) = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            && origin != state.config.public_origin
        {
            return AppError::Forbidden.into_response();
        }
    }
    next.run(req).await
}

pub async fn security_headers(req: Request, next: Next) -> Response {
    let is_api = req.uri().path().starts_with("/api/");
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    let set = |h: &mut axum::http::HeaderMap, k: &'static str, v: &'static str| {
        h.insert(k, HeaderValue::from_static(v));
    };
    set(
        h,
        "content-security-policy",
        "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
         font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; \
         form-action 'self'; frame-ancestors 'none'",
    );
    set(h, "x-content-type-options", "nosniff");
    set(h, "x-frame-options", "DENY");
    set(h, "referrer-policy", "same-origin");
    set(h, "cross-origin-opener-policy", "same-origin");
    // Badges set `cross-origin` themselves so other sites can embed them.
    if !h.contains_key("cross-origin-resource-policy") {
        set(h, "cross-origin-resource-policy", "same-origin");
    }
    set(
        h,
        "permissions-policy",
        "camera=(), microphone=(), geolocation=(), payment=()",
    );
    if is_api {
        set(h, "cache-control", "no-store");
    }
    res
}

/// HSTS only makes sense when the app is actually served over HTTPS.
pub async fn hsts(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    if state.config.public_origin.starts_with("https://") {
        res.headers_mut().insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }
    res
}
