//! One-time enrollment tokens: generation, hashing and creation in
//! `enrollment_tokens` (ADR-0007). Only the SHA-256 of the secret is stored.

use std::time::Duration;

use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::{validate_id, EnrollmentToken, Fingerprint, PeerRole, SECRET_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use sqlx::PgPool;
use uuid::Uuid;

use super::identity;
use super::relay_names::{self, NameError};
use crate::api::audit::{self, Event};

pub const DEFAULT_TTL: Duration = Duration::from_secs(60 * 60);
pub const MIN_TTL: Duration = Duration::from_secs(60);
pub const MAX_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("{0}")]
    Invalid(String),
    /// The request is well formed, and something that exists refuses it.
    #[error("{0}")]
    Conflict(String),
    #[error("system random generator failed")]
    Random,
    #[error("database query failed: {0}")]
    Db(#[from] sqlx::Error),
}

/// Who creates a token: `created_by` and the audit log actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Creator {
    User(Uuid),
    /// `monitorflow-server token create`, run by someone with shell access
    /// to the server.
    Cli,
}

impl Creator {
    pub(crate) fn user_id(self) -> Option<Uuid> {
        match self {
            Self::User(id) => Some(id),
            Self::Cli => None,
        }
    }

    /// `(actor_kind, actor_id)` of the audit log.
    pub(crate) fn actor(self) -> (&'static str, String) {
        match self {
            Self::User(id) => ("user", id.to_string()),
            Self::Cli => ("system", "cli".into()),
        }
    }
}

/// What a new token enrolls.
#[derive(Debug, Clone)]
pub struct TokenRequest {
    /// `Agent` or `Relay`.
    pub role: PeerRole,
    /// ID written in the certificate, see [`validate_id`].
    pub peer_id: String,
    pub site_id: Uuid,
    pub ttl: Duration,
    pub creator: Creator,
    /// DNS names and IP addresses agents use to reach a relay, written in
    /// its certificate (ADR-0025). Empty for agents.
    pub server_names: Vec<String>,
    /// Peer ID of the relay a relay connects through, for relay chaining
    /// (ADR-0028). `None` for agents and for relays of the server.
    pub parent_relay: Option<String>,
}

/// Most names a relay token may carry.
pub const MAX_SERVER_NAMES: usize = 16;

impl TokenRequest {
    fn validate(&self) -> Result<(), TokenError> {
        let invalid = |message: String| Err(TokenError::Invalid(message));
        if self.role == PeerRole::Server {
            return invalid("single-use tokens are for agents and relays".into());
        }
        validate_id(&self.peer_id).or_else(|e| invalid(format!("invalid name: {e}")))?;
        if self.role != PeerRole::Relay && !self.server_names.is_empty() {
            return invalid("addresses are for relay tokens only".into());
        }
        if self.role != PeerRole::Relay && self.parent_relay.is_some() {
            return invalid("a parent relay is for relay tokens only".into());
        }
        if self.parent_relay.as_deref() == Some(self.peer_id.as_str()) {
            return invalid("a relay cannot be its own parent".into());
        }
        if self.server_names.len() > MAX_SERVER_NAMES {
            return invalid(format!("at most {MAX_SERVER_NAMES} addresses"));
        }
        for name in &self.server_names {
            let valid = name.parse::<std::net::IpAddr>().is_ok()
                || (!name.is_empty()
                    && rustls::pki_types::DnsName::try_from(name.as_str()).is_ok());
            if !valid {
                return invalid(format!(
                    "`{}` is not a DNS name or an IP address",
                    name.escape_debug()
                ));
            }
        }
        if !(MIN_TTL..=MAX_TTL).contains(&self.ttl) {
            return invalid(format!(
                "TTL must be between {} and {} seconds",
                MIN_TTL.as_secs(),
                MAX_TTL.as_secs()
            ));
        }
        Ok(())
    }
}

/// A stored token. The string in `token` is shown once and never again.
#[derive(Debug)]
pub struct CreatedToken {
    pub id: Uuid,
    pub token: EnrollmentToken,
    pub expires_at: Timestamp,
}

/// A new token with a random secret, pinned to the CA `ca_fingerprint`.
pub fn generate(ca_fingerprint: Fingerprint) -> Result<EnrollmentToken, TokenError> {
    let mut secret = [0u8; SECRET_LEN];
    SystemRandom::new()
        .fill(&mut secret)
        .map_err(|_| TokenError::Random)?;
    Ok(EnrollmentToken::new(secret, ca_fingerprint))
}

/// The value stored in `enrollment_tokens.token_hash`: SHA-256 of the secret.
pub fn hash(token: &EnrollmentToken) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, token.secret());
    digest
        .as_ref()
        .try_into()
        .expect("SHA-256 digests are 32 bytes")
}

/// Parses a TTL such as `90s`, `15m`, `1h` or `7d`.
pub fn parse_ttl(s: &str) -> Result<Duration, String> {
    let invalid = || format!("invalid TTL `{s}`: expected a number and s, m, h or d, like 1h");
    let unit = match s.chars().last().ok_or_else(invalid)? {
        's' => 1,
        'm' => 60,
        'h' => 60 * 60,
        'd' => 24 * 60 * 60,
        _ => return Err(invalid()),
    };
    let count: u64 = s[..s.len() - 1].parse().map_err(|_| invalid())?;
    count
        .checked_mul(unit)
        .map(Duration::from_secs)
        .ok_or_else(invalid)
}

/// Stores a new token for `request`, with an `audit_log` row, in one
/// transaction. Refused for an ID the other role holds, or of an agent of
/// another site (ADR-0105). A relay's names are stored as given: this is
/// for `token create`, run on the server's host by whoever holds the CA
/// key, which is also how a relay on that host gets the server's name.
pub async fn create(
    pool: &PgPool,
    ca_fingerprint: Fingerprint,
    request: &TokenRequest,
) -> Result<CreatedToken, TokenError> {
    store(pool, ca_fingerprint, request, None).await
}

/// [`create`] for a request of the API: a relay's names get the refusals
/// of name confirmation (ADR-0066), so an administrator of one customer
/// cannot name a relay after the server or after a relay of another site.
/// `central_names` are those of the server's certificate and its public
/// address.
pub async fn create_checked(
    pool: &PgPool,
    ca_fingerprint: Fingerprint,
    request: &TokenRequest,
    central_names: &[String],
) -> Result<CreatedToken, TokenError> {
    store(pool, ca_fingerprint, request, Some(central_names)).await
}

async fn store(
    pool: &PgPool,
    ca_fingerprint: Fingerprint,
    request: &TokenRequest,
    central_names: Option<&[String]>,
) -> Result<CreatedToken, TokenError> {
    request.validate()?;
    let server_names = match central_names {
        Some(central) if !request.server_names.is_empty() => {
            relay_names::check(&request.server_names, central).map_err(name_error)?
        }
        _ => request.server_names.clone(),
    };
    let token = generate(ca_fingerprint)?;
    let mut tx = pool.begin().await?;
    identity::lock(&mut tx).await?;
    let checked = identity::check(
        &mut tx,
        request.role,
        &request.peer_id,
        request.site_id,
        None,
    )
    .await?;
    if let Err(taken) = checked {
        tracing::info!(role = %request.role, peer_id = %request.peer_id, %taken, "token refused");
        // One answer for every case: it must not say which customer's
        // peer has the ID, or where.
        return Err(TokenError::Conflict(format!(
            "the name `{}` is already taken by another server or relay: choose another one",
            request.peer_id
        )));
    }
    if central_names.is_some() && !server_names.is_empty() {
        relay_names::check_free(&mut tx, request.site_id, &server_names)
            .await?
            .map_err(name_error)?;
    }
    let parent_relay_id: Option<Uuid> = match &request.parent_relay {
        Some(parent) => Some(
            sqlx::query_scalar("SELECT id FROM relays WHERE peer_id = $1 AND revoked_at IS NULL")
                .bind(parent)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| {
                    TokenError::Invalid(format!(
                        "parent relay `{}` does not exist or was removed",
                        parent.escape_debug()
                    ))
                })?,
        ),
        None => None,
    };
    let (id, expires_at): (Uuid, Timestamp) = sqlx::query_as(
        "INSERT INTO enrollment_tokens (token_hash, role, peer_id, site_id, created_by, expires_at,
                                        server_names, parent_relay_id)
         VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6), $7, $8)
         RETURNING id, expires_at",
    )
    .bind(hash(&token).as_slice())
    .bind(request.role.as_str())
    .bind(&request.peer_id)
    .bind(request.site_id)
    .bind(request.creator.user_id())
    .bind(request.ttl.as_secs_f64())
    .bind(&server_names)
    .bind(parent_relay_id)
    .fetch_one(&mut *tx)
    .await?;
    let (actor_kind, actor_id) = request.creator.actor();
    let details = serde_json::json!({
        "token_id": id,
        "site_id": request.site_id,
        "expires_at": expires_at,
        "server_names": server_names,
        "parent_relay": request.parent_relay,
    });
    // Through audit::record, which names the API key of the request.
    audit::record(
        &mut *tx,
        Event {
            actor_kind,
            actor_id: &actor_id,
            action: "enrollment_token.create",
            target: Some((request.role.as_str(), &request.peer_id)),
            details,
        },
    )
    .await?;
    tx.commit().await?;
    tracing::info!(token_id = %id, role = %request.role, peer_id = %request.peer_id, %expires_at, "created an enrollment token");
    Ok(CreatedToken {
        id,
        token,
        expires_at,
    })
}

/// A name that cannot be used is the request's fault; one that something
/// else has is a conflict.
fn name_error(error: NameError) -> TokenError {
    match error {
        NameError::ServerName(_) | NameError::Taken(_) => TokenError::Conflict(error.to_string()),
        NameError::Unusable(_) | NameError::Count => TokenError::Invalid(error.to_string()),
    }
}

/// ID of the site `name`; creates it when missing if `create_missing`.
pub async fn site_id(
    pool: &PgPool,
    name: &str,
    create_missing: bool,
) -> Result<Option<Uuid>, sqlx::Error> {
    let existing = sqlx::query_scalar("SELECT id FROM sites WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await?;
    if existing.is_some() || !create_missing {
        return Ok(existing);
    }
    // A concurrent creation of the same name is fine: keep whichever won.
    sqlx::query_scalar(
        "INSERT INTO sites (name) VALUES ($1)
         ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name
         RETURNING id",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_tokens_are_random_and_pinned() {
        let a = generate([1; 32]).unwrap();
        let b = generate([1; 32]).unwrap();
        assert_ne!(a.secret(), b.secret());
        assert_eq!(a.ca_fingerprint(), &[1; 32]);
        // 256 bits from the system generator are never all zero in practice.
        assert_ne!(a.secret(), &[0; SECRET_LEN]);
    }

    #[test]
    fn hash_is_sha256_of_the_secret_only() {
        let token = EnrollmentToken::new([0; SECRET_LEN], [1; 32]);
        let other_ca = EnrollmentToken::new([0; SECRET_LEN], [2; 32]);
        let hex: String = hash(&token).iter().map(|b| format!("{b:02x}")).collect();
        // SHA-256 of 32 zero bytes.
        assert_eq!(
            hex,
            "66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925"
        );
        assert_eq!(hash(&token), hash(&other_ca));
    }

    #[test]
    fn parses_ttls() {
        assert_eq!(parse_ttl("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(parse_ttl("15m"), Ok(Duration::from_secs(900)));
        assert_eq!(parse_ttl("1h"), Ok(DEFAULT_TTL));
        assert_eq!(parse_ttl("7d"), Ok(MAX_TTL));
        for bad in ["", "h", "1", "1w", "-1h", "1.5h", "99999999999999999999d"] {
            assert!(parse_ttl(bad).is_err(), "{bad}");
        }
    }

    fn request(role: PeerRole, peer_id: &str, ttl: Duration) -> TokenRequest {
        TokenRequest {
            role,
            peer_id: peer_id.into(),
            site_id: Uuid::nil(),
            ttl,
            creator: Creator::Cli,
            server_names: Vec::new(),
            parent_relay: None,
        }
    }

    #[test]
    fn only_relays_get_a_parent_and_not_themselves() {
        let with = |role, id: &str, parent: &str| TokenRequest {
            parent_relay: Some(parent.into()),
            ..request(role, id, DEFAULT_TTL)
        };
        assert!(with(PeerRole::Relay, "b", "a").validate().is_ok());
        assert!(with(PeerRole::Agent, "web-01", "a").validate().is_err());
        assert!(with(PeerRole::Relay, "a", "a").validate().is_err());
    }

    #[test]
    fn requests_are_validated() {
        assert!(request(PeerRole::Agent, "web-01", DEFAULT_TTL)
            .validate()
            .is_ok());
        assert!(request(PeerRole::Relay, "relay-1", MIN_TTL)
            .validate()
            .is_ok());
        for bad in [
            request(PeerRole::Server, "central", DEFAULT_TTL),
            request(PeerRole::Agent, "web/01", DEFAULT_TTL),
            request(PeerRole::Agent, "", DEFAULT_TTL),
            request(PeerRole::Agent, "web-01", Duration::from_secs(59)),
            request(PeerRole::Agent, "web-01", MAX_TTL + Duration::from_secs(1)),
        ] {
            assert!(
                matches!(bad.validate(), Err(TokenError::Invalid(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn only_relays_get_valid_server_names() {
        let with = |role, names: &[&str]| TokenRequest {
            server_names: names.iter().map(|n| n.to_string()).collect(),
            ..request(role, "r1", DEFAULT_TTL)
        };
        assert!(
            with(PeerRole::Relay, &["relay.example.com", "10.0.0.1", "::1"])
                .validate()
                .is_ok()
        );
        let many: Vec<String> = (0..=MAX_SERVER_NAMES)
            .map(|i| format!("r{i}.example"))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        for bad in [
            with(PeerRole::Agent, &["web.example.com"]),
            with(PeerRole::Relay, &[""]),
            with(PeerRole::Relay, &["not a name"]),
            with(PeerRole::Relay, &many),
        ] {
            assert!(
                matches!(bad.validate(), Err(TokenError::Invalid(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn names_something_else_has_are_conflicts_and_bad_ones_are_invalid() {
        let conflict = |e| matches!(name_error(e), TokenError::Conflict(_));
        assert!(conflict(NameError::ServerName("mf.example.com".into())));
        assert!(conflict(NameError::Taken("relay.example.com".into())));
        assert!(!conflict(NameError::Unusable("localhost".into())));
        assert!(!conflict(NameError::Count));
        // The message of a taken name says nothing of who has it.
        let message = name_error(NameError::Taken("relay.example.com".into())).to_string();
        assert_eq!(
            message,
            "`relay.example.com` is already the address of a relay of another site"
        );
    }

    #[test]
    fn cli_tokens_have_no_user() {
        assert_eq!(Creator::Cli.user_id(), None);
        assert_eq!(Creator::Cli.actor(), ("system", "cli".into()));
        let id = Uuid::new_v4();
        assert_eq!(Creator::User(id).actor(), ("user", id.to_string()));
    }
}
