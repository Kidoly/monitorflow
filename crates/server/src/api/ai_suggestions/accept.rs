//! Adding a check the AI suggested (ADR-0239): as the AI wrote it, or
//! with what a person changed, checked again as a check added by hand,
//! then added with its alert as accepted recommendations are.

use std::collections::BTreeMap;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::check::{self, By, Draft};
use super::context;
use crate::api::access::authorize;
use crate::api::audit;
use crate::api::auth::CurrentUser;
use crate::api::recommendation_accept::{add_named_checks, NewCheck};
use crate::api::sensors::{self, body, parse_id, site_of_server};
use crate::api::thresholds;
use crate::api::{ApiError, ApiState};
use crate::recommend::ProposedAlert;

/// Body of `POST /api/servers/{id}/ai-suggestions/{suggestion}/accept`:
/// what a person changed, nothing to add the check as suggested.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AcceptAiCheckSuggestion)]
pub struct AcceptRequest {
    /// Replace the parameters, checked as for any check of the kind; the
    /// kind stays. A person may give a password or a token here.
    #[serde(default)]
    pub params: Option<BTreeMap<String, String>>,
    /// How often it runs, in milliseconds: 10000 to 86400000.
    #[serde(default)]
    pub interval_ms: Option<u64>,
    /// New levels of its alert, in the metric's unit; at least one.
    #[serde(default)]
    pub levels: Option<Levels>,
}

impl AcceptRequest {
    fn changes_nothing(&self) -> bool {
        self.params.is_none() && self.interval_ms.is_none() && self.levels.is_none()
    }
}

/// Levels of an alert.
#[derive(Debug, Clone, Copy, Default, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AiCheckSuggestionLevels)]
pub struct Levels {
    #[serde(default)]
    pub warning: Option<f64>,
    #[serde(default)]
    pub critical: Option<f64>,
}

/// Body of the answer: the check added and its alert.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = AiCheckAdded)]
pub struct Accepted {
    pub check: sensors::Entry,
    /// The server's own thresholds on its metric.
    pub alerts: Vec<thresholds::Entry>,
}

/// A suggestion waiting for a person, as stored.
#[derive(sqlx::FromRow)]
struct Stored {
    kind: String,
    name: String,
    params: Value,
    interval_ms: i64,
    metric: String,
    comparison: String,
    warning: Option<f64>,
    critical: Option<f64>,
    duration_s: i32,
    source: String,
}

impl Stored {
    /// The suggestion with a person's `changes`.
    fn draft(self, changes: AcceptRequest) -> Draft {
        let params = match changes.params {
            Some(params) => params,
            None => self
                .params
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect(),
        };
        let levels = changes.levels.unwrap_or(Levels {
            warning: self.warning,
            critical: self.critical,
        });
        let prefix = format!("monitorflow_{}_", self.name);
        Draft {
            kind: self.kind,
            params,
            interval_ms: changes
                .interval_ms
                .unwrap_or(u64::try_from(self.interval_ms).unwrap_or_default()),
            suffix: self
                .metric
                .strip_prefix(&prefix)
                .unwrap_or(&self.metric)
                .to_owned(),
            comparison: self.comparison,
            warning: levels.warning,
            critical: levels.critical,
            duration_s: u32::try_from(self.duration_s).unwrap_or_default(),
        }
    }
}

/// `POST /api/servers/{id}/ai-suggestions/{suggestion}/accept`:
/// operators of the site; 201 with the check and its alert. The
/// suggestion is checked again, with the changes, as a check added by
/// hand. Audited as `ai_check_suggestion.accept`.
pub async fn accept(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path((id, suggestion)): Path<(String, String)>,
    request: Result<Json<AcceptRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Accepted>), ApiError> {
    let server = parse_id(&id)?;
    let suggestion = parse_id(&suggestion)?;
    let site = authorize(&user, site_of_server(&state.pool, server).await?, true)?;
    let changes = body(request)?;
    let target = context::server(&state.pool, server)
        .await?
        .ok_or(ApiError::NotFound)?;

    let mut tx = state.pool.begin().await?;
    let stored: Option<Stored> = sqlx::query_as(
        "SELECT kind, name, params, interval_ms, metric, comparison, warning, critical,
                duration_s, source
         FROM ai_check_suggestions
         WHERE id = $1 AND server_id = $2 AND state = 'open'
         FOR UPDATE",
    )
    .bind(suggestion)
    .bind(server)
    .fetch_optional(&mut *tx)
    .await?;
    let stored = stored.ok_or(ApiError::NotFound)?;
    let source = stored.source.clone();
    let changed = !changes.changes_nothing();
    let by = if changed { By::Person } else { By::Ai };
    let checked =
        check::check(stored.draft(changes), target.os(), by).map_err(ApiError::Invalid)?;
    let name = checked.name().to_owned();
    let threshold = checked.threshold;
    let new = NewCheck {
        kind: checked.sensor.kind,
        params: checked.sensor.params,
        interval_ms: checked.sensor.interval_ms,
        alerts: vec![ProposedAlert {
            metric: threshold
                .metric
                .strip_prefix(&format!("monitorflow_{name}_"))
                .unwrap_or_default()
                .to_owned(),
            comparison: threshold.comparison.unwrap_or_default(),
            warning: threshold.warning,
            critical: threshold.critical,
            duration_s: threshold.duration_s,
        }],
    };
    let added = add_named_checks(&mut tx, server, site, vec![(name, new)])
        .await?
        .pop()
        .expect("one check added");

    sqlx::query(
        "UPDATE ai_check_suggestions SET state = 'accepted', decided_by = $2, decided_at = now()
         WHERE id = $1",
    )
    .bind(suggestion)
    .bind(user.id)
    .execute(&mut *tx)
    .await?;
    audit::by_user(
        &mut *tx,
        user.id,
        "ai_check_suggestion.accept",
        Some(("server", &server.to_string())),
        json!({
            "id": suggestion, "source": source, "changed": changed, "added": added.details,
        }),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(user = %user.id, %server, %suggestion, changed, "added a check the AI suggested");
    Ok((
        StatusCode::CREATED,
        Json(Accepted {
            check: added.check,
            alerts: added.alerts,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::catalogue::Os;
    use super::*;

    fn stored() -> Stored {
        Stored {
            kind: "systemd".into(),
            name: "service_nginx".into(),
            params: json!({ "units": "nginx.service" }),
            interval_ms: 60_000,
            metric: "monitorflow_service_nginx_active".into(),
            comparison: "<".into(),
            warning: None,
            critical: Some(1.0),
            duration_s: 120,
            source: "mock/mock".into(),
        }
    }

    #[test]
    fn without_changes_the_draft_is_the_suggestion() {
        let changes = AcceptRequest::default();
        assert!(changes.changes_nothing());
        let draft = stored().draft(changes);
        assert_eq!(draft.kind, "systemd");
        assert_eq!(draft.params["units"], "nginx.service");
        assert_eq!(draft.interval_ms, 60_000);
        assert_eq!(draft.suffix, "active");
        assert_eq!((draft.warning, draft.critical), (None, Some(1.0)));
        assert_eq!(draft.duration_s, 120);
    }

    #[test]
    fn changes_replace_what_they_name() {
        let changes = AcceptRequest {
            params: Some(BTreeMap::from([("units".into(), "apache2.service".into())])),
            interval_ms: Some(300_000),
            levels: Some(Levels {
                warning: Some(1.0),
                critical: None,
            }),
        };
        assert!(!changes.changes_nothing());
        let draft = stored().draft(changes);
        assert_eq!(draft.params["units"], "apache2.service");
        assert_eq!(draft.interval_ms, 300_000);
        assert_eq!((draft.warning, draft.critical), (Some(1.0), None));
        // What the person cannot change stays.
        assert_eq!(
            (draft.suffix.as_str(), draft.comparison.as_str()),
            ("active", "<")
        );
    }

    #[test]
    fn a_changed_suggestion_is_checked_again() {
        let changes = AcceptRequest {
            interval_ms: Some(1_000),
            ..AcceptRequest::default()
        };
        let draft = stored().draft(changes);
        assert!(check::check(draft, Os::Linux, By::Person).is_err());
    }
}
