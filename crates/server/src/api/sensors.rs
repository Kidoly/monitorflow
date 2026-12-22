//! Sensor configuration endpoints (ADR-0016): the effective configuration
//! of a server, and the site and server rows of `sensor_configs`.
//!
//! Every role reads the sites it covers; operators and above change them.
//! A site or server the user cannot read is reported as not found, so the
//! API does not reveal which IDs exist. Rows are checked with the same
//! `monitorflow_sensors` rules and registry as the agent, so a row the API
//! accepts is one the agent runs. Changes bump the revision through the
//! schema's trigger, and connected agents get them at the next poll.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::time::Timestamp;
use monitorflow_plugin::manifest::{CHECK_KIND, PLUGIN_PARAM};
use monitorflow_sensors::{registry, validate, SensorConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::access::authorize;
use super::audit::{self, Event};
use super::auth::CurrentUser;
use super::tag_layers::{ServerTags, Setter, TagRef};
use super::{ApiError, ApiState};
use crate::plugins;
use crate::secrets::{self, Column};
use crate::sensor_config::{self, Row, Spec};

/// Most parameters on one row.
pub const MAX_PARAMS: usize = 32;
/// Longest parameter name, in bytes.
pub const MAX_PARAM_NAME_LEN: usize = 64;
/// Longest parameter value once turned into the agent's string, in bytes.
pub const MAX_PARAM_VALUE_LEN: usize = 1024;

pub(super) const UNIQUE_VIOLATION: &str = "23505";
pub(super) const FOREIGN_KEY_VIOLATION: &str = "23503";
pub(super) const CHECK_VIOLATION: &str = "23514";

/// Body of a create or an update. An update replaces every field.
#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[schema(as = SensorConfigRequest)]
#[serde(deny_unknown_fields)]
pub struct EntryRequest {
    /// The sensor: `cpu`, `memory`, `disk`, `diskio`, `systemd`, `port`,
    /// `log`, `script`, `eventlog`, `windows_service`, or `plugin` for a
    /// check plugin.
    pub kind: String,
    /// Lowercase letters, digits and `_`, starting with a letter, at most
    /// 64; defaults to `kind`. With `instance`, what a row overrides in the layers
    /// below.
    pub name: Option<String>,
    /// What it watches, like a disk or a service: at most 256 bytes
    /// without control characters, `""` by default.
    #[serde(default)]
    pub instance: String,
    /// How often it runs, in milliseconds: 10000 (10 s) to 86400000 (24 h).
    pub interval_ms: u64,
    /// Milliseconds it may take, at most `interval_ms`; `null` or absent:
    /// one that grows with the interval.
    pub timeout_ms: Option<u64>,
    /// The kind's settings: a flat object of strings, numbers and
    /// booleans, at most 32, each value at most 1024 bytes. Unknown
    /// settings are refused.
    ///
    /// A website check (`http`, ADR-0150) takes `url` (required),
    /// `method` (`GET` or `HEAD`), `status` (`200-299` by default, like
    /// `200,301-302`), `contains`, `not_contains`, `follow_redirects`
    /// (`true` by default), `headers` (`Name: value` lines), `username`,
    /// `password` and `ip` (`any`, `4` or `6`). `password` is accepted
    /// with an `https://` URL only, kept sealed and never returned: absent
    /// from an update, the stored one is kept; `""` removes it.
    ///
    /// The ready-made application checks (ADR-0183) take `host`
    /// (`127.0.0.1` from the agent; the device's address from a probe),
    /// `port`, `user` and `password` (kept sealed as above), and `tls`
    /// (`prefer`, `verify` or `off`): `postgresql` also `database` and
    /// `slow_after`, `mysql` (MySQL and MariaDB) and `redis` nothing
    /// more. `mssql` (SQL Server) also takes `instance` (a named
    /// instance, its port from SQL Server Browser unless `port` is
    /// given), `auth` (`sql`, or `windows` for a Windows account through
    /// SSPI, on the server's Windows agent only: `user` then empty for
    /// the agent's own account, or `DOMAIN\name` with its `password`),
    /// and `tls` `strict` (TDS 8.0).
    /// `jmx` (a Java virtual machine through Jolokia) takes `tls` `off` or
    /// `verify` only, its password over HTTPS or to the loopback only, and
    /// also `path` (`/jolokia/`), `groups` (`tomcat`, `kafka`, `none`) and,
    /// with `verify`, `fingerprint`: the SHA-256 of a certificate the
    /// probe's roots do not trust (often Jolokia's self-signed one), as
    /// `POST /api/servers/{id}/jmx/test` shows it.
    /// `docker`, run by the agent only, takes `engine` (`docker` or
    /// `podman`), `containers` (a regular expression on names) and
    /// `stats`. `kubernetes`, run from a probe only, takes `host` (the
    /// device's address by default), `port` (6443), `token` (a read-only
    /// service account's) and `ca_certificate` (the cluster's CA in PEM,
    /// or a kubeconfig's `certificate-authority-data`), sealed together
    /// and never returned (an update without `token` keeps both; one
    /// with it replaces both), and `namespaces` (a regular expression).
    /// `restic` (ADR-0242), run by the server's Linux agent only, takes
    /// `repository` (a local path, `sftp:`, `rest:`, `s3:`, `b2:` or
    /// `azure:`), `password`, `storage_user` and `storage_key` (the
    /// storage's read-only credentials, for `rest:`, `s3:`, `b2:` and
    /// `azure:`), sealed together like a cluster's (an update without
    /// `password` keeps both while `repository` stays the same), and
    /// `group_by` (`host,paths`). `borg` (ADR-0242), run by the server's
    /// Linux agent only, takes `repository` (a local path,
    /// `ssh://user@host:port/path` or `user@host:path`), `password` (the
    /// passphrase, empty for an unencrypted repository; kept by an update
    /// without it while `repository` stays the same) and `glob` (the
    /// archives that make the job, `--glob-archives`). `pbs`, run from a
    /// probe only, takes `host` (the device's address by default), `port`
    /// (8007), `token_id` (`monitorflow@pbs!monitorflow`), `token` (its
    /// secret, sealed like a password) and `fingerprint`.
    /// `windows_backup`, run by the server's Windows agent only, takes
    /// none. `veeam`, run by the backup server's agent or a probe, takes
    /// `host`, `port` (9419), `user` (an account with the Backup Viewer
    /// role), `password` and `fingerprint`. `veeam_agent`, run by the
    /// server's Linux agent only, takes none. `GET /api/check-templates`
    /// lists what each measures.
    #[serde(default)]
    #[schema(value_type = Object)]
    pub params: Map<String, Value>,
    /// `false` removes the sensor of the same name and instance from the
    /// layers below.
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    /// Who runs the check, on a server's own row (ADR-0148): `central`
    /// for the central server, or the ID of a relay of the server's site.
    /// Absent or `null`: the server's agent; for a device, which has none,
    /// the relay of its site when there is one, else the central server.
    /// The `instance` of such a check defaults to the probe: `central` or
    /// the relay's name.
    #[serde(default)]
    pub probe: Option<String>,
    /// On a create of a ready-made application check (ADR-0183): `true`
    /// also adds the alerts of its template (`GET /api/check-templates`),
    /// named after the check, where the server or site has none on that
    /// metric. Ignored on an update.
    #[serde(default)]
    pub default_alerts: bool,
}

fn enabled_by_default() -> bool {
    true
}

/// What a request does with the stored secret of a website or
/// application check.
#[derive(Clone, PartialEq, Eq)]
pub enum SecretChange {
    /// Keeps it: the request named no `password`.
    Keep,
    Set(String),
    /// Removes it: `""`, or a kind that takes none.
    Clear,
}

impl std::fmt::Debug for SecretChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Keep => "Keep",
            Self::Set(_) => "Set(..)",
            Self::Clear => "Clear",
        })
    }
}

/// An [`EntryRequest`] that passed [`validate_entry`], in database types.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidEntry {
    pub kind: String,
    pub name: String,
    pub instance: String,
    pub interval_ms: i64,
    pub timeout_ms: Option<i64>,
    /// Without the secret.
    pub params: Value,
    pub enabled: bool,
    /// What happens to the stored secret; never in `params`.
    pub secret: SecretChange,
}

impl ValidEntry {
    /// The secret to store, sealed: `None` to clear it, or keep it with
    /// [`SecretChange::Keep`].
    pub(super) fn sealed_secret(&self) -> Result<Option<String>, ApiError> {
        match &self.secret {
            SecretChange::Set(secret) => secrets::seal(Column::SensorConfigs, secret)
                .map(Some)
                .map_err(|error| {
                    ApiError::Internal(format!("cannot seal the password of a check: {error}"))
                }),
            SecretChange::Keep | SecretChange::Clear => Ok(None),
        }
    }
}

/// Whether a kept password still goes where it was meant for: the same
/// kind, and the same scheme, host and port of a website check's `url`,
/// or the same `host` and `port` of an application check (the same
/// `repository` of a backup check, ADR-0242).
fn same_destination(kind_before: &str, before: &Value, after: &ValidEntry) -> bool {
    if kind_before != after.kind {
        return false;
    }
    if monitorflow_apps::takes_secret(&after.kind) {
        let text = |params: &Value, key: &str| match &params[key] {
            Value::String(s) => Some(s.trim().to_owned()),
            Value::Null => None,
            other => Some(other.to_string()),
        };
        return monitorflow_apps::destination_params(&after.kind)
            .iter()
            .all(|key| text(before, key) == text(&after.params, key));
    }
    same_origin(before, &after.params)
}

/// Whether the `url` params of two website checks have the same scheme,
/// host and port.
fn same_origin(before: &Value, after: &Value) -> bool {
    let origin = |params: &Value| {
        params["url"]
            .as_str()
            .and_then(|url| reqwest::Url::parse(url).ok())
            .map(|url| url.origin())
    };
    match (origin(before), origin(after)) {
        (Some(a), Some(b)) => a.is_tuple() && a == b,
        _ => false,
    }
}

/// Refuses a `host` in a row of a kind that runs with its device's
/// credentials: they would go wherever it names.
fn refuse_host(params: &std::collections::BTreeMap<String, String>) -> Result<(), String> {
    if params.contains_key("host") {
        return Err(
            "param `host` is not for a check of this kind: it runs against the device's address"
                .into(),
        );
    }
    Ok(())
}

/// Checks `request` as the agent will: ADR-0012's name, instance,
/// interval and timeout rules, then the kind and its parameters with
/// [`registry::build`], then the API's shortest interval (ADR-0097). The
/// error is a message for the client.
pub fn validate_entry(request: EntryRequest) -> Result<ValidEntry, String> {
    validate_with_host(request, None)
}

/// [`validate_entry`] for a check of a device, whose `host` defaults to
/// the device's `address` when the row names none (ADR-0148). The stored
/// parameters stay without it, so the check follows the address.
pub fn validate_with_host(
    request: EntryRequest,
    address: Option<&str>,
) -> Result<ValidEntry, String> {
    validate_full(request, address, false)
}

/// The parameters a check of `kind` keeps sealed (`password`, or a
/// Kubernetes cluster's `token` and `ca_certificate`), taken out of
/// `params`: what the request does with the stored secret.
fn take_secret(
    kind: &str,
    params: &mut Map<String, Value>,
    stored_secret: bool,
) -> Result<SecretChange, String> {
    let names: &[&str] = if kind == monitorflow_webcheck::KIND {
        &[monitorflow_webcheck::SECRET_PARAM]
    } else {
        monitorflow_apps::secret_params(kind)
    };
    let Some(main) = names.first() else {
        params.remove(monitorflow_webcheck::SECRET_PARAM);
        return Ok(SecretChange::Clear);
    };
    let mut given = std::collections::BTreeMap::new();
    for name in names {
        match params.remove(*name) {
            None => {}
            Some(Value::String(value)) => {
                given.insert((*name).to_owned(), value);
            }
            Some(_) => return Err(format!("param `{name}` must be a string")),
        }
    }
    Ok(match given.get(*main) {
        None if given.is_empty() && stored_secret => SecretChange::Keep,
        None if given.is_empty() => SecretChange::Clear,
        // The token and the CA are sealed together.
        None => {
            return Err(format!(
                "param `{main}` must be given with `{}`",
                names[1..].join("`, `")
            ))
        }
        Some(value) if value.is_empty() => SecretChange::Clear,
        Some(_) if kind == monitorflow_webcheck::KIND => {
            SecretChange::Set(given.remove(*main).unwrap_or_default())
        }
        Some(_) => SecretChange::Set(monitorflow_apps::seal_form(kind, &given)),
    })
}

/// [`validate_with_host`] for a row that may hold a secret already
/// (`stored_secret`), which a request without `password` keeps.
pub fn validate_full(
    mut request: EntryRequest,
    address: Option<&str>,
    stored_secret: bool,
) -> Result<ValidEntry, String> {
    let website = request.kind == monitorflow_webcheck::KIND;
    let app = monitorflow_apps::is_kind(&request.kind);
    let secret = take_secret(&request.kind, &mut request.params, stored_secret)?;
    let name = request.name.unwrap_or_else(|| request.kind.clone());
    validate::sensor_name(&request.kind).map_err(|e| format!("kind: {e}"))?;
    validate::sensor_name(&name).map_err(|e| format!("name: {e}"))?;
    let max_params = if request.kind == monitorflow_snmp::CUSTOM_KIND {
        crate::snmp_custom::MAX_PARAMS
    } else {
        MAX_PARAMS
    };
    if request.params.len() > max_params {
        return Err(format!("at most {max_params} params allowed"));
    }
    for (key, value) in &request.params {
        if key.is_empty() || key.len() > MAX_PARAM_NAME_LEN || key.chars().any(char::is_control) {
            return Err(format!(
                "param names must be 1 to {MAX_PARAM_NAME_LEN} bytes without control characters"
            ));
        }
        let scalar = matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_));
        if !scalar {
            return Err(format!(
                "param `{key}` must be a string, a number or a boolean"
            ));
        }
    }
    let params = Value::Object(request.params);
    let config = SensorConfig {
        name: name.clone(),
        instance: request.instance.clone(),
        interval: std::time::Duration::from_millis(request.interval_ms),
        timeout: request.timeout_ms.map(std::time::Duration::from_millis),
        params: sensor_config::params(params.clone()),
    };
    config.validate().map_err(|e| e.to_string())?;
    if let Some((key, _)) = config
        .params
        .iter()
        .find(|(_, v)| v.len() > MAX_PARAM_VALUE_LEN)
    {
        return Err(format!(
            "param `{key}` must be at most {MAX_PARAM_VALUE_LEN} bytes"
        ));
    }
    if request.kind == CHECK_KIND {
        // The plugin and its settings are checked against what is
        // installed by `check_plugin`.
        let plugin = config.params.get(PLUGIN_PARAM).map(String::as_str);
        if !plugin.is_some_and(monitorflow_plugin::manifest::valid_name) {
            return Err(format!("param `{PLUGIN_PARAM}` must name a check plugin"));
        }
    } else if website {
        // Checked with the secret it will run with, kept or new. A website
        // check names its URL: a device's address is not added.
        let mut check = config.params.clone();
        match &secret {
            SecretChange::Set(secret) => {
                check.insert(monitorflow_webcheck::SECRET_PARAM.into(), secret.clone());
            }
            SecretChange::Keep => {
                check.insert(monitorflow_webcheck::SECRET_PARAM.into(), "kept".into());
            }
            SecretChange::Clear => {}
        }
        monitorflow_webcheck::build(&check, None).map_err(|e| e.to_string())?;
    } else if app {
        if request.kind == monitorflow_apps::JMX && config.params.contains_key("what") {
            return Err(
                "param `what` is not for a check: test with POST /api/servers/{id}/jmx/test".into(),
            );
        }
        // Checked with the address and secret it will run with (ADR-0183).
        let mut check = config.params.clone();
        if let Some(address) = address {
            check
                .entry("host".into())
                .or_insert_with(|| address.to_owned());
        }
        match &secret {
            SecretChange::Set(secret) => {
                monitorflow_apps::open_into(&request.kind, secret, &mut check);
            }
            SecretChange::Keep => {
                let main = monitorflow_apps::secret_params(&request.kind)[0];
                check.insert(main.into(), "kept".into());
            }
            SecretChange::Clear => {}
        }
        monitorflow_apps::build(&request.kind, &check, monitorflow_apps::Place::Check)
            .map_err(|e| e.to_string())?;
    } else if request.kind == monitorflow_snmp::KIND {
        // Credentials belong to the device, not to a row (ADR-0149), and
        // go to its address only.
        refuse_host(&config.params)?;
        if let Some(key) = config
            .params
            .keys()
            .find(|k| monitorflow_snmp::CREDENTIAL_PARAMS.contains(&k.as_str()))
        {
            return Err(format!(
                "param `{key}` is not for a check: set a device's SNMP credentials with PUT /api/devices/{{id}}/snmp"
            ));
        }
        let mut checked = config.params.clone();
        checked
            .entry("host".into())
            .or_insert_with(|| address.unwrap_or("192.0.2.1").to_owned());
        checked.insert("community".into(), "checked".into());
        monitorflow_snmp::parse(&checked)?;
    } else if request.kind == monitorflow_snmp::CUSTOM_KIND {
        // Credentials belong to the device and go to its address only,
        // lookups are named (ADR-0157).
        refuse_host(&config.params)?;
        crate::snmp_custom::check_row(&config.params, address)?;
    } else if request.kind == monitorflow_vmware::KIND {
        // Credentials belong to the device, not to a row (ADR-0156), and
        // go to its address only.
        refuse_host(&config.params)?;
        if let Some(key) = config.params.keys().find(|k| {
            monitorflow_vmware::CREDENTIAL_PARAMS.contains(&k.as_str()) || k.as_str() == "port"
        }) {
            return Err(format!(
                "param `{key}` is not for a check: set a device's vCenter credentials with PUT /api/devices/{{id}}/vmware"
            ));
        }
        let mut checked = config.params.clone();
        checked
            .entry("host".into())
            .or_insert_with(|| address.unwrap_or("192.0.2.1").to_owned());
        checked.insert("user".into(), "checked".into());
        checked.insert("password".into(), "checked".into());
        monitorflow_vmware::parse(&checked)?;
    } else if crate::cloud::is_kind(&request.kind) {
        // A cloud check takes nothing but its device's credentials
        // (ADR-0183), which never go in a row.
        if let Some(key) = config.params.keys().next() {
            return Err(format!(
                "param `{key}` is not for a check: set a device's cloud credentials with PUT /api/devices/{{id}}/cloud"
            ));
        }
    } else {
        let mut checked = config.params.clone();
        if let Some(address) = address {
            checked
                .entry("host".into())
                .or_insert_with(|| address.to_owned());
        }
        registry::build(&request.kind, &checked).map_err(|e| e.to_string())?;
    }
    check_interval(request.interval_ms)?;
    // Both fit: validate() bounds the interval to 24 h and the timeout by it.
    let millis = |ms: u64| i64::try_from(ms).unwrap_or(i64::MAX);
    Ok(ValidEntry {
        kind: request.kind,
        name,
        instance: request.instance,
        interval_ms: millis(request.interval_ms),
        timeout_ms: request.timeout_ms.map(millis),
        params,
        enabled: request.enabled,
        secret,
    })
}

/// Refuses an interval the API does not offer: 10 s to 24 h (ADR-0097).
pub fn check_interval(interval_ms: u64) -> Result<(), String> {
    if (sensor_config::MIN_CHECK_INTERVAL_MS..=sensor_config::MAX_CHECK_INTERVAL_MS)
        .contains(&interval_ms)
    {
        Ok(())
    } else {
        Err("interval must be between 10 s and 24 h".into())
    }
}

/// One row of `sensor_configs`. Exactly one of `site_id`, `server_id` and
/// `tag_id` is set.
#[derive(Debug, Clone, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[schema(as = SensorConfig)]
pub struct Entry {
    pub id: Uuid,
    /// Set for a site's row, which its servers inherit.
    pub site_id: Option<Uuid>,
    /// Set for one server's row.
    pub server_id: Option<Uuid>,
    /// Set for a tag's row, which the servers carrying it inherit over
    /// their site's (ADR-0240).
    pub tag_id: Option<Uuid>,
    pub kind: String,
    pub name: String,
    pub instance: String,
    /// Milliseconds.
    pub interval_ms: i64,
    /// Milliseconds; `null`: one that grows with the interval.
    pub timeout_ms: Option<i64>,
    /// As sent, with its types.
    #[schema(value_type = Object)]
    pub params: Value,
    /// `false`: removes the sensor of the same name and instance from the
    /// layers below.
    pub enabled: bool,
    /// Who runs it (ADR-0148): `null` for the server's agent, `central`
    /// for the central server, `relay` for the relay `probe_relay_id`.
    pub probe: Option<String>,
    pub probe_relay_id: Option<Uuid>,
    /// Whether a website check holds a password, which is never returned.
    pub secret_set: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Body of the list endpoints, sorted by name and instance.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = SensorConfigList)]
pub struct EntryList {
    pub entries: Vec<Entry>,
}

/// Which layer an effective sensor or threshold comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = LayerOrigin)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// The built-in defaults in server code.
    Default,
    /// A row of the site.
    Site,
    /// A row of one of the server's tags (ADR-0240).
    Tag,
    /// A row of the server itself.
    Server,
}

/// One sensor as the agent receives it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct EffectiveSensor {
    pub origin: Origin,
    /// The row it comes from; `null` for a built-in default.
    pub entry_id: Option<Uuid>,
    /// The tag it comes from when `origin` is `tag` (ADR-0240).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<TagRef>,
    /// The server's other tags that set it too and lost, the strongest
    /// first; absent when none did.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also_set_by: Vec<TagRef>,
    pub kind: String,
    pub name: String,
    pub instance: String,
    /// Milliseconds.
    pub interval_ms: u64,
    /// Milliseconds; `null`: one that grows with the interval.
    pub timeout_ms: Option<u64>,
    /// As sent to the agent: every value is a string.
    pub params: std::collections::BTreeMap<String, String>,
    /// Who runs it (ADR-0148): `null` for the agent, `central` or
    /// `relay`; probe checks come after the agent's.
    pub probe: Option<String>,
    pub probe_relay_id: Option<Uuid>,
    /// For a ready-made application check (ADR-0183): the metric that
    /// stands for it in the server's sensor list (ADR-0235). Absent for
    /// other kinds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<PrimaryMetric>,
}

/// The metric that stands for an application check in a server's sensor
/// list, from its template (ADR-0235).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct PrimaryMetric {
    /// Its suffix: `container_running` is
    /// `monitorflow_docker_container_running` for a check named `docker`.
    pub suffix: &'static str,
    /// What each instance is when there is one per container or node,
    /// like `container`: the list shows a row for each, under the check's
    /// own row. `null` when the check has one value.
    pub per: Option<&'static str>,
}

impl PrimaryMetric {
    /// The primary metric of `kind`'s template; `None` for a kind without one.
    pub fn of(kind: &str) -> Option<Self> {
        let template = monitorflow_apps::templates::of(kind)?;
        Some(Self {
            suffix: template.primary,
            per: template.primary_metric().and_then(|m| m.per),
        })
    }
}

/// Whether the built-in checks run at the built-in interval or the site's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum IntervalOrigin {
    /// Every minute, the built-in interval.
    Default,
    /// The site's own, set with `PUT /sites/{id}/check-interval`.
    Site,
}

/// The interval of a site's built-in checks and where it comes from.
fn builtin_interval(check_interval_ms: Option<i32>) -> (u64, IntervalOrigin) {
    let origin = match check_interval_ms {
        Some(_) => IntervalOrigin::Site,
        None => IntervalOrigin::Default,
    };
    (
        sensor_config::site_interval(check_interval_ms.map(i64::from)),
        origin,
    )
}

/// Body of `GET /api/servers/{id}/sensors`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = EffectiveSensors)]
pub struct Effective {
    pub server_id: Uuid,
    pub site_id: Uuid,
    /// Interval of the built-in checks, in milliseconds (ADR-0097).
    pub check_interval_ms: u64,
    pub check_interval_origin: IntervalOrigin,
    /// Revision of the current configuration.
    pub revision: i64,
    /// Revision the agent last acknowledged, `null` if it never did.
    pub applied_revision: Option<i64>,
    /// When it acknowledged it; `null` if it never did.
    pub applied_at: Option<Timestamp>,
    /// Whether the agent acknowledged the current revision.
    pub in_sync: bool,
    /// By name and instance.
    pub sensors: Vec<EffectiveSensor>,
}

/// Body of `GET /api/sites/{id}/sensors`: what the site's servers run
/// unless they override it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = SiteSensors)]
pub struct SiteEffective {
    pub site_id: Uuid,
    /// Interval of the built-in checks, in milliseconds (ADR-0097).
    pub check_interval_ms: u64,
    pub check_interval_origin: IntervalOrigin,
    /// By name and instance.
    pub sensors: Vec<EffectiveSensor>,
}

/// Body of `GET /api/tags/{id}/sensors`: what a tag brings (ADR-0240).
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = TagSensors)]
pub struct TagEffective {
    pub tag_id: Uuid,
    /// Interval of the built-in checks where the site sets none, in
    /// milliseconds; a tag does not change it, each server keeps its site's.
    pub check_interval_ms: u64,
    /// By name and instance; those from the tag have `origin` `tag`.
    pub sensors: Vec<EffectiveSensor>,
}

pub(super) const ENTRY_COLUMNS: &str =
    "id, site_id, server_id, tag_id, kind, name, instance, interval_ms, \
                             timeout_ms, params, enabled, probe, probe_relay_id, \
                             secret IS NOT NULL AS secret_set, created_at, updated_at";

/// A path ID that is not a UUID names nothing.
pub(super) fn parse_id(id: &str) -> Result<Uuid, ApiError> {
    id.parse().map_err(|_| ApiError::NotFound)
}

pub(super) fn body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    body.map(|Json(b)| b)
        .map_err(|rejection| ApiError::Invalid(rejection.body_text()))
}

/// Records `action` of `user` on `target`, a kind and an ID, in the audit
/// log: what the routes of every module write.
pub(super) async fn audit_by(
    db: impl sqlx::PgExecutor<'_>,
    user: &CurrentUser,
    action: &str,
    (kind, id): (&str, &str),
    details: Value,
) -> Result<(), sqlx::Error> {
    let actor = user.id.to_string();
    audit::record(
        db,
        Event {
            actor_kind: "user",
            actor_id: &actor,
            action,
            target: Some((kind, id)),
            details,
        },
    )
    .await
}

pub(super) async fn site_of_server(
    pool: &PgPool,
    server: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT site_id FROM servers WHERE id = $1")
        .bind(server)
        .fetch_optional(pool)
        .await
}

/// Who owns a row: the site it applies to, one server of a site, or a tag
/// its servers carry (ADR-0240).
#[derive(Debug, Clone, Copy)]
pub(super) enum Owner {
    Site(Uuid),
    Server(Uuid),
    Tag(Uuid),
}

/// Where a row's owner is: the site of a site or a server, the customer
/// of a tag (`None` for a global one).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Place {
    pub site: Option<Uuid>,
    pub customer: Option<Uuid>,
}

impl Owner {
    /// The owner of a row with these columns; `site` for a site's row.
    pub(super) fn of(server: Option<Uuid>, tag: Option<Uuid>, site: Option<Uuid>) -> Self {
        match (server, tag) {
            (Some(server), _) => Self::Server(server),
            (None, Some(tag)) => Self::Tag(tag),
            (None, None) => Self::Site(site.unwrap_or_default()),
        }
    }

    /// `site_id`, `server_id` and `tag_id` of its rows.
    pub(super) fn columns(self) -> (Option<Uuid>, Option<Uuid>, Option<Uuid>) {
        match self {
            Self::Site(id) => (Some(id), None, None),
            Self::Server(id) => (None, Some(id), None),
            Self::Tag(id) => (None, None, Some(id)),
        }
    }

    /// Checks `user` may read the owner's rows, or change them with
    /// `modify`: by the roles of the site for a site or a server, by
    /// managing the tag for a tag. 404 for an owner that does not exist.
    pub(super) async fn authorize(
        self,
        db: &mut PgConnection,
        user: &CurrentUser,
        modify: bool,
    ) -> Result<Place, ApiError> {
        let site = match self {
            Self::Tag(id) => {
                let customer = super::tags::reach(db, user, id, modify).await?;
                return Ok(Place {
                    site: None,
                    customer,
                });
            }
            Self::Site(id) => {
                sqlx::query_scalar("SELECT id FROM sites WHERE id = $1")
                    .bind(id)
                    .fetch_optional(&mut *db)
                    .await?
            }
            Self::Server(id) => {
                sqlx::query_scalar("SELECT site_id FROM servers WHERE id = $1")
                    .bind(id)
                    .fetch_optional(&mut *db)
                    .await?
            }
        };
        Ok(Place {
            site: Some(authorize(user, site, modify)?),
            customer: None,
        })
    }
}

async fn list(state: &ApiState, user: &CurrentUser, owner: Owner) -> Result<EntryList, ApiError> {
    let mut conn = state.pool.acquire().await?;
    owner.authorize(&mut conn, user, false).await?;
    let (site_id, server_id, tag_id) = owner.columns();
    // SQL-safe: interpolates only the constant ENTRY_COLUMNS.
    let entries = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTRY_COLUMNS} FROM sensor_configs
         WHERE site_id = $1 OR server_id = $2 OR tag_id = $3 ORDER BY name, instance"
    )))
    .bind(site_id)
    .bind(server_id)
    .bind(tag_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(EntryList { entries })
}

/// `GET /api/tags/{id}/sensor_configs`: the checks a tag brings
/// (ADR-0240), for those who see it.
pub async fn list_tag(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<EntryList>, ApiError> {
    Ok(Json(list(&state, &user, Owner::Tag(parse_id(&id)?)).await?))
}

/// `GET /api/sites/{id}/sensor_configs`.
pub async fn list_site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<EntryList>, ApiError> {
    Ok(Json(
        list(&state, &user, Owner::Site(parse_id(&id)?)).await?,
    ))
}

/// `GET /api/servers/{id}/sensor_configs`.
pub async fn list_server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<EntryList>, ApiError> {
    Ok(Json(
        list(&state, &user, Owner::Server(parse_id(&id)?)).await?,
    ))
}

/// What the audit log keeps of a row. Parameter values are left out:
/// future sensors may take credentials as parameters.
pub(super) fn audit_summary(entry: &Entry) -> Value {
    let param_names: Vec<&String> = entry
        .params
        .as_object()
        .map(|m| m.keys().collect())
        .unwrap_or_default();
    json!({
        "site_id": entry.site_id,
        "server_id": entry.server_id,
        "tag_id": entry.tag_id,
        "kind": entry.kind,
        "name": entry.name,
        "instance": entry.instance,
        "interval_ms": entry.interval_ms,
        "timeout_ms": entry.timeout_ms,
        "enabled": entry.enabled,
        "probe": entry.probe,
        "probe_relay_id": entry.probe_relay_id,
        "param_names": param_names,
        "secret_set": entry.secret_set,
    })
}

async fn record(
    db: &mut PgConnection,
    user: &CurrentUser,
    action: &str,
    entry: &Entry,
    details: Value,
) -> Result<(), sqlx::Error> {
    super::sensors::audit_by(
        db,
        user,
        action,
        ("sensor_config", &entry.id.to_string()),
        details,
    )
    .await
}

/// Maps constraint violations to client errors.
fn write_error(error: sqlx::Error, entry: &ValidEntry) -> ApiError {
    let code = error
        .as_database_error()
        .and_then(|e| e.code())
        .map(|c| c.into_owned());
    match code.as_deref() {
        Some(UNIQUE_VIOLATION) => ApiError::Conflict(format!(
            "sensor `{}` instance `{}` is already configured here",
            entry.name, entry.instance
        )),
        // The owner was deleted meanwhile.
        Some(FOREIGN_KEY_VIOLATION) => ApiError::NotFound,
        Some(CHECK_VIOLATION) => ApiError::Invalid("sensor configuration refused".into()),
        _ => ApiError::Database(error),
    }
}

/// A check plugin's row: the plugin must be a check turned on for the
/// site, or for a tag's customer (everywhere for a global tag) (ADR-0103),
/// and the other params its settings. Disabled rows only remove a sensor,
/// so they pass.
async fn check_plugin(
    db: impl sqlx::PgExecutor<'_>,
    valid: &ValidEntry,
    place: Place,
) -> Result<(), ApiError> {
    if valid.kind != CHECK_KIND || !valid.enabled {
        return Ok(());
    }
    let mut values = sensor_config::params(valid.params.clone());
    let name = values.remove(PLUGIN_PARAM).unwrap_or_default();
    let installed = plugins::usable(db, &name, place.customer, place.site)
        .await?
        .filter(|p| p.manifest.kind == monitorflow_plugin::Kind::Check)
        .ok_or_else(|| {
            ApiError::Invalid(format!(
                "{name} is not a check plugin turned on for this site"
            ))
        })?;
    installed
        .manifest
        .values(&values)
        .map(drop)
        .map_err(|e| ApiError::Invalid(e.to_string()))
}

/// Who runs a row (ADR-0148), resolved and checked against its owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunBy {
    /// `None`: the agent; `central` or `relay`.
    pub probe: Option<&'static str>,
    pub relay: Option<Uuid>,
    /// What the instance of a probe check defaults to: `central` or the
    /// relay's name.
    pub key: String,
    /// The device's address, which its probe checks default to.
    pub address: Option<String>,
}

/// The probe of a device's new check when none is named: the relay of
/// its site that was added first, else the central server.
pub async fn default_probe(
    db: impl sqlx::PgExecutor<'_>,
    site: Uuid,
) -> Result<RunBy, sqlx::Error> {
    let relay: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, peer_id FROM relays WHERE site_id = $1 AND revoked_at IS NULL
         ORDER BY created_at, peer_id LIMIT 1",
    )
    .bind(site)
    .fetch_optional(db)
    .await?;
    Ok(match relay {
        Some((id, peer)) => RunBy {
            probe: Some("relay"),
            relay: Some(id),
            key: peer,
            address: None,
        },
        None => RunBy {
            probe: Some("central"),
            key: monitorflow_probe::CENTRAL.into(),
            ..RunBy::default()
        },
    })
}

/// Who runs a row of `owner` that asks for `wanted`: see
/// [`EntryRequest::probe`].
pub(super) async fn run_by(
    db: &mut PgConnection,
    owner: Owner,
    wanted: Option<&str>,
) -> Result<RunBy, ApiError> {
    let Owner::Server(server) = owner else {
        return match wanted {
            None => Ok(RunBy::default()),
            Some(_) => Err(ApiError::Invalid(
                "`probe` is for a server's own check: the checks of a site or a tag run on agents"
                    .into(),
            )),
        };
    };
    let target: Option<(Uuid, String, Option<String>)> =
        sqlx::query_as("SELECT site_id, kind, address FROM servers WHERE id = $1")
            .bind(server)
            .fetch_optional(&mut *db)
            .await?;
    let (site, kind, address) = target.ok_or(ApiError::NotFound)?;
    let mut by = match wanted {
        None if kind == "device" => default_probe(&mut *db, site).await?,
        None => return Ok(RunBy::default()),
        Some(probe) if probe == monitorflow_probe::CENTRAL => RunBy {
            probe: Some("central"),
            key: probe.into(),
            ..RunBy::default()
        },
        Some(relay) => {
            let id: Option<Uuid> = relay.parse().ok();
            let found: Option<String> = sqlx::query_scalar(
                "SELECT peer_id FROM relays WHERE id = $1 AND site_id = $2 AND revoked_at IS NULL",
            )
            .bind(id)
            .bind(site)
            .fetch_optional(&mut *db)
            .await?;
            let key = found.ok_or_else(|| {
                ApiError::Invalid(
                    "`probe` must be `central` or the ID of a relay of the server's site".into(),
                )
            })?;
            RunBy {
                probe: Some("relay"),
                relay: id,
                key,
                address: None,
            }
        }
    };
    by.address = address;
    Ok(by)
}

/// Whether `valid` may run where `by` says: agents never run probe kinds
/// or UDP, probes only network kinds, and a probe check of a server
/// with an agent names its host. A probe check's instance defaults to
/// the probe.
pub fn check_run_by(valid: &mut ValidEntry, by: &RunBy) -> Result<(), ApiError> {
    let udp = valid.params.get("protocol").and_then(Value::as_str) == Some("udp");
    let probe_only = registry::PROBE_KINDS.contains(&valid.kind.as_str())
        || valid.kind == monitorflow_snmp::KIND
        || valid.kind == monitorflow_snmp::CUSTOM_KIND
        || valid.kind == monitorflow_vmware::KIND
        || valid.kind == monitorflow_apps::KUBERNETES
        || valid.kind == monitorflow_apps::PBS
        || crate::cloud::is_kind(&valid.kind)
        || udp;
    if by.probe.is_none() {
        if probe_only {
            return Err(ApiError::Invalid(format!(
                "a `{}` check runs from the central server or a relay: set `probe`",
                valid.kind
            )));
        }
        return Ok(());
    }
    if !probe_kind(&valid.kind) {
        return Err(ApiError::Invalid(format!(
            "the central server and relays run {} checks, not `{}`",
            PROBE_KINDS_TEXT, valid.kind
        )));
    }
    // SSPI is Windows's: only the Windows agent signs in with an account
    // of the domain (ADR-0183).
    if valid.kind == monitorflow_apps::MSSQL
        && valid.params.get("auth").and_then(Value::as_str) == Some("windows")
    {
        return Err(ApiError::Invalid(
            "a SQL Server check signing in with a Windows account (`auth` `windows`) runs on the server's Windows agent: leave `probe` unset".into(),
        ));
    }
    if crate::cloud::is_kind(&valid.kind) && (by.probe != Some("central") || by.address.is_none()) {
        return Err(ApiError::Invalid(
            "cloud checks are for cloud accounts and run on the central server: add the account as a device (POST /api/devices with `cloud`)".into(),
        ));
    }
    if valid.kind == monitorflow_vmware::KIND && by.address.is_none() {
        return Err(ApiError::Invalid(
            "vCenter checks are for devices: add the vCenter or ESXi host as a device (POST /api/devices)".into(),
        ));
    }
    let snmp = valid.kind == monitorflow_snmp::KIND || valid.kind == monitorflow_snmp::CUSTOM_KIND;
    if snmp && by.address.is_none() {
        return Err(ApiError::Invalid(
            "SNMP checks are for devices: add the address as a device (POST /api/devices)".into(),
        ));
    }
    let website = valid.kind == monitorflow_webcheck::KIND;
    if !website && by.address.is_none() && valid.params.get("host").is_none() {
        return Err(ApiError::Invalid(
            "name the `host` to check: from a probe, the server's own address is not known".into(),
        ));
    }
    if valid.instance.is_empty() {
        valid.instance.clone_from(&by.key);
    }
    Ok(())
}

/// The lookups a custom SNMP check names are built in or its customer's
/// own (ADR-0157).
pub(super) async fn check_lookups(
    tx: &mut PgConnection,
    valid: &ValidEntry,
    site: Option<Uuid>,
) -> Result<(), ApiError> {
    if valid.kind != monitorflow_snmp::CUSTOM_KIND {
        return Ok(());
    }
    let params = crate::sensor_config::params(valid.params.clone());
    let refs = crate::snmp_custom::lookup_refs(&params).map_err(ApiError::Invalid)?;
    let customer: Option<Uuid> = sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1")
        .bind(site)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(customer) = customer else {
        return Err(ApiError::NotFound);
    };
    crate::snmp_custom::check_owned(tx, &refs, customer)
        .await?
        .map_err(ApiError::Invalid)
}

/// Kinds a probe runs.
pub fn probe_kind(kind: &str) -> bool {
    monitorflow_probe::PROBE_RUNS.contains(&kind)
        || kind == monitorflow_webcheck::KIND
        || crate::cloud::is_kind(kind)
}

const PROBE_KINDS_TEXT: &str =
    "`ping`, `port`, `snmp`, `snmp_custom`, `vmware`, `http`, `postgresql`, `mysql`, `mssql`, `redis`, `jmx`, `veeam`, `kubernetes`, `proxmox`, `pbs`, `aws`, `azure` and `gcp`";

async fn create(
    state: &ApiState,
    user: &CurrentUser,
    owner: Owner,
    request: Result<Json<EntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Entry>), ApiError> {
    let request = body(request)?;
    let mut tx = state.pool.begin().await?;
    let place = owner.authorize(&mut tx, user, true).await?;
    let (entry, details) = insert(&mut tx, owner, place, request).await?;
    record(&mut tx, user, "sensor_config.create", &entry, details).await?;
    tx.commit().await?;
    tracing::info!(user = %user.id, entry = %entry.id, name = %entry.name, "sensor config created");
    Ok((StatusCode::CREATED, Json(entry)))
}

/// Adds the row `request` to `owner` at `place` in `tx`, checked as the
/// create routes check it, with its template's alerts when it asks for
/// them. Returns the row and what the audit log keeps of it; the caller
/// records it.
pub(super) async fn insert(
    tx: &mut PgConnection,
    owner: Owner,
    place: Place,
    request: EntryRequest,
) -> Result<(Entry, Value), ApiError> {
    let default_alerts = request.default_alerts;
    let by = run_by(&mut *tx, owner, request.probe.as_deref()).await?;
    let mut valid =
        validate_with_host(request, by.address.as_deref()).map_err(ApiError::Invalid)?;
    check_run_by(&mut valid, &by)?;
    check_plugin(&mut *tx, &valid, place).await?;
    check_lookups(&mut *tx, &valid, place.site).await?;
    // Without its token a Proxmox VE check can only fail, and nothing can
    // propose one: a recommended check is accepted with it (ADR-0233).
    if valid.kind == monitorflow_apps::PROXMOX && !matches!(valid.secret, SecretChange::Set(_)) {
        return Err(ApiError::Invalid(
            "a Proxmox VE check needs `token`: the secret of the read-only token made on the node, \
             which Proxmox shows once"
                .into(),
        ));
    }
    let (site_id, server_id, tag_id) = owner.columns();
    let secret = valid.sealed_secret()?;
    // SQL-safe: interpolates only the constant ENTRY_COLUMNS.
    let entry: Entry = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO sensor_configs
             (site_id, server_id, tag_id, kind, name, instance, interval_ms, timeout_ms, params,
              enabled, probe, probe_relay_id, secret)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         RETURNING {ENTRY_COLUMNS}"
    )))
    .bind(site_id)
    .bind(server_id)
    .bind(tag_id)
    .bind(&valid.kind)
    .bind(&valid.name)
    .bind(&valid.instance)
    .bind(valid.interval_ms)
    .bind(valid.timeout_ms)
    .bind(&valid.params)
    .bind(valid.enabled)
    .bind(by.probe)
    .bind(by.relay)
    .bind(secret)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| write_error(e, &valid))?;
    let mut details = audit_summary(&entry);
    if default_alerts && monitorflow_apps::is_kind(&entry.kind) {
        // The template's alerts, in the same transaction (ADR-0183).
        let added = super::check_templates::add_alerts(
            &mut *tx,
            (site_id, server_id, tag_id),
            &entry.kind,
            &entry.name,
        )
        .await?;
        details["alerts_added"] = json!(added);
    }
    Ok((entry, details))
}

/// `POST /api/sites/{id}/sensor_configs`: 201 with the new [`Entry`].
pub async fn create_site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<EntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Entry>), ApiError> {
    create(&state, &user, Owner::Site(parse_id(&id)?), request).await
}

/// `POST /api/servers/{id}/sensor_configs`: 201 with the new [`Entry`].
pub async fn create_server(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<EntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Entry>), ApiError> {
    create(&state, &user, Owner::Server(parse_id(&id)?), request).await
}

/// `POST /api/tags/{id}/sensor_configs`: 201 with the new [`Entry`], for
/// those who manage the tag (ADR-0240).
pub async fn create_tag(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<EntryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Entry>), ApiError> {
    create(&state, &user, Owner::Tag(parse_id(&id)?), request).await
}

/// Locks the row `id` in `tx` after checking the user may change it;
/// with its owner and where that is.
async fn lock_entry(
    tx: &mut PgConnection,
    user: &CurrentUser,
    id: Uuid,
) -> Result<(Entry, Owner, Place), ApiError> {
    // SQL-safe: interpolates only the constant ENTRY_COLUMNS.
    let entry: Option<Entry> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTRY_COLUMNS} FROM sensor_configs WHERE id = $1 FOR UPDATE"
    )))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(entry) = entry else {
        // As for a row outside the user's sites.
        authorize(user, None, true)?;
        return Err(ApiError::NotFound);
    };
    let owner = Owner::of(entry.server_id, entry.tag_id, entry.site_id);
    let place = owner.authorize(tx, user, true).await?;
    Ok((entry, owner, place))
}

/// `PUT /api/sensor_configs/{id}`: replaces the row; 200 with the
/// updated [`Entry`].
pub async fn update(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<EntryRequest>, JsonRejection>,
) -> Result<Json<Entry>, ApiError> {
    let id = parse_id(&id)?;
    let mut tx = state.pool.begin().await?;
    let (before, owner, place) = lock_entry(&mut tx, &user, id).await?;
    let request = body(request)?;
    let by = run_by(&mut tx, owner, request.probe.as_deref()).await?;
    let mut valid = validate_full(request, by.address.as_deref(), before.secret_set)
        .map_err(ApiError::Invalid)?;
    if valid.secret == SecretChange::Keep && !same_destination(&before.kind, &before.params, &valid)
    {
        return Err(ApiError::Invalid(format!(
            "param `{}` must be given again when the address of the check changes",
            monitorflow_apps::secret_params(&valid.kind)
                .first()
                .unwrap_or(&monitorflow_webcheck::SECRET_PARAM)
        )));
    }
    check_run_by(&mut valid, &by)?;
    check_plugin(&mut *tx, &valid, place).await?;
    check_lookups(&mut tx, &valid, place.site).await?;
    let keep = valid.secret == SecretChange::Keep;
    let secret = valid.sealed_secret()?;
    // SQL-safe: interpolates only the constant ENTRY_COLUMNS.
    let entry: Entry = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE sensor_configs
         SET kind = $2, name = $3, instance = $4, interval_ms = $5, timeout_ms = $6,
             params = $7, enabled = $8, probe = $9, probe_relay_id = $10, updated_at = now(),
             secret = CASE WHEN $11 THEN secret ELSE $12 END
         WHERE id = $1
         RETURNING {ENTRY_COLUMNS}"
    )))
    .bind(id)
    .bind(&valid.kind)
    .bind(&valid.name)
    .bind(&valid.instance)
    .bind(valid.interval_ms)
    .bind(valid.timeout_ms)
    .bind(&valid.params)
    .bind(valid.enabled)
    .bind(by.probe)
    .bind(by.relay)
    .bind(keep)
    .bind(secret)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| write_error(e, &valid))?;
    let details = json!({ "before": audit_summary(&before), "after": audit_summary(&entry) });
    record(&mut tx, &user, "sensor_config.update", &entry, details).await?;
    tx.commit().await?;
    tracing::info!(user = %user.id, entry = %entry.id, "sensor config updated");
    Ok(Json(entry))
}

/// `DELETE /api/sensor_configs/{id}`: 204.
pub async fn delete(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id(&id)?;
    let mut tx = state.pool.begin().await?;
    let (entry, _, _) = lock_entry(&mut tx, &user, id).await?;
    sqlx::query("DELETE FROM sensor_configs WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    record(
        &mut tx,
        &user,
        "sensor_config.delete",
        &entry,
        audit_summary(&entry),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(user = %user.id, entry = %id, "sensor config deleted");
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/servers/{id}/sensors`: the configuration the agent runs, with
/// the origin of each sensor and the drift between applied and current.
pub async fn effective(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<Effective>, ApiError> {
    let server_id = parse_id(&id)?;
    // One snapshot, so the revision matches the rows.
    let mut tx = state.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    type Revisions = (Uuid, i64, Option<i64>, Option<Timestamp>, Option<i32>, bool);
    let server: Option<Revisions> = sqlx::query_as(
        "SELECT s.site_id, si.sensor_revision + s.sensor_revision,
                s.sensor_revision_applied, s.sensor_applied_at, si.check_interval_ms,
                s.kind = 'device'
         FROM servers s JOIN sites si ON si.id = s.site_id
         WHERE s.id = $1",
    )
    .bind(server_id)
    .fetch_optional(&mut *tx)
    .await?;
    let site_id = authorize(&user, server.map(|s| s.0), false)?;
    let (_, revision, applied_revision, applied_at, site_interval, device) =
        server.ok_or(ApiError::NotFound)?;
    let (check_interval_ms, check_interval_origin) = builtin_interval(site_interval);
    let entries = rows_of(&mut tx, site_id, server_id).await?;
    let tags = ServerTags::of(&mut *tx, server_id).await?;
    tx.commit().await?;
    Ok(Json(Effective {
        server_id,
        site_id,
        check_interval_ms,
        check_interval_origin,
        revision,
        applied_revision,
        applied_at,
        in_sync: applied_revision == Some(revision),
        sensors: effective_sensors_of(&entries, check_interval_ms, device, &tags),
    }))
}

/// `GET /api/sites/{id}/sensors`: the built-in defaults overlaid with the
/// site's rows, as a server of the site without rows of its own runs them.
pub async fn effective_site(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<SiteEffective>, ApiError> {
    let id = parse_id(&id)?;
    let site: Option<(Uuid, Option<i32>)> =
        sqlx::query_as("SELECT id, check_interval_ms FROM sites WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    let site_id = authorize(&user, site.map(|s| s.0), false)?;
    let (check_interval_ms, check_interval_origin) = builtin_interval(site.and_then(|s| s.1));
    // SQL-safe: interpolates only the constant ENTRY_COLUMNS.
    let entries: Vec<Entry> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTRY_COLUMNS} FROM sensor_configs WHERE site_id = $1"
    )))
    .bind(site_id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(SiteEffective {
        site_id,
        check_interval_ms,
        check_interval_origin,
        sensors: effective_sensors(&entries, check_interval_ms),
    }))
}

/// `GET /api/tags/{id}/sensors`: the built-in defaults overlaid with the
/// tag's rows (ADR-0240), as a server with only this tag, on a site
/// without rows, runs them.
pub async fn effective_tag(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<TagEffective>, ApiError> {
    let tag_id = parse_id(&id)?;
    let mut conn = state.pool.acquire().await?;
    Owner::Tag(tag_id)
        .authorize(&mut conn, &user, false)
        .await?;
    // SQL-safe: interpolates only the constant ENTRY_COLUMNS.
    let entries: Vec<Entry> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTRY_COLUMNS} FROM sensor_configs WHERE tag_id = $1"
    )))
    .bind(tag_id)
    .fetch_all(&mut *conn)
    .await?;
    let tags = ServerTags::only(&mut *conn, tag_id).await?;
    let (check_interval_ms, _) = builtin_interval(None);
    Ok(Json(TagEffective {
        tag_id,
        check_interval_ms,
        sensors: effective_sensors_of(&entries, check_interval_ms, false, &tags),
    }))
}

/// The sensors `server_id` of `site_id` runs, as
/// `GET /api/servers/{id}/sensors` lists them, for a site whose built-in
/// checks run every `site_interval` milliseconds when set.
pub(super) async fn server_effective(
    pool: &PgPool,
    server_id: Uuid,
    site_id: Uuid,
    site_interval: Option<i32>,
) -> Result<Vec<EffectiveSensor>, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    let entries = rows_of(&mut conn, site_id, server_id).await?;
    let tags = ServerTags::of(&mut *conn, server_id).await?;
    let device: bool = sqlx::query_scalar("SELECT kind = 'device' FROM servers WHERE id = $1")
        .bind(server_id)
        .fetch_optional(pool)
        .await?
        .unwrap_or(false);
    Ok(effective_sensors_of(
        &entries,
        builtin_interval(site_interval).0,
        device,
        &tags,
    ))
}

/// The rows of `server_id` of `site_id`: its own, its site's and its
/// tags'.
async fn rows_of(
    db: &mut PgConnection,
    site_id: Uuid,
    server_id: Uuid,
) -> Result<Vec<Entry>, sqlx::Error> {
    // SQL-safe: interpolates only the constant ENTRY_COLUMNS.
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {ENTRY_COLUMNS} FROM sensor_configs
         WHERE site_id = $1 OR server_id = $2
            OR tag_id IN (SELECT tag_id FROM server_tags WHERE server_id = $2)"
    )))
    .bind(site_id)
    .bind(server_id)
    .fetch_all(&mut *db)
    .await
}

/// Resolves `entries` over the built-in checks every
/// `builtin_interval_ms` with [`sensor_config::resolve`], the function the
/// push uses, then names the row each sensor comes from: the server's
/// row for its key if any, else its strongest tag's, else the site's,
/// else a built-in default.
fn effective_sensors(entries: &[Entry], builtin_interval_ms: u64) -> Vec<EffectiveSensor> {
    effective_sensors_of(entries, builtin_interval_ms, false, &ServerTags::default())
}

/// [`effective_sensors`] of a server, or of a `device`, which runs no
/// agent checks at all; then the probe checks, enabled ones, by name and
/// instance (ADR-0148).
fn effective_sensors_of(
    entries: &[Entry],
    builtin_interval_ms: u64,
    device: bool,
    tags: &ServerTags,
) -> Vec<EffectiveSensor> {
    let mut probe: Vec<EffectiveSensor> = entries
        .iter()
        .filter(|e| e.probe.is_some() && e.enabled)
        .map(|e| EffectiveSensor {
            origin: Origin::Server,
            entry_id: Some(e.id),
            tag: None,
            also_set_by: Vec::new(),
            kind: e.kind.clone(),
            name: e.name.clone(),
            instance: e.instance.clone(),
            interval_ms: u64::try_from(e.interval_ms).unwrap_or(0),
            timeout_ms: e.timeout_ms.map(|t| u64::try_from(t).unwrap_or(0)),
            params: sensor_config::params(e.params.clone()),
            probe: e.probe.clone(),
            probe_relay_id: e.probe_relay_id,
            primary: PrimaryMetric::of(&e.kind),
        })
        .collect();
    probe.sort_by(|a, b| (&a.name, &a.instance).cmp(&(&b.name, &b.instance)));
    if device {
        return probe;
    }
    let entries: Vec<&Entry> = entries.iter().filter(|e| e.probe.is_none()).collect();
    let mut sensors = agent_sensors(&entries, builtin_interval_ms, tags);
    sensors.extend(probe);
    sensors
}

fn agent_sensors(
    entries: &[&Entry],
    builtin_interval_ms: u64,
    tags: &ServerTags,
) -> Vec<EffectiveSensor> {
    let rows = entries
        .iter()
        .map(|e| Row {
            layer: tags.layer(e.server_id.is_some(), e.tag_id),
            spec: Spec {
                kind: e.kind.clone(),
                name: e.name.clone(),
                instance: e.instance.clone(),
                interval_ms: u64::try_from(e.interval_ms).unwrap_or(0),
                timeout_ms: e.timeout_ms.map(|t| u64::try_from(t).unwrap_or(0)),
                params: sensor_config::params(e.params.clone()),
            },
            enabled: e.enabled,
        })
        .collect();
    sensor_config::resolve(rows, builtin_interval_ms)
        .into_iter()
        .map(|spec| {
            let setters: Vec<Setter> = entries
                .iter()
                .filter(|e| e.name == spec.name && e.instance == spec.instance)
                .map(|e| Setter {
                    id: e.id,
                    server: e.server_id.is_some(),
                    tag: e.tag_id,
                })
                .collect();
            let source = tags.source(&setters);
            EffectiveSensor {
                origin: source.origin,
                entry_id: source.entry_id,
                tag: source.tag,
                also_set_by: source.also_set_by,
                primary: PrimaryMetric::of(&spec.kind),
                kind: spec.kind,
                name: spec.name,
                instance: spec.instance,
                interval_ms: spec.interval_ms,
                timeout_ms: spec.timeout_ms,
                params: spec.params,
                probe: None,
                probe_relay_id: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(value: Value) -> Result<ValidEntry, String> {
        validate_entry(serde_json::from_value(value).unwrap())
    }

    #[test]
    fn application_kinds_name_their_primary_metric() {
        let docker = PrimaryMetric::of("docker").unwrap();
        assert_eq!(
            (docker.suffix, docker.per),
            ("container_running", Some("container"))
        );
        assert_eq!(PrimaryMetric::of("mysql").unwrap().per, None);
        assert_eq!(PrimaryMetric::of("cpu"), None);
        let json = serde_json::to_value(PrimaryMetric::of("kubernetes")).unwrap();
        assert_eq!(json, json!({"suffix": "node_ready", "per": "node"}));
    }

    #[test]
    fn valid_entries_get_defaults() {
        let entry = request(json!({"kind": "cpu", "interval_ms": 30_000})).unwrap();
        assert_eq!(entry.name, "cpu");
        assert_eq!(entry.instance, "");
        assert_eq!(entry.timeout_ms, None);
        assert_eq!(entry.params, json!({}));
        assert!(entry.enabled);
        let entry = request(json!({
            "kind": "disk", "name": "disk_data", "instance": "/data", "interval_ms": 10_000,
            "timeout_ms": 5_000, "params": {"mounts_exclude": "/boot"}, "enabled": false,
        }))
        .unwrap();
        assert_eq!(entry.name, "disk_data");
        assert_eq!(entry.timeout_ms, Some(5_000));
        assert!(!entry.enabled);
    }

    #[test]
    fn invalid_entries_say_why() {
        let cases = [
            (
                json!({"kind": "gpu", "interval_ms": 1_000}),
                "unknown sensor kind `gpu`",
            ),
            (
                json!({"kind": "Cpu", "interval_ms": 1_000}),
                "kind: sensor name `Cpu`",
            ),
            (
                json!({"kind": "cpu", "name": "cpu-1", "interval_ms": 1_000}),
                "name: sensor name `cpu-1`",
            ),
            (json!({"kind": "cpu", "interval_ms": 999}), "interval"),
            (
                json!({"kind": "cpu", "interval_ms": 9_999}),
                "interval must be between 10 s and 24 h",
            ),
            (
                json!({"kind": "cpu", "interval_ms": 86_400_001u64}),
                "interval",
            ),
            (
                json!({"kind": "cpu", "interval_ms": 1_000, "timeout_ms": 2_000}),
                "timeout",
            ),
            (
                json!({"kind": "cpu", "interval_ms": 1_000, "timeout_ms": 0}),
                "timeout",
            ),
            (
                json!({"kind": "cpu", "interval_ms": 1_000, "instance": "a\nb"}),
                "instance must be",
            ),
            (
                json!({"kind": "cpu", "interval_ms": 1_000, "params": {"per_cores": true}}),
                "unknown parameter `per_cores`",
            ),
            (
                json!({"kind": "cpu", "interval_ms": 1_000, "params": {"per_core": "maybe"}}),
                "`per_core` must be `true` or `false`",
            ),
            (
                json!({"kind": "cpu", "interval_ms": 1_000, "params": {"per_core": [true]}}),
                "must be a string, a number or a boolean",
            ),
            (
                json!({"kind": "cpu", "interval_ms": 1_000, "params": {"per_core": null}}),
                "must be a string, a number or a boolean",
            ),
            (
                json!({"kind": "disk", "interval_ms": 1_000, "params": {"mounts_exclude": "x".repeat(1025)}}),
                "at most 1024 bytes",
            ),
        ];
        for (body, expected) in cases {
            let error = request(body.clone()).unwrap_err();
            assert!(error.contains(expected), "{body}: {error}");
        }
        let many: Map<String, Value> = (0..33).map(|i| (format!("p{i}"), json!(1))).collect();
        let error = request(json!({"kind": "cpu", "interval_ms": 1_000, "params": many}));
        assert!(error.unwrap_err().contains("at most 32 params"));
    }

    #[test]
    fn intervals_from_10_seconds_to_a_day() {
        for ms in [10_000, 30_000, 60_000, 3_600_000, 86_400_000] {
            assert!(
                request(json!({"kind": "cpu", "interval_ms": ms})).is_ok(),
                "{ms}"
            );
            assert!(check_interval(ms).is_ok());
        }
        for ms in [0, 1_000, 9_999, 86_400_001] {
            assert!(check_interval(ms).is_err(), "{ms}");
        }
        assert_eq!(builtin_interval(None), (60_000, IntervalOrigin::Default));
        assert_eq!(
            builtin_interval(Some(3_600_000)),
            (3_600_000, IntervalOrigin::Site)
        );
    }

    #[test]
    fn requests_refuse_unknown_fields() {
        let parsed = serde_json::from_value::<EntryRequest>(
            json!({"kind": "cpu", "interval_ms": 1_000, "site_id": "x"}),
        );
        assert!(parsed.is_err());
    }

    fn entry(server: bool, name: &str, instance: &str, interval_ms: i64, enabled: bool) -> Entry {
        let owner = Some(Uuid::from_u128(1));
        Entry {
            id: Uuid::new_v4(),
            site_id: owner.filter(|_| !server),
            server_id: owner.filter(|_| server),
            tag_id: None,
            kind: name.into(),
            name: name.into(),
            instance: instance.into(),
            interval_ms,
            timeout_ms: None,
            params: json!({"per_core": false}),
            enabled,
            probe: None,
            probe_relay_id: None,
            secret_set: false,
            created_at: Timestamp::now(),
            updated_at: Timestamp::now(),
        }
    }

    #[test]
    fn effective_sensors_name_their_origin() {
        let entries = [
            entry(false, "cpu", "", 30_000, true),
            entry(true, "cpu", "", 5_000, true),
            entry(false, "memory", "", 10_000, true),
            entry(false, "disk", "", 60_000, false),
            entry(true, "disk", "/data", 60_000, true),
            entry(false, "diskio", "", 60_000, false),
        ];
        let sensors = effective_sensors(&entries, sensor_config::DEFAULT_INTERVAL_MS);
        let view: Vec<_> = sensors
            .iter()
            .map(|s| {
                (
                    s.name.as_str(),
                    s.instance.as_str(),
                    s.origin,
                    s.entry_id,
                    s.interval_ms,
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                ("cpu", "", Origin::Server, Some(entries[1].id), 5_000),
                ("disk", "/data", Origin::Server, Some(entries[4].id), 60_000),
                ("memory", "", Origin::Site, Some(entries[2].id), 10_000),
                ("net", "", Origin::Default, None, 60_000),
            ]
        );
        assert_eq!(sensors[0].params["per_core"], "false");
        let defaults = effective_sensors(&[], 300_000);
        assert!(defaults.iter().all(|s| s.origin == Origin::Default
            && s.entry_id.is_none()
            && s.interval_ms == 300_000));
        assert_eq!(defaults.len(), 5);
    }

    #[test]
    fn tag_checks_come_between_the_site_and_the_server() {
        let (linux, databases) = (Uuid::from_u128(10), Uuid::from_u128(11));
        let tags = ServerTags::new(vec![
            (linux, 0, "linux".into()),
            (databases, 10, "databases".into()),
        ]);
        let of_tag = |tag, name, interval_ms| Entry {
            site_id: None,
            tag_id: Some(tag),
            ..entry(false, name, "", interval_ms, true)
        };
        let entries = [
            entry(false, "cpu", "", 30_000, true),
            of_tag(linux, "cpu", 20_000),
            of_tag(databases, "cpu", 10_000),
            of_tag(linux, "memory", 15_000),
            entry(true, "memory", "", 5_000, true),
        ];
        let sensors = effective_sensors_of(&entries, 60_000, false, &tags);
        let of = |name: &str| sensors.iter().find(|s| s.name == name).unwrap();
        let names = |tags: &[TagRef]| tags.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        let cpu = of("cpu");
        assert_eq!(
            (cpu.origin, cpu.entry_id, cpu.interval_ms),
            (Origin::Tag, Some(entries[2].id), 10_000)
        );
        assert_eq!(cpu.tag.as_ref().map(|t| t.name.as_str()), Some("databases"));
        assert_eq!(names(&cpu.also_set_by), ["linux"]);
        let memory = of("memory");
        assert_eq!(
            (memory.origin, memory.entry_id, memory.interval_ms),
            (Origin::Server, Some(entries[4].id), 5_000)
        );
        assert!(memory.tag.is_none());
        assert_eq!(names(&memory.also_set_by), ["linux"]);
        // A device gets no agent check, from a tag or else.
        assert!(effective_sensors_of(&entries, 60_000, true, &tags).is_empty());
    }
}
