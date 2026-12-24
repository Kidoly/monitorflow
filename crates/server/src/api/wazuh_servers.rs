//! What Wazuh says of servers (ADR-0247): the coverage of the fleet, one
//! server's agent, vulnerabilities and alerts. Reads follow the roles on
//! servers.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::Json;
use monitorflow_common::time::Timestamp;
use serde::Serialize;
use sqlx::PgExecutor;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::access::authorize;
use super::auth::CurrentUser;
use super::notifications::is_global_admin;
use super::sensors::parse_id;
use super::{ApiError, ApiState};
use crate::wazuh::client::generation;
use crate::wazuh::matching::State as LinkState;
use crate::wazuh::security::{self, Alert, Alerts, Vulnerabilities, Vulnerability};
use crate::wazuh::{self, Connection, Indexer, WazuhError};

/// The deadline of a read a page waits for.
const PAGE_TIMEOUT: Duration = Duration::from_secs(15);
/// Reads for pages at once: many open pages do not become Wazuh's load.
static READS: Semaphore = Semaphore::const_new(8);

/// What Wazuh's data rests on, for pages to say how fresh it is.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhReading)]
pub struct Reading {
    /// Whether a connection is set up and on. Everything else is empty
    /// when not.
    pub enabled: bool,
    /// When Wazuh last listed its agents; `null` before the first time.
    pub read_at: Option<Timestamp>,
    /// Since when it does not answer; `null` while it does.
    pub failing_since: Option<Timestamp>,
    /// Whether alerts and vulnerabilities are read too.
    pub indexer: bool,
    /// Since when the indexer does not answer; `null` while it does.
    pub indexer_failing_since: Option<Timestamp>,
    /// Since when most agents have been lost at once; `null` when not.
    pub outage_since: Option<Timestamp>,
    /// Wazuh's dashboard, for links; `null` when not given.
    pub dashboard_url: Option<String>,
}

impl Reading {
    fn of(connection: Option<&Connection>) -> Self {
        let on = connection.filter(|c| c.enabled);
        let indexer = on.and_then(|c| c.indexer.as_ref());
        Self {
            enabled: on.is_some(),
            read_at: on.and_then(|c| c.api.last_success_at),
            failing_since: on.and_then(|c| c.api.failing_since),
            indexer: indexer.is_some(),
            indexer_failing_since: indexer.and_then(|i| i.failing_since),
            outage_since: on.and_then(|c| c.outage_since),
            dashboard_url: on.and_then(|c| c.dashboard_url.clone()),
        }
    }
}

/// The agent on a server.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhServerAgent)]
pub struct ServerAgent {
    /// Wazuh's ID of it, like `001`.
    pub id: String,
    pub name: String,
    /// Like `4.14.12`.
    pub version: Option<String>,
    /// When Wazuh last heard from it; `null` when never, and for the
    /// manager's own agent.
    pub last_keep_alive: Option<Timestamp>,
}

/// A server and what Wazuh says of it.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhServer)]
pub struct ServerView {
    pub server_id: Uuid,
    pub hostname: String,
    pub site_id: Uuid,
    pub site_name: String,
    pub customer_id: Uuid,
    pub customer_name: String,
    /// `connected`, `disconnected`, `never_connected`, `missing` (no agent
    /// of Wazuh is this server's), `ambiguous` (several could be),
    /// `to_confirm` (one probably is) or `excluded` (none is expected).
    pub state: String,
    /// Whether a person decided which agent it is, or that it has none.
    pub chosen: bool,
    /// `null` unless the agent is known for sure.
    pub agent: Option<ServerAgent>,
    /// On `to_confirm`, the agent it probably is, for global
    /// administrators only.
    pub candidate: Option<ServerAgent>,
    /// `null` when not known.
    pub vulnerabilities: Option<Vulnerabilities>,
    /// Serious alerts of the last hour; `null` when not known.
    pub alerts: Option<Alerts>,
}

/// Body of `GET /api/wazuh/servers`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhServerList)]
pub struct ServerList {
    #[serde(flatten)]
    pub reading: Reading,
    /// Every server with an agent of MonitorFlow the user reads, by name.
    pub servers: Vec<ServerView>,
}

/// Body of `GET /api/servers/{id}/wazuh`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhServerState)]
pub struct ServerState {
    #[serde(flatten)]
    pub reading: Reading,
    /// `null` when Wazuh is not connected, and for a device.
    pub server: Option<ServerView>,
}

/// Body of `GET /api/servers/{id}/wazuh/vulnerabilities`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhVulnerabilityList)]
pub struct VulnerabilityList {
    /// The worst 50, by severity then score.
    pub vulnerabilities: Vec<Vulnerability>,
    /// How many there are.
    pub total: i64,
}

/// Body of `GET /api/servers/{id}/wazuh/alerts`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhAlertList)]
pub struct AlertList {
    /// The latest 50, newest first.
    pub alerts: Vec<Alert>,
    /// How many there are.
    pub total: i64,
    /// Over how many days.
    pub days: u32,
}

#[derive(sqlx::FromRow)]
struct Row {
    server_id: Uuid,
    hostname: String,
    site_id: Uuid,
    site_name: String,
    customer_id: Uuid,
    customer_name: String,
    link: Option<String>,
    agent_id: Option<String>,
    agent_name: Option<String>,
    status: Option<String>,
    version: Option<String>,
    last_keep_alive: Option<Timestamp>,
    #[sqlx(flatten)]
    vulnerabilities: Vulnerabilities,
    #[sqlx(flatten)]
    alerts: Alerts,
}

const SELECT: &str = "SELECT s.id AS server_id, s.hostname, s.site_id, si.name AS site_name,
        c.id AS customer_id, c.name AS customer_name, l.state AS link, a.agent_id,
        a.name AS agent_name, a.status, a.version, a.last_keep_alive,
        coalesce(a.vulnerabilities_critical, 0) AS vulnerabilities_critical,
        coalesce(a.vulnerabilities_high, 0) AS vulnerabilities_high,
        coalesce(a.vulnerabilities_medium, 0) AS vulnerabilities_medium,
        coalesce(a.vulnerabilities_low, 0) AS vulnerabilities_low,
        coalesce(a.alerts_critical, 0) AS alerts_critical,
        coalesce(a.alerts_high, 0) AS alerts_high
    FROM servers s
    JOIN sites si ON si.id = s.site_id
    JOIN customers c ON c.id = si.customer_id
    LEFT JOIN wazuh_links l ON l.server_id = s.id
    LEFT JOIN wazuh_agents a ON a.agent_id = l.agent_id
    WHERE s.kind = 'agent' AND s.revoked_at IS NULL";

impl Row {
    fn view(self, connection: &Connection, admin: bool) -> ServerView {
        let link = self.link.as_deref().and_then(LinkState::parse);
        let sure = link.is_some_and(LinkState::holds) && self.agent_id.is_some();
        let state = match (link, self.status.as_deref()) {
            (Some(LinkState::Excluded), _) => "excluded",
            (Some(LinkState::Ambiguous), _) => "ambiguous",
            (Some(LinkState::Proposed), Some(_)) => "to_confirm",
            (Some(LinkState::Auto | LinkState::Manual), Some("active")) => "connected",
            (Some(LinkState::Auto | LinkState::Manual), Some("disconnected")) => "disconnected",
            (Some(LinkState::Auto | LinkState::Manual), Some(_)) => "never_connected",
            _ => "missing",
        };
        let agent = self
            .agent_id
            .zip(self.agent_name)
            .map(|(id, name)| ServerAgent {
                id,
                name,
                version: self.version,
                last_keep_alive: self.last_keep_alive,
            });
        let (agent, candidate) = if sure {
            (agent, None)
        } else {
            (None, agent.filter(|_| admin && state == "to_confirm"))
        };
        // Counts that nothing keeps up to date would read as today's.
        let indexed = connection
            .indexer
            .as_ref()
            .is_some_and(|i| i.last_success_at.is_some() && i.failing_since.is_none());
        let current = sure && indexed && connection.api.failing_since.is_none();
        ServerView {
            server_id: self.server_id,
            hostname: self.hostname,
            site_id: self.site_id,
            site_name: self.site_name,
            customer_id: self.customer_id,
            customer_name: self.customer_name,
            state: state.into(),
            chosen: link.is_some_and(LinkState::chosen),
            agent,
            candidate,
            vulnerabilities: (current && connection.vulnerabilities_at.is_some())
                .then_some(self.vulnerabilities),
            alerts: current.then_some(self.alerts),
        }
    }
}

/// `GET /api/wazuh/servers`: every server the user reads.
pub async fn servers(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<Json<ServerList>, ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    let connection = wazuh::load(&state.pool).await?;
    let reading = Reading::of(connection.as_ref());
    let Some(connection) = connection.filter(|c| c.enabled) else {
        let servers = Vec::new();
        return Ok(Json(ServerList { reading, servers }));
    };
    let (all, sites) = user.readable_sites().bind();
    // SQL-safe: interpolates only the constant SELECT.
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} AND ($1 OR s.site_id = ANY($2)) ORDER BY lower(s.hostname), s.id"
    )))
    .bind(all)
    .bind(&sites)
    .fetch_all(&state.pool)
    .await?;
    let admin = is_global_admin(&user);
    let servers = rows
        .into_iter()
        .map(|row| row.view(&connection, admin))
        .collect();
    Ok(Json(ServerList { reading, servers }))
}

async fn row(db: impl PgExecutor<'_>, server: Uuid) -> Result<Option<Row>, sqlx::Error> {
    // SQL-safe: interpolates only the constant SELECT.
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} AND s.id = $1")))
        .bind(server)
        .fetch_optional(db)
        .await
}

/// The server `id`, if the user reads it.
async fn readable(state: &ApiState, user: &CurrentUser, id: &str) -> Result<Uuid, ApiError> {
    let id = parse_id(id)?;
    let site: Option<Uuid> =
        sqlx::query_scalar("SELECT site_id FROM servers WHERE id = $1 AND revoked_at IS NULL")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    authorize(user, site, false)?;
    Ok(id)
}

/// `GET /api/servers/{id}/wazuh`: whoever reads the server.
pub async fn server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<ServerState>, ApiError> {
    let id = readable(&state, &user, &id).await?;
    let connection = wazuh::load(&state.pool).await?;
    let reading = Reading::of(connection.as_ref());
    let server = match connection.filter(|c| c.enabled) {
        Some(connection) => row(&state.pool, id)
            .await?
            .map(|row| row.view(&connection, is_global_admin(&user))),
        None => None,
    };
    Ok(Json(ServerState { reading, server }))
}

/// The indexer and the agent to ask it about, for a page of the server
/// `id`: the agent is always the matched one, never the caller's word.
async fn asked(
    state: &ApiState,
    user: &CurrentUser,
    id: &str,
) -> Result<(Indexer, wazuh::Generation, String), ApiError> {
    let id = readable(state, user, id).await?;
    let connection = wazuh::load(&state.pool)
        .await?
        .filter(|c| c.enabled)
        .ok_or_else(|| ApiError::Conflict("Wazuh is not connected.".into()))?;
    let agent = row(&state.pool, id)
        .await?
        .and_then(|row| row.view(&connection, false).agent)
        .ok_or_else(|| ApiError::Conflict("No Wazuh agent is known for this server.".into()))?;
    let service = connection
        .indexer
        .as_ref()
        .ok_or_else(|| ApiError::Conflict("The Wazuh indexer is not connected.".into()))?;
    let generation = connection
        .version
        .as_deref()
        .and_then(generation)
        .ok_or_else(|| ApiError::Conflict("Wazuh was not read yet.".into()))?;
    let indexer = service
        .endpoint()
        .and_then(|endpoint| Indexer::with_timeout(endpoint, PAGE_TIMEOUT))
        .map_err(|e| unavailable(user, e))?;
    Ok((indexer, generation, agent.id))
}

/// Wazuh's failure: its words name its address, for administrators.
fn unavailable(user: &CurrentUser, error: WazuhError) -> ApiError {
    tracing::warn!(%error, "could not read the Wazuh indexer for a page");
    ApiError::WazuhUnavailable(if is_global_admin(user) {
        error.message
    } else {
        "Wazuh did not answer. Try again in a moment.".into()
    })
}

async fn turn() -> Result<tokio::sync::SemaphorePermit<'static>, ApiError> {
    match tokio::time::timeout(PAGE_TIMEOUT, READS.acquire()).await {
        Ok(Ok(permit)) => Ok(permit),
        _ => Err(ApiError::WazuhUnavailable(
            "Wazuh is slow to answer. Try again in a moment.".into(),
        )),
    }
}

/// `GET /api/servers/{id}/wazuh/vulnerabilities`: read from Wazuh now.
pub async fn vulnerabilities(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<VulnerabilityList>, ApiError> {
    let (indexer, generation, agent) = asked(&state, &user, &id).await?;
    let _turn = turn().await?;
    let page = security::vulnerabilities(&indexer, generation, &agent)
        .await
        .map_err(|e| unavailable(&user, e))?;
    Ok(Json(VulnerabilityList {
        vulnerabilities: page.items,
        total: page.total,
    }))
}

/// `GET /api/servers/{id}/wazuh/alerts`: read from Wazuh now.
pub async fn alerts(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<AlertList>, ApiError> {
    let (indexer, generation, agent) = asked(&state, &user, &id).await?;
    let _turn = turn().await?;
    let page = security::alerts(&indexer, generation, &agent)
        .await
        .map_err(|e| unavailable(&user, e))?;
    Ok(Json(AlertList {
        alerts: page.items,
        total: page.total,
        days: security::ALERT_DAYS,
    }))
}
