//! How often a site's agents look at what runs, and "Scan now" for one
//! server (ADR-0232). Readers of the site see both; its operators change
//! the interval and ask for scans, audited.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::PeerRole;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::access::authorize;
use super::audit;
use super::auth::CurrentUser;
use super::sensors::{body, parse_id, site_of_server};
use super::{ApiError, ApiState};
use crate::discovery_settings::{valid_interval, MAX_INTERVAL_S, MIN_INTERVAL_S, SCAN_EXPIRES};

/// Body of the request and of the answer.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryInterval {
    /// Seconds between two looks of the site's agents at what runs, 60
    /// (1 minute) to 86400 (24 hours); 300 until someone sets it.
    pub interval_s: i64,
}

/// A server's "Scan now" and its agent's answer.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct DiscoveryScan {
    pub requested_at: Timestamp,
    /// When the agent's report for it came; null while it waits.
    pub answered_at: Option<Timestamp>,
    /// Sent to the agent and not answered yet. False once answered, and
    /// after 10 minutes without an answer.
    pub waiting: bool,
}

/// Body of `GET /api/servers/{id}/discovery`.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct DiscoveryState {
    /// Seconds between two looks, the interval of the server's site.
    pub interval_s: i64,
    /// The agent said in its last connection that it follows the
    /// interval and takes "Scan now". False for older agents, which look
    /// every 5 minutes, and for servers without an agent.
    pub takes_settings: bool,
    /// The server's last "Scan now", if any.
    pub scan: Option<DiscoveryScan>,
}

/// `GET /api/sites/{id}/discovery-interval`.
pub async fn site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<DiscoveryInterval>, ApiError> {
    let id = parse_id(&id)?;
    let row: Option<(Uuid, i32)> =
        sqlx::query_as("SELECT id, discovery_interval_s FROM sites WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    authorize(&user, row.map(|r| r.0), false)?;
    Ok(Json(DiscoveryInterval {
        interval_s: row.map_or(0, |r| r.1).into(),
    }))
}

/// `PUT /api/sites/{id}/discovery-interval`.
pub async fn set_site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<DiscoveryInterval>, JsonRejection>,
) -> Result<Json<DiscoveryInterval>, ApiError> {
    let id = parse_id(&id)?;
    let mut tx = state.pool.begin().await?;
    let before: Option<(Uuid, i32)> =
        sqlx::query_as("SELECT id, discovery_interval_s FROM sites WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    authorize(&user, before.map(|s| s.0), true)?;
    let request = body(request)?;
    if !valid_interval(request.interval_s) {
        return Err(ApiError::Invalid(format!(
            "interval_s must be between {MIN_INTERVAL_S} (1 minute) and {MAX_INTERVAL_S} (24 hours)"
        )));
    }
    let before = before.map(|s| s.1);
    // Bounded above, so it fits.
    let after = request.interval_s as i32;
    if before != Some(after) {
        sqlx::query("UPDATE sites SET discovery_interval_s = $2 WHERE id = $1")
            .bind(id)
            .bind(after)
            .execute(&mut *tx)
            .await?;
        audit::by_user(
            &mut *tx,
            user.id,
            "site.discovery_interval",
            Some(("site", &id.to_string())),
            json!({ "before": before, "after": after }),
        )
        .await?;
    }
    tx.commit().await?;
    if let Some(push) = &state.discovery_settings {
        push.wake();
    }
    tracing::info!(user = %user.id, site = %id, interval_s = after, "discovery interval changed");
    Ok(Json(request))
}

/// The discovery state of `server` and its agent's peer ID.
async fn load(
    pool: &PgPool,
    server: Uuid,
) -> Result<(DiscoveryState, Option<String>), sqlx::Error> {
    let (interval_s, takes_settings, peer_id, requested_at, answered_at, waiting): (
        i32,
        bool,
        Option<String>,
        Option<Timestamp>,
        Option<Timestamp>,
        bool,
    ) = sqlx::query_as(
        "SELECT si.discovery_interval_s, s.discovery_settings AND s.peer_id IS NOT NULL,
                s.peer_id, d.requested_at, d.answered_at,
                coalesce(d.answered_at IS NULL
                         AND d.requested_at > now() - make_interval(secs => $2), false)
         FROM servers s JOIN sites si ON si.id = s.site_id
         LEFT JOIN discovery_scans d ON d.server_id = s.id
         WHERE s.id = $1",
    )
    .bind(server)
    .bind(SCAN_EXPIRES.as_secs_f64())
    .fetch_one(pool)
    .await?;
    let scan = requested_at.map(|requested_at| DiscoveryScan {
        requested_at,
        answered_at,
        waiting,
    });
    let state = DiscoveryState {
        interval_s: interval_s.into(),
        takes_settings,
        scan,
    };
    Ok((state, peer_id))
}

/// `GET /api/servers/{id}/discovery`.
pub async fn server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<DiscoveryState>, ApiError> {
    let server = parse_id(&id)?;
    authorize(&user, site_of_server(&state.pool, server).await?, false)?;
    Ok(Json(load(&state.pool, server).await?.0))
}

/// `POST /api/servers/{id}/discovery/scan`: asks the agent to look now
/// and send what it sees. 409 when the agent does not take it or is not
/// connected.
pub async fn scan(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<DiscoveryState>), ApiError> {
    let server = parse_id(&id)?;
    authorize(&user, site_of_server(&state.pool, server).await?, true)?;
    let (current, peer_id) = load(&state.pool, server).await?;
    let Some(peer_id) = peer_id.filter(|_| current.takes_settings) else {
        return Err(ApiError::Conflict(
            "This server's agent cannot scan on demand. Update the agent to use Scan now.".into(),
        ));
    };
    if state.registry.live(PeerRole::Agent, &peer_id).is_none() {
        return Err(ApiError::Conflict(
            "This server's agent is not connected. Scan now works while it is.".into(),
        ));
    }
    let scan_id = Uuid::new_v4();
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO discovery_scans (server_id, scan_id) VALUES ($1, $2)
         ON CONFLICT (server_id) DO UPDATE
             SET scan_id = EXCLUDED.scan_id, requested_at = now(), answered_at = NULL",
    )
    .bind(server)
    .bind(scan_id)
    .execute(&mut *tx)
    .await?;
    audit::by_user(
        &mut *tx,
        user.id,
        "discovery.scan",
        Some(("server", &server.to_string())),
        json!({ "scan_id": scan_id, "agent_id": peer_id }),
    )
    .await?;
    tx.commit().await?;
    if let Some(push) = &state.discovery_settings {
        push.wake();
    }
    tracing::info!(user = %user.id, %server, %scan_id, "scan asked");
    Ok((
        StatusCode::ACCEPTED,
        Json(load(&state.pool, server).await?.0),
    ))
}
