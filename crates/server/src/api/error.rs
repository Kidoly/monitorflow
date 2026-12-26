//! API errors and their JSON rendering.

use std::io;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// What a handler can fail with. The `Display` text is what clients see, so
/// it stays generic; details go to the server log only.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("not found")]
    NotFound,
    /// The body is not the expected JSON.
    #[error("invalid request body")]
    BadRequest,
    /// The request is well-formed but its content is invalid; the message
    /// says why and is safe to show.
    #[error("{0}")]
    Invalid(String),
    /// The request conflicts with existing data; the message says how.
    #[error("{0}")]
    Conflict(String),
    /// The incident is resolved already (ADR-0225).
    #[error("This incident is already resolved.")]
    AlreadyResolved,
    /// A one-time link that was used, replaced or expired; the message
    /// says how to get a new one.
    #[error("{0}")]
    Gone(String),
    /// Over a rate limit; the message says when to try again.
    #[error("{0}")]
    TooManyRequests(String),
    /// No valid session.
    #[error("authentication required")]
    Unauthorized,
    /// Wrong username or password, or a disabled account: one message for
    /// all, so it does not reveal which accounts exist.
    #[error("invalid credentials")]
    InvalidCredentials,
    /// Authenticated, but no role allows the request.
    #[error("forbidden")]
    Forbidden,
    /// A directory took the password, but none of the person's groups gives
    /// access to MonitorFlow (ADR-0145).
    #[error("Your account is in none of the groups that give access to MonitorFlow. Ask your administrator.")]
    NoAccess,
    /// An API key used outside the areas it was made for (ADR-0101).
    #[error("This API key may not use this part of MonitorFlow. Make one for it under Admin › API keys.")]
    KeyScope,
    /// An `Idempotency-Key` sent again with another request (ADR-0101).
    #[error(
        "This Idempotency-Key was already used for another request. Use a new one for each change."
    )]
    IdempotencyKeyReused,
    /// The first request with this `Idempotency-Key` is still running.
    #[error(
        "The first request with this Idempotency-Key is still running. Try again in a moment."
    )]
    IdempotencyInProgress,
    /// What is created would have the short name of another one; the
    /// message says which.
    #[error("{0}")]
    NameTaken(String),
    /// A state-changing request without the CSRF header, or cross-site.
    #[error("cross-site request rejected")]
    CrossSite,
    /// VictoriaMetrics is unreachable, failing or not configured; the
    /// message is logged, not returned.
    #[error("metrics backend unavailable")]
    MetricsUnavailable(String),
    #[error("metrics backend timed out")]
    MetricsTimeout,
    /// VictoriaLogs is unreachable, failing or not configured; the message
    /// is logged, not returned.
    #[error("logs backend unavailable")]
    LogsUnavailable(String),
    #[error("logs backend timed out")]
    LogsTimeout,
    /// The PSA refused or did not answer (ADR-0164); the message says why
    /// in its words and is safe to show.
    #[error("{0}")]
    PsaUnavailable(String),
    /// Wazuh refused or did not answer (ADR-0247); the message is safe to
    /// show.
    #[error("{0}")]
    WazuhUnavailable(String),
    /// A files operation (ADR-0198), or a call of the Processes, Services
    /// or Registry tab (ADR-0241), failed on the agent or its session; the
    /// message says why and is safe to show.
    #[error("{message}")]
    Files {
        status: StatusCode,
        code: &'static str,
        message: String,
    },
    #[error("internal error")]
    Database(#[from] sqlx::Error),
    /// Any other server-side failure; the message is logged, not returned.
    #[error("internal error")]
    Internal(String),
}

impl ApiError {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::BadRequest | Self::Invalid(_) => StatusCode::BAD_REQUEST,
            Self::Conflict(_) | Self::NameTaken(_) | Self::AlreadyResolved => StatusCode::CONFLICT,
            Self::Gone(_) => StatusCode::GONE,
            Self::TooManyRequests(_) => StatusCode::TOO_MANY_REQUESTS,
            Self::Unauthorized | Self::InvalidCredentials => StatusCode::UNAUTHORIZED,
            Self::Forbidden | Self::CrossSite | Self::KeyScope | Self::NoAccess => {
                StatusCode::FORBIDDEN
            }
            Self::IdempotencyKeyReused => StatusCode::UNPROCESSABLE_ENTITY,
            Self::IdempotencyInProgress => StatusCode::CONFLICT,
            Self::MetricsUnavailable(_) => StatusCode::BAD_GATEWAY,
            Self::MetricsTimeout | Self::LogsTimeout => StatusCode::GATEWAY_TIMEOUT,
            Self::LogsUnavailable(_) | Self::PsaUnavailable(_) | Self::WazuhUnavailable(_) => {
                StatusCode::BAD_GATEWAY
            }
            Self::Files { status, .. } => *status,
            Self::Database(_) | Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// Stable, machine-readable name of the error, sent as `code` next to
    /// `error` (ADR-0101). Codes are only ever added, never renamed.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::BadRequest => "invalid_request",
            Self::Invalid(_) => "invalid",
            Self::Conflict(_) => "conflict",
            Self::NameTaken(_) => "name_taken",
            Self::AlreadyResolved => "already_resolved",
            Self::Gone(_) => "gone",
            Self::TooManyRequests(_) => "rate_limited",
            Self::Unauthorized => "unauthenticated",
            Self::InvalidCredentials => "invalid_credentials",
            Self::Forbidden => "forbidden",
            Self::NoAccess => "no_access",
            Self::KeyScope => "api_key_scope",
            Self::IdempotencyKeyReused => "idempotency_key_reused",
            Self::IdempotencyInProgress => "idempotency_in_progress",
            Self::CrossSite => "cross_site",
            Self::MetricsUnavailable(_) => "metrics_unavailable",
            Self::MetricsTimeout => "metrics_timeout",
            Self::LogsUnavailable(_) => "logs_unavailable",
            Self::LogsTimeout => "logs_timeout",
            Self::PsaUnavailable(_) => "psa_unavailable",
            Self::WazuhUnavailable(_) => "wazuh_unavailable",
            Self::Files { code, .. } => code,
            Self::Database(_) | Self::Internal(_) => "internal",
        }
    }
}

/// Every code [`ApiError::code`] can give, for the OpenAPI document.
pub const CODES: [&str; 46] = [
    "invalid_request",
    "invalid",
    "not_found",
    "conflict",
    "name_taken",
    "already_resolved",
    "gone",
    "unauthenticated",
    "invalid_credentials",
    "forbidden",
    "no_access",
    "api_key_scope",
    "cross_site",
    "rate_limited",
    "idempotency_key_reused",
    "idempotency_in_progress",
    "metrics_unavailable",
    "metrics_timeout",
    "logs_unavailable",
    "logs_timeout",
    "psa_unavailable",
    "wazuh_unavailable",
    "internal",
    // Files (ADR-0198).
    "files_off",
    "agent_offline",
    "agent_busy",
    "files_session_closed",
    "exists",
    "permission_denied",
    "not_text",
    "too_large",
    "cross_device",
    "not_a_file",
    "not_a_folder",
    "not_empty",
    "files_failed",
    // Processes, services and registry (ADR-0241).
    "processes_off",
    "services_off",
    "registry_off",
    "changes_off",
    "unsupported",
    "protected",
    "changed",
    "busy",
    "tool_session_closed",
    "tool_failed",
];

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match &self {
            Self::Database(error) => tracing::error!(%error, "API request failed"),
            Self::Internal(error) => tracing::error!(%error, "API request failed"),
            Self::MetricsUnavailable(error) => tracing::warn!(%error, "metric query failed"),
            Self::MetricsTimeout => tracing::warn!("metric query timed out"),
            Self::LogsUnavailable(error) => tracing::warn!(%error, "log query failed"),
            Self::LogsTimeout => tracing::warn!("log query timed out"),
            _ => {}
        }
        let body = json!({ "error": self.to_string(), "code": self.code() });
        (self.status(), Json(body)).into_response()
    }
}

/// Whether an error from `ServeFile::try_call` means the file cannot be
/// found. `try_call` returns these rather than a 404; these are the ones
/// tower-http's own `Service::call` answers with 404, and a handler serving
/// a file keeps to the same answer.
pub(super) fn is_missing_file(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied | io::ErrorKind::NotADirectory
    )
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use tempfile::TempDir;
    use tower_http::services::ServeFile;

    use super::*;

    #[tokio::test]
    async fn the_errors_of_a_file_that_is_not_there_count_as_missing() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("file"), "x").unwrap();
        for path in ["missing", "file/child"] {
            for method in ["GET", "HEAD"] {
                let request = Request::builder()
                    .method(method)
                    .body(Body::empty())
                    .unwrap();
                match ServeFile::new(dir.path().join(path))
                    .try_call(request)
                    .await
                {
                    Ok(response) => panic!("{method} {path}: {}", response.status()),
                    Err(error) => assert!(is_missing_file(&error), "{method} {path}: {error}"),
                }
            }
        }
    }

    #[test]
    fn every_error_has_a_listed_code() {
        let errors = [
            ApiError::NotFound,
            ApiError::BadRequest,
            ApiError::Invalid(String::new()),
            ApiError::Conflict(String::new()),
            ApiError::AlreadyResolved,
            ApiError::Gone(String::new()),
            ApiError::TooManyRequests(String::new()),
            ApiError::Unauthorized,
            ApiError::InvalidCredentials,
            ApiError::Forbidden,
            ApiError::NoAccess,
            ApiError::KeyScope,
            ApiError::NameTaken(String::new()),
            ApiError::IdempotencyKeyReused,
            ApiError::IdempotencyInProgress,
            ApiError::CrossSite,
            ApiError::MetricsUnavailable(String::new()),
            ApiError::MetricsTimeout,
            ApiError::LogsUnavailable(String::new()),
            ApiError::LogsTimeout,
            ApiError::PsaUnavailable(String::new()),
            ApiError::WazuhUnavailable(String::new()),
            ApiError::Internal(String::new()),
        ];
        let mut codes: std::collections::BTreeSet<_> = errors.iter().map(ApiError::code).collect();
        // Files (ADR-0198): what the agent answers, and the session.
        use crate::remote::files::FilesError;
        use monitorflow_common::remote_files::code;
        for agent in [
            code::NOT_FOUND,
            code::EXISTS,
            code::PERMISSION_DENIED,
            code::NOT_TEXT,
            code::TOO_LARGE,
            code::CROSS_DEVICE,
            code::NOT_A_FILE,
            code::NOT_A_FOLDER,
            code::NOT_EMPTY,
            code::FAILED,
        ] {
            codes.insert(super::super::remote_files::agent_code(agent).1);
        }
        for error in [FilesError::AgentBusy, FilesError::Closed(String::new())] {
            codes.insert(super::super::remote_files::files_error(error).code());
        }
        codes.extend(["files_off", "agent_offline"]);
        // The tabs of ADR-0241: what the agent answers, and the host.
        {
            use crate::remote::tools::ToolsError;
            use monitorflow_common::remote_tools::{code, Tool};
            for agent in [
                code::INVALID,
                code::NOT_FOUND,
                code::PROTECTED,
                code::CHANGED,
                code::PERMISSION_DENIED,
                code::CHANGES_OFF,
                code::BUSY,
                code::UNSUPPORTED,
                code::FAILED,
            ] {
                codes.insert(super::super::remote_tools::agent_code(agent).1);
            }
            codes.insert(
                super::super::remote_tools::tools_error(ToolsError::NoAnswer(String::new())).code(),
            );
            for tool in Tool::ALL {
                codes.insert(super::super::remote_tools::off_code(tool));
            }
        }
        assert_eq!(codes, CODES.into_iter().collect());
    }

    #[test]
    fn other_errors_do_not() {
        assert!(is_missing_file(&io::ErrorKind::PermissionDenied.into()));
        for kind in [io::ErrorKind::IsADirectory, io::ErrorKind::Other] {
            assert!(!is_missing_file(&kind.into()), "{kind}");
        }
    }
}
