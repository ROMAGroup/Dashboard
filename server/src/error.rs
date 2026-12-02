use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// Errors returned by handlers. Internal details are logged, never sent.
#[derive(Debug)]
pub enum AppError {
    BadRequest(String),
    Unauthorized,
    /// Not signed in or bad credentials, with a specific message (API clients).
    Auth(String),
    Forbidden,
    /// Signed in but not allowed, with a specific message.
    Denied(String),
    NotFound,
    Conflict(String),
    TooManyRequests,
    Unavailable(String),
    Internal(String),
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn bad(msg: impl Into<String>) -> Self {
        AppError::BadRequest(msg.into())
    }
    pub fn internal(msg: impl std::fmt::Display) -> Self {
        AppError::Internal(msg.to_string())
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::QueryReturnedNoRows => AppError::NotFound,
            rusqlite::Error::SqliteFailure(ref f, _)
                if f.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                AppError::Conflict("That conflicts with something that already exists.".into())
            }
            other => AppError::Internal(format!("database: {other}")),
        }
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        AppError::Internal(format!("json: {e}"))
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            AppError::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, "Sign in to continue.".into()),
            AppError::Auth(m) => (StatusCode::UNAUTHORIZED, m),
            AppError::Denied(m) => (StatusCode::FORBIDDEN, m),
            AppError::Forbidden => (
                StatusCode::FORBIDDEN,
                "You don't have permission to do that.".into(),
            ),
            AppError::NotFound => (StatusCode::NOT_FOUND, "Not found.".into()),
            AppError::Conflict(m) => (StatusCode::CONFLICT, m),
            AppError::TooManyRequests => (
                StatusCode::TOO_MANY_REQUESTS,
                "Too many attempts. Wait a few minutes and try again.".into(),
            ),
            AppError::Unavailable(m) => (StatusCode::SERVICE_UNAVAILABLE, m),
            AppError::Internal(detail) => {
                tracing::error!(%detail, "internal error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Something went wrong on the server.".into(),
                )
            }
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}
