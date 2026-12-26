//! Accepting check recommendations of a server in one call (ADR-0230).
//! The server computes again what it recommends and takes only that,
//! with the changes a person made to each proposed check, then adds the
//! checks and their alerts in one transaction. [`add_checks`] is the
//! part that adds them, for anything else a person accepts checks from.

use std::collections::BTreeSet;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_apps::templates::metric_name;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::PgConnection;
use uuid::Uuid;

use super::access::authorize;
use super::audit;
use super::auth::CurrentUser;
use super::recommendations::compute;
use super::sensors::{self, body, parse_id, site_of_server, Owner, Place};
use super::thresholds;
use super::{ApiError, ApiState};
use crate::recommend::{ProposedAlert, Recommendation};
use crate::sensor_config;

/// Most recommendations accepted in one call.
pub const MAX_ACCEPTED: usize = 64;

/// Body of `POST /api/servers/{id}/recommendations/accept`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AcceptRecommendations)]
pub struct AcceptRequest {
    /// The recommendations to accept, each once: 1 to 64.
    pub accept: Vec<Accepted>,
}

/// A recommendation to accept, by its key, with what a person changed
/// in its proposed checks.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AcceptedRecommendation)]
pub struct Accepted {
    /// The recommendation's `key`, as `GET /api/servers/{id}/recommendations`
    /// lists it.
    pub key: String,
    /// Changes to some of its checks; the others are added as proposed.
    #[serde(default)]
    pub changes: Vec<CheckChange>,
}

/// What a person changed in one proposed check.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = RecommendedCheckChange)]
pub struct CheckChange {
    /// The proposed check as listed: which one this changes.
    pub check: ProposedRef,
    /// Replace the proposed parameters, checked as for any check of the
    /// kind; the kind stays.
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub params: Option<Map<String, Value>>,
    /// How often it runs, in milliseconds: 10000 to 86400000. By default,
    /// the proposed interval, or the site's interval of built-in checks.
    #[serde(default)]
    pub interval_ms: Option<u64>,
    /// New levels for some of its proposed alerts; the others are added
    /// as proposed.
    #[serde(default)]
    pub alerts: Vec<AlertChange>,
}

/// A proposed check as `GET /api/servers/{id}/recommendations` lists it,
/// named by its `kind` and `params`; its other fields are ignored.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = RecommendedCheckRef)]
pub struct ProposedRef {
    pub kind: String,
    #[schema(value_type = Object)]
    pub params: Map<String, Value>,
}

/// New levels for a proposed alert, in its metric's unit. Both `null`:
/// the alert is not added.
#[derive(Debug, Clone, PartialEq, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = RecommendedAlertChange)]
pub struct AlertChange {
    /// The alert's `metric` as listed: `active`, `up`.
    pub metric: String,
    #[serde(default)]
    pub warning: Option<f64>,
    #[serde(default)]
    pub critical: Option<f64>,
}

/// Body of the answer: what was added.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = AcceptedChecks)]
pub struct AcceptResult {
    pub added: Vec<AddedView>,
}

/// A check added from a recommendation, with its alerts.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = AddedCheck)]
pub struct AddedView {
    /// The recommendation it comes from.
    pub key: String,
    pub check: sensors::Entry,
    /// The server's own thresholds on its metrics.
    pub alerts: Vec<thresholds::Entry>,
}

/// A check to add to a server, with its alerts: each a threshold on one
/// of its metrics by suffix, left out when it has no level.
#[derive(Debug, Clone, PartialEq)]
pub struct NewCheck {
    pub kind: String,
    pub params: Map<String, Value>,
    pub interval_ms: u64,
    pub alerts: Vec<ProposedAlert>,
}

/// A check [`add_checks`] added.
#[derive(Debug)]
pub struct Added {
    pub check: sensors::Entry,
    pub alerts: Vec<thresholds::Entry>,
    /// What the audit log keeps of them.
    pub details: Value,
}

/// Lowercase letters, digits and `_` of the last part of `text`, without
/// a known file extension: `postgresql@16-main.service` gives
/// `postgresql_16_main`.
fn slug(text: &str) -> String {
    let last = text.rsplit(['/', '\\']).next().unwrap_or_default();
    let lower = last.to_lowercase();
    let stem = [".service", ".log", ".sh", ".ps1"]
        .iter()
        .find_map(|ext| lower.strip_suffix(ext))
        .unwrap_or(&lower);
    let mut out = String::new();
    for c in stem.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_owned()
}

fn text(params: &Map<String, Value>, key: &str) -> String {
    match params.get(key) {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

const LOCAL_HOSTS: &[&str] = &["127.0.0.1", "localhost", "::1", "[::1]"];

/// The name of a new check, as Add a check names it:
/// `service_postgresql_16_main`, `port_5432`, the kind for another kind
/// (`redis`). A port of another host gets the host too
/// (`port_2049_nas_example_com`), so that two shares of two file servers
/// do not take the same name.
fn check_name(kind: &str, params: &Map<String, Value>) -> String {
    let udp = text(params, "protocol") == "udp";
    let (prefix, from) = match kind {
        "systemd" => ("service", "units"),
        "windows_service" => ("service", "services"),
        "port" if udp => ("udp", "port"),
        "port" => ("port", "port"),
        other => (other, ""),
    };
    let mut parts = vec![slug(&text(params, from))];
    let host = text(params, "host");
    if kind == "port" && !host.is_empty() && !LOCAL_HOSTS.contains(&host.as_str()) {
        parts.push(slug(&host));
    }
    let mut name = prefix.to_owned();
    for part in parts.into_iter().filter(|p| !p.is_empty()) {
        name.push('_');
        name.push_str(&part);
    }
    name.truncate(monitorflow_sensors::validate::MAX_NAME_LEN);
    name.trim_end_matches('_').to_owned()
}

/// Adds `checks` to `server` of `site` in `tx`, each checked as `POST
/// /api/servers/{id}/sensor_configs` checks it, run by the server's
/// agent, with its alerts as the server's own thresholds: a row it has
/// on that metric for every instance is replaced, as Add a check does.
/// Refuses a name the server or its site has already, which the new row
/// would replace. Not audited: the caller records what the person did.
pub async fn add_checks(
    tx: &mut PgConnection,
    server: Uuid,
    site: Uuid,
    checks: Vec<NewCheck>,
) -> Result<Vec<Added>, ApiError> {
    let named = checks
        .into_iter()
        .map(|check| (check_name(&check.kind, &check.params), check))
        .collect();
    add_named_checks(tx, server, site, named).await
}

/// [`add_checks`], each check under the name given with it, for checks
/// named before a person accepts them.
pub async fn add_named_checks(
    tx: &mut PgConnection,
    server: Uuid,
    site: Uuid,
    checks: Vec<(String, NewCheck)>,
) -> Result<Vec<Added>, ApiError> {
    let mut names = BTreeSet::new();
    let mut out = Vec::with_capacity(checks.len());
    for (name, check) in checks {
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sensor_configs
                            WHERE (site_id = $1 OR server_id = $2) AND name = $3 AND instance = '')",
        )
        .bind(site)
        .bind(server)
        .bind(&name)
        .fetch_one(&mut *tx)
        .await?;
        if taken || !names.insert(name.clone()) {
            return Err(ApiError::Conflict(format!(
                "a check named `{name}` exists already on this server or its site"
            )));
        }
        let request = sensors::EntryRequest {
            kind: check.kind,
            name: Some(name),
            instance: String::new(),
            interval_ms: check.interval_ms,
            timeout_ms: None,
            params: check.params,
            enabled: true,
            probe: None,
            default_alerts: false,
        };
        let (entry, mut details) = sensors::insert(
            &mut *tx,
            Owner::Server(server),
            Place {
                site: Some(site),
                customer: None,
            },
            request,
        )
        .await?;
        details["id"] = json!(entry.id);
        let mut alerts = Vec::new();
        let mut alert_details = Vec::new();
        for proposed in &check.alerts {
            if proposed.warning.is_none() && proposed.critical.is_none() {
                continue;
            }
            let row = alert(&mut *tx, server, &entry.name, proposed).await?;
            let mut summary = thresholds::audit_summary(&row);
            summary["id"] = json!(row.id);
            alert_details.push(summary);
            alerts.push(row);
        }
        out.push(Added {
            details: json!({ "check": details, "alerts": alert_details }),
            check: entry,
            alerts,
        });
    }
    Ok(out)
}

/// Writes the server's own alert `proposed` on the check `name`.
async fn alert(
    tx: &mut PgConnection,
    server: Uuid,
    name: &str,
    proposed: &ProposedAlert,
) -> Result<thresholds::Entry, ApiError> {
    let request = thresholds::EntryRequest {
        metric: metric_name(name, &proposed.metric),
        comparison: Some(proposed.comparison.clone()),
        warning: proposed.warning,
        critical: proposed.critical,
        duration_s: proposed.duration_s,
        ..thresholds::EntryRequest::default()
    };
    let valid = thresholds::validate_entry(request).map_err(ApiError::Invalid)?;
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM thresholds
         WHERE server_id = $1 AND metric = $2 AND instance IS NULL AND kind = 'value'
         FOR UPDATE",
    )
    .bind(server)
    .bind(&valid.metric)
    .fetch_optional(&mut *tx)
    .await?;
    match existing {
        Some(id) => thresholds::replace(tx, id, &valid).await,
        None => thresholds::insert(tx, Owner::Server(server), &valid).await,
    }
}

/// Refuses a request that names nothing, too much, or a recommendation,
/// a check or an alert twice.
fn check_request(accept: &[Accepted]) -> Result<(), ApiError> {
    if accept.is_empty() || accept.len() > MAX_ACCEPTED {
        return Err(ApiError::Invalid(format!(
            "`accept` names 1 to {MAX_ACCEPTED} recommendations"
        )));
    }
    let mut keys = BTreeSet::new();
    for item in accept {
        if !keys.insert(item.key.as_str()) {
            return Err(ApiError::Invalid(format!(
                "recommendation `{}` is named twice",
                item.key
            )));
        }
        let mut checks = Vec::new();
        for change in &item.changes {
            let check = proposed_value(&change.check.kind, &change.check.params);
            if checks.contains(&check) {
                return Err(ApiError::Invalid(format!(
                    "a check of recommendation `{}` is changed twice",
                    item.key
                )));
            }
            checks.push(check);
            let mut metrics = BTreeSet::new();
            if let Some(alert) = change.alerts.iter().find(|a| !metrics.insert(&a.metric)) {
                return Err(ApiError::Invalid(format!(
                    "alert `{}` of a check of recommendation `{}` is changed twice",
                    alert.metric, item.key
                )));
            }
        }
    }
    Ok(())
}

/// A proposed check as JSON, to compare what a request names with what
/// the server proposes, whatever the order of its parameters.
fn proposed_value(kind: &str, params: &Map<String, Value>) -> Value {
    json!({ "kind": kind, "params": params })
}

/// The checks to add for `accept`, taken from what the server recommends
/// now (`current`) with the person's changes; a check without its own
/// interval runs every `interval_ms`. A key it does not recommend now,
/// or a change to a check or an alert it does not propose, is a
/// conflict: what the person saw is no longer what the server proposes.
fn plan(
    accept: Vec<Accepted>,
    current: &[Recommendation],
    interval_ms: u64,
) -> Result<Vec<(String, Vec<NewCheck>)>, ApiError> {
    let mut out = Vec::with_capacity(accept.len());
    for Accepted { key, mut changes } in accept {
        let recommendation = current.iter().find(|r| r.key == key).ok_or_else(|| {
            ApiError::Conflict(format!(
                "`{key}` is not recommended now: what it proposed is checked already, \
                 or the agent no longer sees it"
            ))
        })?;
        let mut checks = Vec::with_capacity(recommendation.checks.len());
        for proposed in &recommendation.checks {
            let params: Map<String, Value> = proposed
                .params
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect();
            let wanted = proposed_value(&proposed.kind, &params);
            let change = changes
                .iter()
                .position(|c| proposed_value(&c.check.kind, &c.check.params) == wanted)
                .map(|i| changes.swap_remove(i));
            let mut check = NewCheck {
                kind: proposed.kind.clone(),
                params,
                interval_ms: proposed.interval_ms.unwrap_or(interval_ms),
                alerts: proposed.alerts.clone(),
            };
            if let Some(change) = change {
                if let Some(params) = change.params {
                    check.params = params;
                }
                if let Some(ms) = change.interval_ms {
                    check.interval_ms = ms;
                }
                for levels in change.alerts {
                    let alert = check
                        .alerts
                        .iter_mut()
                        .find(|a| a.metric == levels.metric)
                        .ok_or_else(|| {
                            ApiError::Conflict(format!(
                                "the `{}` check of `{key}` proposes no alert on `{}`",
                                check.kind, levels.metric
                            ))
                        })?;
                    alert.warning = levels.warning;
                    alert.critical = levels.critical;
                }
            }
            // A password or token the rule cannot know: the person gives
            // it, or the check would fail at once.
            if let Some(asked) = proposed.asks.iter().find(|asked| {
                check
                    .params
                    .get(asked.as_str())
                    .is_none_or(|v| v.as_str().is_some_and(|s| s.trim().is_empty()))
            }) {
                return Err(ApiError::Invalid(format!(
                    "the `{}` check of `{key}` needs `{asked}`: give it in the change's `params`",
                    check.kind
                )));
            }
            checks.push(check);
        }
        if let Some(change) = changes.first() {
            return Err(ApiError::Conflict(format!(
                "`{key}` no longer proposes the `{}` check {}",
                change.check.kind,
                Value::Object(change.check.params.clone())
            )));
        }
        out.push((key, checks));
    }
    Ok(out)
}

/// `POST /api/servers/{id}/recommendations/accept`: adds the checks of
/// the recommendations named, with their alerts, in one transaction; 201
/// with what was added.
pub async fn accept(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<AcceptRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<AcceptResult>), ApiError> {
    let server = parse_id(&id)?;
    let site = authorize(&user, site_of_server(&state.pool, server).await?, true)?;
    let AcceptRequest { accept } = body(request)?;
    check_request(&accept)?;
    let site_interval: Option<i32> =
        sqlx::query_scalar("SELECT check_interval_ms FROM sites WHERE id = $1")
            .bind(site)
            .fetch_optional(&state.pool)
            .await?
            .flatten();
    let interval_ms = sensor_config::site_interval(site_interval.map(i64::from));
    // Only what the server recommends now, never a proposal from the request.
    let (_, current) = compute(&state.pool, server, site).await?;
    let plan = plan(accept, &current, interval_ms)?;

    let mut tx = state.pool.begin().await?;
    let mut added = Vec::new();
    for (key, checks) in plan {
        let made = add_checks(&mut tx, server, site, checks).await?;
        let details: Vec<&Value> = made.iter().map(|a| &a.details).collect();
        audit::by_user(
            &mut *tx,
            user.id,
            "check_recommendation.accept",
            Some(("server", &server.to_string())),
            json!({ "key": key, "checks": details }),
        )
        .await?;
        added.extend(made.into_iter().map(|a| AddedView {
            key: key.clone(),
            check: a.check,
            alerts: a.alerts,
        }));
    }
    tx.commit().await?;
    // The checks are added whatever happens to their links (ADR-0249); the
    // agent's next report sets them otherwise.
    if let Err(error) = crate::dependencies::links::refresh(&state.pool, server).await {
        tracing::warn!(server = %server, %error, "could not link the new checks");
    }
    tracing::info!(user = %user.id, server = %server, checks = added.len(), "check recommendations accepted");
    Ok((StatusCode::CREATED, Json(AcceptResult { added })))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::recommend::Proposed;

    fn params(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn down(metric: &str) -> ProposedAlert {
        ProposedAlert {
            metric: metric.into(),
            comparison: "<".into(),
            warning: None,
            critical: Some(1.0),
            duration_s: 60,
        }
    }

    fn proposed(kind: &str, pairs: &[(&str, &str)], metric: &str) -> Proposed {
        Proposed {
            kind: kind.into(),
            params: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<BTreeMap<_, _>>(),
            interval_ms: None,
            alerts: vec![down(metric)],
            asks: Vec::new(),
        }
    }

    fn postgres() -> Recommendation {
        Recommendation {
            key: "postgresql".into(),
            title: "PostgreSQL is running".into(),
            name: None,
            evidence: Vec::new(),
            checks: vec![
                proposed(
                    "systemd",
                    &[("units", "postgresql@16-main.service")],
                    "active",
                ),
                proposed("port", &[("host", "127.0.0.1"), ("port", "5432")], "up"),
            ],
            note: None,
        }
    }

    fn accepted(key: &str, changes: Vec<CheckChange>) -> Accepted {
        Accepted {
            key: key.into(),
            changes,
        }
    }

    fn port_change(port: &str, metric: &str) -> CheckChange {
        CheckChange {
            check: ProposedRef {
                kind: "port".into(),
                params: params(json!({ "host": "127.0.0.1", "port": port })),
            },
            params: Some(params(json!({ "port": "5433", "host": "127.0.0.1" }))),
            interval_ms: Some(300_000),
            alerts: vec![AlertChange {
                metric: metric.into(),
                warning: Some(1.0),
                critical: None,
            }],
        }
    }

    #[test]
    fn names_follow_the_add_form() {
        let name = |kind, p| check_name(kind, &params(p));
        assert_eq!(
            name("systemd", json!({ "units": "postgresql@16-main.service" })),
            "service_postgresql_16_main"
        );
        assert_eq!(name("systemd", json!({ "units": "sshd" })), "service_sshd");
        assert_eq!(
            name("windows_service", json!({ "services": "W3SVC" })),
            "service_w3svc"
        );
        assert_eq!(
            name("port", json!({ "port": "5432", "host": "127.0.0.1" })),
            "port_5432"
        );
        assert_eq!(
            name("port", json!({ "port": 443, "host": "localhost" })),
            "port_443"
        );
        assert_eq!(
            name("port", json!({ "port": "53", "protocol": "udp" })),
            "udp_53"
        );
        assert_eq!(
            name("port", json!({ "port": "2049", "host": "nas.example.com" })),
            "port_2049_nas_example_com"
        );
        assert_eq!(name("redis", json!({ "host": "127.0.0.1" })), "redis");
        let long = "a".repeat(100);
        let named = name("systemd", json!({ "units": long }));
        assert_eq!(named.len(), monitorflow_sensors::validate::MAX_NAME_LEN);
        assert_eq!(name("systemd", json!({ "units": "../--" })), "service");
    }

    #[test]
    fn takes_the_proposals_as_they_are_by_default() {
        let mut current = postgres();
        current.checks[1].interval_ms = Some(30_000);
        let plan = plan(vec![accepted("postgresql", Vec::new())], &[current], 60_000).unwrap();
        assert_eq!(plan.len(), 1);
        let (key, checks) = &plan[0];
        assert_eq!(key, "postgresql");
        assert_eq!(
            checks,
            &[
                NewCheck {
                    kind: "systemd".into(),
                    params: params(json!({ "units": "postgresql@16-main.service" })),
                    interval_ms: 60_000,
                    alerts: vec![down("active")],
                },
                NewCheck {
                    kind: "port".into(),
                    params: params(json!({ "port": "5432", "host": "127.0.0.1" })),
                    interval_ms: 30_000,
                    alerts: vec![down("up")],
                },
            ]
        );
    }

    #[test]
    fn a_check_that_asks_needs_what_it_asks() {
        let mut current = postgres();
        current.checks[1] = Proposed {
            asks: vec!["password".into()],
            ..proposed("postgresql", &[("host", "127.0.0.1")], "up")
        };
        let error = plan(
            vec![accepted("postgresql", Vec::new())],
            &[current.clone()],
            60_000,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("the `postgresql` check of `postgresql` needs `password`"),
            "{error}"
        );
        let with = |password: &str| CheckChange {
            check: ProposedRef {
                kind: "postgresql".into(),
                params: params(json!({ "host": "127.0.0.1" })),
            },
            params: Some(params(json!({ "host": "127.0.0.1", "password": password }))),
            interval_ms: None,
            alerts: Vec::new(),
        };
        assert!(plan(
            vec![accepted("postgresql", vec![with(" ")])],
            &[current.clone()],
            60_000
        )
        .is_err());
        let plan = plan(
            vec![accepted("postgresql", vec![with("secret")])],
            &[current],
            60_000,
        )
        .unwrap();
        assert_eq!(plan[0].1[1].params["password"], "secret");
    }

    #[test]
    fn applies_a_change_to_the_check_it_names() {
        let plan = plan(
            vec![accepted("postgresql", vec![port_change("5432", "up")])],
            &[postgres()],
            60_000,
        )
        .unwrap();
        let checks = &plan[0].1;
        assert_eq!(checks[0].interval_ms, 60_000);
        assert_eq!(
            checks[1],
            NewCheck {
                kind: "port".into(),
                params: params(json!({ "port": "5433", "host": "127.0.0.1" })),
                interval_ms: 300_000,
                alerts: vec![ProposedAlert {
                    warning: Some(1.0),
                    critical: None,
                    ..down("up")
                }],
            }
        );
    }

    #[test]
    fn refuses_what_the_server_does_not_propose_now() {
        let conflict = |accept| match plan(accept, &[postgres()], 60_000) {
            Err(ApiError::Conflict(message)) => message,
            other => panic!("{other:?}"),
        };
        assert!(conflict(vec![accepted("redis", Vec::new())])
            .contains("`redis` is not recommended now"));
        // A change to a check the recommendation no longer proposes.
        assert!(conflict(vec![accepted(
            "postgresql",
            vec![port_change("6432", "up")]
        )])
        .contains("no longer proposes the `port` check"));
        // Or to an alert it does not propose.
        assert!(conflict(vec![accepted(
            "postgresql",
            vec![port_change("5432", "latency")]
        )])
        .contains("proposes no alert on `latency`"));
    }

    #[test]
    fn refuses_requests_naming_nothing_or_twice() {
        let invalid = |accept: Vec<Accepted>| match check_request(&accept) {
            Err(ApiError::Invalid(message)) => message,
            other => panic!("{other:?}"),
        };
        assert!(invalid(Vec::new()).contains("1 to 64"));
        assert!(invalid(
            (0..65)
                .map(|i| accepted(&format!("k{i}"), Vec::new()))
                .collect()
        )
        .contains("1 to 64"));
        assert!(invalid(vec![
            accepted("redis", Vec::new()),
            accepted("redis", Vec::new())
        ])
        .contains("named twice"));
        assert!(invalid(vec![accepted(
            "postgresql",
            vec![port_change("5432", "up"), port_change("5432", "up")]
        )])
        .contains("changed twice"));
        let mut twice = port_change("5432", "up");
        twice.alerts.push(twice.alerts[0].clone());
        assert!(invalid(vec![accepted("postgresql", vec![twice])]).contains("alert `up`"));
        assert!(check_request(&[accepted("postgresql", vec![port_change("5432", "up")])]).is_ok());
    }

    #[test]
    fn a_request_reads_as_documented() {
        let request: AcceptRequest = serde_json::from_value(json!({
            "accept": [
                { "key": "postgresql" },
                { "key": "share:/mnt/backup", "changes": [{
                    // The check as listed, its interval and alerts included.
                    "check": { "kind": "port", "params": { "port": "2049", "host": "nas.example.com" },
                               "interval_ms": null, "alerts": [] },
                    "interval_ms": 300000,
                    "alerts": [{ "metric": "up", "warning": null, "critical": null }],
                }] },
            ]
        }))
        .unwrap();
        assert_eq!(request.accept.len(), 2);
        let change = &request.accept[1].changes[0];
        assert_eq!(
            change.alerts,
            [AlertChange {
                metric: "up".into(),
                warning: None,
                critical: None
            }]
        );
        assert!(change.params.is_none());
        assert!(serde_json::from_value::<AcceptRequest>(
            json!({ "accept": [{ "key": "x", "checks": [] }] })
        )
        .is_err());
    }
}
