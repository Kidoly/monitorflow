//! What dashboard panels show (ADR-0095), fetched for a whole dashboard
//! in one request, and the metric lists the panel editor picks from.
//!
//! Tenancy does not rely on what is stored: the servers of each panel are
//! resolved for the viewer, from the sites it can read now, within the
//! dashboard's sharing. Queries are built here from those servers only:
//! their site names (and peer names when the panel names servers), with
//! the same site filter passed as VictoriaMetrics `extra_filters[]`, and
//! series of any other peer dropped from the answer.
//!
//! One request reads the servers once, runs at most [`PARALLEL`] queries
//! at a time, and keeps answers [`CACHE_TTL`] in [`Cache`], keyed by the
//! exact query, filters included.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::Json;
use monitorflow_common::time::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use uuid::Uuid;

use super::auth::CurrentUser;
use super::dashboards::{
    check_panels, Combine, Order, Panel, PanelKind, Servers, TableColumn, TimeRange,
};
use super::metrics::{check_metric, quote, series, SeriesView, METRIC_PREFIX};
use super::sensors::body;
use super::servers::{states_of, ServerState};
use super::{ApiError, ApiState};
use crate::vm_query::{QueryError, VmQuery};

/// Queries of one request running at once.
pub const PARALLEL: usize = 6;
/// How long an answer is reused.
pub const CACHE_TTL: Duration = Duration::from_secs(15);
/// Most answers kept.
const CACHE_ENTRIES: usize = 2_000;
/// Longest query plus filter sent, well under VictoriaMetrics' default
/// `-search.maxQueryLen` of 16 KiB.
pub const MAX_QUERY_BYTES: usize = 12_000;
/// Lines of a chart showing each server.
pub const EACH_LINES: usize = 8;
/// Most squares of a states panel: the worst ones.
pub const MAX_CELLS: usize = 500;
/// Servers named in a pie of a metric; the rest are one slice.
pub const PIE_SLICES: usize = 7;
/// Most stretches of alerts in one row of a timeline.
const MAX_SPANS: usize = 200;
/// Figures and top lists show now, to this many seconds, so refreshes
/// within it share one answer.
const NOW_STEP: i64 = 30;
/// How far back the metric lists look.
const CATALOG_WINDOW: i64 = 86_400;
const MAX_CATALOG: usize = 1_000;

/// Answers of VictoriaMetrics by query, shared by every request of this
/// server instance. Two users share an entry only when they would have
/// sent the same query, filters included.
#[derive(Debug, Default)]
pub struct Cache {
    entries: Mutex<HashMap<String, (Instant, Value)>>,
}

impl Cache {
    fn get(&self, key: &str) -> Option<Value> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .get(key)
            .filter(|(at, _)| at.elapsed() < CACHE_TTL)
            .map(|(_, value)| value.clone())
    }

    fn put(&self, key: String, value: Value) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if entries.len() >= CACHE_ENTRIES {
            entries.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
            if entries.len() >= CACHE_ENTRIES {
                entries.clear();
            }
        }
        entries.insert(key, (Instant::now(), value));
    }
}

/// The servers a dashboard can show at most: everything the viewer reads,
/// or one site or customer of it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[schema(as = DashboardWithin)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Within {
    #[default]
    All,
    Site {
        id: Uuid,
    },
    Customer {
        id: Uuid,
    },
}

impl Within {
    fn bind(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::All => (None, None),
            Self::Site { id } => (Some(id), None),
            Self::Customer { id } => (None, Some(id)),
        }
    }
}

/// Body of `POST /api/dashboard-data`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = DashboardDataRequest)]
#[serde(deny_unknown_fields)]
pub struct DataRequest {
    pub range: TimeRange,
    /// The dashboard's sharing: a site's or customer's dashboard shows
    /// only its servers.
    #[serde(default)]
    pub within: Within,
    /// At most 24, checked as when saving.
    pub panels: Vec<Panel>,
}

/// One line of a chart.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ChartSeries {
    /// The server, and the instance when there are several, or how the
    /// servers combine.
    pub label: String,
    /// The server of a line per server; absent when combined.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_id: Option<Uuid>,
    /// `[unix seconds, value]` every `step`; the value is `null` where
    /// nothing was reported.
    #[schema(value_type = Vec<Vec<Option<f64>>>)]
    pub points: Vec<(f64, Option<f64>)>,
}

/// One row of a top list.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct TopRow {
    pub server_id: Uuid,
    pub hostname: String,
    /// The disk, core or interface; `null` for a metric without one.
    pub instance: Option<String>,
    /// In the metric's unit: a ratio from 0 to 1 for `_ratio` metrics.
    pub value: Option<f64>,
}

/// One row of a table: a server and its value in each column.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct TableRow {
    pub server_id: Uuid,
    pub hostname: String,
    /// In the order of the panel's columns; `null` where the server does
    /// not report it.
    pub values: Vec<Option<f64>>,
}

/// One square of a states panel: a server's state, or its value.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct StateCell {
    pub server_id: Uuid,
    pub hostname: String,
    /// Its state on the fleet's pages; absent for a panel of a metric.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<ServerState>,
    /// Its value of the panel's metric, the worst of its instances;
    /// absent for a panel of states.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
}

/// One slice of a pie: a state and how many servers are in it, or a
/// server and its share; neither for the rest of the servers.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PieSlice {
    /// The state, the server's name, or `Other`.
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<ServerState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_id: Option<Uuid>,
    pub value: f64,
}

/// A stretch of time a server had an open alert.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Span {
    /// Unix seconds, within the range.
    pub start: i64,
    pub end: i64,
    /// `warning` or `critical`.
    pub severity: String,
}

/// One row of a timeline.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct TimelineRow {
    pub server_id: Uuid,
    pub hostname: String,
    /// By start; at most 200.
    pub spans: Vec<Span>,
}

/// One open alert.
#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
#[schema(as = DashboardAlert)]
pub struct AlertRow {
    /// The incident's ID.
    pub id: Uuid,
    pub server_id: Uuid,
    pub hostname: String,
    pub metric: String,
    pub instance: String,
    /// The check that writes the metric, to name it as people do: "Port
    /// 80", not `port_80_up`. `null` for a built-in metric or a
    /// check removed since.
    #[sqlx(skip)]
    pub check: Option<crate::check_names::CheckRef>,
    /// `warning` or `critical`.
    pub severity: String,
    pub opened_at: Timestamp,
    /// When the last silence covering it ends, if one does now (ADR-0079,
    /// ADR-0151).
    pub silenced_until: Option<Timestamp>,
    /// Whether a maintenance window covers it now: "In maintenance until
    /// 04:00".
    pub in_maintenance: bool,
}

/// A server of an alerts panel that is unreachable now.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UnreachableServer {
    pub server_id: Uuid,
    pub hostname: String,
    #[serde(flatten)]
    pub note: super::dependencies::UnreachableNote,
}

/// What a panel shows. `kind` is the shape of the data, the panel's kind
/// or the one it draws differently: `chart` for `chart`, `area` and
/// `columns` and `heatmap`; `figure` for `figure` and `gauge`; `top`
/// for `top` and `bars` (ADR-0178).
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PanelResult {
    Chart {
        series: Vec<ChartSeries>,
    },
    Figure {
        value: Option<f64>,
    },
    Top {
        rows: Vec<TopRow>,
    },
    /// A table: a row per server, sorted by its first column.
    Table {
        rows: Vec<TableRow>,
    },
    /// A text panel, which reads nothing.
    Text {},
    /// Squares, worst first, at most 500.
    States {
        cells: Vec<StateCell>,
    },
    /// Slices, largest or worst first.
    Pie {
        slices: Vec<PieSlice>,
    },
    /// A row per server, those with the most time in alert first, from the
    /// start of the range to `now`.
    Timeline {
        rows: Vec<TimelineRow>,
    },
    Alerts {
        alerts: Vec<AlertRow>,
        /// Its servers behind a parent that is down (ADR-0152): they open
        /// no incident of their own meanwhile.
        unreachable: Vec<UnreachableServer>,
    },
    /// A network map as it is now (ADR-0185).
    Map {
        map: Box<super::maps::MapLive>,
    },
    /// A sentence for the panel; other panels still show.
    Error {
        error: String,
    },
}

/// One panel's data.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PanelData {
    /// The panel's `id`.
    pub id: String,
    /// Servers the panel covers for this viewer.
    pub servers: usize,
    /// Servers the panel names that are removed or not visible to the
    /// viewer, without saying which.
    pub unavailable: usize,
    #[serde(flatten)]
    pub result: PanelResult,
}

/// Body of `POST /api/dashboard-data`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = DashboardData)]
pub struct DataResponse {
    /// The charts' range and step, unix seconds.
    pub start: i64,
    /// Unix seconds.
    pub end: i64,
    /// Seconds between points.
    pub step: i64,
    /// When figures and top lists were read.
    pub at: i64,
    /// The server's clock when it answered, so a screen with a wrong
    /// clock still shows the right time (ADR-0099).
    pub now: i64,
    pub panels: Vec<PanelData>,
}

/// A server the viewer reads, within the dashboard.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Visible {
    pub id: Uuid,
    pub peer_id: String,
    pub hostname: String,
    pub site_id: Uuid,
    pub site_name: String,
    pub customer_id: Uuid,
    pub removed: bool,
    /// Its tags now (ADR-0240).
    pub tags: Vec<Uuid>,
}

/// The servers of `target` among `visible`, removed ones left out, and
/// how many named servers are not there.
pub fn resolve<'a>(visible: &'a [Visible], target: &Servers) -> (Vec<&'a Visible>, usize) {
    let live = visible.iter().filter(|s| !s.removed);
    let found: Vec<&Visible> = match target {
        Servers::All => live.collect(),
        Servers::Site { id } => live.filter(|s| s.site_id == *id).collect(),
        Servers::Customer { id } => live.filter(|s| s.customer_id == *id).collect(),
        Servers::List { ids } => live.filter(|s| ids.contains(&s.id)).collect(),
        Servers::Tag { id } => live.filter(|s| s.tags.contains(id)).collect(),
    };
    let missing = match target {
        Servers::List { ids } => ids.iter().collect::<BTreeSet<_>>().len() - found.len(),
        _ => 0,
    };
    (found, missing)
}

/// `value` as a literal inside a RE2 regular expression.
fn regex_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A quoted regex matching exactly one of `names`.
pub(super) fn one_of<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let set: BTreeSet<&str> = names.into_iter().collect();
    quote(
        &set.into_iter()
            .map(regex_escape)
            .collect::<Vec<_>>()
            .join("|"),
    )
}

/// What a panel's query selects: its servers' sites, their peers when the
/// panel names servers, and the removed servers of those sites otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub sites: String,
    pub peers: Option<String>,
    pub excluded: Option<String>,
}

impl Selection {
    pub fn new(servers: &[&Visible], visible: &[Visible], named: bool) -> Self {
        let sites: BTreeSet<&str> = servers.iter().map(|s| s.site_name.as_str()).collect();
        let excluded: Vec<&str> = visible
            .iter()
            .filter(|s| s.removed && sites.contains(s.site_name.as_str()))
            .map(|s| s.peer_id.as_str())
            .collect();
        Self {
            sites: one_of(sites.iter().copied()),
            peers: named.then(|| one_of(servers.iter().map(|s| s.peer_id.as_str()))),
            excluded: (!named && !excluded.is_empty()).then(|| one_of(excluded)),
        }
    }

    /// The selector of `metric`, optionally of one instance.
    pub fn selector(&self, metric: &str, instance: Option<&str>) -> String {
        let mut out = format!("{metric}{{site=~{}", self.sites);
        if let Some(peers) = &self.peers {
            out.push_str(&format!(",peer=~{peers}"));
        }
        if let Some(excluded) = &self.excluded {
            out.push_str(&format!(",peer!~{excluded}"));
        }
        if let Some(instance) = instance {
            out.push_str(&format!(",instance={}", quote(instance)));
        }
        out.push('}');
        out
    }

    /// The `extra_filters[]` VictoriaMetrics adds to every selector.
    pub fn filter(&self) -> String {
        format!("{{site=~{}}}", self.sites)
    }
}

/// Whether a low value of `metric` is the bad one (available, free, up),
/// as in the web interface's rollups (ADR-0020).
pub fn low_is_bad(metric: &str) -> bool {
    let short = metric.strip_prefix(METRIC_PREFIX).unwrap_or(metric);
    short.contains("available")
        || short.contains("free")
        || ["_up", "_active", "_loaded", "_installed"]
            .iter()
            .any(|end| short.ends_with(end))
}

/// The rollup of each step on long ranges: the worst value of the step,
/// or the average for sizes.
fn rollup(metric: &str) -> &'static str {
    let short = metric.strip_prefix(METRIC_PREFIX).unwrap_or(metric);
    let high_is_bad = [
        "_ratio",
        "_used_bytes",
        "_seconds",
        "_status",
        "_failed",
        "_matches",
        "_lag_bytes",
        "_lag_events",
        "_restarts",
    ]
    .iter()
    .any(|end| short.ends_with(end))
        || short.starts_with("cpu_load");
    if low_is_bad(metric) {
        "min_over_time"
    } else if high_is_bad {
        "max_over_time"
    } else {
        "avg_over_time"
    }
}

fn aggregation(combine: Combine) -> &'static str {
    match combine {
        Combine::Avg => "avg",
        Combine::Max => "max",
        Combine::Min => "min",
        Combine::Sum => "sum",
        Combine::Count | Combine::Each => "count",
    }
}

/// A query of a range or of now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    Range(String),
    Instant(String),
}

/// The MetricsQL of a chart, figure or top list over `selector`.
pub fn build(panel: &Panel, selector: &str, range: TimeRange) -> Option<Call> {
    let metric = panel.metric.as_deref()?;
    let combine = panel.combine.unwrap_or(Combine::Avg);
    Some(match panel.kind {
        PanelKind::Heatmap => {
            let rolled = if range.rolls_up() {
                format!("{}({selector}[{}s])", rollup(metric), range.step())
            } else {
                selector.to_owned()
            };
            let count = panel.count.unwrap_or(10);
            Call::Range(if low_is_bad(metric) {
                format!("bottomk_min({count}, {rolled})")
            } else {
                format!("topk_max({count}, {rolled})")
            })
        }
        PanelKind::Chart | PanelKind::Area | PanelKind::Columns => {
            let rolled = if range.rolls_up() {
                format!("{}({selector}[{}s])", rollup(metric), range.step())
            } else {
                selector.to_owned()
            };
            Call::Range(match combine {
                Combine::Each if low_is_bad(metric) => {
                    format!("bottomk_min({EACH_LINES}, {rolled})")
                }
                Combine::Each => format!("topk_max({EACH_LINES}, {rolled})"),
                other => format!("{}({rolled})", aggregation(other)),
            })
        }
        PanelKind::Figure | PanelKind::Gauge => Call::Instant(match combine {
            Combine::Count => format!("count(count by (peer) ({selector}))"),
            other => format!("{}({selector})", aggregation(other)),
        }),
        PanelKind::Top | PanelKind::Bars => {
            let function = match panel.order {
                Some(Order::Lowest) => "bottomk",
                _ => "topk",
            };
            Call::Instant(format!(
                "{function}({}, {selector})",
                panel.count.unwrap_or(5)
            ))
        }
        PanelKind::States => {
            let (function, worst) = if low_is_bad(metric) {
                ("bottomk", "min")
            } else {
                ("topk", "max")
            };
            Call::Instant(format!(
                "{function}({MAX_CELLS}, {worst} by (peer) ({selector}))"
            ))
        }
        PanelKind::Pie => Call::Instant(format!("topk({PIE_SLICES}, sum by (peer) ({selector}))")),
        PanelKind::Alerts
        | PanelKind::Table
        | PanelKind::Text
        | PanelKind::Timeline
        | PanelKind::Map => return None,
    })
}

/// The queries of a table, one per column: each server's value, the worst
/// of its instances when the column names none, for the `count` servers
/// first by the first column, so no answer has more series than rows.
pub fn table_calls(
    columns: &[TableColumn],
    selection: &Selection,
    order: Option<Order>,
    count: u32,
) -> Vec<Call> {
    let value = |c: &TableColumn| {
        let worst = if low_is_bad(&c.metric) { "min" } else { "max" };
        format!(
            "{worst} by (peer) ({})",
            selection.selector(&c.metric, c.instance.as_deref())
        )
    };
    let Some(first) = columns.first() else {
        return Vec::new();
    };
    let function = match order {
        Some(Order::Lowest) => "bottomk",
        _ => "topk",
    };
    let rows = format!("{function}({count}, {})", value(first));
    std::iter::once(Call::Instant(rows.clone()))
        .chain(
            columns[1..]
                .iter()
                .map(|c| Call::Instant(format!("{} and on (peer) {rows}", value(c)))),
        )
        .collect()
}

fn combined_label(combine: Combine) -> &'static str {
    match combine {
        Combine::Avg => "Average",
        Combine::Max => "Highest",
        Combine::Min => "Lowest",
        Combine::Sum => "Total",
        Combine::Count | Combine::Each => "Servers",
    }
}

/// A sentence for a panel whose query failed.
fn failure(error: &QueryError) -> String {
    match error {
        QueryError::Timeout => "The metrics backend timed out. Try a shorter range.".into(),
        QueryError::Rejected(message) => {
            tracing::warn!(%message, "VictoriaMetrics rejected a dashboard query");
            "The metrics backend refused this panel's query. Choose fewer servers or one disk."
                .into()
        }
        other => {
            tracing::warn!(error = %other, "dashboard query failed");
            "The metrics backend is unavailable.".into()
        }
    }
}

/// GETs `path` from `vm` through `cache`.
pub(super) async fn cached(
    vm: &VmQuery,
    cache: &Cache,
    path: &str,
    params: &[(&str, String)],
) -> Result<Value, QueryError> {
    let key = std::iter::once(path.to_owned())
        .chain(params.iter().map(|(k, v)| format!("{k}={v}")))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(value) = cache.get(&key) {
        return Ok(value);
    }
    let value = vm.get(path, params).await?;
    cache.put(key, value.clone());
    Ok(value)
}

/// The readable servers of `within`, removed ones included so queries
/// can leave them out.
async fn visible_servers(
    state: &ApiState,
    user: &CurrentUser,
    within: Within,
) -> Result<Vec<Visible>, ApiError> {
    let (all, sites) = user.readable_sites().bind();
    let (site, customer) = within.bind();
    Ok(sqlx::query_as(
        "SELECT s.id, s.peer_id, s.hostname, s.site_id, si.name AS site_name, si.customer_id,
                s.revoked_at IS NOT NULL AS removed,
                ARRAY(SELECT g.tag_id FROM server_tags g WHERE g.server_id = s.id) AS tags
         FROM servers s JOIN sites si ON si.id = s.site_id
         WHERE ($1 OR s.site_id = ANY($2))
           AND ($3::uuid IS NULL OR s.site_id = $3)
           AND ($4::uuid IS NULL OR si.customer_id = $4)",
    )
    .bind(all)
    .bind(&sites)
    .bind(site)
    .bind(customer)
    .fetch_all(&state.pool)
    .await?)
}

/// How bad a state is, worst first, to order squares and slices.
fn rank(state: ServerState) -> u8 {
    match state {
        ServerState::Critical => 0,
        ServerState::Warning => 1,
        ServerState::Unreachable => 2,
        ServerState::Offline => 3,
        ServerState::Acknowledged => 4,
        ServerState::Silenced => 5,
        ServerState::Waiting => 6,
        ServerState::Ok => 7,
    }
}

/// The servers' states as squares, or as a pie's slices, worst first.
pub fn by_state(
    kind: PanelKind,
    servers: &[&Visible],
    states: &HashMap<Uuid, ServerState>,
) -> PanelResult {
    let mut known: Vec<(&Visible, ServerState)> = servers
        .iter()
        .filter_map(|s| Some((*s, *states.get(&s.id)?)))
        .collect();
    known.sort_by(|a, b| (rank(a.1), &a.0.hostname).cmp(&(rank(b.1), &b.0.hostname)));
    if kind == PanelKind::Pie {
        let mut slices: Vec<PieSlice> = Vec::new();
        for (_, state) in known {
            match slices.last_mut() {
                Some(last) if last.state == Some(state) => last.value += 1.0,
                _ => slices.push(PieSlice {
                    label: serde_json::to_value(state)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default(),
                    state: Some(state),
                    server_id: None,
                    value: 1.0,
                }),
            }
        }
        return PanelResult::Pie { slices };
    }
    PanelResult::States {
        cells: known
            .into_iter()
            .take(MAX_CELLS)
            .map(|(s, state)| StateCell {
                server_id: s.id,
                hostname: s.hostname.clone(),
                state: Some(state),
                value: None,
            })
            .collect(),
    }
}

/// A pie of a metric: the largest servers' shares, then the rest as one
/// slice, from the answers of `topk` and of the total.
fn convert_pie(servers: &[&Visible], answers: Vec<Value>) -> Result<PanelResult, ApiError> {
    let by_peer: HashMap<&str, &Visible> =
        servers.iter().map(|s| (s.peer_id.as_str(), *s)).collect();
    let mut answers = answers.into_iter();
    let mut slices: Vec<PieSlice> = series(answers.next().unwrap_or_default())?
        .into_iter()
        .filter_map(|found| {
            let server = by_peer.get(found.labels.get("peer")?.as_str())?;
            let value = found.points.last()?.1.filter(|v| *v > 0.0)?;
            Some(PieSlice {
                label: server.hostname.clone(),
                state: None,
                server_id: Some(server.id),
                value,
            })
        })
        .collect();
    slices.sort_by(|a, b| b.value.total_cmp(&a.value));
    let total = answers
        .next()
        .map(series)
        .transpose()?
        .and_then(|all| all.first().and_then(|s| s.points.last()).and_then(|p| p.1));
    let named: f64 = slices.iter().map(|s| s.value).sum();
    if let Some(rest) = total
        .map(|t| t - named)
        .filter(|r| *r > named * 1e-9 && *r > 0.0)
    {
        slices.push(PieSlice {
            label: "Other".into(),
            state: None,
            server_id: None,
            value: rest,
        });
    }
    Ok(PanelResult::Pie { slices })
}

/// A states panel of a metric: each server's worst value, worst first.
fn convert_states(
    panel: &Panel,
    servers: &[&Visible],
    data: Value,
) -> Result<PanelResult, ApiError> {
    let by_peer: HashMap<&str, &Visible> =
        servers.iter().map(|s| (s.peer_id.as_str(), *s)).collect();
    let mut cells: Vec<StateCell> = series(data)?
        .into_iter()
        .filter_map(|found| {
            let server = by_peer.get(found.labels.get("peer")?.as_str())?;
            Some(StateCell {
                server_id: server.id,
                hostname: server.hostname.clone(),
                state: None,
                value: found.points.last().and_then(|p| p.1),
            })
        })
        .collect();
    let low = low_is_bad(panel.metric.as_deref().unwrap_or_default());
    cells.sort_by(|a, b| {
        let (x, y) = (a.value.unwrap_or(f64::NAN), b.value.unwrap_or(f64::NAN));
        let order = if low {
            x.total_cmp(&y)
        } else {
            y.total_cmp(&x)
        };
        order.then_with(|| a.hostname.cmp(&b.hostname))
    });
    Ok(PanelResult::States { cells })
}

/// One incident's stretch: `(server, severity, opened, resolved)`.
type IncidentRow = (Uuid, String, Timestamp, Option<Timestamp>);

/// A timeline's rows: the servers with the most time in alert between
/// `start` and `now`, then the others by name, at most `count`.
pub fn timeline(
    servers: &[&Visible],
    incidents: &[IncidentRow],
    start: i64,
    now: i64,
    count: usize,
) -> PanelResult {
    let mut rows: Vec<(i64, TimelineRow)> = servers
        .iter()
        .map(|server| {
            let mut spans: Vec<Span> = incidents
                .iter()
                .filter(|(id, ..)| *id == server.id)
                .map(|(_, severity, opened, resolved)| Span {
                    start: opened.as_second().max(start),
                    end: resolved.map_or(now, |r| r.as_second()).min(now),
                    severity: severity.clone(),
                })
                .filter(|span| span.end > span.start)
                .collect();
            spans.sort_by_key(|span| span.start);
            spans.truncate(MAX_SPANS);
            let time: i64 = spans.iter().map(|span| span.end - span.start).sum();
            (
                time,
                TimelineRow {
                    server_id: server.id,
                    hostname: server.hostname.clone(),
                    spans,
                },
            )
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.hostname.cmp(&b.1.hostname)));
    PanelResult::Timeline {
        rows: rows.into_iter().take(count).map(|(_, row)| row).collect(),
    }
}

/// What a table's answers, one per column, become: the servers reporting
/// any column, sorted by the first, those without it last.
fn convert_table(
    panel: &Panel,
    servers: &[&Visible],
    answers: Vec<Value>,
) -> Result<PanelResult, ApiError> {
    let columns = answers.len();
    let mut rows: Vec<TableRow> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    let by_peer: HashMap<&str, &Visible> =
        servers.iter().map(|s| (s.peer_id.as_str(), *s)).collect();
    for (column, data) in answers.into_iter().enumerate() {
        for found in series(data)? {
            // Defense in depth: a series of a peer outside the panel is dropped.
            let Some(server) = found
                .labels
                .get("peer")
                .and_then(|p| by_peer.get(p.as_str()))
            else {
                continue;
            };
            let index = *at.entry(server.peer_id.as_str()).or_insert_with(|| {
                rows.push(TableRow {
                    server_id: server.id,
                    hostname: server.hostname.clone(),
                    values: vec![None; columns],
                });
                rows.len() - 1
            });
            rows[index].values[column] = found.points.last().and_then(|p| p.1);
        }
    }
    let lowest = panel.order == Some(Order::Lowest);
    rows.sort_by(|a, b| match (a.values[0], b.values[0]) {
        (Some(x), Some(y)) if lowest => x.total_cmp(&y),
        (Some(x), Some(y)) => y.total_cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.hostname.cmp(&b.hostname),
    });
    rows.truncate(panel.count.unwrap_or(10) as usize);
    Ok(PanelResult::Table { rows })
}

/// What one metric panel's answer becomes.
fn convert(panel: &Panel, servers: &[&Visible], data: Value) -> Result<PanelResult, ApiError> {
    let by_peer: HashMap<&str, &Visible> =
        servers.iter().map(|s| (s.peer_id.as_str(), *s)).collect();
    let combine = panel.combine.unwrap_or(Combine::Avg);
    let per_server = panel.kind.base() == PanelKind::Top
        || panel.kind == PanelKind::Heatmap
        || (panel.kind.base() == PanelKind::Chart && combine == Combine::Each);
    // Defense in depth: a series of a peer outside the panel is dropped.
    let found: Vec<(Option<&Visible>, SeriesView)> = series(data)?
        .into_iter()
        .filter_map(|s| match s.labels.get("peer") {
            Some(peer) => by_peer.get(peer.as_str()).map(|v| (Some(*v), s)),
            None if !per_server => Some((None, s)),
            None => None,
        })
        .collect();
    Ok(match panel.kind {
        PanelKind::Chart | PanelKind::Area | PanelKind::Columns | PanelKind::Heatmap => {
            let mut lines: Vec<ChartSeries> = found
                .into_iter()
                .map(|(server, s)| {
                    let label = match server {
                        None => combined_label(combine).to_owned(),
                        Some(server) => match (&panel.instance, s.labels.get("instance")) {
                            (None, Some(instance)) if !instance.is_empty() => {
                                format!("{} {instance}", server.hostname)
                            }
                            _ => server.hostname.clone(),
                        },
                    };
                    ChartSeries {
                        label,
                        server_id: server.map(|v| v.id),
                        points: s.points,
                    }
                })
                .collect();
            lines.sort_by(|a, b| a.label.cmp(&b.label));
            PanelResult::Chart { series: lines }
        }
        PanelKind::Figure | PanelKind::Gauge => PanelResult::Figure {
            value: found
                .first()
                .and_then(|(_, s)| s.points.last())
                .and_then(|p| p.1),
        },
        PanelKind::Top | PanelKind::Bars => {
            let mut rows: Vec<TopRow> = found
                .into_iter()
                .filter_map(|(server, s)| {
                    let server = server?;
                    Some(TopRow {
                        server_id: server.id,
                        hostname: server.hostname.clone(),
                        instance: s.labels.get("instance").filter(|i| !i.is_empty()).cloned(),
                        value: s.points.last().and_then(|p| p.1),
                    })
                })
                .collect();
            let lowest = panel.order == Some(Order::Lowest);
            rows.sort_by(|a, b| {
                let (x, y) = (a.value.unwrap_or(f64::NAN), b.value.unwrap_or(f64::NAN));
                let order = x.total_cmp(&y);
                if lowest {
                    order
                } else {
                    order.reverse()
                }
            });
            rows.truncate(panel.count.unwrap_or(5) as usize);
            PanelResult::Top { rows }
        }
        PanelKind::Alerts => PanelResult::Alerts {
            alerts: Vec::new(),
            unreachable: Vec::new(),
        },
        // Read by `convert_table`, `convert_pie`, `convert_states` or from
        // the database.
        PanelKind::Table => PanelResult::Table { rows: Vec::new() },
        PanelKind::Text => PanelResult::Text {},
        PanelKind::States => PanelResult::States { cells: Vec::new() },
        PanelKind::Pie => PanelResult::Pie { slices: Vec::new() },
        PanelKind::Timeline => PanelResult::Timeline { rows: Vec::new() },
        // Read by `maps::panel`.
        PanelKind::Map => PanelResult::Error {
            error: "This map could not be read.".into(),
        },
    })
}

/// `POST /api/dashboard-data`: every panel of a dashboard at once.
pub async fn data(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<DataRequest>, JsonRejection>,
) -> Result<Json<DataResponse>, ApiError> {
    let request = body(request)?;
    Ok(Json(compute(&state, &user, &request).await?))
}

/// What `request`'s panels show to `user`. Also what a display link shows,
/// as the person who made it (ADR-0099).
pub(super) async fn compute(
    state: &ApiState,
    user: &CurrentUser,
    request: &DataRequest,
) -> Result<DataResponse, ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    check_panels(&request.panels).map_err(ApiError::Invalid)?;
    let now = Timestamp::now().as_second();
    let (range, step) = (request.range, request.range.step());
    let end = now / step * step;
    let start = end - range.seconds();
    let at = now / NOW_STEP * NOW_STEP;

    let visible = visible_servers(state, user, request.within).await?;
    // A panel whose tag was removed shows no server, and says so (ADR-0240).
    let tags: Vec<Uuid> = request
        .panels
        .iter()
        .filter_map(|p| match p.servers {
            Servers::Tag { id } => Some(id),
            _ => None,
        })
        .collect();
    let gone: HashSet<Uuid> = if tags.is_empty() {
        HashSet::new()
    } else {
        let found: HashSet<Uuid> = sqlx::query_scalar("SELECT id FROM tags WHERE id = ANY($1)")
            .bind(&tags)
            .fetch_all(&state.pool)
            .await?
            .into_iter()
            .collect();
        tags.into_iter().filter(|t| !found.contains(t)).collect()
    };
    let resolved: Vec<(Vec<&Visible>, usize)> = request
        .panels
        .iter()
        .map(|p| resolve(&visible, &p.servers))
        .collect();

    // Open alerts of every alerts panel, in one statement.
    let alert_servers: BTreeSet<Uuid> = request
        .panels
        .iter()
        .zip(&resolved)
        .filter(|(p, _)| p.kind == PanelKind::Alerts)
        .flat_map(|(_, (servers, _))| servers.iter().map(|s| s.id))
        .collect();
    let mut alerts: Vec<AlertRow> = if alert_servers.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT i.id, i.server_id, s.hostname, i.metric, i.instance, i.severity, i.opened_at,
                    (SELECT max(coalesce(x.ended_at, x.ends_at)) FROM covering_silences(
                         s.id, NULL, s.site_id, si.customer_id, i.metric, i.instance) x)
                        AS silenced_until,
                    EXISTS (SELECT 1 FROM covering_silences(
                         s.id, NULL, s.site_id, si.customer_id, i.metric, i.instance) x
                        WHERE x.window_id IS NOT NULL) AS in_maintenance
             FROM incidents i JOIN servers s ON s.id = i.server_id
             JOIN sites si ON si.id = s.site_id
             WHERE i.state = 'open' AND i.server_id = ANY($1)
             ORDER BY i.severity = 'critical' DESC, i.opened_at DESC, i.id",
        )
        .bind(alert_servers.into_iter().collect::<Vec<_>>())
        .fetch_all(&state.pool)
        .await?
    };

    crate::check_names::attach(
        &state.pool,
        &mut alerts,
        |a| Some((a.server_id, a.metric.as_str(), a.instance.as_str())),
        |a, check| a.check = Some(check),
    )
    .await?;

    let unreachable = super::dependencies::unreachable_notes(
        state,
        user,
        &request
            .panels
            .iter()
            .zip(&resolved)
            .filter(|(p, _)| p.kind == PanelKind::Alerts)
            .flat_map(|(_, (servers, _))| servers.iter().map(|s| s.id))
            .collect::<BTreeSet<Uuid>>()
            .into_iter()
            .collect::<Vec<_>>(),
    )
    .await?;

    // States of the servers of states and pie panels without a metric, and
    // the incidents of timelines, each in one read.
    let of_kind = |wanted: &dyn Fn(&Panel) -> bool| -> Vec<Uuid> {
        request
            .panels
            .iter()
            .zip(&resolved)
            .filter(|(p, _)| wanted(p))
            .flat_map(|(_, (servers, _))| servers.iter().map(|s| s.id))
            .collect::<BTreeSet<Uuid>>()
            .into_iter()
            .collect()
    };
    let states = states_of(
        state,
        &of_kind(&|p| matches!(p.kind, PanelKind::States | PanelKind::Pie) && p.metric.is_none()),
    )
    .await?;
    let online: BTreeSet<Uuid> = super::servers::online(
        state,
        &[],
        &of_kind(&|p| p.kind == PanelKind::Figure && p.metric.is_none()),
    )
    .await?
    .into_iter()
    .filter_map(|(id, _, online)| online.then_some(id))
    .collect();
    let timeline_servers = of_kind(&|p| p.kind == PanelKind::Timeline);
    let incidents: Vec<IncidentRow> = if timeline_servers.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT server_id, severity, opened_at, resolved_at FROM incidents
             WHERE server_id = ANY($1) AND opened_at < to_timestamp($3)
               AND (resolved_at IS NULL OR resolved_at > to_timestamp($2))",
        )
        .bind(&timeline_servers)
        .bind(start as f64)
        .bind(now as f64)
        .fetch_all(&state.pool)
        .await?
    };

    // Metric queries, at most PARALLEL at a time; a table sends one per column.
    let semaphore = Arc::new(Semaphore::new(PARALLEL));
    let mut tasks = JoinSet::new();
    let mut results: Vec<Option<PanelResult>> = Vec::new();
    let mut answers: Vec<Vec<Option<Value>>> = Vec::new();
    for (index, (panel, (servers, _))) in request.panels.iter().zip(&resolved).enumerate() {
        answers.push(Vec::new());
        // A map reads its own nodes, within the dashboard (ADR-0185).
        if let (PanelKind::Map, Some(map)) = (panel.kind, panel.map_id) {
            results.push(Some(
                match super::maps::panel(state, user, map, request.within).await? {
                    Ok(live) => PanelResult::Map {
                        map: Box::new(live),
                    },
                    Err(error) => PanelResult::Error { error },
                },
            ));
            continue;
        }
        let selection = Selection::new(
            servers,
            &visible,
            matches!(panel.servers, Servers::List { .. } | Servers::Tag { .. }),
        );
        let calls: Vec<Call> = match &panel.columns {
            Some(columns) if panel.kind == PanelKind::Table => {
                table_calls(columns, &selection, panel.order, panel.count.unwrap_or(10))
            }
            _ if panel.kind == PanelKind::Pie && panel.metric.is_some() => {
                let selector = selection.selector(
                    panel.metric.as_deref().unwrap_or_default(),
                    panel.instance.as_deref(),
                );
                let call = build(panel, &selector, range);
                call.into_iter()
                    .chain([Call::Instant(format!("sum({selector})"))])
                    .collect()
            }
            // Read from the database.
            _ if panel.kind == PanelKind::Figure && panel.metric.is_none() => Vec::new(),
            _ => {
                let selector = selection.selector(
                    panel.metric.as_deref().unwrap_or_default(),
                    panel.instance.as_deref(),
                );
                build(panel, &selector, range).into_iter().collect()
            }
        };
        let empty = || match panel.kind {
            PanelKind::Chart | PanelKind::Area | PanelKind::Columns | PanelKind::Heatmap => {
                PanelResult::Chart { series: Vec::new() }
            }
            PanelKind::Figure | PanelKind::Gauge => PanelResult::Figure { value: None },
            PanelKind::Top | PanelKind::Bars => PanelResult::Top { rows: Vec::new() },
            PanelKind::Table => PanelResult::Table { rows: Vec::new() },
            PanelKind::Text => PanelResult::Text {},
            PanelKind::States => PanelResult::States { cells: Vec::new() },
            PanelKind::Pie => PanelResult::Pie { slices: Vec::new() },
            PanelKind::Timeline => PanelResult::Timeline { rows: Vec::new() },
            PanelKind::Map => PanelResult::Error {
                error: "This map could not be read.".into(),
            },
            PanelKind::Alerts => PanelResult::Alerts {
                alerts: Vec::new(),
                unreachable: Vec::new(),
            },
        };
        if servers.is_empty() {
            results.push(Some(empty()));
            continue;
        }
        if calls.is_empty() {
            // From the database: states, or a timeline of incidents.
            results.push(Some(match panel.kind {
                PanelKind::States | PanelKind::Pie => by_state(panel.kind, servers, &states),
                PanelKind::Figure => PanelResult::Figure {
                    value: Some(servers.iter().filter(|s| online.contains(&s.id)).count() as f64),
                },
                PanelKind::Timeline => timeline(
                    servers,
                    &incidents,
                    start,
                    now,
                    panel.count.unwrap_or(10) as usize,
                ),
                _ => empty(),
            }));
            continue;
        }
        let filter = selection.filter();
        let requests: Vec<(&'static str, Vec<(&'static str, String)>)> = calls
            .into_iter()
            .map(|call| match call {
                Call::Range(query) => (
                    "/api/v1/query_range",
                    vec![
                        ("query", query),
                        ("start", start.to_string()),
                        ("end", end.to_string()),
                        ("step", step.to_string()),
                    ],
                ),
                Call::Instant(query) => (
                    "/api/v1/query",
                    vec![("query", query), ("time", at.to_string())],
                ),
            })
            .collect();
        if requests
            .iter()
            .any(|(_, params)| params[0].1.len() + filter.len() > MAX_QUERY_BYTES)
        {
            results.push(Some(PanelResult::Error {
                error: "Too many sites or servers for one panel. Choose a site or a customer."
                    .into(),
            }));
            continue;
        }
        let Some(vm) = state.metrics.clone() else {
            results.push(Some(PanelResult::Error {
                error: "No metrics backend is configured.".into(),
            }));
            continue;
        };
        results.push(None);
        answers[index] = vec![None; requests.len()];
        for (sub, (path, mut params)) in requests.into_iter().enumerate() {
            params.push(("extra_filters[]", filter.clone()));
            let (vm, cache, semaphore) =
                (vm.clone(), state.dashboard_cache.clone(), semaphore.clone());
            tasks.spawn(async move {
                let _permit = semaphore.acquire_owned().await;
                (index, sub, cached(&vm, &cache, path, &params).await)
            });
        }
    }
    while let Some(joined) = tasks.join_next().await {
        let (index, sub, answer) = joined.map_err(|e| ApiError::Internal(e.to_string()))?;
        match answer {
            Ok(data) => answers[index][sub] = Some(data),
            // The first failure of a panel is the one it shows.
            Err(error) if results[index].is_none() => {
                results[index] = Some(PanelResult::Error {
                    error: failure(&error),
                });
            }
            Err(_) => {}
        }
    }
    for (index, panel) in request.panels.iter().enumerate() {
        if results[index].is_some() {
            continue;
        }
        let data: Vec<Value> = std::mem::take(&mut answers[index])
            .into_iter()
            .flatten()
            .collect();
        let servers = &resolved[index].0;
        let converted = if panel.kind == PanelKind::Table {
            convert_table(panel, servers, data)
        } else if panel.kind == PanelKind::Pie {
            convert_pie(servers, data)
        } else if panel.kind == PanelKind::States {
            match data.into_iter().next() {
                Some(data) => convert_states(panel, servers, data),
                None => Err(ApiError::Internal("no answer".into())),
            }
        } else {
            match data.into_iter().next() {
                Some(data) => convert(panel, servers, data),
                None => Err(ApiError::Internal("no answer".into())),
            }
        };
        results[index] = Some(converted.unwrap_or_else(|e| PanelResult::Error {
            error: e.to_string(),
        }));
    }

    let panels = request
        .panels
        .iter()
        .zip(resolved.iter())
        .zip(results)
        .map(|((panel, (servers, unavailable)), result)| {
            let result = match (panel.kind, result) {
                _ if matches!(panel.servers, Servers::Tag { id } if gone.contains(&id)) => {
                    PanelResult::Error {
                        error: "This panel's tag was removed: choose its servers again.".into(),
                    }
                }
                (PanelKind::Alerts, _) => {
                    let ids: BTreeSet<Uuid> = servers.iter().map(|s| s.id).collect();
                    PanelResult::Alerts {
                        alerts: alerts
                            .iter()
                            .filter(|a| ids.contains(&a.server_id))
                            .take(panel.count.unwrap_or(10) as usize)
                            .map(|a| AlertRow {
                                id: a.id,
                                server_id: a.server_id,
                                hostname: a.hostname.clone(),
                                metric: a.metric.clone(),
                                instance: a.instance.clone(),
                                check: a.check.clone(),
                                severity: a.severity.clone(),
                                opened_at: a.opened_at,
                                silenced_until: a.silenced_until,
                                in_maintenance: a.in_maintenance,
                            })
                            .collect(),
                        unreachable: servers
                            .iter()
                            .filter_map(|s| {
                                Some(UnreachableServer {
                                    server_id: s.id,
                                    hostname: s.hostname.clone(),
                                    note: unreachable.get(&s.id)?.clone(),
                                })
                            })
                            .collect(),
                    }
                }
                (_, Some(result)) => result,
                (_, None) => PanelResult::Error {
                    error: "internal error".into(),
                },
            };
            PanelData {
                id: panel.id.clone(),
                servers: servers.len(),
                unavailable: *unavailable,
                result,
            }
        })
        .collect();
    Ok(DataResponse {
        start,
        end,
        step,
        at,
        now,
        panels,
    })
}

/// Query string of `GET /api/dashboard-metrics`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct CatalogParams {
    /// Only the servers of this site.
    pub site_id: Option<Uuid>,
    /// Only the servers of this customer.
    pub customer_id: Option<Uuid>,
    /// Also list what this metric watches.
    pub metric: Option<String>,
}

/// Body of `GET /api/dashboard-metrics`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = MetricCatalog)]
pub struct Catalog {
    /// `monitorflow_*` metrics reported in the last day, sorted.
    pub metrics: Vec<String>,
    /// The instances of `metric`, sorted; empty without it.
    pub instances: Vec<String>,
}

/// `GET /api/dashboard-metrics`: what panels can show, among the servers
/// the user reads, optionally of one site or customer.
pub async fn catalog(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<CatalogParams>, QueryRejection>,
) -> Result<Json<Catalog>, ApiError> {
    let Query(params) = params.map_err(|r| ApiError::Invalid(r.body_text()))?;
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    if let Some(metric) = &params.metric {
        check_metric(metric)?;
    }
    if params
        .site_id
        .is_some_and(|s| !user.readable_sites().contains(s))
    {
        return Err(ApiError::NotFound);
    }
    let (all, sites) = user.readable_sites().bind();
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sites
         WHERE ($1 OR id = ANY($2)) AND ($3::uuid IS NULL OR id = $3)
           AND ($4::uuid IS NULL OR customer_id = $4)",
    )
    .bind(all)
    .bind(&sites)
    .bind(params.site_id)
    .bind(params.customer_id)
    .fetch_all(&state.pool)
    .await?;
    let mut catalog = Catalog {
        metrics: Vec::new(),
        instances: Vec::new(),
    };
    if names.is_empty() {
        return Ok(Json(catalog));
    }
    let vm = state
        .metrics
        .clone()
        .ok_or_else(|| ApiError::MetricsUnavailable("no VictoriaMetrics configured".into()))?;
    let sites = one_of(names.iter().map(String::as_str));
    let filter = format!("{{site=~{sites}}}");
    if filter.len() * 2 > MAX_QUERY_BYTES {
        return Err(ApiError::Invalid(
            "Too many sites at once. Choose a customer or a site.".into(),
        ));
    }
    // Aligned to the minute, so the editor's requests share answers.
    let now = Timestamp::now().as_second() / 60 * 60;
    let window = |matcher: String| {
        vec![
            ("match[]", matcher),
            ("start", (now - CATALOG_WINDOW).to_string()),
            ("end", now.to_string()),
            ("extra_filters[]", filter.clone()),
        ]
    };
    let strings = |data: Value| -> Vec<String> {
        match data {
            Value::Array(values) => values
                .into_iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .take(MAX_CATALOG)
                .collect(),
            _ => Vec::new(),
        }
    };
    let cache = &state.dashboard_cache;
    let matcher = format!(
        "{{__name__=~{},site=~{sites}}}",
        quote(&format!("{METRIC_PREFIX}.+"))
    );
    let names = cached(
        &vm,
        cache,
        "/api/v1/label/__name__/values",
        &window(matcher),
    )
    .await
    .map_err(backend)?;
    catalog.metrics = strings(names)
        .into_iter()
        .filter(|m| check_metric(m).is_ok())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if let Some(metric) = &params.metric {
        let matcher = format!("{metric}{{site=~{sites}}}");
        let values = cached(
            &vm,
            cache,
            "/api/v1/label/instance/values",
            &window(matcher),
        )
        .await
        .map_err(backend)?;
        catalog.instances = strings(values)
            .into_iter()
            .filter(|i| !i.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
    }
    Ok(Json(catalog))
}

fn backend(error: QueryError) -> ApiError {
    match error {
        QueryError::Timeout => ApiError::MetricsTimeout,
        other => ApiError::MetricsUnavailable(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn server(n: u128, site: &str, customer: u128, removed: bool) -> Visible {
        Visible {
            id: Uuid::from_u128(n),
            peer_id: format!("agent-{n}"),
            hostname: format!("web-{n}"),
            site_id: Uuid::from_u128(1000 + site.len() as u128),
            site_name: site.to_owned(),
            customer_id: Uuid::from_u128(customer),
            removed,
            tags: vec![Uuid::from_u128(40 + n)],
        }
    }

    fn panel(value: Value) -> Panel {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn regex_characters_in_site_names_are_literal() {
        assert_eq!(regex_escape("a.b|c(d)*"), r"a\.b\|c\(d\)\*");
        assert_eq!(one_of(["b", "a.x", "b"]), r#""a\\.x|b""#);
        assert_eq!(one_of(["o\"b"]), r#""o\"b""#);
    }

    #[test]
    fn selections_name_sites_peers_and_leave_out_removed_servers() {
        let visible = vec![
            server(1, "paris", 1, false),
            server(2, "paris", 1, true),
            server(3, "lyon.x", 1, false),
        ];
        let (all, missing) = resolve(&visible, &Servers::All);
        assert_eq!((all.len(), missing), (2, 0));
        let selection = Selection::new(&all, &visible, false);
        assert_eq!(
            selection.selector("monitorflow_cpu_usage_ratio", Some("total")),
            r#"monitorflow_cpu_usage_ratio{site=~"lyon\\.x|paris",peer!~"agent-2",instance="total"}"#
        );
        assert_eq!(selection.filter(), r#"{site=~"lyon\\.x|paris"}"#);

        let ids = vec![Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(9)];
        let (named, missing) = resolve(&visible, &Servers::List { ids });
        assert_eq!((named.len(), missing), (1, 2));
        let selection = Selection::new(&named, &visible, true);
        assert_eq!(
            selection.selector("monitorflow_disk_used_ratio", None),
            r#"monitorflow_disk_used_ratio{site=~"paris",peer=~"agent-1"}"#
        );
        let site = Servers::Site {
            id: visible[2].site_id,
        };
        assert_eq!(resolve(&visible, &site).0.len(), 1);
        let other = Servers::Customer {
            id: Uuid::from_u128(7),
        };
        assert!(resolve(&visible, &other).0.is_empty());
        // A tag: its servers now, never a removed one.
        let tag = |n: u128| Servers::Tag {
            id: Uuid::from_u128(40 + n),
        };
        let (tagged, missing) = resolve(&visible, &tag(3));
        assert_eq!((tagged.len(), tagged[0].id, missing), (1, visible[2].id, 0));
        assert!(resolve(&visible, &tag(2)).0.is_empty());
        let selection = Selection::new(&tagged, &visible, true);
        assert_eq!(
            selection.selector("monitorflow_disk_used_ratio", None),
            r#"monitorflow_disk_used_ratio{site=~"lyon\\.x",peer=~"agent-3"}"#
        );
    }

    #[test]
    fn panels_become_aggregations_in_the_backend() {
        let s = "m{site=~\"p\"}";
        let chart = |combine: &str, metric: &str| {
            panel(
                json!({"id": "a", "title": "t", "kind": "chart", "metric": metric, "combine": combine}),
            )
        };
        let cpu = "monitorflow_cpu_usage_ratio";
        let free = "monitorflow_memory_available_bytes";
        assert_eq!(
            build(&chart("each", cpu), s, TimeRange::Hour),
            Some(Call::Range(format!("topk_max(8, {s})")))
        );
        assert_eq!(
            build(&chart("each", free), s, TimeRange::Week),
            Some(Call::Range(format!(
                "bottomk_min(8, min_over_time({s}[1800s]))"
            )))
        );
        assert_eq!(
            build(&chart("avg", cpu), s, TimeRange::Day),
            Some(Call::Range(format!("avg(max_over_time({s}[300s]))")))
        );
        assert_eq!(
            build(
                &chart("sum", "monitorflow_disk_total_bytes"),
                s,
                TimeRange::Month
            ),
            Some(Call::Range(format!("sum(avg_over_time({s}[7200s]))")))
        );
        let figure = panel(
            json!({"id": "a", "title": "t", "kind": "figure", "metric": cpu, "combine": "count"}),
        );
        assert_eq!(
            build(&figure, s, TimeRange::Hour),
            Some(Call::Instant(format!("count(count by (peer) ({s}))")))
        );
        let top = panel(
            json!({"id": "a", "title": "t", "kind": "top", "metric": free, "order": "lowest", "count": 3}),
        );
        assert_eq!(
            build(&top, s, TimeRange::Hour),
            Some(Call::Instant(format!("bottomk(3, {s})")))
        );
        let alerts = panel(json!({"id": "a", "title": "t", "kind": "alerts", "count": 3}));
        assert_eq!(build(&alerts, s, TimeRange::Hour), None);
        // Kinds drawing the same data run the same query.
        for (kind, base) in [("area", "chart"), ("columns", "chart")] {
            let fields = json!({"id": "a", "title": "t", "metric": cpu, "combine": "each"});
            let mut other = fields.clone();
            other["kind"] = json!(kind);
            let mut same = fields;
            same["kind"] = json!(base);
            assert_eq!(
                build(&panel(other), s, TimeRange::Day),
                build(&panel(same), s, TimeRange::Day)
            );
        }
        let gauge = panel(
            json!({"id": "a", "title": "t", "kind": "gauge", "metric": cpu, "combine": "max"}),
        );
        assert_eq!(
            build(&gauge, s, TimeRange::Hour),
            Some(Call::Instant(format!("max({s})")))
        );
        let bars = panel(
            json!({"id": "a", "title": "t", "kind": "bars", "metric": free, "order": "lowest", "count": 4}),
        );
        assert_eq!(
            build(&bars, s, TimeRange::Hour),
            Some(Call::Instant(format!("bottomk(4, {s})")))
        );
    }

    #[test]
    fn answers_keep_only_the_panels_servers() {
        let visible = [server(1, "paris", 1, false), server(2, "paris", 1, false)];
        let servers: Vec<&Visible> = visible.iter().collect();
        let matrix = json!({"result": [
            {"metric": {"peer": "agent-1", "instance": "/"}, "values": [[1, "0.5"]]},
            {"metric": {"peer": "agent-2", "instance": "/data"}, "values": [[1, "0.9"]]},
            {"metric": {"peer": "intruder", "instance": "/"}, "values": [[1, "0.99"]]},
            {"metric": {}, "values": [[1, "0.1"]]}
        ]});
        let chart = panel(json!({"id": "a", "title": "t", "kind": "chart",
            "metric": "monitorflow_disk_used_ratio", "combine": "each"}));
        let PanelResult::Chart { series } = convert(&chart, &servers, matrix.clone()).unwrap()
        else {
            panic!()
        };
        let labels: Vec<&str> = series.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, ["web-1 /", "web-2 /data"]);

        let top = panel(json!({"id": "a", "title": "t", "kind": "top",
            "metric": "monitorflow_disk_used_ratio", "order": "highest", "count": 1}));
        let PanelResult::Top { rows } = convert(&top, &servers, matrix.clone()).unwrap() else {
            panic!()
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].hostname.as_str(), rows[0].value),
            ("web-2", Some(0.9))
        );

        let avg = panel(json!({"id": "a", "title": "t", "kind": "chart",
            "metric": "monitorflow_disk_used_ratio", "combine": "avg"}));
        let combined = json!({"result": [{"metric": {}, "values": [[1, "0.1"]]}]});
        let PanelResult::Chart { series } = convert(&avg, &servers, combined).unwrap() else {
            panic!()
        };
        assert_eq!(
            (series[0].label.as_str(), series[0].server_id),
            ("Average", None)
        );
        // Bars draw top rows, a gauge a figure.
        let bars = panel(json!({"id": "a", "title": "t", "kind": "bars",
            "metric": "monitorflow_disk_used_ratio", "order": "highest", "count": 1}));
        assert!(
            matches!(convert(&bars, &servers, matrix).unwrap(), PanelResult::Top { rows } if rows.len() == 1)
        );
        let gauge = panel(json!({"id": "a", "title": "t", "kind": "gauge",
            "metric": "monitorflow_disk_used_ratio", "combine": "max"}));
        let one = json!({"result": [{"metric": {}, "values": [[1, "0.7"]]}]});
        assert!(
            matches!(convert(&gauge, &servers, one).unwrap(), PanelResult::Figure { value: Some(v) } if v == 0.7)
        );
    }

    #[test]
    fn heatmaps_take_the_worst_rows_and_tables_a_query_per_column() {
        let s = "m{site=~\"p\"}";
        let heat = panel(json!({"id": "a", "title": "t", "kind": "heatmap",
            "metric": "monitorflow_cpu_usage_ratio", "count": 12}));
        assert_eq!(
            build(&heat, s, TimeRange::Day),
            Some(Call::Range(format!(
                "topk_max(12, max_over_time({s}[300s]))"
            )))
        );
        let visible = [server(1, "paris", 1, false)];
        let servers: Vec<&Visible> = visible.iter().collect();
        let selection = Selection::new(&servers, &visible, false);
        let columns = vec![
            TableColumn {
                metric: "monitorflow_cpu_usage_ratio".into(),
                instance: Some("total".into()),
            },
            TableColumn {
                metric: "monitorflow_memory_available_ratio".into(),
                instance: None,
            },
        ];
        let first = r#"topk(5, max by (peer) (monitorflow_cpu_usage_ratio{site=~"paris",instance="total"}))"#;
        assert_eq!(
            table_calls(&columns, &selection, Some(Order::Highest), 5),
            [
                Call::Instant(first.into()),
                Call::Instant(format!(
                    r#"min by (peer) (monitorflow_memory_available_ratio{{site=~"paris"}}) and on (peer) {first}"#
                )),
            ]
        );
    }

    #[test]
    fn tables_sort_servers_by_their_first_column() {
        let visible = [
            server(1, "paris", 1, false),
            server(2, "paris", 1, false),
            server(3, "paris", 1, false),
        ];
        let servers: Vec<&Visible> = visible.iter().collect();
        let table = panel(
            json!({"id": "a", "title": "t", "kind": "table", "order": "highest", "count": 2,
            "columns": [{"metric": "monitorflow_cpu_usage_ratio"}, {"metric": "monitorflow_disk_used_ratio"}]}),
        );
        let cpu = json!({"result": [
            {"metric": {"peer": "agent-1"}, "value": [1, "0.2"]},
            {"metric": {"peer": "agent-2"}, "value": [1, "0.9"]},
            {"metric": {"peer": "intruder"}, "value": [1, "1"]}
        ]});
        let disk = json!({"result": [
            {"metric": {"peer": "agent-3"}, "value": [1, "0.5"]},
            {"metric": {"peer": "agent-2"}, "value": [1, "0.4"]}
        ]});
        let PanelResult::Table { rows } = convert_table(&table, &servers, vec![cpu, disk]).unwrap()
        else {
            panic!()
        };
        let shown: Vec<(&str, Vec<Option<f64>>)> = rows
            .iter()
            .map(|r| (r.hostname.as_str(), r.values.clone()))
            .collect();
        assert_eq!(
            shown,
            [
                ("web-2", vec![Some(0.9), Some(0.4)]),
                ("web-1", vec![Some(0.2), None])
            ]
        );
    }

    #[test]
    fn states_go_worst_first_as_squares_or_slices() {
        let visible = [
            server(1, "paris", 1, false),
            server(2, "paris", 1, false),
            server(3, "paris", 1, false),
            server(4, "paris", 1, false),
        ];
        let servers: Vec<&Visible> = visible.iter().collect();
        let states: HashMap<Uuid, ServerState> = [
            (Uuid::from_u128(1), ServerState::Ok),
            (Uuid::from_u128(2), ServerState::Critical),
            (Uuid::from_u128(3), ServerState::Ok),
        ]
        .into();
        let PanelResult::States { cells } = by_state(PanelKind::States, &servers, &states) else {
            panic!()
        };
        let names: Vec<&str> = cells.iter().map(|c| c.hostname.as_str()).collect();
        assert_eq!(names, ["web-2", "web-1", "web-3"]);
        let PanelResult::Pie { slices } = by_state(PanelKind::Pie, &servers, &states) else {
            panic!()
        };
        let shares: Vec<(&str, f64)> = slices.iter().map(|s| (s.label.as_str(), s.value)).collect();
        assert_eq!(shares, [("critical", 1.0), ("ok", 2.0)]);
    }

    #[test]
    fn pies_of_a_metric_name_the_largest_servers_and_the_rest() {
        let visible = [server(1, "paris", 1, false), server(2, "paris", 1, false)];
        let servers: Vec<&Visible> = visible.iter().collect();
        let top = json!({"result": [
            {"metric": {"peer": "agent-1"}, "value": [1, "30"]},
            {"metric": {"peer": "agent-2"}, "value": [1, "60"]},
            {"metric": {"peer": "intruder"}, "value": [1, "999"]}
        ]});
        let total = json!({"result": [{"metric": {}, "value": [1, "100"]}]});
        let PanelResult::Pie { slices } = convert_pie(&servers, vec![top, total]).unwrap() else {
            panic!()
        };
        let shares: Vec<(&str, f64)> = slices.iter().map(|s| (s.label.as_str(), s.value)).collect();
        assert_eq!(shares, [("web-2", 60.0), ("web-1", 30.0), ("Other", 10.0)]);
        let pie =
            panel(json!({"id": "a", "title": "t", "kind": "pie", "metric": "monitorflow_x_bytes"}));
        assert_eq!(
            build(&pie, "m", TimeRange::Hour),
            Some(Call::Instant("topk(7, sum by (peer) (m))".into()))
        );
        let states = panel(
            json!({"id": "a", "title": "t", "kind": "states", "metric": "monitorflow_memory_available_ratio"}),
        );
        assert_eq!(
            build(&states, "m", TimeRange::Hour),
            Some(Call::Instant("bottomk(500, min by (peer) (m))".into()))
        );
    }

    #[test]
    fn timelines_clip_alerts_to_the_range_and_put_the_longest_first() {
        let visible = [
            server(1, "paris", 1, false),
            server(2, "paris", 1, false),
            server(3, "paris", 1, false),
        ];
        let servers: Vec<&Visible> = visible.iter().collect();
        let at = |t: i64| Timestamp::from_second(t).unwrap();
        let incidents: Vec<IncidentRow> = vec![
            (Uuid::from_u128(2), "warning".into(), at(50), Some(at(150))),
            (Uuid::from_u128(3), "critical".into(), at(900), None),
            (Uuid::from_u128(1), "warning".into(), at(10), Some(at(20))),
        ];
        let PanelResult::Timeline { rows } = timeline(&servers, &incidents, 100, 1_000, 2) else {
            panic!()
        };
        let shown: Vec<(&str, Vec<(i64, i64)>)> = rows
            .iter()
            .map(|r| {
                (
                    r.hostname.as_str(),
                    r.spans.iter().map(|s| (s.start, s.end)).collect(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [("web-3", vec![(900, 1_000)]), ("web-2", vec![(100, 150)])]
        );
    }

    #[test]
    fn the_cache_keeps_answers_for_a_while() {
        let cache = Cache::default();
        cache.put("q".into(), json!(1));
        assert_eq!(cache.get("q"), Some(json!(1)));
        assert_eq!(cache.get("other"), None);
        for i in 0..CACHE_ENTRIES + 1 {
            cache.put(i.to_string(), json!(i));
        }
        assert!(cache.entries.lock().unwrap().len() <= CACHE_ENTRIES);
    }
}
