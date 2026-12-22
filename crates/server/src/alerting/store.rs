//! Thresholds, incidents and alert states in PostgreSQL (ADR-0017).

use std::collections::{HashMap, HashSet};

use monitorflow_common::time::Timestamp;
use monitorflow_common::tls::PeerRole;
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use std::collections::BTreeMap;

use super::offline::OFFLINE_METRIC;
use super::rules::{resolve, Condition, Kind, Row, Rule, Rules};
use super::state::{SeriesState, Transition};
use super::summary::{needs, Need};
use super::Severity;
use crate::api::metrics::Target;
use crate::dependencies::{self, store::Streams, Holds};
use crate::grpc::Registry;
use crate::ingest::validate::METRIC_PREFIX;
use crate::sensor_config::{Layer, SensorConfigStore, Spec};

/// One series under one kind of rule: server row, full metric name,
/// instance (`''` for none) and the rule's kind (ADR-0153).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SeriesKey {
    pub server_id: Uuid,
    pub metric: String,
    pub instance: String,
    pub kind: Kind,
}

impl SeriesKey {
    /// The `value` rule's key of a series, as before ADR-0153.
    pub fn value(server_id: Uuid, metric: impl Into<String>, instance: impl Into<String>) -> Self {
        Self {
            server_id,
            metric: metric.into(),
            instance: instance.into(),
            kind: Kind::Value,
        }
    }

    /// The series an incident row is about: `None` for an offline
    /// incident (ADR-0072), which no threshold judges, a relay's included,
    /// and for a kind this version cannot read.
    pub fn of_incident(
        server_id: Option<Uuid>,
        metric: &str,
        instance: &str,
        kind: &str,
    ) -> Option<Self> {
        if metric == OFFLINE_METRIC {
            return None;
        }
        Some(Self {
            server_id: server_id?,
            metric: metric.to_owned(),
            instance: instance.to_owned(),
            kind: kind.parse().ok()?,
        })
    }
}

/// The effective thresholds of one server, and how often its checks run.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerRules {
    pub server_id: Uuid,
    /// The agent ID and site name, as series are labelled (ADR-0013).
    pub peer: String,
    pub site: String,
    /// Threshold and sensor revisions together: either moving reloads.
    pub revision: u64,
    pub rules: Rules,
    pub intervals: CheckIntervals,
    /// What richer rules keep of each metric (ADR-0153).
    pub needs: BTreeMap<String, Need>,
}

impl ServerRules {
    /// The labels of the server's series, for history queries.
    pub fn target(&self) -> Target {
        Target {
            peer: self.peer.clone(),
            site: self.site.clone(),
        }
    }
}

/// The collection interval of each check of a server, by sensor name; the
/// longest of its instances.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckIntervals(std::collections::BTreeMap<String, u64>);

impl CheckIntervals {
    pub fn new(sensors: &[Spec]) -> Self {
        let mut intervals = std::collections::BTreeMap::new();
        for spec in sensors {
            let interval = intervals.entry(spec.name.clone()).or_insert(0);
            *interval = spec.interval_ms.max(*interval);
        }
        Self(intervals)
    }

    /// The interval of the check that writes `metric`, in milliseconds:
    /// the sensor with the longest name that prefixes it
    /// (`monitorflow_disk_data_used_ratio` comes from `disk_data`, not
    /// `disk`), as the web interface matches them.
    pub fn of(&self, metric: &str) -> Option<u64> {
        let short = metric.strip_prefix(METRIC_PREFIX)?;
        self.0
            .iter()
            .filter(|(name, _)| {
                short
                    .strip_prefix(name.as_str())
                    .is_some_and(|rest| rest.starts_with('_'))
            })
            .max_by_key(|(name, _)| name.len())
            .map(|(_, interval)| *interval)
    }
}

/// A series that was pending or firing when the engine stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub key: SeriesKey,
    pub state: SeriesState,
    /// The open incident and its peak value.
    pub incident: Option<(Uuid, f64)>,
}

/// What one evaluated sample changes in the database.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IncidentStep<'a> {
    None,
    /// Opens an incident, or adopts the open one of the series.
    Open {
        severity: Severity,
        rule: &'a Rule,
    },
    /// Records the value, and the severity when it changed.
    Update {
        id: Uuid,
        severity: Severity,
        peak: f64,
    },
    Resolve {
        id: Uuid,
    },
}

/// What [`AlertStore::apply`] did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Applied {
    /// Written; after an [`IncidentStep::Open`], the open incident's ID
    /// and peak.
    Written(Option<(Uuid, f64)>),
    /// The incident of an [`IncidentStep::Update`] is not open any more:
    /// resolved by hand (ADR-0225) or by another server instance. Nothing
    /// was written; the series starts again from OK.
    Gone,
}

impl Applied {
    /// The open incident's ID and peak after an [`IncidentStep::Open`].
    pub fn opened(self) -> Option<(Uuid, f64)> {
        match self {
            Self::Written(opened) => opened,
            Self::Gone => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Step<'a> {
    pub key: &'a SeriesKey,
    /// Sample time, Unix milliseconds, or the server clock without a
    /// sample.
    pub at: i64,
    /// `None` when no sample caused the step; the incident keeps its last
    /// value.
    pub value: Option<f64>,
    pub incident: IncidentStep<'a>,
    /// Recorded in `incident_events` when set.
    pub transition: Option<Transition>,
    /// Why, in the event's details, when not a sample crossing a threshold.
    pub reason: Option<&'static str>,
    /// Written to `alert_states` when set; an OK state deletes the row.
    pub state: Option<&'a SeriesState>,
}

/// One line of [`AlertStore::load_rules`]: the server, and one of the
/// threshold rows of its site, its tags or itself when it has any.
#[derive(sqlx::FromRow)]
struct RuleLine {
    id: Uuid,
    revision: i64,
    site: String,
    server_row: Option<bool>,
    tag_id: Option<Uuid>,
    tag_priority: Option<i16>,
    tag_name: Option<String>,
    metric: Option<String>,
    instance: Option<String>,
    comparison: Option<String>,
    warning: Option<f64>,
    critical: Option<f64>,
    duration_s: Option<i32>,
    hysteresis: Option<f64>,
    enabled: Option<bool>,
    kind: Option<String>,
    function: Option<String>,
    window_s: Option<i32>,
    offset_s: Option<i32>,
    target: Option<f64>,
    conditions: Option<serde_json::Value>,
}

impl RuleLine {
    /// The row, or `None` without one or for one this version cannot read;
    /// a tag's ranked with `ranks`.
    fn row(self, ranks: &HashMap<Uuid, u32>) -> Option<Row> {
        let seconds = |v: Option<i32>| v.and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
        let conditions: Vec<Condition> = match self.conditions {
            Some(value) => serde_json::from_value(value).ok()?,
            None => Vec::new(),
        };
        Some(Row {
            layer: Layer::of(self.server_row?, self.tag_id, ranks),
            rule: Rule {
                metric: self.metric?,
                instance: self.instance,
                kind: self.kind?.parse().ok()?,
                comparison: self.comparison?.parse().ok()?,
                warning: self.warning,
                critical: self.critical,
                duration_s: seconds(self.duration_s),
                hysteresis: self.hysteresis?,
                function: match self.function {
                    Some(f) => Some(f.parse().ok()?),
                    None => None,
                },
                window_s: seconds(self.window_s),
                offset_s: seconds(self.offset_s),
                target: self.target,
                conditions,
            },
            enabled: self.enabled?,
        })
    }
}

/// The threshold rows of servers, of their sites, their tags and
/// themselves, one line per row and one without a row for a server that
/// has none; the caller adds which servers. A tag's thresholds apply to
/// devices too (ADR-0240).
const RULE_LINES: &str = "SELECT s.id, si.threshold_revision + s.threshold_revision
                          + si.sensor_revision + s.sensor_revision AS revision,
                    si.name AS site, t.server_id IS NOT NULL AS server_row, t.tag_id,
                    tg.priority AS tag_priority, tg.name AS tag_name, t.metric, t.instance,
                    t.comparison, t.warning, t.critical, t.duration_s, t.hysteresis, t.enabled,
                    t.kind, t.function, t.window_s, t.offset_s, t.target, t.conditions
             FROM servers s
             JOIN sites si ON si.id = s.site_id
             LEFT JOIN thresholds t
                  ON t.site_id = s.site_id OR t.server_id = s.id
                  OR t.tag_id IN (SELECT st.tag_id FROM server_tags st WHERE st.server_id = s.id)
             LEFT JOIN tags tg ON tg.id = t.tag_id";

/// The lines of one server read with [`RULE_LINES`], resolved.
struct Resolved {
    server_id: Uuid,
    revision: i64,
    site: String,
    rules: Rules,
}

impl Resolved {
    /// `None` without a line: no such server, or a removed one.
    fn of(lines: Vec<RuleLine>) -> Option<Self> {
        let first = lines.first()?;
        let (server_id, revision, site) = (first.id, first.revision, first.site.clone());
        let ranks = crate::tags::ranks(
            lines
                .iter()
                .filter_map(|l| Some((l.tag_id?, l.tag_priority?, l.tag_name.as_deref()?))),
        );
        let rows = lines.into_iter().filter_map(|l| l.row(&ranks)).collect();
        Some(Self {
            server_id,
            revision,
            site,
            rules: resolve(rows),
        })
    }
}

fn time(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).unwrap_or_default()
}

fn non_negative(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

#[derive(Clone)]
pub struct AlertStore {
    pool: PgPool,
    /// Who has a stream, for dependencies (ADR-0152); without it, the last
    /// time each peer was heard from.
    registry: Option<Registry>,
}

impl std::fmt::Debug for AlertStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlertStore").finish_non_exhaustive()
    }
}

impl AlertStore {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            registry: None,
        }
    }

    /// Reads who has a stream from `registry`, every instance's streams.
    pub fn with_registry(mut self, registry: Registry) -> Self {
        self.registry = Some(registry);
        self
    }

    /// What dependencies hold now (ADR-0152).
    pub async fn holds(&self) -> Result<Holds, sqlx::Error> {
        let live: Option<HashSet<(PeerRole, String)>> = self.registry.as_ref().map(|registry| {
            registry
                .live_all()
                .into_iter()
                .map(|p| (p.role, p.id))
                .collect()
        });
        let streams = live.as_ref().map_or(Streams::LastSeen, Streams::Live);
        let mut conn = self.pool.acquire().await?;
        dependencies::store::holds(&mut conn, streams).await
    }

    /// The thresholds of the agent `peer_id` and the intervals of its
    /// checks, or `None` without a `servers` row or for a removed server
    /// (ADR-0062). The thresholds come with the revision in one statement;
    /// the checks are read after it, so a change in between is newer than
    /// the revision and only causes one more reload.
    pub async fn load_rules(&self, peer_id: &str) -> Result<Option<ServerRules>, sqlx::Error> {
        // SQL-safe: interpolates only the constant RULE_LINES.
        let lines: Vec<RuleLine> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{RULE_LINES} WHERE s.peer_id = $1 AND s.revoked_at IS NULL"
        )))
        .bind(peer_id)
        .fetch_all(&self.pool)
        .await?;
        let Some(Resolved {
            server_id,
            revision,
            site,
            rules,
        }) = Resolved::of(lines)
        else {
            return Ok(None);
        };
        let mut sensors = SensorConfigStore::new(self.pool.clone())
            .load(peer_id)
            .await?
            .map(|resolved| resolved.sensors)
            .unwrap_or_default();
        // Probe checks (ADR-0148) time their series the same way.
        let probe: Vec<(String, i64)> = sqlx::query_as(
            "SELECT c.name, c.interval_ms FROM sensor_configs c
             WHERE c.server_id = $1 AND c.probe IS NOT NULL AND c.enabled",
        )
        .bind(server_id)
        .fetch_all(&self.pool)
        .await?;
        sensors.extend(probe.into_iter().map(|(name, interval)| Spec {
            name,
            ..Spec::new("probe", non_negative(interval))
        }));
        Ok(Some(ServerRules {
            server_id,
            peer: peer_id.to_owned(),
            site,
            revision: non_negative(revision),
            needs: needs(&rules),
            rules,
            intervals: CheckIntervals::new(&sensors),
        }))
    }

    /// The rule the engine judges the series `key` with now (ADR-0226):
    /// the thresholds of its server read and resolved as
    /// [`Self::load_rules`] does, then [`Rules::lookup_kind`], as the
    /// engine evaluates a sample and keeps an open incident. `None` when no
    /// rule applies any more (its row removed or muted) or the server is
    /// removed. The engine reloads a change within its poll interval.
    pub async fn rule_in_force(&self, key: &SeriesKey) -> Result<Option<Rule>, sqlx::Error> {
        // SQL-safe: interpolates only the constant RULE_LINES.
        let lines: Vec<RuleLine> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{RULE_LINES} WHERE s.id = $1 AND s.revoked_at IS NULL"
        )))
        .bind(key.server_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(Resolved::of(lines).and_then(|r| {
            r.rules
                .lookup_kind(&key.metric, &key.instance, key.kind)
                .cloned()
        }))
    }

    /// Current threshold and sensor revisions of `server_ids`, removed
    /// ones left out, so the engine forgets them.
    pub async fn revisions(&self, server_ids: &[Uuid]) -> Result<Vec<(Uuid, u64)>, sqlx::Error> {
        let rows: Vec<(Uuid, i64)> = sqlx::query_as(
            "SELECT s.id, si.threshold_revision + s.threshold_revision
                          + si.sensor_revision + s.sensor_revision
             FROM servers s JOIN sites si ON si.id = s.site_id
             WHERE s.id = ANY($1) AND s.revoked_at IS NULL",
        )
        .bind(server_ids)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, rev)| (id, non_negative(rev)))
            .collect())
    }

    /// Every series that is pending or has an open incident. The severity
    /// comes from the incident, the timers from `alert_states`.
    pub async fn load_states(&self) -> Result<Vec<Stored>, sqlx::Error> {
        self.states(None).await
    }

    /// [`Self::load_states`] of one server, as the engine reads them when
    /// its agent's stream comes to this instance (ADR-0089).
    pub async fn load_server_states(&self, server_id: Uuid) -> Result<Vec<Stored>, sqlx::Error> {
        self.states(Some(server_id)).await
    }

    async fn states(&self, server_id: Option<Uuid>) -> Result<Vec<Stored>, sqlx::Error> {
        type Line = (
            Uuid,
            String,
            String,
            String,
            Option<Timestamp>,
            Option<Timestamp>,
            Option<Timestamp>,
            Option<Uuid>,
            Option<String>,
            Option<f64>,
            Option<Timestamp>,
        );
        let lines: Vec<Line> = sqlx::query_as(
            "SELECT server_id, metric, instance, kind, a.warning_since, a.critical_since,
                    a.last_sample_at, i.id, i.severity, i.peak_value, i.last_value_at
             FROM alert_states a
             -- Offline incidents belong to their own task (ADR-0072).
             FULL JOIN (SELECT * FROM incidents WHERE state = 'open' AND metric <> 'offline') i
                 USING (server_id, metric, instance, kind)
             WHERE $1::uuid IS NULL OR server_id = $1",
        )
        .bind(server_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(lines
            .into_iter()
            .map(|line| {
                let (
                    server_id,
                    metric,
                    instance,
                    kind,
                    warning,
                    critical,
                    sampled,
                    id,
                    severity,
                    peak,
                    valued,
                ) = line;
                let last_at = sampled.max(valued).map(|t| t.as_millisecond());
                Stored {
                    key: SeriesKey {
                        server_id,
                        metric,
                        instance,
                        kind: kind.parse().unwrap_or_default(),
                    },
                    state: SeriesState {
                        firing: severity.and_then(|s| s.parse().ok()),
                        warning_since: warning.map(|t| t.as_millisecond()),
                        critical_since: critical.map(|t| t.as_millisecond()),
                        last_at,
                    },
                    incident: id.zip(peak),
                }
            })
            .collect())
    }

    /// Applies `step` in one transaction.
    pub async fn apply(&self, step: &Step<'_>) -> Result<Applied, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let (at, value) = (time(step.at), step.value);
        let mut opened = None;
        let incident = match step.incident {
            IncidentStep::None => None,
            IncidentStep::Open { severity, rule } => {
                let (id, peak, inserted) = open(&mut tx, step, severity, rule).await?;
                opened = Some((id, peak));
                // An adopted incident already has its opening event.
                (inserted || !matches!(step.transition, Some(Transition::Opened(_)))).then_some(id)
            }
            IncidentStep::Update { id, severity, peak } => {
                let updated = sqlx::query(
                    "UPDATE incidents SET severity = $2, last_value = $3, last_value_at = $4,
                                          peak_value = $5
                     WHERE id = $1 AND state = 'open'",
                )
                .bind(id)
                .bind(severity.as_str())
                .bind(value)
                .bind(at)
                .bind(peak)
                .execute(&mut *tx)
                .await?;
                // Resolved meanwhile, by hand (ADR-0225) or by another
                // server instance (ADR-0089): nothing happened to it, and
                // the state written with it would be stale.
                if updated.rows_affected() == 0 {
                    return Ok(Applied::Gone);
                }
                Some(id)
            }
            IncidentStep::Resolve { id } => {
                let resolved = sqlx::query(
                    "UPDATE incidents SET state = 'resolved', resolved_at = GREATEST($2, opened_at),
                                          last_value = COALESCE($3, last_value),
                                          last_value_at = GREATEST($2, last_value_at)
                     WHERE id = $1 AND state = 'open'",
                )
                .bind(id)
                .bind(at)
                .bind(value)
                .execute(&mut *tx)
                .await?;
                (resolved.rows_affected() > 0).then_some(id)
            }
        };
        if let (Some(id), Some(transition)) = (incident, step.transition) {
            let details = step
                .reason
                .map_or_else(|| json!({}), |r| json!({ "reason": r }));
            sqlx::query(
                "INSERT INTO incident_events (incident_id, occurred_at, kind, severity, value, details)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(id)
            .bind(at)
            .bind(transition.kind())
            .bind(transition.severity().map(Severity::as_str))
            .bind(value)
            .bind(details)
            .execute(&mut *tx)
            .await?;
        }
        if let Some(state) = step.state {
            save_state(&mut tx, step.key, state).await?;
        }
        tx.commit().await?;
        Ok(Applied::Written(opened))
    }
}

/// Resolves the open incident `id` by hand (ADR-0225), in `tx`, as `by`
/// at `at` on the server clock. The `resolved` event says so, which tells
/// whoever the engine's resolution would, and the series' alert state is
/// deleted: whichever instance evaluates it next judges it again from OK,
/// so a condition that still holds opens a new incident after its
/// duration. `false` when the incident is not open.
pub async fn resolve_by_hand(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    by: &str,
    at: Timestamp,
) -> Result<bool, sqlx::Error> {
    let resolved: Option<(Timestamp, Option<Uuid>, String, String, String)> = sqlx::query_as(
        "UPDATE incidents SET state = 'resolved', resolved_at = GREATEST($2, opened_at)
         WHERE id = $1 AND state = 'open'
         RETURNING resolved_at, server_id, metric, instance, kind",
    )
    .bind(id)
    .bind(at)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((resolved_at, server, metric, instance, kind)) = resolved else {
        return Ok(false);
    };
    sqlx::query(
        "INSERT INTO incident_events (incident_id, occurred_at, kind, details)
         VALUES ($1, $2, 'resolved', $3)",
    )
    .bind(id)
    .bind(resolved_at)
    .bind(json!({ "reason": "manual", "by": by }))
    .execute(&mut **tx)
    .await?;
    // Offline incidents have none: their task reads the registry each time.
    if let Some(server) = server {
        sqlx::query(
            "DELETE FROM alert_states
             WHERE server_id = $1 AND metric = $2 AND instance = $3 AND kind = $4",
        )
        .bind(server)
        .bind(metric)
        .bind(instance)
        .bind(kind)
        .execute(&mut **tx)
        .await?;
    }
    Ok(true)
}

/// Inserts the open incident of the series, or takes the one already open.
async fn open(
    tx: &mut Transaction<'_, Postgres>,
    step: &Step<'_>,
    severity: Severity,
    rule: &Rule,
) -> Result<(Uuid, f64, bool), sqlx::Error> {
    let key = step.key;
    let at = time(step.at);
    let value = step.value.unwrap_or_default();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO incidents (server_id, metric, instance, severity, opened_at, last_value,
                                last_value_at, peak_value, threshold, kind)
         VALUES ($1, $2, $3, $4, $5, $6, $5, $6, $7, $8)
         ON CONFLICT (server_id, metric, instance, kind) WHERE state = 'open' DO NOTHING
         RETURNING id",
    )
    .bind(key.server_id)
    .bind(&key.metric)
    .bind(&key.instance)
    .bind(severity.as_str())
    .bind(at)
    .bind(value)
    .bind(rule.snapshot())
    .bind(key.kind.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(id) = inserted {
        return Ok((id, value, true));
    }
    // Another writer opened it first; it is committed, so this statement
    // sees it.
    let (id, peak): (Uuid, f64) = sqlx::query_as(
        "UPDATE incidents SET severity = $4, last_value = $5,
                              last_value_at = GREATEST($6, last_value_at),
                              peak_value = CASE WHEN $7 THEN GREATEST(peak_value, $5)
                                                ELSE LEAST(peak_value, $5) END
         WHERE server_id = $1 AND metric = $2 AND instance = $3 AND kind = $8
               AND state = 'open'
         RETURNING id, peak_value",
    )
    .bind(key.server_id)
    .bind(&key.metric)
    .bind(&key.instance)
    .bind(severity.as_str())
    .bind(value)
    .bind(at)
    .bind(rule.judged().above())
    .bind(key.kind.as_str())
    .fetch_one(&mut **tx)
    .await?;
    Ok((id, peak, false))
}

async fn save_state(
    tx: &mut Transaction<'_, Postgres>,
    key: &SeriesKey,
    state: &SeriesState,
) -> Result<(), sqlx::Error> {
    if state.is_ok() {
        sqlx::query(
            "DELETE FROM alert_states
             WHERE server_id = $1 AND metric = $2 AND instance = $3 AND kind = $4",
        )
        .bind(key.server_id)
        .bind(&key.metric)
        .bind(&key.instance)
        .bind(key.kind.as_str())
        .execute(&mut **tx)
        .await?;
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO alert_states (server_id, metric, instance, severity, warning_since,
                                   critical_since, last_sample_at, kind)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (server_id, metric, instance, kind) DO UPDATE
         SET severity = $4, warning_since = $5, critical_since = $6, last_sample_at = $7,
             updated_at = now()",
    )
    .bind(key.server_id)
    .bind(&key.metric)
    .bind(&key.instance)
    .bind(state.firing.map(Severity::as_str))
    .bind(state.warning_since.map(time))
    .bind(state.critical_since.map(time))
    .bind(time(state.last_at.unwrap_or_default()))
    .bind(key.kind.as_str())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CheckIntervals, Spec};

    #[test]
    fn intervals_come_from_the_check_with_the_longest_matching_name() {
        let mut data = Spec::new("disk", 300_000);
        data.name = "disk_data".into();
        let mut root = Spec::new("disk", 60_000);
        root.instance = "/".into();
        let intervals = CheckIntervals::new(&[
            Spec::new("cpu", 3_600_000),
            Spec::new("disk", 10_000),
            root,
            data,
            Spec::new("diskio", 30_000),
        ]);
        assert_eq!(intervals.of("monitorflow_cpu_usage_ratio"), Some(3_600_000));
        // The longest of the instances of one check.
        assert_eq!(intervals.of("monitorflow_disk_used_ratio"), Some(60_000));
        assert_eq!(
            intervals.of("monitorflow_disk_data_used_ratio"),
            Some(300_000)
        );
        assert_eq!(intervals.of("monitorflow_diskio_busy_ratio"), Some(30_000));
        assert_eq!(intervals.of("monitorflow_memory_available_ratio"), None);
        assert_eq!(intervals.of("monitorflow_cpu"), None);
        assert_eq!(intervals.of("cpu_usage_ratio"), None);
        assert_eq!(intervals.of("offline"), None);
    }

    use super::*;

    #[test]
    fn incidents_name_their_series_unless_offline() {
        let server = Uuid::from_u128(1);
        let disk = "monitorflow_disk_used_ratio";
        assert_eq!(
            SeriesKey::of_incident(Some(server), disk, "/var", "forecast"),
            Some(SeriesKey {
                kind: Kind::Forecast,
                ..SeriesKey::value(server, disk, "/var")
            })
        );
        assert_eq!(
            SeriesKey::of_incident(Some(server), OFFLINE_METRIC, "", "value"),
            None
        );
        // A relay's offline incident has no server.
        assert_eq!(
            SeriesKey::of_incident(None, OFFLINE_METRIC, "", "value"),
            None
        );
        assert_eq!(SeriesKey::of_incident(None, disk, "/", "value"), None);
        assert_eq!(
            SeriesKey::of_incident(Some(server), disk, "/", "median"),
            None
        );
    }

    #[test]
    fn times_round_trip() {
        assert_eq!(time(1_800_000_000_123).as_millisecond(), 1_800_000_000_123);
        assert_eq!(non_negative(-1), 0);
    }
}
