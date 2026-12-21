//! PostgreSQL access: connection pool and migrations in `crates/server/migrations`.

use std::str::FromStr;
use std::time::Duration;

use monitorflow_common::config::{DatabaseUrl, ServerConfig};
use monitorflow_common::tls::{PeerIdentity, PeerRole};
use sqlx::migrate::{MigrateError, Migrator};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::{ConnectOptions, Connection};

pub mod roles;

/// Migrations embedded at compile time from `crates/server/migrations`.
pub static MIGRATOR: Migrator = sqlx::migrate!();

const MAX_CONNECTIONS: u32 = 16;
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);
const IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_LIFETIME: Duration = Duration::from_secs(30 * 60);
/// Longest a statement of the server's pool may run; none of its queries
/// comes near, so a stuck one (a lock never released) ends and frees its
/// connection instead of taking the pool. Migrations do not use the pool.
const STATEMENT_TIMEOUT: Duration = Duration::from_secs(60);
/// Longest a transaction may sit idle, for the same reason: a handler that
/// stopped between two statements must not hold its locks for good.
const IDLE_IN_TRANSACTION_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// The source error comes from URL parsing and never contains the URL.
    #[error("invalid database URL")]
    InvalidUrl(#[source] sqlx::Error),
    #[error("cannot connect to PostgreSQL: {0}")]
    Connect(#[source] sqlx::Error),
    #[error("database migration failed: {0}")]
    Migrate(#[from] MigrateError),
    #[error("database query failed: {0}")]
    Query(#[from] sqlx::Error),
    #[error("database schema: {0}")]
    Schema(String),
    #[error("database role: {0}")]
    Role(String),
}

/// Parses `url` into connection options without echoing it in errors.
/// Never log the result: its `Debug` output includes the password.
fn connect_options(url: &DatabaseUrl) -> Result<PgConnectOptions, DbError> {
    PgConnectOptions::from_str(url.expose()).map_err(DbError::InvalidUrl)
}

/// `options` with the timeouts of the server's pool, set for each
/// connection when it opens.
fn with_timeouts(options: PgConnectOptions) -> PgConnectOptions {
    options.options([
        (
            "statement_timeout",
            STATEMENT_TIMEOUT.as_millis().to_string(),
        ),
        (
            "idle_in_transaction_session_timeout",
            IDLE_IN_TRANSACTION_TIMEOUT.as_millis().to_string(),
        ),
    ])
}

/// Opens a connection pool and checks that one connection succeeds. Its
/// connections have a statement timeout and an idle-in-transaction one;
/// migrations, which can run long, use a connection of their own
/// ([`migrate_as_owner`], [`open`]).
pub async fn connect(url: &DatabaseUrl) -> Result<PgPool, DbError> {
    let options = with_timeouts(connect_options(url)?);
    let pool = PgPoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .acquire_timeout(ACQUIRE_TIMEOUT)
        .idle_timeout(IDLE_TIMEOUT)
        .max_lifetime(MAX_LIFETIME)
        .connect_with(options)
        .await
        .map_err(DbError::Connect)?;
    // `DatabaseUrl`'s Debug output redacts the password.
    tracing::info!(url = ?url, "connected to PostgreSQL");
    Ok(pool)
}

/// Applies pending migrations. Safe to call on every start.
pub async fn migrate(pool: &PgPool) -> Result<(), DbError> {
    MIGRATOR.run(pool).await?;
    tracing::info!("database migrations applied");
    Ok(())
}

/// As the owner role of `owner_url` (ADR-0109): applies pending migrations,
/// then creates the role of `runtime_url` if needed and gives it its rights.
/// Uses one connection, closed before returning.
pub async fn migrate_as_owner(
    owner_url: &DatabaseUrl,
    runtime_url: &DatabaseUrl,
) -> Result<(), DbError> {
    let (name, password) = roles::credentials(runtime_url)?;
    let mut owner = connect_options(owner_url)?
        .connect()
        .await
        .map_err(DbError::Connect)?;
    MIGRATOR.run(&mut owner).await?;
    tracing::info!("database migrations applied");
    roles::ensure_runtime_role(&mut owner, &name, &password).await?;
    owner.close().await?;
    Ok(())
}

/// Opens the pool the server runs on, with the schema of this build
/// (ADR-0109):
///
/// - with `database_migrate_url`, migrations run through it and the role of
///   `database_url` gets its rights;
/// - without it, a role that owns the schema migrates as before, with a
///   warning when `warn`, or an error when
///   `database_require_restricted_role`: it can rewrite the audit log;
/// - a role that owns nothing only checks that the migrations are there.
pub async fn open(config: &ServerConfig, warn: bool) -> Result<PgPool, DbError> {
    if let Some(owner_url) = &config.database_migrate_url {
        migrate_as_owner(owner_url, &config.database_url).await?;
        return connect(&config.database_url).await;
    }
    let pool = connect(&config.database_url).await?;
    let status = roles::status(&pool).await?;
    if !status.privileged() {
        roles::verify_schema(&pool).await?;
        return Ok(pool);
    }
    if config.database_require_restricted_role {
        return Err(DbError::Role(format!(
            "the role {:?} of database_url is a superuser or owns the tables, and database_require_restricted_role is set; give the server its own role (docs/deploy-server.md)",
            status.name
        )));
    }
    if warn {
        tracing::warn!(
            role = %status.name,
            superuser = status.superuser,
            "the server runs on a database role that can switch off the append-only protection of the audit log; \
             set database_migrate_url to this role and database_url to a role of its own (ADR-0109)"
        );
    }
    // On a connection without the pool's timeouts: a migration can run for
    // minutes on a large table.
    let mut owner = connect_options(&config.database_url)?
        .connect()
        .await
        .map_err(DbError::Connect)?;
    MIGRATOR.run(&mut owner).await?;
    owner.close().await?;
    tracing::info!("database migrations applied");
    Ok(pool)
}

/// Site of the latest enrollment token consumed by the agent `$1`: where
/// its `servers` row is created at its first Hello (ADR-0008).
pub const ENROLLED_AGENT_SITE: &str = "SELECT site_id FROM enrollment_tokens
     WHERE peer_id = $1 AND role = 'agent' AND used_at IS NOT NULL
     ORDER BY used_at DESC LIMIT 1";

/// Whether the relay with certificate ID `relay_peer_id` may speak for the
/// agent `agent_peer_id` (ADR-0004): the relay exists and is not revoked,
/// the agent's row is not revoked, and the agent belongs to the relay's
/// site. An agent without a row yet belongs to the site of its enrollment
/// token, so its first Hello can come through a relay (ADR-0008).
pub async fn relay_may_speak_for(
    pool: &PgPool,
    relay_peer_id: &str,
    agent_peer_id: &str,
) -> Result<bool, DbError> {
    let allowed = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1
             FROM relays r
             WHERE r.peer_id = $1 AND r.revoked_at IS NULL
               -- Until an administrator confirms it, a relay speaks for itself only.
               AND r.pending_names IS NULL
               AND r.site_id = COALESCE(
                   (SELECT s.site_id FROM servers s WHERE s.peer_id = $2),
                   (SELECT t.site_id FROM enrollment_tokens t
                    WHERE t.peer_id = $2 AND t.role = 'agent' AND t.used_at IS NOT NULL
                    ORDER BY t.used_at DESC LIMIT 1))
               AND NOT EXISTS (
                   SELECT 1 FROM servers s WHERE s.peer_id = $2 AND s.revoked_at IS NOT NULL
                   -- A removed server enrolled again, waiting for approval.
                   AND NOT EXISTS (SELECT 1 FROM pending_hosts p WHERE p.peer_id = $2))
         )",
    )
    .bind(relay_peer_id)
    .bind(agent_peer_id)
    .fetch_one(pool)
    .await?;
    Ok(allowed)
}

/// Whether a call forwarded along `relays` may speak for `origin`
/// (ADR-0028). `relays` starts with the connecting relay and ends with the
/// one `origin` is attached to; each must be the parent of the next, and
/// none revoked. An agent must then belong to the site of the relay it is
/// attached to ([`relay_may_speak_for`]); a relay must be the child of it.
/// So a relay speaks only for its own subtree.
pub async fn relay_route_allowed(
    pool: &PgPool,
    relays: &[&str],
    origin: &PeerIdentity,
) -> Result<bool, DbError> {
    let Some(attached) = relays.last() else {
        return Ok(false);
    };
    let links_ok: bool = sqlx::query_scalar(
        "SELECT count(*) = cardinality($1::text[]) - 1
         FROM unnest($1::text[]) WITH ORDINALITY AS hop (peer_id, n)
         JOIN relays child ON child.peer_id = hop.peer_id AND child.revoked_at IS NULL
         JOIN relays parent ON parent.id = child.parent_relay_id AND parent.revoked_at IS NULL
              AND parent.pending_names IS NULL
         WHERE hop.n > 1 AND parent.peer_id = ($1::text[])[hop.n - 1]",
    )
    .bind(relays)
    .fetch_one(pool)
    .await?;
    if !links_ok {
        return Ok(false);
    }
    match origin.role() {
        PeerRole::Agent => relay_may_speak_for(pool, attached, origin.id()).await,
        PeerRole::Relay => Ok(sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM relays child
                 JOIN relays parent ON parent.id = child.parent_relay_id
                 WHERE child.peer_id = $1 AND parent.peer_id = $2 AND parent.revoked_at IS NULL
                   AND parent.pending_names IS NULL)",
        )
        .bind(origin.id())
        .bind(attached)
        .fetch_one(pool)
        .await?),
        PeerRole::Server => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_url_error_does_not_echo_password() {
        let url: DatabaseUrl = "postgres://mf:hunter2@db:notaport/mf".parse().unwrap();
        let err = connect_options(&url).unwrap_err();
        assert!(matches!(err, DbError::InvalidUrl(_)));
        let chain = format!("{err} {:?}", std::error::Error::source(&err));
        assert!(!chain.contains("hunter2"), "{chain}");
    }

    #[test]
    fn valid_url_parses() {
        let url: DatabaseUrl = "postgres://mf:pw@localhost:5432/mf".parse().unwrap();
        let options = connect_options(&url).unwrap();
        assert_eq!(options.get_database(), Some("mf"));
    }

    #[test]
    fn the_pool_sets_its_timeouts_and_migrations_do_not() {
        let url: DatabaseUrl = "postgres://mf:pw@localhost:5432/mf".parse().unwrap();
        let plain = connect_options(&url).unwrap();
        assert_eq!(plain.get_options(), None);
        let options = with_timeouts(plain);
        let startup = options.get_options().unwrap();
        assert!(startup.contains("statement_timeout=60000"), "{startup}");
        assert!(
            startup.contains("idle_in_transaction_session_timeout=60000"),
            "{startup}"
        );
    }

    #[test]
    fn migrations_are_embedded() {
        assert!(MIGRATOR.iter().any(|m| m.description == "initial schema"));
    }
}
