//! Updating the server from the web interface (ADR-0056): the status the
//! updater container reports, a check of the latest release, what the daily
//! check saw (ADR-0061), the request that starts an update, and when the
//! server updates by itself (ADR-0246). Every route needs a global administrator
//! role: the server is shared by every customer.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use jiff::civil;
use monitorflow_common::config::ServerConfig;
use monitorflow_common::release::{self, PublicKey, Version};
use monitorflow_common::server_update::channel::{fetch_channel, Channel};
use monitorflow_common::server_update::database::DatabaseUpgrade;
use monitorflow_common::server_update::{
    self as update, read_small, write_atomic, Images, Milestone, Request, Running, Status,
    UpdateError, UpdateRun, HEARTBEAT, MAX_STATE_FILE, REQUEST_FILE, STATUS_FILE,
};
use monitorflow_common::time::{time_zone, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

pub(super) use super::access::require_global_admin;
use super::audit;
use super::auth::CurrentUser;
use super::sensors::body;
use super::servers::page_limit;
use super::{ApiError, ApiState};
use crate::release_check::{self, running_version};
use crate::server_auto_update::{self, Schedule};
use crate::server_history;

/// The subdirectory of the update volume the server writes requests in.
pub(super) const INBOX: &str = "inbox";
/// Older heartbeats mean the updater is gone.
const ALIVE: Duration = Duration::from_secs(4 * HEARTBEAT.as_secs());

/// Where updates come from and how they are asked for, from
/// [`ServerConfig`].
#[derive(Debug, Clone)]
pub struct ServerUpdateSettings {
    /// The volume shared with the updater; `None` turns updates off.
    pub dir: Option<PathBuf>,
    /// The backups volume, read-only, for downloads (ADR-0058).
    pub backup_dir: Option<PathBuf>,
    /// `release_url`, else `agent_download_url`.
    pub source: String,
    /// The keys built in; tests use their own.
    pub keys: Vec<PublicKey>,
    pub client: reqwest::Client,
}

impl ServerUpdateSettings {
    pub fn from_config(config: &ServerConfig) -> Self {
        Self {
            dir: config.server_update_dir.clone(),
            backup_dir: config.backup_dir.clone(),
            source: update::source(config.release_url.as_deref(), &config.agent_download_url)
                .to_owned(),
            keys: release::trusted_keys()
                .map(<[PublicKey]>::to_vec)
                .unwrap_or_default(),
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(30))
                .build()
                .expect("a reqwest client with rustls builds"),
        }
    }

    /// The updater's directory when it can take an update now, else a
    /// [`ApiError::Conflict`] saying why not.
    pub(crate) async fn ready_to_update(&self) -> Result<PathBuf, ApiError> {
        let Some(dir) = self.dir.clone() else {
            return Err(ApiError::Conflict(NOT_SET_UP.into()));
        };
        let (status, requested) = read_state(Some(dir.clone())).await?;
        let Some(status) = status.filter(alive) else {
            return Err(ApiError::Conflict("the updater is not running".into()));
        };
        if requested || status.update.is_some_and(|u| !u.state.is_final()) {
            return Err(ApiError::Conflict(
                "an update is already in progress".into(),
            ));
        }
        Ok(dir)
    }
}

const NOT_SET_UP: &str = "this server is not set up for updates from the web interface";

/// Body of `GET /api/server-update`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UpdateView {
    /// The version of this server process.
    pub running_version: &'static str,
    /// Whether `server_update_dir` is set.
    pub enabled: bool,
    /// Base URL releases are fetched from.
    pub source: String,
    /// What the updater last reported; `None` when it never did.
    pub updater: Option<UpdaterView>,
    /// The last update, running or finished.
    pub update: Option<UpdateRun>,
    /// The milestones of `update` in order, each with when it was
    /// reached, from its steps; empty without an update. The steps stay
    /// the updater's own words; these are what a person follows.
    pub milestones: Vec<Milestone>,
    /// A request waits for the updater to take it.
    pub requested: bool,
    /// The last move of the database to another PostgreSQL major version,
    /// which an update makes when its compose file changes that version
    /// (ADR-0196); `null` when none ever ran.
    pub database: Option<DatabaseUpgrade>,
    /// A newer release the last check saw.
    pub available: Option<release_check::Available>,
    /// The releases this server is offered: `tested` while a license key
    /// is valid, `regular` otherwise (ADR-0147).
    pub channel: Channel,
    /// Whether and when the server installs new releases by itself.
    pub automatic: AutomaticView,
}

/// The updater service, as it last reported.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UpdaterView {
    /// The updater's own version.
    pub version: String,
    /// When it last wrote its status, every 30 seconds while it runs.
    pub heartbeat_at: Timestamp,
    /// The heartbeat is recent.
    pub alive: bool,
    /// What runs now; `null` before the updater first looked.
    pub running: Option<Running>,
}

/// Body of `POST /api/server-update/check`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct CheckResult {
    /// Base URL releases are fetched from.
    pub source: String,
    pub running_version: &'static str,
    /// The channel checked: `tested` while a license key is valid,
    /// `regular` otherwise (ADR-0147).
    pub channel: Channel,
    /// Whether the source answered; `false` on an offline server.
    pub reachable: bool,
    /// Why there is no `latest`.
    pub error: Option<String>,
    /// `null` when the release could not be fetched or verified.
    pub latest: Option<Latest>,
}

/// A verified release and what installing it changes.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = LatestRelease)]
pub struct Latest {
    pub version: String,
    /// Newer than the running server: it can be installed.
    pub newer: bool,
    /// `null` when the source has none.
    pub release_notes_url: Option<String>,
    /// The images, pinned by digest, that installing it runs.
    pub images: Images,
    /// The images differ from the running ones, as the updater reported
    /// them; a local build always differs.
    pub web_changes: bool,
    pub updater_changes: bool,
    /// The release's agents are already cached for agents.
    pub agent_release_cached: bool,
}

/// Body of `POST /api/server-update`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = ServerUpdateRequest)]
#[serde(deny_unknown_fields)]
pub struct StartRequest {
    /// A release version like `0.2.0`, newer than the running one.
    pub version: String,
}

/// Body of the 202 answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ServerUpdateStarted)]
pub struct Started {
    /// The `update.id` of the update once the updater takes it.
    pub id: String,
}

/// `status.json` and whether a request waits, read off the runtime.
pub(crate) async fn read_state(dir: Option<PathBuf>) -> Result<(Option<Status>, bool), ApiError> {
    let Some(dir) = dir else {
        return Ok((None, false));
    };
    tokio::task::spawn_blocking(move || {
        let status = read_small(&dir.join(STATUS_FILE), MAX_STATE_FILE)
            .map_err(|e| ApiError::Internal(format!("reading the update status: {e}")))?
            .and_then(|bytes| serde_json::from_slice::<Status>(&bytes).ok());
        let requested = dir.join(INBOX).join(REQUEST_FILE).exists();
        Ok((status, requested))
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
}

pub(super) fn alive(status: &Status) -> bool {
    std::time::Duration::try_from(Timestamp::now() - status.heartbeat_at)
        .is_ok_and(|age| age < ALIVE)
        || status.heartbeat_at > Timestamp::now()
}

/// `GET /api/server-update`.
pub async fn get(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<Json<UpdateView>, ApiError> {
    require_global_admin(&user)?;
    let settings = &state.settings.server_update;
    let (status, requested) = read_state(settings.dir.clone()).await?;
    let available = release_check::available(&state.pool, &running_version()).await?;
    let channel = channel(&state).await?;
    if let Some(run) = status.as_ref().and_then(|s| s.update.as_ref()) {
        // The history copies the last run (ADR-0172).
        server_history::record(&state.pool, run).await?;
    }
    let (updater, update, database) = match status {
        None => (None, None, None),
        Some(status) => (
            Some(UpdaterView {
                alive: alive(&status),
                version: status.updater_version,
                heartbeat_at: status.heartbeat_at,
                running: status.running,
            }),
            status.update,
            status.database,
        ),
    };
    let milestones = update
        .as_ref()
        .map(UpdateRun::milestones)
        .unwrap_or_default();
    Ok(Json(UpdateView {
        running_version: monitorflow_common::VERSION,
        enabled: settings.dir.is_some(),
        source: settings.source.clone(),
        updater,
        update,
        milestones,
        requested,
        database,
        available,
        channel,
        automatic: server_auto_update::load(&state.pool).await?.into(),
    }))
}

/// The channel the installed license key puts this server on (ADR-0147),
/// with the keys of `state`, so tests can use their own.
async fn channel(state: &ApiState) -> Result<Channel, ApiError> {
    #[cfg(feature = "enterprise")]
    return Ok(
        crate::edition::update_channel_with(&state.pool, &state.settings.license_keys).await?,
    );
    #[cfg(not(feature = "enterprise"))]
    {
        let _ = state;
        Ok(Channel::Regular)
    }
}

/// `POST /api/server-update/check`: fetches and verifies the latest
/// release of the server's channel, as the updater will.
pub async fn check(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<Json<CheckResult>, ApiError> {
    require_global_admin(&user)?;
    let settings = &state.settings.server_update;
    let channel = channel(&state).await?;
    let mut result = CheckResult {
        source: settings.source.clone(),
        running_version: monitorflow_common::VERSION,
        channel,
        reachable: true,
        error: None,
        latest: None,
    };
    let candidate =
        match fetch_channel(&settings.client, &settings.source, &settings.keys, channel).await {
            Ok(candidate) => candidate,
            Err(e) => {
                result.reachable = !matches!(e, UpdateError::Download { .. });
                result.error = Some(e.to_string());
                return Ok(Json(result));
            }
        };
    let (status, _) = read_state(settings.dir.clone()).await?;
    let running = status.and_then(|s| s.running);
    let differs = |pinned: Option<&String>, image: &update::ImageRef| {
        pinned.is_none_or(|pinned| pinned != image.as_str())
    };
    let version = candidate.release.version;
    let release_notes_url = update::release_notes_url(&settings.source, &version);
    release_check::record(
        &state.pool,
        &version,
        release_notes_url.as_deref(),
        &running_version(),
    )
    .await?;
    let cache = state.settings.agent_releases.cache.clone();
    let cached_version = version.clone();
    let agent_release_cached = tokio::task::spawn_blocking(move || cache.has(&cached_version))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    result.latest = Some(Latest {
        newer: version > running_version(),
        release_notes_url,
        web_changes: differs(
            running.as_ref().and_then(|r| r.web_image.as_ref()),
            &candidate.images.web,
        ),
        updater_changes: differs(
            running.as_ref().and_then(|r| r.updater_image.as_ref()),
            &candidate.images.updater,
        ),
        agent_release_cached,
        images: candidate.images,
        version: version.to_string(),
    });
    Ok(Json(result))
}

/// `POST /api/server-update`: asks the updater to install `version`.
pub async fn start(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<StartRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Started>), ApiError> {
    require_global_admin(&user)?;
    let request = body(request)?;
    let target: Version = request
        .version
        .parse()
        .map_err(|_| ApiError::Invalid("version must be a release version like 0.2.0".into()))?;
    let current = running_version();
    if target <= current {
        return Err(ApiError::Invalid(format!(
            "{target} is not newer than the running {current}"
        )));
    }
    let id = request_update(
        &state.pool,
        &state.settings.server_update,
        &current,
        &target,
        Requester::User(&user),
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(Started { id })))
}

/// Who asks for an update.
pub(crate) enum Requester<'a> {
    User(&'a CurrentUser),
    /// The server itself, at the time chosen (ADR-0246).
    Automatic,
}

/// Asks the updater to replace `current` with `target`, and records it in
/// the history and the audit log; returns the request's ID.
pub(crate) async fn request_update(
    pool: &PgPool,
    settings: &ServerUpdateSettings,
    current: &Version,
    target: &Version,
    by: Requester<'_>,
) -> Result<String, ApiError> {
    let dir = settings.ready_to_update().await?;
    let user_id;
    let (actor_kind, actor_id, name) = match by {
        Requester::User(user) => {
            user_id = user.id.to_string();
            ("user", user_id.as_str(), user.username.as_str())
        }
        Requester::Automatic => (
            "system",
            server_auto_update::REQUESTED_BY,
            server_auto_update::REQUESTED_BY,
        ),
    };
    let id = Uuid::new_v4().to_string();
    let file = Request {
        id: id.clone(),
        version: target.to_string(),
        requested_by: name.to_owned(),
        requested_at: Timestamp::now(),
    };
    send_to_updater(&dir, REQUEST_FILE, &file, "update request").await?;
    // The request is out: a failure here only leaves the history to the
    // updater's run.
    if let Err(error) =
        server_history::requested(pool, &id, &current.to_string(), &target.to_string(), name).await
    {
        tracing::warn!(%error, %id, "could not record the update request in the history");
    }
    audit::record(
        pool,
        audit::Event {
            actor_kind,
            actor_id,
            action: "server.update",
            target: None,
            details: json!({ "request_id": id, "from": current.to_string(), "to": target.to_string() }),
        },
    )
    .await?;
    tracing::info!(%id, from = %current, to = %target, by = %name, "server update requested");
    Ok(id)
}

/// When the server updates itself, in `GET /api/server-update` and as the
/// answer of `PUT /api/server-update/automatic`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ServerAutomaticUpdate)]
pub struct AutomaticView {
    /// Off until a global administrator turns it on.
    pub enabled: bool,
    /// `HH:MM`, local.
    pub time: String,
    /// IANA time zone `time` is in.
    pub time_zone: String,
    /// The next time it looks for a release to install; `null` while off.
    pub next_at: Option<Timestamp>,
}

impl From<Schedule> for AutomaticView {
    fn from(schedule: Schedule) -> Self {
        Self {
            enabled: schedule.enabled,
            time: schedule.start_time.strftime("%H:%M").to_string(),
            next_at: schedule.next_at(Timestamp::now()),
            time_zone: schedule.time_zone,
        }
    }
}

/// Body of `PUT /api/server-update/automatic`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = ServerAutomaticUpdateRequest)]
#[serde(deny_unknown_fields)]
pub struct AutomaticRequest {
    pub enabled: bool,
    /// Local time to update at, every day, `HH:MM`.
    pub time: String,
    /// IANA time zone `time` is in, like `Europe/Paris`; daylight saving
    /// is followed.
    pub time_zone: String,
}

/// `PUT /api/server-update/automatic`: whether and when the server installs
/// new releases by itself (ADR-0246).
pub async fn set_automatic(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<AutomaticRequest>, JsonRejection>,
) -> Result<Json<AutomaticView>, ApiError> {
    require_global_admin(&user)?;
    let request = body(request)?;
    let time = civil::Time::strptime("%H:%M", request.time.trim())
        .map_err(|_| ApiError::Invalid("Give the time as HH:MM, like 03:00.".into()))?;
    if time_zone(&request.time_zone).is_none() {
        return Err(ApiError::Invalid(format!(
            "`{}` is not a time zone; choose one like Europe/Paris.",
            request.time_zone
        )));
    }
    if request.enabled && state.settings.server_update.dir.is_none() {
        return Err(ApiError::Conflict(NOT_SET_UP.into()));
    }
    let mut tx = state.pool.begin().await?;
    server_auto_update::save(&mut *tx, request.enabled, time.into(), &request.time_zone).await?;
    audit::by_user(
        &mut *tx,
        user.id,
        "server.automatic_update",
        None,
        json!({
            "enabled": request.enabled,
            "time": time.strftime("%H:%M").to_string(),
            "time_zone": request.time_zone,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(server_auto_update::load(&state.pool).await?.into()))
}

/// Query string of `GET /api/server-update/history`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct HistoryParams {
    /// 1 to 200, default 50.
    pub limit: Option<u32>,
}

/// Body of `GET /api/server-update/history`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ServerUpdateHistory)]
pub struct History {
    /// Newest first.
    pub updates: Vec<server_history::Entry>,
}

/// `GET /api/server-update/history`: the server's updates, newest first
/// (ADR-0172).
pub async fn history(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<HistoryParams>, QueryRejection>,
) -> Result<Json<History>, ApiError> {
    require_global_admin(&user)?;
    let Query(params) = params.map_err(|r| ApiError::Invalid(r.body_text()))?;
    let limit = page_limit(params.limit, 50, 200)?;
    let (status, requested) = read_state(state.settings.server_update.dir.clone()).await?;
    let run = status.and_then(|s| s.update);
    if let Some(run) = &run {
        server_history::record(&state.pool, run).await?;
    }
    // What runs or waits now: the updater's run, else the newest request
    // while one waits in the inbox.
    let busy =
        match &run {
            Some(run) if !run.state.is_final() => Some(run.id.clone()),
            _ if requested => sqlx::query_scalar(
                "SELECT id FROM server_updates WHERE state = $1 ORDER BY started_at DESC LIMIT 1",
            )
            .bind(server_history::REQUESTED)
            .fetch_optional(&state.pool)
            .await?,
            _ => None,
        };
    let updates = server_history::list(
        &state.pool,
        monitorflow_common::VERSION,
        busy.as_deref(),
        i64::from(limit),
    )
    .await?;
    Ok(Json(History { updates }))
}

/// Leaves `request` as `file` in the inbox of the updater whose directory
/// is `dir`; `what` names it in the error.
pub(super) async fn send_to_updater<T: Serialize>(
    dir: &Path,
    file: &'static str,
    request: &T,
    what: &'static str,
) -> Result<(), ApiError> {
    let bytes = serde_json::to_vec(request).expect("a request serializes");
    let inbox = dir.join(INBOX);
    tokio::task::spawn_blocking(move || write_atomic(&inbox, file, &bytes, 0o600))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(format!("writing the {what}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::SignedDuration;

    fn status(age: i64) -> Status {
        Status {
            updater_version: "0.2.0".into(),
            heartbeat_at: Timestamp::now() - SignedDuration::from_secs(age),
            running: None,
            update: None,
            backups: Default::default(),
            retention: None,
            database: None,
        }
    }

    #[test]
    fn the_updater_is_alive_while_its_heartbeat_is_recent() {
        assert!(alive(&status(10)));
        assert!(alive(&status(-5)), "a clock slightly ahead");
        assert!(!alive(&status(ALIVE.as_secs() as i64 + 1)));
    }
}
