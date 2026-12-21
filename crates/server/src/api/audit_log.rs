//! `GET /api/audit-log/chain`: whether the audit log's hash chain is
//! intact, or where it breaks (ADR-0236). The log spans every customer, so
//! only global administrators read it. A check reads every row, so each
//! central server checks at most once a minute.

use std::time::{Duration, Instant};

use axum::extract::State;
use axum::Json;
use tokio::sync::Mutex;

use super::auth::CurrentUser;
use super::server_update::require_global_admin;
use super::{ApiError, ApiState};
use crate::audit_chain::{self, ChainError, ChainReport};

/// How long an answer is given again instead of checking anew.
pub const FRESH: Duration = Duration::from_secs(60);

/// The last check of this central server. Requests that come while a check
/// runs wait for it instead of starting their own.
#[derive(Debug, Default)]
pub struct ChainCache(Mutex<Option<(Instant, ChainReport)>>);

/// `GET /api/audit-log/chain`.
pub async fn chain(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<Json<ChainReport>, ApiError> {
    require_global_admin(&user)?;
    let mut last = state.audit_chain.0.lock().await;
    if let Some((_, report)) = last.as_ref().filter(|(at, _)| at.elapsed() < FRESH) {
        return Ok(Json(report.clone()));
    }
    let report = audit_chain::verify(&state.pool)
        .await
        .map_err(|error| match error {
            ChainError::Database(error) => ApiError::Database(error),
            other => ApiError::Internal(other.to_string()),
        })?;
    if !report.valid {
        tracing::error!(
            reason = ?report.reason,
            entry = ?report.broken_at,
            "the audit log's hash chain is broken"
        );
    }
    *last = Some((Instant::now(), report.clone()));
    Ok(Json(report))
}
