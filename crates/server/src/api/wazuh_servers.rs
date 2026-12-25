//! What Wazuh says of servers (ADR-0247): the coverage of the fleet, one
//! server's agent, vulnerabilities and alerts, and which agent is whose.
//! Reads follow the roles on servers. Wazuh's list of agents and the
//! matches are for global administrators, as they name every customer's
//! machines.

use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgExecutor};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::access::authorize;
use super::auth::CurrentUser;
use super::notifications::{audit_by, is_global_admin};
use super::psa::require_global_admin;
use super::sensors::{body, parse_id};
use super::wazuh::not_set_up;
use super::{ApiError, ApiState};
use crate::wazuh::client::generation;
use crate::wazuh::matching::{Link, State as LinkState};
use crate::wazuh::security::{self, Alert, Alerts, Vulnerabilities, Vulnerability};
use crate::wazuh::{self, store, Connection, Indexer, WazuhError};

/// The deadline of a read a page waits for.
const PAGE_TIMEOUT: Duration = Duration::from_secs(15);
/// Reads for pages at once: many open pages do not become Wazuh's load.
static READS: Semaphore = Semaphore::const_new(8);
/// Servers confirmed at once.
const MAX_CONFIRMED: usize = 5000;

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

/// An agent as Wazuh lists it.
#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[schema(as = WazuhAgent)]
pub struct AgentView {
    pub id: String,
    pub name: String,
    pub addresses: Vec<String>,
    /// `active`, `disconnected`, `never_connected` or `pending`.
    pub status: String,
    pub version: Option<String>,
    pub platform: Option<String>,
    pub last_keep_alive: Option<Timestamp>,
    /// The server it is on; `null` when none, or only probably.
    pub server_id: Option<Uuid>,
    pub server_name: Option<String>,
}

/// Body of `GET /api/wazuh/agents`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhAgentList)]
pub struct AgentList {
    /// By name.
    pub agents: Vec<AgentView>,
}

/// Body of `PUT /api/wazuh/links/{server_id}`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = WazuhLinkRequest)]
#[serde(deny_unknown_fields)]
pub struct LinkRequest {
    /// `linked` to `agent_id`, `none` (no agent is this server's) or
    /// `excluded` (no agent is expected here).
    pub state: String,
    /// An `id` of `GET /api/wazuh/agents`, with `linked` only.
    #[serde(default)]
    pub agent_id: Option<String>,
}

/// Body of `POST /api/wazuh/links/confirm`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = WazuhConfirmRequest)]
#[serde(deny_unknown_fields)]
pub struct ConfirmRequest {
    /// Servers to confirm; those not `to_confirm` are left as they are.
    pub server_ids: Vec<Uuid>,
}

/// Body of the answer of `POST /api/wazuh/links/confirm`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhConfirmed)]
pub struct Confirmed {
    /// How many servers were confirmed.
    pub confirmed: u64,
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

/// `GET /api/wazuh/agents`: global administrators.
pub async fn agents(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<Json<AgentList>, ApiError> {
    require_global_admin(&user)?;
    let agents = sqlx::query_as(
        "SELECT a.agent_id AS id, a.name, a.addresses, a.status, a.version, a.platform,
                a.last_keep_alive, s.id AS server_id, s.hostname AS server_name
         FROM wazuh_agents a
         LEFT JOIN wazuh_links l ON l.agent_id = a.agent_id AND l.state IN ('auto', 'manual')
         LEFT JOIN servers s ON s.id = l.server_id
         ORDER BY lower(a.name), a.agent_id",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(AgentList { agents }))
}

/// The hostname of a server that can have an agent.
async fn matchable(db: &mut PgConnection, id: Uuid) -> Result<String, ApiError> {
    sqlx::query_scalar(
        "SELECT hostname FROM servers WHERE id = $1 AND kind = 'agent' AND revoked_at IS NULL",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or(ApiError::NotFound)
}

/// The agent each of `servers` has for sure.
async fn held(
    db: &mut PgConnection,
    servers: &[Uuid],
) -> Result<Vec<(Uuid, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT server_id, agent_id FROM wazuh_links
         WHERE server_id = ANY($1) AND state IN ('auto', 'manual')",
    )
    .bind(servers)
    .fetch_all(db)
    .await
}

/// `PUT /api/wazuh/links/{server_id}`: which agent is this server's, by a
/// person; global administrators; audited as `wazuh.link.update`.
pub async fn put_link(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<LinkRequest>, JsonRejection>,
) -> Result<Json<ServerView>, ApiError> {
    require_global_admin(&user)?;
    let id = parse_id(&id)?;
    let request = body(request)?;
    let mut tx = state.pool.begin().await?;
    let connection = wazuh::lock(&mut *tx).await?.ok_or_else(not_set_up)?;
    let hostname = matchable(&mut tx, id).await?;
    let mut concerned = vec![id];
    let link = match (request.state.as_str(), request.agent_id) {
        ("linked", Some(agent)) => {
            let name: String =
                sqlx::query_scalar("SELECT name FROM wazuh_agents WHERE agent_id = $1")
                    .bind(&agent)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| ApiError::Invalid("Wazuh has no such agent.".into()))?;
            let holder: Option<(Uuid, String, String)> = sqlx::query_as(
                "SELECT l.server_id, l.state, s.hostname
                 FROM wazuh_links l JOIN servers s ON s.id = l.server_id
                 WHERE l.agent_id = $1 AND l.server_id <> $2",
            )
            .bind(&agent)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((server, link, hostname)) = holder {
                if link == LinkState::Manual.as_str() {
                    return Err(ApiError::Conflict(format!(
                        "This agent was already chosen for {hostname}."
                    )));
                }
                concerned.push(server);
            }
            Link {
                state: LinkState::Manual,
                agent_id: Some(agent),
                agent_name: Some(name),
                matched_by: Some("person"),
            }
        }
        (chosen @ ("none" | "excluded"), None) => Link {
            state: match chosen {
                "none" => LinkState::None,
                _ => LinkState::Excluded,
            },
            agent_id: None,
            agent_name: None,
            matched_by: None,
        },
        _ => {
            return Err(ApiError::Invalid(
                "`state` is `linked` with an `agent_id`, or `none` or `excluded` without.".into(),
            ))
        }
    };
    let before = held(&mut tx, &concerned).await?;
    sqlx::query("DELETE FROM wazuh_links WHERE server_id = ANY($1)")
        .bind(&concerned)
        .execute(&mut *tx)
        .await?;
    store::insert_link(&mut tx, id, &link).await?;
    store::rematch(&mut tx).await?;
    end_moved(&mut tx, &concerned, &before).await?;
    audit_by(
        &mut *tx,
        &user,
        "wazuh.link.update",
        ("server", &id.to_string()),
        json!({ "server": hostname, "state": request.state, "agent": link.agent_name,
                "agent_id": link.agent_id }),
    )
    .await?;
    let row = row(&mut *tx, id).await?.ok_or(ApiError::NotFound)?;
    tx.commit().await?;
    Ok(Json(row.view(&connection, true)))
}

/// Resolves the incidents of the servers whose agent is no longer the one
/// of `before`: they were about another agent.
async fn end_moved(
    db: &mut PgConnection,
    servers: &[Uuid],
    before: &[(Uuid, Option<String>)],
) -> Result<(), sqlx::Error> {
    let after = held(&mut *db, servers).await?;
    let moved: Vec<Uuid> = before
        .iter()
        .filter(|had| !after.contains(had))
        .map(|(server, _)| *server)
        .collect();
    store::end_incidents(db, Some(&moved), &store::METRICS).await
}

/// `DELETE /api/wazuh/links/{server_id}`: back to matching by name and
/// address; global administrators; 404 when no person had chosen; audited
/// as `wazuh.link.delete`.
pub async fn delete_link(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    require_global_admin(&user)?;
    let id = parse_id(&id)?;
    let mut tx = state.pool.begin().await?;
    wazuh::lock(&mut *tx).await?.ok_or_else(not_set_up)?;
    let hostname = matchable(&mut tx, id).await?;
    let before = held(&mut tx, &[id]).await?;
    let done = sqlx::query(
        "DELETE FROM wazuh_links
         WHERE server_id = $1 AND state IN ('manual', 'none', 'excluded')",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    store::rematch(&mut tx).await?;
    end_moved(&mut tx, &[id], &before).await?;
    audit_by(
        &mut *tx,
        &user,
        "wazuh.link.delete",
        ("server", &id.to_string()),
        json!({ "server": hostname }),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/wazuh/links/confirm`: the probable agents of these servers
/// are theirs; global administrators; audited as `wazuh.link.confirm`.
pub async fn confirm(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<ConfirmRequest>, JsonRejection>,
) -> Result<Json<Confirmed>, ApiError> {
    require_global_admin(&user)?;
    let request = body(request)?;
    if request.server_ids.len() > MAX_CONFIRMED {
        return Err(ApiError::Invalid(format!(
            "At most {MAX_CONFIRMED} servers at once."
        )));
    }
    let mut tx = state.pool.begin().await?;
    wazuh::lock(&mut *tx).await?.ok_or_else(not_set_up)?;
    let confirmed: Vec<(String, Option<String>)> = sqlx::query_as(
        "UPDATE wazuh_links l SET state = 'manual', matched_by = 'person', updated_at = now()
         FROM servers s
         WHERE s.id = l.server_id AND l.server_id = ANY($1) AND l.state = 'proposed'
         RETURNING s.hostname, l.agent_name",
    )
    .bind(&request.server_ids)
    .fetch_all(&mut *tx)
    .await?;
    if !confirmed.is_empty() {
        let servers: Vec<_> = confirmed
            .iter()
            .map(|(server, agent)| json!({ "server": server, "agent": agent }))
            .collect();
        audit_by(
            &mut *tx,
            &user,
            "wazuh.link.confirm",
            ("wazuh_connection", "wazuh"),
            json!({ "servers": servers }),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Json(Confirmed {
        confirmed: confirmed.len() as u64,
    }))
}
