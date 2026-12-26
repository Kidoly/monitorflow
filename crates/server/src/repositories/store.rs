//! `package_repositories` in PostgreSQL (ADR-0238). Credentials are
//! sealed before they are written (ADR-0125) and opened only for the
//! code that sends them on; every change is audited, with the key's
//! fingerprint and never the credentials.

use monitorflow_common::mirror::demand::{LoginFuture, Logins};
use monitorflow_common::openpgp::PublicKey;
use monitorflow_common::time::Timestamp;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use super::model::{
    validate_login_url, validate_name, validate_slug, Credentials, Delivery, Family, Invalid,
    Source,
};
use crate::api::audit;
use crate::secrets::{self, Column, SecretsError};

/// Columns of [`Repository`], `secret` read only as whether it is set.
pub const COLUMNS: &str = "id, customer_id, name, slug, family, delivery, url, suite, components,
     architectures, key_fingerprint, key_armored, secret IS NOT NULL AS credentials, template,
     mirror_id, created_at, updated_at";

/// A `package_repositories` row, without its credentials.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Repository {
    pub id: Uuid,
    pub customer_id: Option<Uuid>,
    pub name: String,
    pub slug: String,
    pub family: Family,
    pub delivery: Delivery,
    pub url: String,
    pub suite: String,
    pub components: Vec<String>,
    pub architectures: Vec<String>,
    pub key_fingerprint: String,
    pub key_armored: String,
    /// Whether it has a login.
    pub credentials: bool,
    pub template: Option<String>,
    pub mirror_id: Option<Uuid>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Repository {
    pub fn source(&self) -> Source {
        Source {
            family: self.family,
            url: self.url.clone(),
            suite: self.suite.clone(),
            components: self.components.clone(),
            architectures: self.architectures.clone(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Invalid(#[from] Invalid),
    /// The short name is used already; the message says by what.
    #[error("{0}")]
    Taken(String),
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    #[error("database query failed: {0}")]
    Database(#[from] sqlx::Error),
}

/// A repository to create.
#[derive(Debug, Clone)]
pub struct New {
    /// `None` for one copied by a mirror.
    pub customer_id: Option<Uuid>,
    pub name: String,
    pub slug: String,
    pub source: Source,
    pub delivery: Delivery,
    pub key: PublicKey,
    pub credentials: Option<Credentials>,
    pub template: Option<String>,
    pub mirror_id: Option<Uuid>,
}

impl New {
    pub fn validate(&self) -> Result<(), Invalid> {
        validate_name(&self.name)?;
        validate_slug(&self.slug)?;
        self.source.validate()?;
        if let Some(credentials) = &self.credentials {
            credentials.validate()?;
        }
        validate_login_url(&self.source.url, self.credentials.is_some())?;
        match (self.delivery, self.customer_id) {
            (Delivery::Direct, None) => Err(Invalid(
                "a direct repository belongs to a customer: give customer_id".into(),
            )),
            (Delivery::Mirror, Some(_)) => Err(Invalid(
                "a repository copied by a mirror is shared by every customer: leave customer_id out"
                    .into(),
            )),
            _ => Ok(()),
        }
    }
}

/// What a change sets; `None` keeps the current value.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub name: Option<String>,
    /// The whole source; its family must stay.
    pub source: Option<Source>,
    pub key: Option<PublicKey>,
    /// `Some(None)` removes the login.
    pub credentials: Option<Option<Credentials>>,
}

fn sealed(credentials: Option<&Credentials>) -> Result<Option<String>, StoreError> {
    credentials
        .map(|c| {
            let plain = serde_json::to_string(c).map_err(|e| Invalid(e.to_string()))?;
            Ok(secrets::seal(Column::PackageRepositories, &plain)?)
        })
        .transpose()
}

fn taken(error: sqlx::Error, slug: &str) -> StoreError {
    match &error {
        sqlx::Error::Database(e) if e.is_unique_violation() => StoreError::Taken(format!(
            "a repository with the short name `{slug}` exists already"
        )),
        _ => error.into(),
    }
}

/// Refuses a short name that a server could get twice: a mirror's for a
/// direct repository, as servers use both together; a customer's
/// repository's for a shared one, which every server may use.
async fn check_slug(db: &mut PgConnection, new: &New) -> Result<(), StoreError> {
    let clash: Option<String> = match new.delivery {
        Delivery::Direct => {
            sqlx::query_scalar("SELECT 'a mirror is named' FROM mirrors WHERE name = $1")
        }
        // Its mirror, named after it, is created first and refuses the
        // name of another mirror.
        Delivery::Mirror => sqlx::query_scalar(
            "SELECT 'a customer''s repository is named' FROM package_repositories
             WHERE slug = $1 AND customer_id IS NOT NULL LIMIT 1",
        ),
    }
    .bind(&new.slug)
    .fetch_optional(&mut *db)
    .await?;
    match clash {
        Some(what) => Err(StoreError::Taken(format!(
            "{what} `{}`: choose another short name",
            new.slug
        ))),
        None => Ok(()),
    }
}

/// Validates and inserts `new`, audited as `repository.create` by the
/// user `actor`, in the caller's transaction.
pub async fn create(
    tx: &mut PgConnection,
    new: &New,
    actor: Uuid,
) -> Result<Repository, StoreError> {
    new.validate()?;
    check_slug(tx, new).await?;
    let secret = sealed(new.credentials.as_ref())?;
    // SQL-safe: interpolates only the constant COLUMNS.
    let repository: Repository = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO package_repositories
             (customer_id, name, slug, family, delivery, url, suite, components, architectures,
              key_fingerprint, key_armored, secret, template, mirror_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
         RETURNING {COLUMNS}"
    )))
    .bind(new.customer_id)
    .bind(new.name.trim())
    .bind(&new.slug)
    .bind(new.source.family)
    .bind(new.delivery)
    .bind(&new.source.url)
    .bind(&new.source.suite)
    .bind(&new.source.components)
    .bind(&new.source.architectures)
    .bind(&new.key.fingerprint)
    .bind(&new.key.armored)
    .bind(secret)
    .bind(&new.template)
    .bind(new.mirror_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| taken(e, &new.slug))?;
    let details = json!({
        "name": repository.name,
        "slug": repository.slug,
        "customer_id": repository.customer_id,
        "family": repository.family,
        "delivery": repository.delivery,
        "url": repository.url,
        "key_fingerprint": repository.key_fingerprint,
        "credentials": repository.credentials,
        "template": repository.template,
    });
    record(tx, actor, "repository.create", &repository, details).await?;
    Ok(repository)
}

async fn record(
    db: &mut PgConnection,
    actor: Uuid,
    action: &str,
    repository: &Repository,
    details: Value,
) -> Result<(), sqlx::Error> {
    let id = repository.id.to_string();
    audit::by_user(db, actor, action, Some(("repository", &id)), details).await
}

/// Applies `changes` to `current`, audited as `repository.update` with
/// the names of the fields that changed, in the caller's transaction.
pub async fn update(
    tx: &mut PgConnection,
    current: &Repository,
    changes: &Changes,
    actor: Uuid,
) -> Result<Repository, StoreError> {
    let name = changes.name.clone().unwrap_or_else(|| current.name.clone());
    validate_name(&name)?;
    let source = changes.source.clone().unwrap_or_else(|| current.source());
    if source.family != current.family {
        return Err(
            Invalid("the family of a repository cannot change: add another one".into()).into(),
        );
    }
    source.validate()?;
    if let Some(Some(credentials)) = &changes.credentials {
        credentials.validate()?;
    }
    let login = match &changes.credentials {
        Some(credentials) => credentials.is_some(),
        None => current.credentials,
    };
    validate_login_url(&source.url, login)?;
    let (fingerprint, armored) = match &changes.key {
        Some(key) => (key.fingerprint.clone(), key.armored.clone()),
        None => (current.key_fingerprint.clone(), current.key_armored.clone()),
    };
    let secret = changes
        .credentials
        .as_ref()
        .map(|c| sealed(c.as_ref()))
        .transpose()?;
    // SQL-safe: interpolates only the constant COLUMNS.
    let updated: Repository = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE package_repositories SET name = $2, url = $3, suite = $4, components = $5,
             architectures = $6, key_fingerprint = $7, key_armored = $8,
             secret = CASE WHEN $9 THEN $10 ELSE secret END, updated_at = now()
         WHERE id = $1 RETURNING {COLUMNS}"
    )))
    .bind(current.id)
    .bind(name.trim())
    .bind(&source.url)
    .bind(&source.suite)
    .bind(&source.components)
    .bind(&source.architectures)
    .bind(&fingerprint)
    .bind(&armored)
    .bind(secret.is_some())
    .bind(secret.flatten())
    .fetch_one(&mut *tx)
    .await?;
    let mut changed = Vec::new();
    for (field, differs) in [
        ("name", updated.name != current.name),
        ("url", updated.url != current.url),
        ("suite", updated.suite != current.suite),
        ("components", updated.components != current.components),
        (
            "architectures",
            updated.architectures != current.architectures,
        ),
        ("key", updated.key_fingerprint != current.key_fingerprint),
        ("credentials", changes.credentials.is_some()),
    ] {
        if differs {
            changed.push(field);
        }
    }
    let details = json!({
        "name": updated.name,
        "changed": changed,
        "url": updated.url,
        "key_fingerprint": updated.key_fingerprint,
        "credentials": updated.credentials,
    });
    record(tx, actor, "repository.update", &updated, details).await?;
    Ok(updated)
}

/// Deletes `repository`, audited as `repository.delete`, in the caller's
/// transaction.
pub async fn delete(
    tx: &mut PgConnection,
    repository: &Repository,
    actor: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM package_repositories WHERE id = $1")
        .bind(repository.id)
        .execute(&mut *tx)
        .await?;
    let details = json!({
        "name": repository.name,
        "slug": repository.slug,
        "customer_id": repository.customer_id,
        "delivery": repository.delivery,
    });
    record(tx, actor, "repository.delete", repository, details).await
}

pub async fn get(db: impl PgExecutor<'_>, id: Uuid) -> Result<Option<Repository>, sqlx::Error> {
    // SQL-safe: interpolates only the constant COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM package_repositories WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// The repositories `ids`, by name.
pub async fn by_ids(db: impl PgExecutor<'_>, ids: &[Uuid]) -> Result<Vec<Repository>, sqlx::Error> {
    // SQL-safe: interpolates only the constant COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM package_repositories WHERE id = ANY($1)
         ORDER BY lower(name), slug, id"
    )))
    .bind(ids)
    .fetch_all(db)
    .await
}

/// The shared repositories and those of the customers in `customers`
/// (all of them with `all`), narrowed to the shared ones and those of
/// `customer` when set; by name.
pub async fn list(
    db: impl PgExecutor<'_>,
    all: bool,
    customers: &[Uuid],
    customer: Option<Uuid>,
) -> Result<Vec<Repository>, sqlx::Error> {
    // SQL-safe: interpolates only the constant COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM package_repositories
         WHERE (customer_id IS NULL OR $1 OR customer_id = ANY($2))
           AND ($3::uuid IS NULL OR customer_id IS NULL OR customer_id = $3)
         ORDER BY lower(name), slug, id"
    )))
    .bind(all)
    .bind(customers)
    .bind(customer)
    .fetch_all(db)
    .await
}

/// The login of the repository `id`, opened; `None` without one. Only
/// for the code that sends it on: never log or return it.
pub async fn credentials(
    db: impl PgExecutor<'_>,
    id: Uuid,
) -> Result<Option<Credentials>, StoreError> {
    let stored: Option<Option<String>> =
        sqlx::query_scalar("SELECT secret FROM package_repositories WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?;
    stored.flatten().map(|sealed| opened(&sealed)).transpose()
}

/// The login of the repository the mirror named `mirror` copies, opened;
/// `None` without one, or for a mirror copying no repository. Only for
/// the central server's own downloads from that upstream (ADR-0238).
pub async fn mirror_login(
    db: impl PgExecutor<'_>,
    mirror: &str,
) -> Result<Option<Credentials>, StoreError> {
    let stored: Option<Option<String>> = sqlx::query_scalar(
        "SELECT r.secret FROM package_repositories r JOIN mirrors m ON m.id = r.mirror_id
         WHERE m.name = $1",
    )
    .bind(mirror)
    .fetch_optional(db)
    .await?;
    stored.flatten().map(|sealed| opened(&sealed)).transpose()
}

/// Whether the repository the mirror `mirror` copies has a login.
pub async fn mirror_has_login(db: impl PgExecutor<'_>, mirror: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM package_repositories WHERE mirror_id = $1 AND secret IS NOT NULL)",
    )
    .bind(mirror)
    .fetch_one(db)
    .await
}

fn opened(sealed: &str) -> Result<Credentials, StoreError> {
    let opened = secrets::open(Column::PackageRepositories, sealed)?;
    serde_json::from_str(opened.expose()).map_err(|_| StoreError::Secrets(SecretsError::Corrupted))
}

/// The logins on-demand mirrors send their upstream: each download asks
/// the database, so a changed login applies at once.
pub struct MirrorLogins(pub sqlx::PgPool);

impl Logins for MirrorLogins {
    fn login<'a>(&'a self, mirror: &'a str) -> LoginFuture<'a> {
        Box::pin(async move {
            mirror_login(&self.0, mirror)
                .await
                .map(|login| login.map(Credentials::into_login))
                .map_err(|e| e.to_string())
        })
    }
}
