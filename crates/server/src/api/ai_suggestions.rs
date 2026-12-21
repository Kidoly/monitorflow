//! Check suggestions by the AI (ADR-0239): on a person's ask, the AI
//! reads what the server runs and what it checks already, and suggests
//! the checks it lacks. Each suggestion is checked as a check added by
//! hand, then waits for a person to add it, change it or refuse it.
//! Nothing is asked unless a person asks, and only while a global
//! administrator has switched it on.

pub mod accept;
pub mod catalogue;
pub mod check;
pub mod context;

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_ai::{AiError, AiProvider, Connection};
use monitorflow_common::time::Timestamp;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::access::authorize;
use super::audit;
use super::auth::CurrentUser;
use super::sensors::{parse_id, site_of_server};
use super::{ApiError, ApiState};
use crate::remediation::{language, switch};
use check::{By, Draft};

const SWITCHED_OFF: &str =
    "Check suggestions by the AI are off. A global administrator turns them \
     on in Settings, AI.";
const AI_OFF: &str = "AI is off. A global administrator sets it up in Settings, AI.";
const BUSY: &str = "The AI is already looking at this server. Wait for its answer.";

/// The servers an ask is running for, on this central server.
static ASKING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

/// An ask running for a server, until dropped.
struct Asking(Uuid);

impl Asking {
    fn start(server: Uuid) -> Option<Self> {
        // The lock is let go before a guard exists: a guard dropped while
        // it is held would wait for it forever.
        let inserted = ASKING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(server);
        inserted.then(|| Self(server))
    }

    fn running(server: Uuid) -> bool {
        let asking = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        asking.contains(&server)
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        let mut asking = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        asking.remove(&self.0);
    }
}

/// A suggestion waiting for a person.
#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[schema(as = AiCheckSuggestion)]
pub struct SuggestionView {
    pub id: Uuid,
    /// The check, as `POST /api/v1/servers/{id}/sensor_configs` takes it.
    pub kind: String,
    pub name: String,
    #[schema(value_type = Object)]
    pub params: Value,
    pub interval_ms: i64,
    /// The alert, as `POST /api/v1/servers/{id}/thresholds` takes it.
    pub metric: String,
    pub comparison: String,
    pub warning: Option<f64>,
    pub critical: Option<f64>,
    pub duration_s: i32,
    /// Why, in the AI's words: untrusted text, to show as text only.
    pub justification: String,
    /// The AI that suggested it, `provider/model`.
    pub source: String,
    /// Who asked; null once the user is removed.
    pub asked_by: Option<String>,
    #[schema(value_type = String, format = DateTime)]
    pub asked_at: Timestamp,
}

/// Body of `GET /api/servers/{id}/ai-suggestions`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = AiCheckSuggestionList)]
pub struct SuggestionList {
    /// Whether people may ask: AI is set up and a global administrator
    /// switched check suggestions on.
    pub available: bool,
    /// Whether an ask for this server is running.
    pub asking: bool,
    /// What waits for a person, the latest ask's.
    pub suggestions: Vec<SuggestionView>,
}

/// Body of the answer to `POST /api/servers/{id}/ai-suggestions`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = AiCheckSuggestionsAsked)]
pub struct Asked {
    pub suggestions: Vec<SuggestionView>,
    /// Suggestions left out: not the expected shape, not a valid check,
    /// or a check the server has.
    pub left_out: usize,
}

/// The AI to ask, and how to name it and its failures.
struct Ai {
    provider: Arc<dyn AiProvider>,
    source: String,
    connection: Option<Connection>,
}

impl Ai {
    fn plain(&self, error: &AiError) -> String {
        match &self.connection {
            Some(connection) => connection.explain(error),
            None => error.to_string(),
        }
    }
}

/// The configured AI, else the one set in the web interface.
async fn ai(state: &ApiState) -> Result<Ai, ApiError> {
    let settings = &state.settings.ai;
    if let Some(provider) = &settings.suggestions_by {
        return Ok(Ai {
            source: provider.name().to_owned(),
            provider: provider.clone(),
            connection: None,
        });
    }
    let connection = if settings.config.enabled {
        let mut connection = Connection::from_config(&settings.config);
        connection.api_key = monitorflow_ai::read_config_key(&settings.config)
            .await
            .map_err(|e| ApiError::Invalid(connection.explain(&e)))?;
        connection
    } else {
        switch::wanted(&state.pool)
            .await?
            .ok_or_else(|| ApiError::Conflict(AI_OFF.into()))?
            .connection(&settings.config)
    };
    let provider = connection
        .provider()
        .map_err(|e| ApiError::Invalid(connection.explain(&e)))?;
    Ok(Ai {
        source: format!("{}/{}", connection.kind.as_str(), connection.model),
        provider,
        connection: Some(connection),
    })
}

/// Whether people may ask for suggestions now.
async fn available(state: &ApiState) -> Result<bool, ApiError> {
    if !super::ai::check_suggestions(&state.pool).await? {
        return Ok(false);
    }
    let settings = &state.settings.ai;
    Ok(settings.suggestions_by.is_some()
        || settings.config.enabled
        || switch::wanted(&state.pool).await?.is_some())
}

/// The suggestions of `server` waiting for a person, the latest first.
async fn open(pool: &PgPool, server: Uuid) -> Result<Vec<SuggestionView>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.kind, s.name, s.params, s.interval_ms, s.metric, s.comparison,
                s.warning, s.critical, s.duration_s, s.justification, s.source,
                u.username AS asked_by, s.asked_at
         FROM ai_check_suggestions s LEFT JOIN users u ON u.id = s.asked_by
         WHERE s.server_id = $1 AND s.state = 'open'
         ORDER BY s.asked_at DESC, s.id",
    )
    .bind(server)
    .fetch_all(pool)
    .await
}

/// `GET /api/servers/{id}/ai-suggestions`: any role on the site.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<SuggestionList>, ApiError> {
    let server = parse_id(&id)?;
    authorize(&user, site_of_server(&state.pool, server).await?, false)?;
    Ok(Json(SuggestionList {
        available: available(&state).await?,
        asking: Asking::running(server),
        suggestions: open(&state.pool, server).await?,
    }))
}

/// `POST /api/servers/{id}/ai-suggestions`: operators of the site, while
/// check suggestions are on; one ask per server at a time. The new
/// suggestions replace those still waiting. Audited as
/// `ai_check_suggestion.ask`.
pub async fn ask(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Asked>), ApiError> {
    let server = parse_id(&id)?;
    authorize(&user, site_of_server(&state.pool, server).await?, true)?;
    if !super::ai::check_suggestions(&state.pool).await? {
        return Err(ApiError::Conflict(SWITCHED_OFF.into()));
    }
    let ai = ai(&state).await?;
    let _asking = Asking::start(server).ok_or_else(|| ApiError::Conflict(BUSY.into()))?;
    let target = context::server(&state.pool, server)
        .await?
        .ok_or(ApiError::NotFound)?;
    let language = language::effective(&state.pool).await?;
    let request = context::request(&state.pool, &target, language).await?;
    let answer = ai
        .provider
        .suggest_checks(&request)
        .await
        .map_err(|error| {
            tracing::warn!(%server, source = %ai.source, %error, "the AI did not suggest checks");
            ApiError::Invalid(ai.plain(&error))
        })?;

    let mut names = taken(&state.pool, &target).await?;
    let mut kept = Vec::new();
    let mut left_out = answer.left_out;
    for suggestion in &answer.checks {
        match check::check(Draft::from(suggestion), target.os(), By::Ai) {
            Ok(checked) if names.insert(checked.name().to_owned()) => {
                kept.push((checked, &suggestion.justification));
            }
            Ok(checked) => {
                left_out += 1;
                tracing::info!(
                    name = checked.name(),
                    "left out an AI suggestion the server has"
                );
            }
            Err(reason) => {
                left_out += 1;
                tracing::info!(%reason, "left out an AI suggestion that is not a valid check");
            }
        }
    }

    let mut tx = state.pool.begin().await?;
    let replaced =
        sqlx::query("DELETE FROM ai_check_suggestions WHERE server_id = $1 AND state = 'open'")
            .bind(server)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    for (checked, justification) in &kept {
        let threshold = &checked.threshold;
        sqlx::query(
            "INSERT INTO ai_check_suggestions
                 (server_id, asked_by, source, kind, name, params, interval_ms, metric,
                  comparison, warning, critical, duration_s, justification)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        )
        .bind(server)
        .bind(user.id)
        .bind(&ai.source)
        .bind(&checked.sensor.kind)
        .bind(checked.name())
        .bind(Value::Object(checked.sensor.params.clone()))
        .bind(i64::try_from(checked.sensor.interval_ms).unwrap_or(i64::MAX))
        .bind(&threshold.metric)
        .bind(&threshold.comparison)
        .bind(threshold.warning)
        .bind(threshold.critical)
        .bind(i32::try_from(threshold.duration_s).unwrap_or(i32::MAX))
        .bind(justification.as_str())
        .execute(&mut *tx)
        .await?;
    }
    audit::by_user(
        &mut *tx,
        user.id,
        "ai_check_suggestion.ask",
        Some(("server", &server.to_string())),
        json!({
            "source": ai.source,
            "suggested": kept.iter().map(|(c, _)| c.name()).collect::<Vec<_>>(),
            "left_out": left_out,
            "replaced": replaced,
        }),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(user = %user.id, %server, kept = kept.len(), left_out, "asked the AI for check suggestions");
    let suggestions = open(&state.pool, server).await?;
    Ok((
        StatusCode::CREATED,
        Json(Asked {
            suggestions,
            left_out,
        }),
    ))
}

/// `POST /api/servers/{id}/ai-suggestions/{suggestion}/refuse`:
/// operators of the site; 204. The suggestion stays, refused, so the AI
/// sees it and does not suggest it again. Audited as
/// `ai_check_suggestion.refuse`.
pub async fn refuse(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path((id, suggestion)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let server = parse_id(&id)?;
    let suggestion = parse_id(&suggestion)?;
    authorize(&user, site_of_server(&state.pool, server).await?, true)?;
    let mut tx = state.pool.begin().await?;
    let refused: Option<(String, String, String, String)> = sqlx::query_as(
        "UPDATE ai_check_suggestions SET state = 'refused', decided_by = $3, decided_at = now()
         WHERE id = $1 AND server_id = $2 AND state = 'open'
         RETURNING kind, name, metric, source",
    )
    .bind(suggestion)
    .bind(server)
    .bind(user.id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((kind, name, metric, source)) = refused else {
        return Err(ApiError::NotFound);
    };
    audit::by_user(
        &mut *tx,
        user.id,
        "ai_check_suggestion.refuse",
        Some(("server", &server.to_string())),
        json!({
            "id": suggestion, "kind": kind, "name": name, "metric": metric, "source": source,
        }),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(user = %user.id, %server, %suggestion, "refused a check suggested by the AI");
    Ok(StatusCode::NO_CONTENT)
}

/// The names of the checks the server and its site have, which a new
/// check would replace.
async fn taken(pool: &PgPool, server: &context::Server) -> Result<BTreeSet<String>, sqlx::Error> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sensor_configs
         WHERE (server_id = $1 OR site_id = $2) AND instance = ''",
    )
    .bind(server.id)
    .bind(server.site)
    .fetch_all(pool)
    .await?;
    Ok(names.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_ask_per_server_at_a_time() {
        let (web, db) = (Uuid::new_v4(), Uuid::new_v4());
        let first = Asking::start(web).unwrap();
        assert!(Asking::running(web));
        assert!(Asking::start(web).is_none());
        let other = Asking::start(db).unwrap();
        drop(first);
        assert!(!Asking::running(web));
        assert!(Asking::start(web).is_some());
        drop(other);
    }
}
