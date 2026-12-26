//! Import runs in the database (ADR-0146): what MonitorFlow has already,
//! the preview, the confirmation and the undo.

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::{civil, SignedDuration};
use monitorflow_common::redact::Secret;
use monitorflow_common::time::{Date, Time, Timestamp};
use monitorflow_common::tls::PeerRole;
use monitorflow_import::Inventory;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::plan::{bits, channel_key, Existing, ExistingServer, WEEKDAYS};
use super::{ChannelSecret, CheckRef, Create, Item, PREVIEW_HOURS};
use crate::dependencies::{self, Edge, Node};
use crate::enroll::identity::{self, Pending};
use crate::enroll::install_key::peer_id_from_hostname;
use crate::notify::maintenance::write;
use crate::notify::{self, Coverage, Destination};
use crate::secrets::{self, Column};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("{0}")]
    Secrets(String),
    /// A sentence for the person, about the run's state.
    #[error("{0}")]
    State(String),
}

/// What a confirmation or an undo did.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
#[schema(as = ImportResult)]
pub struct Outcome {
    /// Created, by object: `server`, `check`, `threshold`, `silence`,
    /// `window`, `network_scan`, `channel`, `service`, `dependency`, `tag`;
    /// and `tagged`, the tags put on servers.
    #[serde(default)]
    pub created: BTreeMap<String, u32>,
    /// Items unticked, or that need an unticked one.
    #[serde(default)]
    pub skipped: u32,
    /// Items MonitorFlow had already, then or by the confirmation.
    #[serde(default)]
    pub present: u32,
    /// Items that could not be created, and why.
    #[serde(default)]
    pub failed: Vec<Failure>,
    /// Removed by the undo, by object.
    #[serde(default)]
    pub removed: BTreeMap<String, u32>,
    /// Servers an agent took over, which the undo keeps with what was
    /// created on them.
    #[serde(default)]
    pub kept_servers: Vec<String>,
}

/// An item that could not be created.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
#[schema(as = ImportFailure)]
pub struct Failure {
    pub item: String,
    /// In English.
    pub error: String,
}

/// One run as stored.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Run {
    pub id: Uuid,
    pub source: String,
    pub site_id: Uuid,
    pub input: String,
    pub state: String,
    /// Empty from [`list`]: a large import has tens of thousands.
    pub items: sqlx::types::Json<Vec<Item>>,
    pub counts: sqlx::types::Json<crate::api::imports::Counts>,
    pub secrets: Option<String>,
    pub result: Option<sqlx::types::Json<Outcome>>,
    pub created_at: Timestamp,
    pub created_by: Option<Uuid>,
    pub confirmed_at: Option<Timestamp>,
    pub undone_at: Option<Timestamp>,
}

/// The columns of a [`Run`] but its items.
const RUN_COLUMNS: &str = "id, source, site_id, input, state, counts, secrets, result,
    created_at, created_by, confirmed_at, undone_at";

/// What MonitorFlow has of what `inventory` describes. `may_change` says
/// which sites the person administers.
pub async fn existing(
    pool: &PgPool,
    inventory: &Inventory,
    site_id: Uuid,
    may_change: impl Fn(Uuid) -> bool,
    may_change_customer: impl Fn(Uuid) -> bool,
) -> Result<Existing, StoreError> {
    let ids: Vec<String> = inventory
        .hosts
        .iter()
        .map(|h| peer_id_from_hostname(&h.name).to_ascii_lowercase())
        .collect();
    let names: Vec<String> = inventory
        .hosts
        .iter()
        .map(|h| h.name.trim().to_ascii_lowercase())
        .collect();
    let rows: Vec<(Uuid, String, String, Uuid, bool)> = sqlx::query_as(
        "SELECT id, peer_id, hostname, site_id, kind = 'device' FROM servers
         WHERE revoked_at IS NULL
           AND (lower(peer_id) = ANY($1) OR lower(hostname) = ANY($2))",
    )
    .bind(&ids)
    .bind(&names)
    .fetch_all(pool)
    .await?;
    let mut existing = Existing::default();
    let server_ids: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
    let mut peer_of: HashMap<Uuid, String> = HashMap::new();
    for (id, peer_id, hostname, site, device) in rows {
        peer_of.insert(id, peer_id.to_ascii_lowercase());
        existing.servers.push(ExistingServer {
            peer_id,
            hostname,
            site_id: site,
            may_change: may_change(site),
            device,
        });
    }
    let checks: Vec<(Uuid, String)> = sqlx::query_as(
        // Any instance: a check run by a probe has the probe as its
        // instance (ADR-0148), and is the same check.
        "SELECT DISTINCT server_id, name FROM sensor_configs WHERE server_id = ANY($1)",
    )
    .bind(&server_ids)
    .fetch_all(pool)
    .await?;
    existing.checks = checks
        .into_iter()
        .filter_map(|(id, name)| Some((peer_of.get(&id)?.clone(), name)))
        .collect();
    let thresholds: Vec<(Uuid, String, Option<String>, String)> = sqlx::query_as(
        "SELECT server_id, metric, instance, kind FROM thresholds WHERE server_id = ANY($1)",
    )
    .bind(&server_ids)
    .fetch_all(pool)
    .await?;
    existing.thresholds = thresholds
        .into_iter()
        .filter_map(|(id, metric, instance, kind)| {
            Some((peer_of.get(&id)?.clone(), metric, instance, kind))
        })
        .collect();
    let silences: Vec<(Option<Uuid>, Timestamp, String)> = sqlx::query_as(
        "SELECT server_id, ends_at, reason FROM silences
         WHERE ended_at IS NULL AND ends_at > now()
           AND (server_id = ANY($1) OR site_id = $2)",
    )
    .bind(&server_ids)
    .bind(site_id)
    .fetch_all(pool)
    .await?;
    existing.silences = silences
        .into_iter()
        .map(|(id, ends, reason)| (id.and_then(|id| peer_of.get(&id).cloned()), ends, reason))
        .collect();
    let mut conn = pool.acquire().await?;
    existing.may_change_customer = site_customer(&mut conn, site_id)
        .await?
        .is_some_and(may_change_customer);
    existing.windows = existing_windows(&mut conn, site_id).await?;
    existing.scans = existing_scans(&mut conn, site_id).await?;
    existing.probe = crate::api::sensors::default_probe(&mut *conn, site_id)
        .await?
        .key;
    existing.services = sqlx::query_scalar::<_, String>(
        "SELECT lower(b.name) FROM business_services b JOIN sites s ON s.customer_id = b.customer_id
         WHERE s.id = $1",
    )
    .bind(site_id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    existing.tags = sqlx::query_scalar::<_, String>(
        "SELECT lower(t.name) FROM tags t, sites s
         WHERE s.id = $1 AND (t.customer_id IS NULL OR t.customer_id = s.customer_id)",
    )
    .bind(site_id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    let tagged: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT st.server_id, lower(t.name) FROM server_tags st JOIN tags t ON t.id = st.tag_id
         WHERE st.server_id = ANY($1) AND st.by_hand",
    )
    .bind(&server_ids)
    .fetch_all(&mut *conn)
    .await?;
    existing.tagged = tagged
        .into_iter()
        .filter_map(|(id, name)| Some((peer_of.get(&id)?.clone(), name)))
        .collect();
    let channels = covering(&mut conn, site_id, None).await?;
    drop(conn);
    existing.channels.extend(
        channels
            .into_iter()
            .filter_map(|(kind, settings, sealed)| stored_key(&kind, &settings, sealed)),
    );
    Ok(existing)
}

/// The customer of `site_id`.
async fn site_customer(db: &mut PgConnection, site_id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1")
        .bind(site_id)
        .fetch_optional(db)
        .await
}

/// Stores a preview; returns its ID. Old previews nobody confirmed go.
pub async fn create(
    pool: &PgPool,
    source: &str,
    site_id: Uuid,
    input: &str,
    items: &[Item],
    channel_secrets: &BTreeMap<String, ChannelSecret>,
    user: Uuid,
) -> Result<Uuid, StoreError> {
    let sealed = if channel_secrets.is_empty() {
        None
    } else {
        let json = serde_json::to_string(channel_secrets).unwrap_or_default();
        Some(
            secrets::seal(Column::ImportRuns, &json)
                .map_err(|e| StoreError::Secrets(e.to_string()))?,
        )
    };
    let input: String = input.chars().take(1024).collect();
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM import_runs WHERE state = 'preview' AND created_at < now() - interval '7 days'")
        .execute(&mut *tx)
        .await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO import_runs (source, site_id, input, items, secrets, created_by)
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(source)
    .bind(site_id)
    .bind(if input.is_empty() {
        "?".to_owned()
    } else {
        input
    })
    .bind(sqlx::types::Json(items))
    .bind(sealed)
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// The run `id`.
pub async fn get(db: &mut PgConnection, id: Uuid, lock: bool) -> Result<Option<Run>, StoreError> {
    let lock = if lock { " FOR UPDATE" } else { "" };
    // SQL-safe: interpolates only constants.
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS}, items FROM import_runs WHERE id = $1{lock}"
    )))
    .bind(id)
    .fetch_optional(db)
    .await?)
}

/// The latest runs of `sites` (every site with `all`), without their items.
pub async fn list(pool: &PgPool, all: bool, sites: &[Uuid]) -> Result<Vec<Run>, StoreError> {
    // SQL-safe: interpolates only constants.
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {RUN_COLUMNS}, '[]'::jsonb AS items FROM import_runs WHERE $1 OR site_id = ANY($2)
         ORDER BY created_at DESC LIMIT 50"
    )))
    .bind(all)
    .bind(sites)
    .fetch_all(pool)
    .await?)
}

/// The items to create: not unticked, not present, and whose needs are
/// created or present too. Items come in dependency order.
pub fn chosen(items: &[Item], skip: &HashSet<String>) -> (Vec<Item>, u32, u32) {
    let mut kept: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    let (mut skipped, mut present) = (0, 0);
    for item in items {
        if item.create.is_none() || item.list == super::List::NotMovable {
            continue;
        }
        let needs_ok = item.needs.iter().all(|n| kept.contains(n.as_str()));
        if skip.contains(&item.id) || !needs_ok {
            skipped += 1;
            continue;
        }
        kept.insert(&item.id);
        if item.present {
            present += 1;
        } else {
            out.push(item.clone());
        }
    }
    (out, skipped, present)
}

/// What a confirmation knows of what is there, itself included, read once:
/// an import may have thousands of dependencies and windows, each compared
/// with all the others.
#[derive(Default)]
struct Known {
    /// Servers by lowercase ID.
    servers: HashMap<String, Uuid>,
    /// What is behind what, once a dependency asks.
    edges: Option<Vec<Edge>>,
    /// The [`window_key`](super::plan::window_key)s of the site, once a
    /// window asks.
    windows: Option<HashSet<String>>,
}

/// Creates what `run` planned but `skip`, in one transaction; records
/// what it created. `channel_public_only` is what the channels page sets
/// for someone who is not a global administrator. `may_change` says
/// which sites the person who confirms administers: a server already
/// there is used only in one of them, whoever made the preview and
/// whatever moved since. `make_tags` says whether they manage the tags of
/// the site's customer, and so may make the tags it does not have.
#[allow(clippy::too_many_arguments)]
pub async fn confirm(
    pool: &PgPool,
    id: Uuid,
    skip: &HashSet<String>,
    user: Uuid,
    channel_public_only: bool,
    make_tags: bool,
    now: Timestamp,
    may_change: impl Fn(Uuid) -> bool + Sync,
    may_change_customer: impl Fn(Uuid) -> bool,
) -> Result<(Run, Outcome), StoreError> {
    let mut tx = pool.begin().await?;
    let run = get(&mut tx, id, true)
        .await?
        .ok_or_else(|| StoreError::State("There is no such import.".into()))?;
    if run.state != "preview" {
        return Err(StoreError::State(
            "This import was confirmed already.".into(),
        ));
    }
    if now - run.created_at > SignedDuration::from_hours(PREVIEW_HOURS) {
        return Err(StoreError::State(
            "This preview is more than a day old: read the source again.".into(),
        ));
    }
    let channel_secrets: BTreeMap<String, ChannelSecret> = match &run.secrets {
        Some(sealed) => {
            let opened = secrets::open(Column::ImportRuns, sealed)
                .map_err(|e| StoreError::Secrets(e.to_string()))?;
            serde_json::from_str(opened.expose()).unwrap_or_default()
        }
        None => BTreeMap::new(),
    };
    let (items, skipped, present) = chosen(&run.items, skip);
    let mut outcome = Outcome {
        skipped,
        present,
        ..Outcome::default()
    };
    let mut known = Known::default();
    // A business service is its customer's, not the site's (the preview
    // may be a global administrator's, confirmed by a site administrator).
    let customer_changes = site_customer(&mut tx, run.site_id)
        .await?
        .is_some_and(may_change_customer);
    for item in &items {
        let create = item.create.as_ref().expect("chosen items create");
        if matches!(create, Create::Service { .. }) && !customer_changes {
            outcome.failed.push(Failure {
                item: item.id.clone(),
                error:
                    "Business services belong to the whole customer, which you do not administer."
                        .into(),
            });
            continue;
        }
        let mut savepoint = sqlx::Acquire::begin(&mut *tx).await?;
        if let Create::Tag {
            name,
            servers: peers,
        } = create
        {
            let tagged = Tagging {
                run: run.id,
                item: &item.id,
                site_id: run.site_id,
                user,
                make_tags,
            };
            match tag(
                &mut savepoint,
                &tagged,
                name,
                peers,
                &known.servers,
                &may_change,
            )
            .await
            {
                Ok((made, placed)) => {
                    savepoint.commit().await?;
                    if made {
                        *outcome.created.entry("tag".into()).or_default() += 1;
                    }
                    if placed > 0 {
                        *outcome.created.entry("tagged".into()).or_default() += placed;
                    }
                    if !made && placed == 0 {
                        outcome.present += 1;
                    }
                }
                Err(error) => {
                    savepoint.rollback().await?;
                    outcome.failed.push(Failure {
                        item: item.id.clone(),
                        error,
                    });
                }
            }
            continue;
        }
        let result = create_one(
            &mut savepoint,
            run.site_id,
            create,
            channel_secrets.get(&item.id),
            &mut known,
            user,
            channel_public_only,
            &may_change,
        )
        .await;
        match result {
            Ok(Some(object_id)) => {
                sqlx::query(
                    "INSERT INTO import_created (run_id, item_id, object, object_id)
                     VALUES ($1, $2, $3, $4)",
                )
                .bind(run.id)
                .bind(&item.id)
                .bind(create.object())
                .bind(object_id)
                .execute(&mut *savepoint)
                .await?;
                savepoint.commit().await?;
                *outcome
                    .created
                    .entry(create.object().to_owned())
                    .or_default() += 1;
            }
            Ok(None) => {
                savepoint.commit().await?;
                outcome.present += 1;
            }
            Err(error) => {
                savepoint.rollback().await?;
                outcome.failed.push(Failure {
                    item: item.id.clone(),
                    error,
                });
            }
        }
    }
    sqlx::query(
        "UPDATE import_runs SET state = 'confirmed', confirmed_at = now(), confirmed_by = $2,
                secrets = NULL, result = $3
         WHERE id = $1",
    )
    .bind(run.id)
    .bind(user)
    .bind(sqlx::types::Json(&outcome))
    .execute(&mut *tx)
    .await?;
    crate::api::audit::record(
        &mut *tx,
        crate::api::audit::Event {
            actor_kind: "user",
            actor_id: &user.to_string(),
            action: "import.confirm",
            target: Some(("import", &run.id.to_string())),
            details: json!({
                "source": run.source,
                "site_id": run.site_id,
                "created": outcome.created,
                "skipped": outcome.skipped,
                "present": outcome.present,
                "failed": outcome.failed.len(),
            }),
        },
    )
    .await?;
    let run = get(&mut tx, id, false).await?.expect("the run exists");
    tx.commit().await?;
    Ok((run, outcome))
}

/// The server of ID `peer_id`, not removed; an error when it is in a site
/// `may_change` refuses.
async fn server_id(
    tx: &mut PgConnection,
    peer_id: &str,
    may_change: &(dyn Fn(Uuid) -> bool + Sync),
) -> Result<Option<Uuid>, String> {
    let found: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, site_id FROM servers WHERE lower(peer_id) = lower($1) AND revoked_at IS NULL",
    )
    .bind(peer_id)
    .fetch_optional(tx)
    .await
    .map_err(db_error)?;
    match found {
        Some((_, site)) if !may_change(site) => Err(format!(
            "the server {peer_id} is in a site you do not administer"
        )),
        found => Ok(found.map(|(id, _)| id)),
    }
}

fn db_error(error: sqlx::Error) -> String {
    match &error {
        sqlx::Error::Database(e) => e.message().to_owned(),
        _ => error.to_string(),
    }
}

/// The lookup `lookup` stands for: the site's customer's lookup of that
/// name, or a new one (ADR-0157). Lookups stay after an undo: other checks
/// may use them.
async fn imported_lookup(
    tx: &mut Transaction<'_, Postgres>,
    site_id: Uuid,
    lookup: &super::ImportedLookup,
    user: Uuid,
) -> Result<Uuid, String> {
    let definition: monitorflow_snmp::custom::Lookup =
        serde_json::from_value(lookup.definition.clone())
            .map_err(|e| format!("its lookup {} does not read: {e}", lookup.name))?;
    definition
        .validate()
        .map_err(|e| format!("its lookup {}: {e}", lookup.name))?;
    let customer: Uuid = sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1")
        .bind(site_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(db_error)?;
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM snmp_lookups WHERE customer_id = $1 AND name = $2")
            .bind(customer)
            .bind(&lookup.name)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_error)?;
    if let Some(id) = found {
        return Ok(id);
    }
    let value = serde_json::to_value(&definition).map_err(|e| e.to_string())?;
    sqlx::query_scalar(
        "INSERT INTO snmp_lookups (customer_id, name, definition, created_by) VALUES ($1, $2, $3, $4)
         RETURNING id",
    )
    .bind(customer)
    .bind(&lookup.name)
    .bind(value)
    .bind(user)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_error)
}

/// The server `peer_id` an item is on: made by this confirmation, or
/// there already in a site `may_change` allows.
async fn server_of(
    tx: &mut PgConnection,
    peer_id: &str,
    servers: &HashMap<String, Uuid>,
    may_change: &(dyn Fn(Uuid) -> bool + Sync),
) -> Result<Uuid, String> {
    match servers.get(&peer_id.to_ascii_lowercase()) {
        Some(id) => Ok(*id),
        None => server_id(tx, peer_id, may_change)
            .await?
            .ok_or_else(|| "its server is not there".to_owned()),
    }
}

/// Creates one object; `None` when it exists already.
#[allow(clippy::too_many_arguments)]
async fn create_one(
    tx: &mut Transaction<'_, Postgres>,
    site_id: Uuid,
    create: &Create,
    secret: Option<&ChannelSecret>,
    known: &mut Known,
    user: Uuid,
    public_only: bool,
    may_change: &(dyn Fn(Uuid) -> bool + Sync),
) -> Result<Option<Uuid>, String> {
    match create {
        Create::Server {
            peer_id,
            hostname,
            os_family,
            ..
        } => {
            identity::lock(tx).await.map_err(db_error)?;
            if let Some(id) = server_id(tx, peer_id, may_change).await? {
                known.servers.insert(peer_id.to_ascii_lowercase(), id);
                return Ok(None);
            }
            let taken = identity::held_by_other_role(tx, PeerRole::Agent, peer_id, Pending::Counts)
                .await
                .map_err(db_error)?
                || sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS (SELECT 1 FROM servers WHERE lower(peer_id) = lower($1))",
                )
                .bind(peer_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(db_error)?;
            if taken {
                return Err(format!(
                    "the ID {peer_id} is taken by a relay or a removed server"
                ));
            }
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO servers (peer_id, site_id, hostname, os_family, awaiting_agent,
                                      package_updates)
                 VALUES ($1, $2, $3, $4, true, false) RETURNING id",
            )
            .bind(peer_id)
            .bind(site_id)
            .bind(hostname)
            .bind(os_family)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_error)?;
            known.servers.insert(peer_id.to_ascii_lowercase(), id);
            Ok(Some(id))
        }
        Create::Device {
            peer_id,
            hostname,
            address,
        } => {
            if let Some(id) = server_id(tx, peer_id, may_change).await? {
                known.servers.insert(peer_id.to_ascii_lowercase(), id);
                return Ok(None);
            }
            let address = crate::api::devices::check_address(address)
                .map_err(|_| "its address is not valid")?;
            let (id, made) = crate::api::devices::insert(tx, site_id, hostname, &address)
                .await
                .map_err(|e| e.to_string())?;
            known.servers.insert(peer_id.to_ascii_lowercase(), id);
            known.servers.insert(made.to_ascii_lowercase(), id);
            Ok(Some(id))
        }
        Create::Check {
            server: peer_id,
            kind,
            name,
            interval_ms,
            timeout_ms,
            params,
            probe,
            lookups,
        } => {
            let id = server_of(tx, peer_id, &known.servers, may_change).await?;
            // Never a secret: an imported website check has no password
            // (the person sets it after the import).
            // A probe check runs from the site's default probe (ADR-0148).
            let by = if *probe {
                crate::api::sensors::default_probe(&mut **tx, site_id)
                    .await
                    .map_err(db_error)?
            } else {
                crate::api::sensors::RunBy::default()
            };
            let address: Option<String> =
                sqlx::query_scalar("SELECT address FROM servers WHERE id = $1")
                    .bind(id)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(db_error)?;
            // A custom SNMP check's lookups: the customer's of the same
            // name, or new ones (ADR-0157).
            let mut params = params.clone();
            for lookup in lookups {
                let id = imported_lookup(tx, site_id, lookup, user).await?;
                params.insert(
                    format!("lookup{}", lookup.channel),
                    Value::String(id.to_string()),
                );
            }
            let valid = crate::api::sensors::validate_with_host(
                crate::api::sensors::EntryRequest {
                    kind: kind.clone(),
                    name: Some(name.clone()),
                    instance: String::new(),
                    interval_ms: *interval_ms,
                    timeout_ms: *timeout_ms,
                    params,
                    enabled: true,
                    probe: None,
                    default_alerts: false,
                },
                address.as_deref(),
            )?;
            sqlx::query_scalar(
                "INSERT INTO sensor_configs (server_id, kind, name, instance, interval_ms, timeout_ms,
                                             params, probe, probe_relay_id)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 ON CONFLICT ON CONSTRAINT sensor_configs_key DO NOTHING RETURNING id",
            )
            .bind(id)
            .bind(&valid.kind)
            .bind(&valid.name)
            .bind(if *probe { by.key.as_str() } else { "" })
            .bind(valid.interval_ms)
            .bind(valid.timeout_ms)
            .bind(&valid.params)
            .bind(by.probe)
            .bind(by.relay)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_error)
        }
        Create::Dependency {
            server: peer_id,
            check,
            parent,
            parent_check,
        } => {
            let child_id = server_of(tx, peer_id, &known.servers, may_change).await?;
            let parent_id = server_of(tx, parent, &known.servers, may_change).await?;
            let node = |id: Uuid, check: &Option<CheckRef>| match check {
                Some(c) => Node::Check(id, c.name.clone(), c.instance.clone()),
                None => Node::Server(id),
            };
            let (child, parent) = (node(child_id, check), node(parent_id, parent_check));
            if known.edges.is_none() {
                known.edges = Some(dependencies::store::edges(tx).await.map_err(db_error)?);
            }
            let edges = known.edges.get_or_insert_default();
            if dependencies::graph::cycle(edges, &[(child.clone(), parent.clone())]).is_some() {
                return Err("it would put something behind itself".into());
            }
            let made: Option<Uuid> = sqlx::query_scalar(
                "INSERT INTO dependencies (server_id, check_name, check_instance, parent_server_id,
                                           parent_check_name, parent_check_instance, created_by)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT ON CONSTRAINT dependencies_key DO NOTHING RETURNING id",
            )
            .bind(child_id)
            .bind(check.as_ref().map(|c| c.name.as_str()))
            .bind(check.as_ref().map_or("", |c| c.instance.as_str()))
            .bind(parent_id)
            .bind(parent_check.as_ref().map(|c| c.name.as_str()))
            .bind(parent_check.as_ref().map_or("", |c| c.instance.as_str()))
            .bind(user)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_error)?;
            if made.is_some() {
                edges.push(Edge {
                    id: made,
                    child,
                    parent,
                    link: None,
                });
            }
            Ok(made)
        }
        Create::Threshold {
            server: peer_id,
            metric,
            instance,
            comparison,
            warning,
            critical,
            duration_s,
            hysteresis,
            richer,
        } => {
            let id = server_of(tx, peer_id, &known.servers, may_change).await?;
            let valid =
                crate::api::thresholds::validate_entry(crate::api::thresholds::EntryRequest {
                    metric: metric.clone(),
                    instance: instance.clone(),
                    comparison: Some(comparison.clone()),
                    warning: *warning,
                    critical: *critical,
                    duration_s: *duration_s,
                    hysteresis: *hysteresis,
                    ..super::plan::entry_fields(richer)
                })?;
            sqlx::query_scalar(
                "INSERT INTO thresholds (server_id, metric, instance, comparison, warning,
                                         critical, duration_s, hysteresis, kind, function,
                                         window_s, offset_s, target, conditions)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
                 ON CONFLICT ON CONSTRAINT thresholds_key DO NOTHING RETURNING id",
            )
            .bind(id)
            .bind(&valid.metric)
            .bind(&valid.instance)
            .bind(valid.comparison.as_str())
            .bind(valid.warning)
            .bind(valid.critical)
            .bind(valid.duration_s)
            .bind(valid.hysteresis)
            .bind(valid.kind.as_str())
            .bind(valid.function.map(|f| f.as_str()))
            .bind(valid.window_s)
            .bind(valid.offset_s)
            .bind(valid.target)
            .bind(serde_json::json!(valid.conditions))
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_error)
        }
        Create::Silence {
            server: peer_id,
            starts_at,
            ends_at,
            reason,
            checks,
        } => {
            let server_id = match peer_id {
                Some(p) => Some(server_of(tx, p, &known.servers, may_change).await?),
                None => None,
            };
            let site = server_id.is_none().then_some(site_id);
            let checks_json = (!checks.is_empty()).then(|| sqlx::types::Json(checks.clone()));
            let starts_at = (*starts_at).max(Timestamp::now());
            if *ends_at <= starts_at {
                return Err("the window is over".into());
            }
            let same: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM silences
                 WHERE server_id IS NOT DISTINCT FROM $1 AND site_id IS NOT DISTINCT FROM $2
                   AND relay_id IS NULL AND customer_id IS NULL AND ended_at IS NULL
                   AND window_id IS NULL AND checks IS NOT DISTINCT FROM $5
                   AND ends_at = $3 AND reason = $4 LIMIT 1",
            )
            .bind(server_id)
            .bind(site)
            .bind(ends_at)
            .bind(reason)
            .bind(&checks_json)
            .fetch_optional(&mut **tx)
            .await
            .map_err(db_error)?;
            if same.is_some() {
                return Ok(None);
            }
            sqlx::query_scalar(
                "INSERT INTO silences (server_id, site_id, starts_at, ends_at, reason, created_by,
                                       checks)
                 VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
            )
            .bind(server_id)
            .bind(site)
            .bind(starts_at)
            .bind(ends_at)
            .bind(reason)
            .bind(user)
            .bind(&checks_json)
            .fetch_one(&mut **tx)
            .await
            .map(Some)
            .map_err(db_error)
        }
        Create::Window { servers: peers, .. } => {
            let mut ids = Vec::new();
            for peer in peers {
                ids.push(server_of(tx, peer, &known.servers, may_change).await?);
            }
            create_window(tx, site_id, create, &ids, user, &mut known.windows).await
        }
        Create::NetworkScan { .. } => create_scan(tx, site_id, create, secret, user).await,
        Create::Service {
            name,
            at_least,
            target,
            members,
        } => {
            let mut ids = Vec::new();
            for member in members {
                ids.push(server_of(tx, &member.server, &known.servers, may_change).await?);
            }
            create_service(tx, site_id, name, *at_least, *target, members, &ids, user).await
        }
        Create::Tag { .. } => Err("a tag is put on its servers by itself".into()),
        Create::Channel {
            kind,
            settings,
            site_id: covered,
            ..
        } => {
            let mut settings = Value::Object(settings.clone());
            let secret = secret.cloned().unwrap_or_default();
            if let Some(url) = &secret.url {
                settings["url"] = Value::String(url.clone());
            }
            let (destination, secret) =
                crate::api::notifications::checked(kind, settings, secret.secret, None)
                    .map_err(|e| e.to_string())?;
            // A channel of everything is a global administrator's to make,
            // whoever made the preview: anyone else's covers the site.
            let coverage = match covered {
                Some(site) => Coverage::Site(*site),
                None if public_only => Coverage::Site(site_id),
                None => Coverage::Everything,
            };
            if channel_exists(tx, site_id, &destination, secret.as_deref())
                .await
                .map_err(db_error)?
            {
                return Ok(None);
            }
            let secret = secret.map(Secret::new);
            notify::insert(
                &mut **tx,
                &destination,
                secret.as_ref(),
                coverage,
                public_only,
            )
            .await
            .map(Some)
            .map_err(db_error)
        }
    }
}

/// What [`tag`] works for.
struct Tagging<'a> {
    run: Uuid,
    item: &'a str,
    site_id: Uuid,
    user: Uuid,
    make_tags: bool,
}

/// Puts the tag `name` by hand on the servers `peers` there are: the site's
/// customer's tag of that name, else a global one, else a new one of the
/// customer when `make_tags` (ADR-0240). Records what it made and where it
/// put the tag, for the undo. Whether it made the tag, and on how many
/// servers it put it.
async fn tag(
    tx: &mut Transaction<'_, Postgres>,
    on: &Tagging<'_>,
    name: &str,
    peers: &[String],
    servers: &HashMap<String, Uuid>,
    may_change: &(dyn Fn(Uuid) -> bool + Sync),
) -> Result<(bool, u32), String> {
    let mut ids = Vec::new();
    for peer in peers {
        // A server left out of the import is left out of the tag.
        if let Ok(id) = server_of(tx, peer, servers, may_change).await {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err("none of its servers is there".into());
    }
    // As the tags API does: two tags of one name are not made at once.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('tag:' || lower($1)))")
        .bind(name)
        .execute(&mut **tx)
        .await
        .map_err(db_error)?;
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT t.id FROM tags t, sites s
         WHERE s.id = $1 AND lower(t.name) = lower($2)
           AND (t.customer_id IS NULL OR t.customer_id = s.customer_id)
         ORDER BY t.customer_id IS NULL LIMIT 1",
    )
    .bind(on.site_id)
    .bind(name)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error)?;
    let (id, made) = match found {
        Some(id) => (id, false),
        None if on.make_tags => {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO tags (customer_id, name, created_by)
                 SELECT customer_id, $2, $3 FROM sites WHERE id = $1 RETURNING id",
            )
            .bind(on.site_id)
            .bind(name)
            .bind(on.user)
            .fetch_one(&mut **tx)
            .await
            .map_err(db_error)?;
            sqlx::query(
                "INSERT INTO import_created (run_id, item_id, object, object_id)
                 VALUES ($1, $2, 'tag', $3)",
            )
            .bind(on.run)
            .bind(on.item)
            .bind(id)
            .execute(&mut **tx)
            .await
            .map_err(db_error)?;
            (id, true)
        }
        None => {
            return Err(format!(
                "there is no tag named {name}, and making one needs the right to manage tags"
            ))
        }
    };
    // Only where it was not by hand already, and on servers that may
    // carry it: a customer's tag goes on that customer's servers.
    let placed: Vec<Uuid> = sqlx::query_scalar(
        "WITH put AS (
             INSERT INTO server_tags (server_id, tag_id, by_hand)
             SELECT s.id, t.id, true
             FROM servers s JOIN sites si ON si.id = s.site_id, tags t
             WHERE s.id = ANY($1) AND t.id = $2
               AND (t.customer_id IS NULL OR t.customer_id = si.customer_id)
             ON CONFLICT (server_id, tag_id) DO UPDATE SET by_hand = true
                 WHERE NOT server_tags.by_hand
             RETURNING server_id
         )
         INSERT INTO import_tag_placements (run_id, server_id, tag_id)
         SELECT $3, server_id, $2 FROM put
         RETURNING server_id",
    )
    .bind(&ids)
    .bind(id)
    .bind(on.run)
    .fetch_all(&mut **tx)
    .await
    .map_err(db_error)?;
    if made && placed.is_empty() {
        return Err("none of its servers may carry it".into());
    }
    Ok((made, u32::try_from(placed.len()).unwrap_or(u32::MAX)))
}

/// A business service of the site's customer, with `members` as the
/// servers `ids`; `None` when the customer has one of that name.
#[allow(clippy::too_many_arguments)]
async fn create_service(
    tx: &mut Transaction<'_, Postgres>,
    site_id: Uuid,
    name: &str,
    at_least: Option<u32>,
    target: Option<f64>,
    members: &[super::ServiceMember],
    ids: &[Uuid],
    user: Uuid,
) -> Result<Option<Uuid>, String> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO business_services (customer_id, name, rule, at_least, target, created_by)
         SELECT customer_id, $2, $3, $4, $5, $6 FROM sites WHERE id = $1
         ON CONFLICT ON CONSTRAINT business_services_name_key DO NOTHING
         RETURNING id",
    )
    .bind(site_id)
    .bind(name)
    .bind(if at_least.is_some() {
        "at_least"
    } else {
        "all"
    })
    .bind(at_least.and_then(|n| i32::try_from(n).ok()))
    .bind(target)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error)?;
    let Some(id) = id else {
        return Ok(None);
    };
    for (position, (member, server)) in members.iter().zip(ids).enumerate() {
        sqlx::query(
            "INSERT INTO business_service_members
                 (service_id, server_id, check_name, check_instance, position)
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(server)
        .bind(member.check.as_ref().map(|c| &c.name))
        .bind(member.check.as_ref().map_or("", |c| c.instance.as_str()))
        .bind(i32::try_from(position).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .map_err(db_error)?;
    }
    Ok(Some(id))
}

/// A maintenance window of the site with the servers `ids`, and its
/// occurrences; `None` when the same one is there (ADR-0151).
async fn create_window(
    tx: &mut Transaction<'_, Postgres>,
    site_id: Uuid,
    create: &Create,
    ids: &[Uuid],
    user: Uuid,
    known: &mut Option<HashSet<String>>,
) -> Result<Option<Uuid>, String> {
    let Create::Window {
        checks,
        repeat,
        every,
        weekdays,
        month_day,
        month_week,
        months,
        start_time,
        duration_minutes,
        time_zone,
        starts_on,
        ends_on,
        reason,
        ..
    } = create
    else {
        return Err("not a window".into());
    };
    let key = super::plan::window_key(create);
    if known.is_none() {
        *known = Some(existing_windows(tx, site_id).await.map_err(db_error)?);
    }
    let existing = known.get_or_insert_default();
    if key.as_ref().is_some_and(|k| existing.contains(k)) {
        return Ok(None);
    }
    let index = |names: &[&str], value: &str| names.iter().position(|n| *n == value);
    let weekdays: i16 = weekdays
        .iter()
        .filter_map(|d| index(&WEEKDAYS, d))
        .map(|i| 1i16 << i)
        .sum();
    let months: i16 = match months.iter().map(|m| 1i16 << (m - 1)).sum() {
        0 => 0xfff,
        m => m,
    };
    let start = civil::Time::strptime("%H:%M", start_time).map_err(|e| e.to_string())?;
    let starts_on = starts_on.unwrap_or_else(|| Timestamp::now().utc_date());
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO maintenance_windows (site_id, checks, repeat, every, weekdays, month_day,
                                          month_week, months, start_time, duration_minutes,
                                          time_zone, starts_on, ends_on, reason, created_by,
                                          whole_site)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
         RETURNING id",
    )
    .bind(site_id)
    .bind((!checks.is_empty()).then(|| sqlx::types::Json(checks.clone())))
    .bind(repeat)
    .bind(i16::try_from(*every).unwrap_or(1))
    .bind(weekdays)
    .bind(month_day.map(i16::from))
    .bind(month_week.map(i16::from))
    .bind(months)
    .bind(Time::from(start))
    .bind(i32::try_from(*duration_minutes).unwrap_or(1))
    .bind(time_zone)
    .bind(Date::from(starts_on))
    .bind(ends_on.map(Date::from))
    .bind(reason)
    .bind(user)
    .bind(ids.is_empty())
    .fetch_one(&mut **tx)
    .await
    .map_err(db_error)?;
    sqlx::query(
        "INSERT INTO maintenance_window_servers (window_id, server_id)
         SELECT $1, unnest($2::uuid[])",
    )
    .bind(id)
    .bind(ids)
    .execute(&mut **tx)
    .await
    .map_err(db_error)?;
    let stored = write::load(tx, id)
        .await
        .map_err(db_error)?
        .ok_or("the window is gone")?;
    write::write(tx, &stored, Timestamp::now())
        .await
        .map_err(db_error)?;
    existing.extend(key);
    Ok(Some(id))
}

/// The lowercase names of the site's network scans.
async fn existing_scans(
    db: &mut PgConnection,
    site_id: Uuid,
) -> Result<HashSet<String>, sqlx::Error> {
    let names: Vec<String> =
        sqlx::query_scalar("SELECT lower(name) FROM network_scans WHERE site_id = $1")
            .bind(site_id)
            .fetch_all(db)
            .await?;
    Ok(names.into_iter().collect())
}

/// A network scan of the site from its default probe, notifications off
/// (ADR-0154); `None` when one of that name is there. Checked as the
/// network scans API checks one; it runs on its schedule, not now.
async fn create_scan(
    tx: &mut Transaction<'_, Postgres>,
    site_id: Uuid,
    create: &Create,
    secret: Option<&ChannelSecret>,
    user: Uuid,
) -> Result<Option<Uuid>, String> {
    use crate::api::network_scans::MAX_PER_SITE;
    use crate::netscan::targets;
    let Create::NetworkScan {
        name,
        targets: entries,
        ports,
        every,
        ..
    } = create
    else {
        return Err("not a network scan".into());
    };
    sqlx::query("SELECT 1 FROM sites WHERE id = $1 FOR UPDATE")
        .bind(site_id)
        .execute(&mut **tx)
        .await
        .map_err(db_error)?;
    if existing_scans(tx, site_id)
        .await
        .map_err(db_error)?
        .contains(&name.to_lowercase())
    {
        return Ok(None);
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM network_scans WHERE site_id = $1")
        .bind(site_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(db_error)?;
    if count >= MAX_PER_SITE {
        return Err(format!("a site has at most {MAX_PER_SITE} scans"));
    }
    let (entries, _) = targets::expand(entries)?;
    let ports = targets::ports(Some(ports))?;
    if every
        .as_deref()
        .is_some_and(|e| !matches!(e, "hour" | "day" | "week"))
    {
        return Err("its schedule is not hour, day or week".into());
    }
    let sealed = match secret.and_then(|s| s.secret.as_deref()) {
        Some(json) => {
            let request: crate::snmp::CredentialsRequest =
                serde_json::from_str(json).map_err(|_| "its SNMP credentials do not read")?;
            let credentials = crate::snmp::check(&request, None)?;
            Some(crate::netscan::seal(&credentials)?)
        }
        None => None,
    };
    let by = crate::api::sensors::default_probe(&mut **tx, site_id)
        .await
        .map_err(db_error)?;
    sqlx::query_scalar(
        "INSERT INTO network_scans (site_id, name, targets, ports, probe, probe_relay_id, every,
                                    notify, snmp_secret, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, false, $8, $9) RETURNING id",
    )
    .bind(site_id)
    .bind(name)
    .bind(&entries)
    .bind(ports.iter().map(|p| i32::from(*p)).collect::<Vec<_>>())
    .bind(by.probe)
    .bind(by.relay)
    .bind(every)
    .bind(&sealed)
    .bind(user)
    .fetch_one(&mut **tx)
    .await
    .map(Some)
    .map_err(db_error)
}

/// The [`window_key`](super::plan::window_key)s of the site's windows not
/// removed.
async fn existing_windows(
    db: &mut PgConnection,
    site_id: Uuid,
) -> Result<HashSet<String>, sqlx::Error> {
    // SQL-safe: interpolates only the constant SELECT.
    let rows: Vec<write::Stored> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{} WHERE w.site_id = $1 AND w.removed_at IS NULL",
        write::SELECT
    )))
    .bind(site_id)
    .fetch_all(&mut *db)
    .await?;
    let mut keys = HashSet::new();
    for row in rows {
        // A window whose servers were all removed covers nothing.
        if !row.whole_site && row.servers.is_empty() {
            continue;
        }
        let peers: Vec<String> =
            sqlx::query_scalar("SELECT peer_id FROM servers WHERE id = ANY($1)")
                .bind(&row.servers)
                .fetch_all(&mut *db)
                .await?;
        let create = Create::Window {
            servers: peers,
            checks: row
                .checks
                .as_ref()
                .and_then(|c| serde_json::from_value(c.clone()).ok())
                .unwrap_or_default(),
            repeat: row.repeat.clone(),
            every: u16::try_from(row.every).unwrap_or(1),
            weekdays: bits(row.weekdays as u16, &WEEKDAYS),
            month_day: row.month_day.and_then(|v| u8::try_from(v).ok()),
            month_week: row.month_week.and_then(|v| u8::try_from(v).ok()),
            months: (1..=12u8)
                .filter(|m| row.months & (1 << (m - 1)) != 0)
                .collect(),
            start_time: row.start_time.strftime("%H:%M").to_string(),
            duration_minutes: u32::try_from(row.duration_minutes).unwrap_or(0),
            time_zone: row.time_zone.clone(),
            starts_on: None,
            ends_on: None,
            reason: row.reason.clone(),
        };
        keys.extend(super::plan::window_key(&create));
    }
    Ok(keys)
}

/// `(kind, settings, sealed secret)` of the channels whose messages cover
/// `site_id`, of `kind` only when given: those of every event, of the
/// site's customer and of the site. Another customer's channel to the same
/// destination is not this site's, and saying it exists would tell its
/// destination.
async fn covering(
    db: &mut PgConnection,
    site_id: Uuid,
    kind: Option<&str>,
) -> Result<Vec<(String, Value, Option<String>)>, sqlx::Error> {
    let customer: Option<Uuid> = sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1")
        .bind(site_id)
        .fetch_optional(&mut *db)
        .await?;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(String, Value, Option<String>, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT kind, settings, secret, customer_id, site_id FROM notification_channels
         WHERE $1::text IS NULL OR kind = $1",
    )
    .bind(kind)
    .fetch_all(&mut *db)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|(_, _, _, customer_id, site)| {
            Coverage::from_columns(*customer_id, *site)
                .is_some_and(|c| c.includes(customer, Some(site_id)))
        })
        .map(|(kind, settings, secret, _, _)| (kind, settings, secret))
        .collect())
}

/// Whether a channel of `site_id` with the same destination exists, so a
/// second import adds none. The same comparison as the preview's.
async fn channel_exists(
    tx: &mut PgConnection,
    site_id: Uuid,
    destination: &Destination,
    secret: Option<&str>,
) -> Result<bool, sqlx::Error> {
    let kind = destination.kind();
    let Some(wanted) = destination_key(kind, &destination.settings(), secret) else {
        return Ok(false);
    };
    let rows = covering(tx, site_id, Some(kind)).await?;
    Ok(rows.into_iter().any(|(kind, settings, sealed)| {
        stored_key(&kind, &settings, sealed) == Some(wanted.clone())
    }))
}

/// The [`channel_key`] of a destination: an email channel by its server
/// and recipients, a webhook by its URL, a chat by its secret URL.
fn destination_key(kind: &str, settings: &Value, secret: Option<&str>) -> Option<String> {
    match kind {
        "email" => {
            let mut to: Vec<&str> = settings["to"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            to.sort_unstable();
            let host = settings["host"].as_str().unwrap_or_default();
            Some(channel_key("email", &format!("{host}|{}", to.join(","))))
        }
        "webhook" => settings["url"].as_str().map(|u| channel_key("webhook", u)),
        "slack" | "teams" | "discord" => secret.map(|url| channel_key(kind, url)),
        _ => None,
    }
}

/// The [`channel_key`] of a stored channel; a chat's secret is opened
/// only for this.
fn stored_key(kind: &str, settings: &Value, sealed: Option<String>) -> Option<String> {
    let opened = match kind {
        "slack" | "teams" | "discord" => {
            secrets::open_stored(Column::NotificationChannels, sealed).and_then(|o| o.ok())
        }
        _ => None,
    };
    destination_key(kind, settings, opened.as_ref().map(|s| s.expose()))
}

/// Removes what run `id` created and still exists; servers an agent took
/// over stay, with what was created on them. Only what is in the sites the
/// person administers goes (`sites`, or every one with `all`): a run a
/// global administrator confirmed may have added checks to servers of
/// other sites, or a channel of everything, which an administrator of the
/// run's site may not remove; a business service goes only when the person
/// may change its whole customer (`customers`).
pub async fn undo(
    pool: &PgPool,
    id: Uuid,
    user: Uuid,
    all: bool,
    sites: &[Uuid],
    customers: &crate::api::access::Scope,
) -> Result<(Run, Outcome), StoreError> {
    let mut tx = pool.begin().await?;
    let run = get(&mut tx, id, true)
        .await?
        .ok_or_else(|| StoreError::State("There is no such import.".into()))?;
    match run.state.as_str() {
        "preview" => {
            return Err(StoreError::State(
                "This import was not confirmed: nothing to undo.".into(),
            ))
        }
        "undone" => return Err(StoreError::State("This import was undone already.".into())),
        _ => {}
    }
    let mut outcome = run.result.as_ref().map(|r| r.0.clone()).unwrap_or_default();
    // Servers the run made that an agent took over.
    let kept: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT s.id, s.hostname FROM import_created c JOIN servers s ON s.id = c.object_id
         WHERE c.run_id = $1 AND c.object = 'server' AND NOT s.awaiting_agent
           AND s.kind = 'agent'",
    )
    .bind(run.id)
    .fetch_all(&mut *tx)
    .await?;
    let kept_ids: Vec<Uuid> = kept.iter().map(|k| k.0).collect();
    outcome.kept_servers = kept.into_iter().map(|k| k.1).collect();
    let (all_customers, customers) = customers.bind();
    let mut removed = BTreeMap::new();
    // Rows made by the run, of `object`.
    const MADE: &str = "SELECT object_id FROM import_created WHERE run_id = $1 AND object = ";
    // Servers of the sites the person administers.
    const MINE: &str = "(SELECT id FROM servers WHERE $3 OR site_id = ANY($4))";
    // Tags the run put on servers by hand come off; the row stays when a
    // rule puts the tag there too.
    // SQL-safe: interpolates only the constant MINE.
    let untagged: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "WITH placed AS (
             SELECT st.server_id, st.tag_id, st.by_rule FROM server_tags st
             JOIN import_tag_placements p ON p.server_id = st.server_id AND p.tag_id = st.tag_id
             WHERE p.run_id = $1 AND st.by_hand
               AND NOT (st.server_id = ANY($2)) AND st.server_id IN {MINE}
         ),
         off AS (
             UPDATE server_tags st SET by_hand = false FROM placed
             WHERE st.server_id = placed.server_id AND st.tag_id = placed.tag_id
               AND placed.by_rule
             RETURNING 1
         ),
         gone AS (
             DELETE FROM server_tags st USING placed
             WHERE st.server_id = placed.server_id AND st.tag_id = placed.tag_id
               AND NOT placed.by_rule
             RETURNING 1
         )
         SELECT (SELECT count(*) FROM off) + (SELECT count(*) FROM gone)"
    )))
    .bind(run.id)
    .bind(&kept_ids)
    .bind(all)
    .bind(sites)
    .fetch_one(&mut *tx)
    .await?;
    removed.insert(
        "tagged".to_owned(),
        u32::try_from(untagged).unwrap_or(u32::MAX),
    );
    for (object, sql) in [
        (
            "dependency",
            format!(
                "DELETE FROM dependencies WHERE id IN ({MADE}'dependency')
                   AND server_id IN {MINE} AND parent_server_id IN {MINE}"
            ),
        ),
        (
            "check",
            format!(
                "DELETE FROM sensor_configs WHERE id IN ({MADE}'check')
                   AND NOT (server_id = ANY($2)) AND server_id IN {MINE}"
            ),
        ),
        (
            "threshold",
            format!(
                "DELETE FROM thresholds WHERE id IN ({MADE}'threshold')
                   AND NOT (server_id = ANY($2)) AND server_id IN {MINE}"
            ),
        ),
        (
            "silence",
            format!(
                "DELETE FROM silences WHERE id IN ({MADE}'silence')
                   AND (server_id IS NULL OR NOT (server_id = ANY($2)))
                   AND (server_id IS NULL OR server_id IN {MINE})
                   AND (site_id IS NULL OR $3 OR site_id = ANY($4))"
            ),
        ),
        (
            "window",
            format!(
                "DELETE FROM maintenance_windows WHERE id IN ({MADE}'window')
                   AND ($3 OR site_id = ANY($4))"
            ),
        ),
        (
            "network_scan",
            format!(
                "DELETE FROM network_scans WHERE id IN ({MADE}'network_scan')
                   AND ($3 OR site_id = ANY($4))"
            ),
        ),
        (
            "service",
            format!(
                "DELETE FROM business_services WHERE id IN ({MADE}'service')
                   AND ($5 OR customer_id = ANY($6))"
            ),
        ),
        (
            "channel",
            format!(
                "DELETE FROM notification_channels WHERE id IN ({MADE}'channel')
                   AND ($3 OR site_id = ANY($4))"
            ),
        ),
        (
            "server",
            format!(
                "DELETE FROM servers WHERE id IN ({MADE}'server')
                   AND (awaiting_agent OR kind = 'device') AND id IN {MINE}"
            ),
        ),
        // A tag the run made goes once nothing uses it: no server carries
        // it, and it has no rule, check, threshold or follower.
        (
            "tag",
            format!(
                "DELETE FROM tags t WHERE id IN ({MADE}'tag')
                   AND NOT EXISTS (SELECT 1 FROM server_tags WHERE tag_id = t.id)
                   AND NOT EXISTS (SELECT 1 FROM tag_rules WHERE tag_id = t.id)
                   AND NOT EXISTS (SELECT 1 FROM sensor_configs WHERE tag_id = t.id)
                   AND NOT EXISTS (SELECT 1 FROM thresholds WHERE tag_id = t.id)
                   AND NOT EXISTS (SELECT 1 FROM automation_rules WHERE tag_id = t.id)
                   AND NOT EXISTS (SELECT 1 FROM campaigns WHERE tag_id = t.id)
                   AND NOT EXISTS (SELECT 1 FROM notification_channels WHERE tag_id = t.id)
                   AND NOT EXISTS (SELECT 1 FROM report_schedules WHERE tag_id = t.id)
                   AND NOT EXISTS (SELECT 1 FROM silences WHERE tag_id = t.id
                                   AND ended_at IS NULL AND ends_at > now())"
            ),
        ),
    ] {
        // SQL-safe: interpolates only the constants above.
        let done = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(run.id)
            .bind(&kept_ids)
            .bind(all)
            .bind(sites)
            .bind(all_customers)
            .bind(&customers)
            .execute(&mut *tx)
            .await?;
        removed.insert(
            object.to_owned(),
            u32::try_from(done.rows_affected()).unwrap_or(u32::MAX),
        );
    }
    outcome.removed = removed;
    sqlx::query(
        "UPDATE import_runs SET state = 'undone', undone_at = now(), undone_by = $2, result = $3
         WHERE id = $1",
    )
    .bind(run.id)
    .bind(user)
    .bind(sqlx::types::Json(&outcome))
    .execute(&mut *tx)
    .await?;
    crate::api::audit::record(
        &mut *tx,
        crate::api::audit::Event {
            actor_kind: "user",
            actor_id: &user.to_string(),
            action: "import.undo",
            target: Some(("import", &run.id.to_string())),
            details: json!({
                "source": run.source,
                "site_id": run.site_id,
                "removed": outcome.removed,
                "kept_servers": outcome.kept_servers,
            }),
        },
    )
    .await?;
    let run = get(&mut tx, id, false).await?.expect("the run exists");
    tx.commit().await?;
    Ok((run, outcome))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The preview and the confirmation compare channels the same way:
    /// recipients in any order, addresses in any case.
    #[test]
    fn destinations_compare_as_the_preview_does() {
        let email = |to: Value| json!({"host": "smtp.example.com", "to": to});
        assert_eq!(
            destination_key(
                "email",
                &email(json!(["b@example.com", "a@example.com"])),
                None
            ),
            destination_key(
                "email",
                &email(json!(["a@example.com", "b@example.com"])),
                None
            ),
        );
        assert_ne!(
            destination_key("email", &email(json!(["a@example.com"])), None),
            destination_key("email", &email(json!(["b@example.com"])), None),
        );
        assert_eq!(
            destination_key(
                "webhook",
                &json!({"url": "https://Hooks.example.com/x"}),
                None
            ),
            Some(channel_key("webhook", "https://hooks.example.com/x")),
        );
        assert_eq!(
            destination_key("slack", &json!({}), Some("https://hooks.slack.com/T/B/x")),
            Some(channel_key("slack", "https://hooks.slack.com/T/B/x")),
        );
        assert_eq!(destination_key("slack", &json!({}), None), None);
        assert_eq!(destination_key("plugin", &json!({}), Some("x")), None);
    }

    #[test]
    fn a_stored_chat_is_compared_by_its_opened_secret() {
        secrets::install_for_tests();
        let url = "https://hooks.slack.com/T/B/x";
        let sealed = secrets::seal(Column::NotificationChannels, url).unwrap();
        assert_eq!(
            stored_key("slack", &json!({"name": "Ops"}), Some(sealed)),
            destination_key("slack", &json!({}), Some(url)),
        );
        assert_eq!(stored_key("teams", &json!({}), None), None);
        let webhook = json!({"url": "https://hooks.example.com/x"});
        assert_eq!(
            stored_key("webhook", &webhook, None),
            destination_key("webhook", &webhook, None)
        );
    }
}
