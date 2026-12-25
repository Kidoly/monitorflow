//! Wazuh beside monitoring (ADR-0247): MonitorFlow reads the agents, the
//! vulnerabilities and the serious alerts Wazuh holds, and never writes
//! to it. One connection per installation, managed by global
//! administrators; its passwords are sealed at rest (ADR-0125) and never
//! returned.

pub mod client;
pub mod matching;
pub mod security;
pub mod store;
pub mod sync;

use monitorflow_common::redact::Secret;
use monitorflow_common::time::Timestamp;
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::secrets::{self, Column};

pub use client::{Certificate, Endpoint, Generation, Indexer, Reason, ServerApi, WazuhError};

/// The page of the connection, under the web interface's URL.
pub const PAGE: &str = "/settings/integrations/wazuh/";
/// The port of the server API when an address names none.
pub const API_PORT: u16 = 55000;
/// The port of the indexer when an address names none.
pub const INDEXER_PORT: u16 = 9200;

/// One of the two services: how to reach it and how it last answered.
#[derive(Debug, Clone)]
pub struct Service {
    pub url: String,
    pub user: String,
    /// The password, or why it does not open.
    pub password: secrets::Opened,
    pub fingerprint: Option<String>,
    pub last_success_at: Option<Timestamp>,
    pub error: Option<String>,
    pub error_reason: Option<String>,
    pub failing_since: Option<Timestamp>,
    /// Whether the channels were told of this failure.
    pub told: bool,
}

impl Service {
    /// What signs in, or why the password does not open.
    pub fn endpoint(&self) -> Result<Endpoint, WazuhError> {
        let password = self
            .password
            .as_ref()
            .map_err(|e| WazuhError::new(Reason::Secret, e.clone()))?;
        Ok(Endpoint {
            url: self.url.clone(),
            user: self.user.clone(),
            password: password.clone(),
            fingerprint: self.fingerprint.clone(),
        })
    }
}

/// The connection as stored.
#[derive(Debug, Clone)]
pub struct Connection {
    pub id: Uuid,
    pub enabled: bool,
    pub api: Service,
    pub indexer: Option<Service>,
    pub dashboard_url: Option<String>,
    pub version: Option<String>,
    pub outage_since: Option<Timestamp>,
    pub outage_agents: Option<i32>,
    pub vulnerabilities_at: Option<Timestamp>,
    pub created_at: Timestamp,
    /// When a person last changed it.
    pub updated_at: Timestamp,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    enabled: bool,
    api_url: String,
    api_user: String,
    api_password: String,
    api_fingerprint: Option<String>,
    indexer_url: Option<String>,
    indexer_user: Option<String>,
    indexer_password: Option<String>,
    indexer_fingerprint: Option<String>,
    dashboard_url: Option<String>,
    version: Option<String>,
    api_success_at: Option<Timestamp>,
    api_error: Option<String>,
    api_error_reason: Option<String>,
    api_failing_since: Option<Timestamp>,
    api_told: bool,
    indexer_success_at: Option<Timestamp>,
    indexer_error: Option<String>,
    indexer_error_reason: Option<String>,
    indexer_failing_since: Option<Timestamp>,
    indexer_told: bool,
    outage_since: Option<Timestamp>,
    outage_agents: Option<i32>,
    vulnerabilities_at: Option<Timestamp>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl From<Row> for Connection {
    fn from(row: Row) -> Self {
        let open = |column, sealed: &str| secrets::open(column, sealed).map_err(|e| e.to_string());
        let indexer = match (row.indexer_url, row.indexer_user, row.indexer_password) {
            (Some(url), Some(user), Some(password)) => Some(Service {
                url,
                user,
                password: open(Column::WazuhIndexer, &password),
                fingerprint: row.indexer_fingerprint,
                last_success_at: row.indexer_success_at,
                error: row.indexer_error,
                error_reason: row.indexer_error_reason,
                failing_since: row.indexer_failing_since,
                told: row.indexer_told,
            }),
            _ => None,
        };
        Self {
            id: row.id,
            enabled: row.enabled,
            api: Service {
                url: row.api_url,
                user: row.api_user,
                password: open(Column::WazuhApi, &row.api_password),
                fingerprint: row.api_fingerprint,
                last_success_at: row.api_success_at,
                error: row.api_error,
                error_reason: row.api_error_reason,
                failing_since: row.api_failing_since,
                told: row.api_told,
            },
            indexer,
            dashboard_url: row.dashboard_url,
            version: row.version,
            outage_since: row.outage_since,
            outage_agents: row.outage_agents,
            vulnerabilities_at: row.vulnerabilities_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

const SELECT: &str = "SELECT id, enabled, api_url, api_user, api_password, api_fingerprint,
        indexer_url, indexer_user, indexer_password, indexer_fingerprint, dashboard_url, version,
        api_success_at, api_error, api_error_reason, api_failing_since, api_told,
        indexer_success_at, indexer_error, indexer_error_reason, indexer_failing_since,
        indexer_told, outage_since, outage_agents, vulnerabilities_at, created_at, updated_at
    FROM wazuh_connections";

/// The connection, if there is one.
pub async fn load(db: impl PgExecutor<'_>) -> Result<Option<Connection>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(SELECT).fetch_optional(db).await?;
    Ok(row.map(Connection::from))
}

/// The connection, locked until the transaction ends.
pub async fn lock(db: impl PgExecutor<'_>) -> Result<Option<Connection>, sqlx::Error> {
    // SQL-safe: interpolates only the constant SELECT.
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} FOR UPDATE")))
        .fetch_optional(db)
        .await?;
    Ok(row.map(Connection::from))
}

/// Which of the two services an outcome is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Api,
    Indexer,
}

impl Side {
    fn prefix(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Indexer => "indexer",
        }
    }

    fn column(self) -> Column {
        match self {
            Self::Api => Column::WazuhApi,
            Self::Indexer => Column::WazuhIndexer,
        }
    }

    /// `secret` sealed for its column (ADR-0125), as a database error when
    /// it cannot be.
    pub fn sealed(self, secret: &Secret) -> Result<String, sqlx::Error> {
        secrets::seal(self.column(), secret.expose()).map_err(|e| sqlx::Error::Encode(Box::new(e)))
    }
}

/// Records how `side` of the connection `id` answered. Written for the
/// connection as a person last changed it at `updated_at`: an answer to
/// older settings says nothing of the new ones.
pub async fn record(
    db: impl PgExecutor<'_>,
    id: Uuid,
    updated_at: Timestamp,
    side: Side,
    outcome: Result<(), &WazuhError>,
) -> Result<(), sqlx::Error> {
    let p = side.prefix();
    let set = match outcome {
        Ok(()) => format!(
            "{p}_success_at = now(), {p}_error = $3, {p}_error_reason = $4,
             {p}_failing_since = NULL, {p}_told = false"
        ),
        Err(_) => format!(
            "{p}_error = $3, {p}_error_reason = $4,
             {p}_failing_since = coalesce({p}_failing_since, now())"
        ),
    };
    let error = outcome.err();
    // SQL-safe: interpolates only the constant column names above.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE wazuh_connections SET {set} WHERE id = $1 AND updated_at = $2"
    )))
    .bind(id)
    .bind(updated_at)
    .bind(error.map(|e| e.message.as_str()))
    .bind(error.map(|e| e.reason.as_str()))
    .execute(db)
    .await?;
    Ok(())
}

/// Forgets the agents, and the matches no person made, after the address
/// changed or the connection was removed.
pub async fn forget_agents(db: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM wazuh_agents")
        .execute(&mut *db)
        .await?;
    sqlx::query("DELETE FROM wazuh_links WHERE state IN ('auto', 'proposed', 'ambiguous')")
        .execute(&mut *db)
        .await?;
    Ok(())
}
