//! The Wazuh connection (ADR-0247): one per installation, managed by
//! global administrators only, since one Wazuh serves every customer. Its
//! passwords are sealed at rest and never returned; an edit without one
//! keeps it only for the same address.

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::redact::Secret;
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::trust;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::auth::CurrentUser;
use super::notifications::audit_by;
use super::psa::{given, require_global_admin};
use super::sensors::body;
use super::{ApiError, ApiState};
use crate::wazuh::client::{generation, normalize_url};
use crate::wazuh::{
    self, security, store, Certificate, Connection, Endpoint, Indexer, Reason, ServerApi, Service,
    Side, WazuhError, API_PORT, INDEXER_PORT,
};

/// Longest user name.
const MAX_USER: usize = 200;

/// One of the two services as the web interface shows it; never its
/// password.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhService)]
pub struct ServiceView {
    /// Like `https://wazuh.example.com:55000`.
    pub url: String,
    pub user: String,
    /// The SHA-256 fingerprint of the certificate a person trusted; `null`
    /// when the central server's authorities decide.
    pub fingerprint: Option<String>,
    /// Why the stored password does not open (ADR-0125), so it must be
    /// entered again; `null` when it opens.
    pub password_error: Option<String>,
    /// The last time it answered; `null` before the first.
    pub last_success_at: Option<Timestamp>,
    /// Why it fails; `null` while it works.
    pub error: Option<String>,
    /// `connect`, `timeout`, `certificate`, `login`, `permission`,
    /// `no_agents`, `answer` or `secret`; `null` while it works.
    pub error_reason: Option<String>,
    /// Since when it fails; `null` while it works.
    pub failing_since: Option<Timestamp>,
}

impl From<Service> for ServiceView {
    fn from(s: Service) -> Self {
        Self {
            url: s.url,
            user: s.user,
            fingerprint: s.fingerprint,
            password_error: s.password.err(),
            last_success_at: s.last_success_at,
            error: s.error,
            error_reason: s.error_reason,
            failing_since: s.failing_since,
        }
    }
}

/// The connection as the web interface shows it.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhConnection)]
pub struct ConnectionView {
    /// Whether MonitorFlow reads Wazuh.
    pub enabled: bool,
    /// The server API, which lists the agents.
    pub api: ServiceView,
    /// The indexer, which holds alerts and vulnerabilities; `null` when
    /// not set up.
    pub indexer: Option<ServiceView>,
    /// The address of Wazuh's dashboard, for links; `null` when not given.
    pub dashboard_url: Option<String>,
    /// Like `4.14.12`; `null` before the first success.
    pub version: Option<String>,
    /// Since when most agents have been lost at once, which holds the
    /// alerts about them; `null` when they are not.
    pub outage_since: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<Connection> for ConnectionView {
    fn from(c: Connection) -> Self {
        Self {
            enabled: c.enabled,
            api: c.api.into(),
            indexer: c.indexer.map(ServiceView::from),
            dashboard_url: c.dashboard_url,
            version: c.version,
            outage_since: c.outage_since,
            created_at: c.created_at,
            updated_at: c.updated_at,
        }
    }
}

/// Body of `GET /api/wazuh/connection`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhConnectionState)]
pub struct ConnectionState {
    /// The connection; `null` when none is set up.
    pub connection: Option<ConnectionView>,
}

/// One service in a request.
#[derive(Debug, Default, Clone, Deserialize, utoipa::ToSchema)]
#[schema(as = WazuhServiceRequest)]
#[serde(deny_unknown_fields)]
pub struct ServiceRequest {
    /// https only; without a port, 55000 for the server API and 9200 for
    /// the indexer.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub user: Option<String>,
    /// Write-only. Absent or empty keeps the stored one, but only for the
    /// same address.
    #[serde(default)]
    pub password: Option<String>,
    /// The SHA-256 fingerprint of a certificate to trust, as the test
    /// shows it; absent or `null` leaves it to the central server's
    /// authorities.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

/// Body of `PUT /api/wazuh/connection` and of
/// `POST /api/wazuh/connection/test`.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[schema(as = WazuhConnectionRequest)]
#[serde(deny_unknown_fields)]
pub struct ConnectionRequest {
    /// The server API. On the test, absent means the stored connection as
    /// it is, indexer included.
    #[serde(default)]
    pub api: Option<ServiceRequest>,
    /// The indexer; absent or `null` for none.
    #[serde(default)]
    pub indexer: Option<ServiceRequest>,
    /// Where pages link to Wazuh's dashboard; never called.
    #[serde(default)]
    pub dashboard_url: Option<String>,
    /// Whether MonitorFlow reads Wazuh; absent means `true`. Ignored by
    /// the test.
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// How one service answered a test.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhServiceTest)]
pub struct ServiceTest {
    /// Whether it answered what MonitorFlow will ask.
    pub ok: bool,
    /// Why not; `null` when it worked.
    pub reason: Option<Reason>,
    /// The same in words; `null` when it worked.
    pub error: Option<String>,
    /// The certificate met; `null` when nothing answered over TLS.
    pub certificate: Option<Certificate>,
}

impl ServiceTest {
    fn new(outcome: Result<(), WazuhError>, certificate: Option<Certificate>) -> Self {
        let error = outcome.err();
        Self {
            ok: error.is_none(),
            reason: error.as_ref().map(|e| e.reason),
            error: error.map(|e| e.message),
            certificate,
        }
    }
}

/// Body of the answer of `POST /api/wazuh/connection/test`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = WazuhConnectionTest)]
pub struct TestResult {
    pub api: ServiceTest,
    /// `null` when no indexer was given.
    pub indexer: Option<ServiceTest>,
    /// The version of Wazuh, when the server API said it.
    pub version: Option<String>,
    /// How many agents the account sees, when it may list them.
    pub agents: Option<usize>,
}

/// The endpoint `request` asks for. The password comes from `current`
/// only for the same address, or a changed address could send it
/// elsewhere.
fn endpoint(
    request: ServiceRequest,
    current: Option<&Service>,
    port: u16,
    what: &str,
) -> Result<Endpoint, ApiError> {
    let url = normalize_url(&request.url.unwrap_or_default(), port)
        .map_err(|e| ApiError::Invalid(format!("{what}: {e}")))?;
    let user =
        given(request.user).ok_or_else(|| ApiError::Invalid(format!("{what}: enter the user.")))?;
    if user.chars().count() > MAX_USER || user.chars().any(char::is_control) {
        return Err(ApiError::Invalid(format!(
            "{what}: the user is at most {MAX_USER} characters, on one line."
        )));
    }
    let fingerprint = given(request.fingerprint)
        .map(|text| {
            trust::parse_fingerprint(&text)
                .map(|f| trust::show_fingerprint(&f))
                .ok_or_else(|| {
                    ApiError::Invalid(format!(
                        "{what}: a SHA-256 fingerprint is 32 pairs of hexadecimal digits."
                    ))
                })
        })
        .transpose()?;
    // Not trimmed: a space can be part of a password.
    let password = match request.password.filter(|p| !p.is_empty()) {
        Some(password) => Secret::new(password),
        None => match current.filter(|c| c.url == url) {
            Some(current) => current
                .password
                .clone()
                .map_err(|_| ApiError::Invalid(format!("{what}: enter the password again.")))?,
            None => return Err(ApiError::Invalid(format!("{what}: enter the password."))),
        },
    };
    Ok(Endpoint {
        url,
        user,
        password,
        fingerprint,
    })
}

/// Both endpoints of `request`.
fn endpoints(
    api: ServiceRequest,
    indexer: Option<ServiceRequest>,
    current: Option<&Connection>,
) -> Result<(Endpoint, Option<Endpoint>), ApiError> {
    let api = endpoint(api, current.map(|c| &c.api), API_PORT, "Server API")?;
    let indexer = indexer
        .map(|i| {
            let stored = current.and_then(|c| c.indexer.as_ref());
            endpoint(i, stored, INDEXER_PORT, "Indexer")
        })
        .transpose()?;
    Ok((api, indexer))
}

fn dashboard(url: Option<String>) -> Result<Option<String>, ApiError> {
    given(url)
        .map(|url| {
            reqwest::Url::parse(&url)
                .ok()
                .filter(|u| {
                    matches!(u.scheme(), "https" | "http")
                        && u.host_str().is_some()
                        && u.username().is_empty()
                        && u.password().is_none()
                        && url.len() <= 2048
                })
                .map(|u| u.as_str().trim_end_matches('/').to_owned())
                .ok_or_else(|| {
                    ApiError::Invalid(
                        "Dashboard: enter a full address, like https://wazuh.example.com.".into(),
                    )
                })
        })
        .transpose()
}

/// What the audit keeps of an endpoint: never the password.
fn audited(endpoint: &Endpoint, password_changed: bool) -> Value {
    json!({
        "url": endpoint.url,
        "user": endpoint.user,
        "fingerprint": endpoint.fingerprint,
        "password_changed": password_changed,
    })
}

fn has_password(request: Option<&ServiceRequest>) -> bool {
    request.is_some_and(|r| r.password.as_ref().is_some_and(|p| !p.is_empty()))
}

/// `GET /api/wazuh/connection`: global administrators.
pub async fn get_connection(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<Json<ConnectionState>, ApiError> {
    require_global_admin(&user)?;
    let connection = wazuh::load(&state.pool).await?.map(ConnectionView::from);
    Ok(Json(ConnectionState { connection }))
}

/// `PUT /api/wazuh/connection`: sets up or changes the connection; global
/// administrators; audited as `wazuh.connection.create` or
/// `wazuh.connection.update`. Saving tests nothing: the test is its own
/// request.
pub async fn put_connection(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<ConnectionRequest>, JsonRejection>,
) -> Result<Json<ConnectionView>, ApiError> {
    require_global_admin(&user)?;
    let request = body(request)?;
    let enabled = request.enabled.unwrap_or(true);
    let dashboard_url = dashboard(request.dashboard_url)?;
    let api_password = has_password(request.api.as_ref());
    let indexer_password = has_password(request.indexer.as_ref());
    let mut tx = state.pool.begin().await?;
    let current = wazuh::lock(&mut *tx).await?;
    let (api, indexer) = endpoints(
        request.api.unwrap_or_default(),
        request.indexer,
        current.as_ref(),
    )?;
    let sealed = Side::Api.sealed(&api.password)?;
    let indexer_sealed = indexer
        .as_ref()
        .map(|i| Side::Indexer.sealed(&i.password))
        .transpose()?;
    // What was last answered means nothing for other settings.
    let unchanged = |stored: Option<&Service>, now: Option<&Endpoint>| {
        stored.and_then(|s| s.endpoint().ok()).as_ref() == now
    };
    let same_api = unchanged(current.as_ref().map(|c| &c.api), Some(&api));
    let same_indexer = unchanged(
        current.as_ref().and_then(|c| c.indexer.as_ref()),
        indexer.as_ref(),
    );
    sqlx::query(
        "INSERT INTO wazuh_connections AS w (enabled, api_url, api_user, api_password,
             api_fingerprint, indexer_url, indexer_user, indexer_password, indexer_fingerprint,
             dashboard_url)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         ON CONFLICT (single) DO UPDATE SET enabled = $1, api_url = $2, api_user = $3,
             api_password = $4, api_fingerprint = $5, indexer_url = $6, indexer_user = $7,
             indexer_password = $8, indexer_fingerprint = $9, dashboard_url = $10,
             updated_at = now(),
             api_error = CASE WHEN $11 THEN w.api_error END,
             api_error_reason = CASE WHEN $11 THEN w.api_error_reason END,
             api_failing_since = CASE WHEN $11 THEN w.api_failing_since END,
             api_told = $11 AND w.api_told,
             indexer_success_at = CASE WHEN $12 THEN w.indexer_success_at END,
             indexer_error = CASE WHEN $12 THEN w.indexer_error END,
             indexer_error_reason = CASE WHEN $12 THEN w.indexer_error_reason END,
             indexer_failing_since = CASE WHEN $12 THEN w.indexer_failing_since END,
             indexer_told = $12 AND w.indexer_told,
             vulnerabilities_at = CASE WHEN $12 THEN w.vulnerabilities_at END",
    )
    .bind(enabled)
    .bind(&api.url)
    .bind(&api.user)
    .bind(sealed)
    .bind(&api.fingerprint)
    .bind(indexer.as_ref().map(|i| &i.url))
    .bind(indexer.as_ref().map(|i| &i.user))
    .bind(indexer_sealed)
    .bind(indexer.as_ref().and_then(|i| i.fingerprint.as_ref()))
    .bind(&dashboard_url)
    .bind(same_api)
    .bind(same_indexer)
    .execute(&mut *tx)
    .await?;
    // Agents of another Wazuh mean nothing here.
    if current.as_ref().is_some_and(|c| c.api.url != api.url) {
        wazuh::forget_agents(&mut tx).await?;
        store::end_incidents(&mut tx, None, &store::METRICS).await?;
        sqlx::query(
            "UPDATE wazuh_connections SET version = NULL, api_success_at = NULL,
                 outage_since = NULL, outage_agents = NULL, vulnerabilities_at = NULL",
        )
        .execute(&mut *tx)
        .await?;
    }
    // Nothing measures these any more.
    if !enabled {
        store::end_incidents(&mut tx, None, &store::METRICS).await?;
    } else if indexer.is_none() {
        store::end_incidents(&mut tx, None, &store::METRICS[1..]).await?;
    }
    let action = if current.is_some() {
        "wazuh.connection.update"
    } else {
        "wazuh.connection.create"
    };
    let details = json!({
        "enabled": enabled,
        "api": audited(&api, api_password),
        "indexer": indexer.as_ref().map(|i| audited(i, indexer_password)),
        "dashboard_url": dashboard_url,
    });
    let object = ("wazuh_connection", "wazuh");
    audit_by(&mut *tx, &user, action, object, details).await?;
    let saved = wazuh::load(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    tx.commit().await?;
    tracing::info!(user = %user.id, "saved the Wazuh connection");
    Ok(Json(saved.into()))
}

/// `DELETE /api/wazuh/connection`: global administrators; 204, or 404 when
/// there is none; audited as `wazuh.connection.delete`.
pub async fn delete_connection(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<StatusCode, ApiError> {
    require_global_admin(&user)?;
    let mut tx = state.pool.begin().await?;
    let current = wazuh::lock(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    sqlx::query("DELETE FROM wazuh_connections WHERE id = $1")
        .bind(current.id)
        .execute(&mut *tx)
        .await?;
    wazuh::forget_agents(&mut tx).await?;
    store::end_incidents(&mut tx, None, &store::METRICS).await?;
    sqlx::query("DELETE FROM wazuh_links")
        .execute(&mut *tx)
        .await?;
    audit_by(
        &mut *tx,
        &user,
        "wazuh.connection.delete",
        ("wazuh_connection", "wazuh"),
        json!({ "url": current.api.url }),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/wazuh/connection/test`: signs in to both services and reads
/// what MonitorFlow will read, with the body's values, so a form can be
/// tested before it is saved. A body without `api` tests the stored
/// connection and records the outcome on it.
pub async fn test_connection(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<ConnectionRequest>, JsonRejection>,
) -> Result<Json<TestResult>, ApiError> {
    require_global_admin(&user)?;
    let request = body(request)?;
    let current = wazuh::load(&state.pool).await?;
    let Some(api) = request.api else {
        let current = current.ok_or_else(not_set_up)?;
        let api = current.api.endpoint();
        let indexer = current.indexer.as_ref().map(Service::endpoint);
        let result = test(api, indexer).await;
        for (side, tested) in [
            (Side::Api, Some(&result.api)),
            (Side::Indexer, result.indexer.as_ref()),
        ] {
            let Some(tested) = tested else { continue };
            let error = tested
                .reason
                .map(|r| WazuhError::new(r, tested.error.clone().unwrap_or_default()));
            wazuh::record(
                &state.pool,
                current.id,
                current.updated_at,
                side,
                error.as_ref().map_or(Ok(()), Err),
            )
            .await?;
        }
        return Ok(Json(result));
    };
    let (api, indexer) = endpoints(api, request.indexer, current.as_ref())?;
    Ok(Json(test(Ok(api), indexer.map(Ok)).await))
}

pub(super) fn not_set_up() -> ApiError {
    ApiError::Conflict("Set up the Wazuh connection first.".into())
}

async fn test(
    api: Result<Endpoint, WazuhError>,
    indexer: Option<Result<Endpoint, WazuhError>>,
) -> TestResult {
    let mut version = None;
    let mut agents = None;
    let api = match api.and_then(ServerApi::new) {
        Err(error) => ServiceTest::new(Err(error), None),
        Ok(client) => {
            let outcome = async {
                version = Some(client.version().await?);
                agents = Some(client.agents().await?.len());
                Ok(())
            }
            .await;
            ServiceTest::new(outcome, client.certificate())
        }
    };
    let indexer = match indexer {
        None => None,
        Some(endpoint) => Some(match endpoint.and_then(Indexer::new) {
            Err(error) => ServiceTest::new(Err(error), None),
            Ok(client) => {
                let known = version.as_deref().and_then(generation);
                let outcome = security::check(&client, known).await;
                ServiceTest::new(outcome, client.certificate())
            }
        }),
    };
    TestResult {
        api,
        indexer,
        version,
        agents,
    }
}
