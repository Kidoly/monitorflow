//! `POST /api/remediation/incidents/{id}/messages`: a person writes to the
//! AI on a remediation incident (ADR-0223).
//!
//! The message is a `message` event of the incident, redacted like every
//! other (ADR-0040), and `remediation.message` in `audit_log`. The AI reads
//! it at its next step; an incident handed over (escalated, failed) goes
//! back to `open` with it, and its limits count again from it. Writing
//! needs the role that approves the incident's read-only commands
//! (ADR-0045), as the AI then runs them at once.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::access::authorize;
use super::approvals::approver_role;
use super::audit::{self, Event};
use super::auth::CurrentUser;
use super::remediation_runs::{ai_on, AI_OFF};
use super::sensors::{body, parse_id, UNIQUE_VIOLATION};
use super::{ApiError, ApiState};
use crate::remediation::audit::StoredEvent;
use crate::remediation::audit::{self as chain, Actor, AuditError, IncidentState, NewEvent};
use crate::remediation::redact::Redactor;
use crate::remediation::risk::Tier;
use crate::remediation::runner::store;

/// Longest message, in characters, once trimmed.
pub const MAX_TEXT_CHARS: usize = 2000;

const RESOLVED: &str = "the incident is resolved, so the AI no longer works on it";
const ALERT_RESOLVED: &str = "the alert is resolved, so the AI no longer works on this incident";
const LATER: &str = "a later AI remediation attempt of this alert exists: write on that one";
const IN_PROGRESS: &str =
    "another AI remediation attempt of this alert is in progress: write on that one";

/// Body of `POST /api/remediation/incidents/{id}/messages`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = RemediationMessageRequest)]
#[serde(deny_unknown_fields)]
pub struct MessageRequest {
    /// What to tell the AI: 1 to 2000 characters once trimmed. Secrets in
    /// it are redacted before it is stored or sent to the AI.
    pub text: String,
}

/// `text` trimmed, or why it cannot be a message.
pub fn check_text(text: &str) -> Result<&str, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Err("text must not be empty");
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err("text must be at most 2000 characters");
    }
    // PostgreSQL keeps no NUL in a JSON string.
    if text.contains('\0') {
        return Err("text must not contain NUL characters");
    }
    Ok(text)
}

/// `POST /api/remediation/incidents/{id}/messages`: 201 with the stored
/// `message` event.
pub async fn write(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<MessageRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<StoredEvent>), ApiError> {
    let id = parse_id(&id)?;
    let site: Option<Uuid> = sqlx::query_scalar(
        "SELECT s.site_id FROM remediation_incidents i JOIN servers s ON s.id = i.server_id
         WHERE i.id = $1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await?;
    authorize(&user, site, false)?;
    let site = site.ok_or(ApiError::NotFound)?;
    if !user
        .sites_with(approver_role(Tier::ReadOnly))
        .contains(site)
    {
        return Err(ApiError::Forbidden);
    }
    let request = body(request)?;
    let text = check_text(&request.text).map_err(|m| ApiError::Invalid(m.into()))?;
    if !ai_on(&state).await? {
        return Err(ApiError::Conflict(AI_OFF.into()));
    }
    let text = Redactor::new().redact(text);

    let mut tx = state.pool.begin().await?;
    let from = store::lock(&mut tx, id).await.map_err(from_chain)?;
    if from == IncidentState::Resolved {
        return Err(ApiError::Conflict(RESOLVED.into()));
    }
    let (alert_resolved, later): (bool, bool) = sqlx::query_as(
        "SELECT coalesce(a.state = 'resolved', false),
                EXISTS (SELECT 1 FROM remediation_incidents r
                        WHERE r.alert_incident_id = i.alert_incident_id
                          AND (r.opened_at, r.id) > (i.opened_at, i.id))
         FROM remediation_incidents i LEFT JOIN incidents a ON a.id = i.alert_incident_id
         WHERE i.id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if alert_resolved {
        return Err(ApiError::Conflict(ALERT_RESOLVED.into()));
    }
    if later {
        return Err(ApiError::Conflict(LATER.into()));
    }
    let message = NewEvent::message(user.id, &user.username, text.as_str());
    let event = chain::append_in(&mut tx, id, message)
        .await
        .map_err(from_chain)?;
    let reopened = from.is_closed();
    if reopened {
        let change = NewEvent::state_change(Actor::User(user.id), from, IncidentState::Open);
        chain::append_in(&mut tx, id, change)
            .await
            .map_err(from_chain)?;
        store::set_state(&mut tx, id, IncidentState::Open)
            .await
            .map_err(from_chain)?;
    }
    let actor = user.id.to_string();
    let incident = id.to_string();
    // The text is in the incident's chain; the summary row says who wrote.
    audit::record(
        &mut *tx,
        Event {
            actor_kind: "user",
            actor_id: &actor,
            action: "remediation.message",
            target: Some(("remediation_incident", &incident)),
            details: json!({ "seq": event.seq, "reopened": reopened }),
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(event)))
}

fn from_chain(error: AuditError) -> ApiError {
    match error {
        AuditError::NotFound => ApiError::NotFound,
        // Another attempt of the alert became active first.
        AuditError::Database(sqlx::Error::Database(e))
            if e.code().as_deref() == Some(UNIQUE_VIOLATION) =>
        {
            ApiError::Conflict(IN_PROGRESS.into())
        }
        AuditError::Database(e) => ApiError::Database(e),
        other => ApiError::Internal(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_trimmed_and_bounded() {
        assert_eq!(
            check_text("  clean the apt cache \n"),
            Ok("clean the apt cache")
        );
        assert!(check_text(" \n\t").is_err());
        assert!(check_text(&"é".repeat(MAX_TEXT_CHARS)).is_ok());
        assert!(check_text(&format!(" {} ", "é".repeat(MAX_TEXT_CHARS))).is_ok());
        assert!(check_text(&"é".repeat(MAX_TEXT_CHARS + 1)).is_err());
        assert!(check_text("a\0b").is_err());
    }

    #[test]
    fn bodies_refuse_unknown_fields() {
        assert!(serde_json::from_str::<MessageRequest>(r#"{"text": "x"}"#).is_ok());
        assert!(serde_json::from_str::<MessageRequest>("{}").is_err());
        assert!(serde_json::from_str::<MessageRequest>(r#"{"text": "x", "to": "ai"}"#).is_err());
    }
}
