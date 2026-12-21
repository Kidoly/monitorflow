//! Enrollment tokens from the web interface (ADR-0029): `POST /api/tokens`
//! returns the token once, `GET /api/tokens` lists tokens without their
//! secret, `DELETE /api/tokens/{id}` revokes an unused one. Tokens are
//! created by [`crate::enroll::token::create`], like the CLI's.

use std::time::Duration;

use super::public_address::PublicAddress;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::config::ServerConfig;
use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::{Fingerprint, PeerRole};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::access::{authorize_admin, Scope};
use super::audit::{self, Event};
use super::auth::CurrentUser;
use super::sensors::{body, parse_id};
use super::servers::{decode_cursor, encode_cursor, page_limit};
use super::{ApiError, ApiState};
use crate::enroll::token::{self, Creator, TokenError, TokenRequest};

/// Page size of `GET /api/tokens` without `limit`.
pub const DEFAULT_LIMIT: u32 = 100;
/// Largest accepted `limit`.
pub const MAX_LIMIT: u32 = 500;

/// What the API needs to create tokens and the configuration snippet that
/// goes with them; from the server's CA and configuration.
#[derive(Debug, Clone)]
pub struct EnrollmentSettings {
    /// SHA-256 of the CA certificate at start, pinned in every token
    /// (ADR-0007), unless a change of certificate authority replaced it
    /// ([`super::ApiState::ca_pin`]).
    pub ca_fingerprint: Fingerprint,
    /// Names the server's certificate is issued for, the first one being
    /// the default public address.
    pub server_names: Vec<String>,
    /// Ports peers reach the gRPC and enrollment listeners at.
    pub grpc_port: u16,
    pub enroll_port: u16,
    /// Hosts of `victoriametrics_url` and `victorialogs_url`. The server
    /// sends the stores' password to whatever certificate answers there,
    /// so a relay cannot have them.
    pub store_names: Vec<String>,
}

impl EnrollmentSettings {
    /// The configured names, and the published ports of the listeners.
    pub fn from_config(config: &ServerConfig, ca_fingerprint: Fingerprint) -> Self {
        Self {
            ca_fingerprint,
            server_names: config.server_names.clone(),
            grpc_port: config
                .grpc_public_port
                .unwrap_or(config.grpc_listen_addr.port()),
            enroll_port: config
                .enroll_public_port
                .unwrap_or(config.enroll_listen_addr.port()),
            store_names: store_hosts(&[&config.victoriametrics_url, &config.victorialogs_url]),
        }
    }

    /// The names a relay cannot have: those agents know the server by at
    /// `address`, and the stores'.
    pub fn central_names(&self, address: &PublicAddress) -> Vec<String> {
        let mut names = address.names.clone();
        names.push(address.address.clone());
        names.extend(self.store_names.iter().cloned());
        names
    }

    /// The first server name, the one the certificate is issued for
    /// first; `localhost` without any.
    pub fn default_address(&self) -> &str {
        self.server_names
            .first()
            .map_or("localhost", String::as_str)
    }

    /// `upstream_url` of a peer that connects to this server at `address`.
    pub fn upstream_url(&self, address: &str) -> String {
        url(address, self.grpc_port)
    }

    /// `enroll_url` of this server's enrollment listener at `address`.
    pub fn enroll_url(&self, address: &str) -> String {
        url(address, self.enroll_port)
    }
}

fn url(host: &str, port: u16) -> String {
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(ip)) => format!("https://[{ip}]:{port}"),
        _ => format!("https://{host}:{port}"),
    }
}

/// What the token enrolls: `agent` for a server, `relay` for a relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum TokenRole {
    Agent,
    Relay,
}

impl From<TokenRole> for PeerRole {
    fn from(role: TokenRole) -> Self {
        match role {
            TokenRole::Agent => Self::Agent,
            TokenRole::Relay => Self::Relay,
        }
    }
}

/// Body of `POST /api/tokens`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = EnrollmentTokenRequest)]
#[serde(deny_unknown_fields)]
pub struct CreateRequest {
    pub role: TokenRole,
    /// The ID the server or relay will have: its certificate name, 1 to 64
    /// ASCII letters, digits, `.`, `_` and `-`. An ID another server or
    /// relay holds is refused.
    pub peer_id: String,
    /// The site it joins.
    pub site_id: Uuid,
    /// Validity in seconds, 60 to 604800 (7 days); 3600 (one hour) when
    /// absent or `null`.
    #[schema(minimum = 60, maximum = 604800)]
    pub ttl_s: Option<u64>,
    /// Relays only, at most 16: the DNS names and IP addresses its agents
    /// connect to, which its certificate will carry. The central server's
    /// own names and names another site's relay holds are refused. Empty
    /// for agents.
    #[serde(default)]
    pub server_names: Vec<String>,
}

/// `pending` until used or expired; a used token stays `used`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = EnrollmentTokenState)]
#[serde(rename_all = "lowercase")]
pub enum TokenState {
    Pending,
    Used,
    Expired,
}

/// One token, never with its secret.
#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[schema(as = EnrollmentToken)]
pub struct TokenView {
    pub id: Uuid,
    /// `agent` or `relay`.
    pub role: String,
    /// The ID the enrolled server or relay gets.
    pub peer_id: String,
    pub site_id: Uuid,
    pub site_name: String,
    pub customer_id: Uuid,
    pub customer_name: String,
    /// Relay tokens: the names its certificate will carry. Empty for
    /// agents.
    pub server_names: Vec<String>,
    /// `null` for tokens made with the server CLI.
    pub created_by: Option<Uuid>,
    /// `null` for tokens made with the server CLI, or when that user was
    /// deleted.
    pub created_by_username: Option<String>,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    /// When a host enrolled with it; `null` while unused.
    pub used_at: Option<Timestamp>,
    #[sqlx(try_from = "String")]
    pub state: TokenState,
}

impl TokenState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Used => "used",
            Self::Expired => "expired",
        }
    }
}

impl TryFrom<String> for TokenState {
    type Error = String;

    fn try_from(state: String) -> Result<Self, String> {
        [Self::Pending, Self::Used, Self::Expired]
            .into_iter()
            .find(|s| s.as_str() == state)
            .ok_or_else(|| format!("unknown token state `{state}`"))
    }
}

/// Body of `POST /api/tokens`: the stored token, its secret string and the
/// peer configuration it needs. Shown once; nothing returns it again. No
/// `Debug`, so the secret cannot end up in a log line.
#[derive(Serialize, utoipa::ToSchema)]
#[schema(as = CreatedEnrollmentToken)]
pub struct CreatedToken {
    #[serde(flatten)]
    pub view: TokenView,
    /// The secret: `mfe1.`, 43 characters of base64url, `.`, and the
    /// pinned SHA-256 of the certificate authority in 43 more. Shown in
    /// this answer only; MonitorFlow keeps only its hash.
    pub token: String,
    /// Where the enrolled peer connects, `https://host:port`.
    pub upstream_url: String,
    /// Where the installer enrolls, `https://host:port`.
    pub enroll_url: String,
    /// The install sources and the default one (ADR-0054).
    pub install: super::settings::AgentInstall,
    /// The address in `upstream_url` and `enroll_url`, which the tokens
    /// page lets administrators change.
    pub address: super::public_address::PublicAddress,
}

/// Query string of `GET /api/tokens`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ListParams {
    /// Only tokens in this state.
    pub state: Option<TokenState>,
    /// 1 to 500, default 100.
    pub limit: Option<u32>,
    /// `next_cursor` of the previous page.
    pub cursor: Option<String>,
}

/// Body of `GET /api/tokens`, newest first.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = EnrollmentTokenList)]
pub struct TokenList {
    pub tokens: Vec<TokenView>,
    /// Pass as `cursor` for the next page; `null` on the last one.
    pub next_cursor: Option<String>,
}

const SELECT_TOKENS: &str = "SELECT t.id, t.role, t.peer_id, t.site_id, si.name AS site_name,
            si.customer_id, c.name AS customer_name, t.server_names, t.created_by,
            u.username AS created_by_username, t.created_at, t.expires_at, t.used_at,
            CASE WHEN t.used_at IS NOT NULL THEN 'used'
                 WHEN t.expires_at <= now() THEN 'expired'
                 ELSE 'pending' END AS state
     FROM enrollment_tokens t
     JOIN sites si ON si.id = t.site_id
     JOIN customers c ON c.id = si.customer_id
     LEFT JOIN users u ON u.id = t.created_by";

impl From<TokenError> for ApiError {
    fn from(error: TokenError) -> Self {
        match error {
            TokenError::Invalid(message) => Self::Invalid(message),
            TokenError::Conflict(message) => Self::Conflict(message),
            TokenError::Db(error) => Self::Database(error),
            TokenError::Random => Self::Internal(error.to_string()),
        }
    }
}

async fn site_of_token(state: &ApiState, id: Uuid) -> Result<Option<Uuid>, ApiError> {
    Ok(
        sqlx::query_scalar("SELECT site_id FROM enrollment_tokens WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?,
    )
}

async fn fetch(state: &ApiState, id: Uuid) -> Result<TokenView, ApiError> {
    // SQL-safe: interpolates only the constant SELECT_TOKENS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT_TOKENS} WHERE t.id = $1"
    )))
    .bind(id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or(ApiError::NotFound)
}

/// The hosts of `urls`, lowercase, IPv6 without brackets. A URL that does
/// not parse names nothing: the configuration already refused it.
fn store_hosts(urls: &[&str]) -> Vec<String> {
    let mut hosts = Vec::new();
    for url in urls {
        let Some(host) = reqwest::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
        else {
            continue;
        };
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

/// `POST /api/tokens`: administrators of the site's customer. A site the
/// user does not read is 404.
pub async fn create(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<CreateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<CreatedToken>), ApiError> {
    let request = body(request)?;
    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM sites WHERE id = $1")
        .bind(request.site_id)
        .fetch_optional(&state.pool)
        .await?;
    let site_id = authorize_admin(&user, exists)?;
    let settings = state
        .enrollment
        .as_deref()
        .ok_or_else(|| ApiError::Internal("enrollment is not configured".into()))?;
    refuse_removed_elsewhere(&state, &user, &request, site_id).await?;
    // Before the token exists, so a failure here does not lose one.
    let install = super::settings::agent_install(&state).await?;
    let address = super::public_address::current(&state.pool, settings).await?;
    let ttl = request
        .ttl_s
        .map_or(token::DEFAULT_TTL, Duration::from_secs);
    // What agents know the server by, and the stores: a relay token cannot name them.
    let central_names = settings.central_names(&address);
    let created = token::create_checked(
        &state.pool,
        state.ca_pin(settings),
        &TokenRequest {
            role: request.role.into(),
            peer_id: request.peer_id,
            site_id,
            ttl,
            creator: Creator::User(user.id),
            server_names: request.server_names,
            parent_relay: None,
        },
        &central_names,
    )
    .await?;
    let view = fetch(&state, created.id).await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedToken {
            view,
            token: created.token.to_secret_string().expose().to_owned(),
            upstream_url: address.upstream_url.clone(),
            enroll_url: address.enroll_url.clone(),
            install,
            address,
        }),
    ))
}

/// 409 when the ID belongs to a peer removed from another site: enrollment
/// could not bring it back here (ADR-0062), so say it before the install,
/// naming the site only to someone who reads it.
async fn refuse_removed_elsewhere(
    state: &ApiState,
    user: &CurrentUser,
    request: &CreateRequest,
    site_id: Uuid,
) -> Result<(), ApiError> {
    // The table name is one of two constants, never input.
    let table = match PeerRole::from(request.role) {
        PeerRole::Relay => "relays",
        _ => "servers",
    };
    // SQL-safe: `table` is one of two constants, never input.
    let elsewhere: Option<(Uuid, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT si.id, si.name FROM {table} p JOIN sites si ON si.id = p.site_id
         WHERE p.peer_id = $1 AND p.revoked_at IS NOT NULL AND p.site_id <> $2"
    )))
    .bind(&request.peer_id)
    .bind(site_id)
    .fetch_optional(&state.pool)
    .await?;
    match elsewhere {
        Some((id, name)) => Err(ApiError::Conflict(removed_elsewhere(
            &request.peer_id,
            user.readable_sites().contains(id).then_some(name.as_str()),
        ))),
        None => Ok(()),
    }
}

/// The site is named only to someone who reads it: it may be another
/// customer's. To anyone else the ID is just taken, in the very words of
/// an ID a live peer has (`enroll::token`), so that it does not say
/// that a peer of this name once existed elsewhere.
fn removed_elsewhere(peer_id: &str, site: Option<&str>) -> String {
    match site {
        Some(site) => format!(
            "`{peer_id}` was removed from the site {site}: enroll it there, or give it another ID"
        ),
        None => format!(
            "the name `{peer_id}` is already taken by another server or relay: choose another one"
        ),
    }
}

/// `GET /api/tokens`: tokens of the sites whose customer the user
/// administers, newest first, without the records of install key
/// enrollments (ADR-0073). 403 without such a grant.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<ListParams>, QueryRejection>,
) -> Result<Json<TokenList>, ApiError> {
    let Query(params) = params.map_err(|r| ApiError::Invalid(r.body_text()))?;
    let scope = user.administered_sites();
    if scope == Scope::Only(Vec::new()) {
        return Err(ApiError::Forbidden);
    }
    let (all_sites, sites) = scope.bind();
    let limit = page_limit(params.limit, DEFAULT_LIMIT, MAX_LIMIT)?;
    let after: Option<(Timestamp, Uuid)> =
        params.cursor.as_deref().map(decode_cursor).transpose()?;
    let (after_time, after_id) = after.unzip();
    // SQL-safe: interpolates only the constant SELECT_TOKENS.
    let mut tokens: Vec<TokenView> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT * FROM ({SELECT_TOKENS}
                        WHERE ($1 OR t.site_id = ANY($2)) AND t.install_key_id IS NULL
                          AND ($3::timestamptz IS NULL OR (t.created_at, t.id) < ($3, $4))) x
         WHERE $5::text IS NULL OR x.state = $5
         ORDER BY x.created_at DESC, x.id DESC
         LIMIT $6"
    )))
    .bind(all_sites)
    .bind(&sites)
    .bind(after_time)
    .bind(after_id)
    .bind(params.state.map(TokenState::as_str))
    .bind(i64::from(limit) + 1)
    .fetch_all(&state.pool)
    .await?;
    let next_cursor = if tokens.len() > limit as usize {
        tokens.truncate(limit as usize);
        tokens.last().map(|t| encode_cursor(&(t.created_at, t.id)))
    } else {
        None
    };
    Ok(Json(TokenList {
        tokens,
        next_cursor,
    }))
}

/// `DELETE /api/tokens/{id}`: revokes a token that was not used, expired
/// or not, by deleting it; the audit log keeps its record. A used token is
/// 409.
pub async fn delete(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id(&id)?;
    authorize_admin(&user, site_of_token(&state, id).await?)?;
    let mut tx = state.pool.begin().await?;
    // Waits for an enrollment consuming it, then sees `used_at`.
    let deleted: Option<(String, String, Uuid)> = sqlx::query_as(
        "DELETE FROM enrollment_tokens WHERE id = $1 AND used_at IS NULL
         RETURNING role, peer_id, site_id",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((role, peer_id, site_id)) = deleted else {
        return Err(ApiError::Conflict("the token was already used".into()));
    };
    let actor = user.id.to_string();
    audit::record(
        &mut *tx,
        Event {
            actor_kind: "user",
            actor_id: &actor,
            action: "enrollment_token.revoke",
            target: Some((&role, &peer_id)),
            details: json!({ "token_id": id, "site_id": site_id }),
        },
    )
    .await?;
    tx.commit().await?;
    tracing::info!(user = %user.id, token_id = %id, %role, %peer_id, "revoked an enrollment token");
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_the_user_does_not_read_is_not_named() {
        let named = removed_elsewhere("web-1", Some("paris"));
        assert!(named.contains("removed from the site paris"), "{named}");
        let unnamed = removed_elsewhere("web-1", None);
        // As for a name a live peer has: nothing says it was removed.
        assert_eq!(
            unnamed,
            "the name `web-1` is already taken by another server or relay: choose another one"
        );
    }

    #[test]
    fn requests_and_states_parse() {
        let request: CreateRequest = serde_json::from_value(json!({
            "role": "relay", "peer_id": "r1", "site_id": Uuid::nil(),
            "server_names": ["relay.example"]
        }))
        .unwrap();
        assert_eq!(request.role, TokenRole::Relay);
        assert_eq!(request.ttl_s, None);
        assert_eq!(PeerRole::from(TokenRole::Agent), PeerRole::Agent);
        for bad in [
            json!({ "role": "server", "peer_id": "s", "site_id": Uuid::nil() }),
            json!({ "role": "agent", "peer_id": "a", "site_id": Uuid::nil(), "token": "x" }),
        ] {
            assert!(serde_json::from_value::<CreateRequest>(bad).is_err());
        }
        assert_eq!(
            TokenState::try_from("used".to_owned()),
            Ok(TokenState::Used)
        );
        assert!(TokenState::try_from("revoked".to_owned()).is_err());
    }

    #[test]
    fn the_stores_hosts_are_central_names() {
        let mut config = ServerConfig {
            victoriametrics_url: "https://VictoriaMetrics:8428".into(),
            victorialogs_url: "https://[fd00::5]:9428/".into(),
            ..ServerConfig::default()
        };
        let settings = EnrollmentSettings::from_config(&config, [0; 32]);
        assert_eq!(settings.store_names, ["victoriametrics", "fd00::5"]);
        config.victorialogs_url = "http://victoriametrics:9428".into();
        let settings = EnrollmentSettings::from_config(&config, [0; 32]);
        assert_eq!(settings.store_names, ["victoriametrics"]);
        let address = super::super::public_address::view(&settings, Some("mf.example"));
        let mut expected = address.names.clone();
        expected.extend(["mf.example".to_owned(), "victoriametrics".to_owned()]);
        assert_eq!(settings.central_names(&address), expected);
    }

    #[test]
    fn urls_default_to_the_first_server_name() {
        let mut config = ServerConfig::default();
        let settings = EnrollmentSettings::from_config(&config, [0; 32]);
        assert_eq!(settings.default_address(), "localhost");
        assert_eq!(settings.upstream_url("localhost"), "https://localhost:7443");
        assert_eq!(settings.enroll_url("localhost"), "https://localhost:7445");
        // Behind published ports, as the compose file sets them.
        let published = ServerConfig {
            grpc_public_port: Some(27443),
            enroll_public_port: Some(27445),
            server_names: vec!["mf.example".into(), "10.0.0.2".into()],
            ..ServerConfig::default()
        };
        let settings = EnrollmentSettings::from_config(&published, [0; 32]);
        assert_eq!(settings.default_address(), "mf.example");
        assert_eq!(settings.upstream_url("10.0.0.2"), "https://10.0.0.2:27443");
        assert_eq!(
            settings.enroll_url("mf.example"),
            "https://mf.example:27445"
        );
        config.server_names = vec!["::1".into()];
        let settings = EnrollmentSettings::from_config(&config, [0; 32]);
        assert_eq!(
            settings.enroll_url(settings.default_address()),
            "https://[::1]:7445"
        );
    }

    #[test]
    fn token_errors_map_to_statuses() {
        let status = |e: TokenError| ApiError::from(e).status();
        assert_eq!(
            status(TokenError::Invalid("bad".into())),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            status(TokenError::Random),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
}
