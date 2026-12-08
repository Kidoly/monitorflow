//! Metric query proxy to VictoriaMetrics (ADR-0018).
//!
//! Callers never send PromQL. They name a server, a metric and optionally
//! an instance and an aggregation; the API builds the query itself with
//! the server's `peer` and `site` matchers (ADR-0013) and also passes them
//! as VictoriaMetrics `extra_label` filters, so a series of another server
//! cannot be selected even if the builder had a bug. The server is looked
//! up with the user's site scope first: one outside it is 404 and nothing
//! is sent to VictoriaMetrics.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::Json;
use jiff::SignedDuration;
use monitorflow_common::time::Timestamp;
use monitorflow_sensors::validate;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::access::authorize;
use super::auth::CurrentUser;
use super::{ApiError, ApiState};
use crate::vm_query::{QueryError, VmQuery};

/// Prefix of every metric the ingest writes (ADR-0013).
pub use crate::ingest::validate::METRIC_PREFIX;
/// Longest range of a range query.
pub const MAX_RANGE: SignedDuration = SignedDuration::from_hours(31 * 24);
/// Default range of a range query without `start`.
pub const DEFAULT_RANGE: SignedDuration = SignedDuration::from_hours(1);
/// Most points per series, as Prometheus allows.
pub const MAX_POINTS: i64 = 11_000;
/// Smallest step, in seconds.
pub const MIN_STEP: i64 = 1;
/// Points per series when the step is not given.
const DEFAULT_POINTS: i64 = 720;
/// Most series in one answer.
pub const MAX_SERIES: usize = 500;
/// Longest `lookback` of an instant query, in seconds: two intervals of
/// the longest check (ADR-0097).
pub const MAX_LOOKBACK: i64 = 2 * 86_400;
/// How far back discovery looks.
pub const DISCOVERY_WINDOW: SignedDuration = SignedDuration::from_hours(24);
/// Most series discovery reads for one server.
pub const MAX_DISCOVERY_SERIES: usize = 10_000;

/// A simple aggregation across the selected series.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Aggregation {
    Avg,
    Min,
    Max,
    Sum,
    Count,
}

impl Aggregation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Avg => "avg",
            Self::Min => "min",
            Self::Max => "max",
            Self::Sum => "sum",
            Self::Count => "count",
        }
    }
}

/// How each point of a range summarizes the samples since the previous
/// point. Without it, a point is the last sample before it, so a spike
/// between two points of a long range is not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Rollup {
    Avg,
    Max,
    Min,
    Last,
}

impl Rollup {
    pub(super) fn function(self) -> &'static str {
        match self {
            Self::Avg => "avg_over_time",
            Self::Max => "max_over_time",
            Self::Min => "min_over_time",
            Self::Last => "last_over_time",
        }
    }
}

/// Query string of `GET /api/metrics/query`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct InstantParams {
    /// The server whose metric to read.
    pub server_id: Uuid,
    /// Full name, `monitorflow_<sensor metric>`.
    pub metric: String,
    /// What the sensor watches, like `/var` or `total`; every instance when
    /// absent.
    pub instance: Option<String>,
    /// Defaults to now.
    pub time: Option<Timestamp>,
    /// Combines the series into one: `avg`, `min`, `max`, `sum` or `count`.
    pub agg: Option<Aggregation>,
    /// 1 to 172800 seconds: the last value within this window rather than within
    /// VictoriaMetrics' default, for checks that run less often (ADR-0097).
    pub lookback: Option<i64>,
}

/// Query string of `GET /api/metrics/query_range`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct RangeParams {
    /// The server whose metric to read.
    pub server_id: Uuid,
    /// Full name, `monitorflow_<sensor metric>`.
    pub metric: String,
    /// What the sensor watches, like `/var` or `total`; every instance when
    /// absent.
    pub instance: Option<String>,
    /// Defaults to `end` minus one hour.
    pub start: Option<Timestamp>,
    /// Defaults to now.
    pub end: Option<Timestamp>,
    /// Seconds; defaults to the range over 720, at least one second.
    pub step: Option<i64>,
    /// Combines the series into one: `avg`, `min`, `max`, `sum` or `count`.
    pub agg: Option<Aggregation>,
    /// Applied per series over a window of one step, before `agg`.
    pub rollup: Option<Rollup>,
}

/// One series: its labels and its `[unix seconds, value]` points. A value
/// that is not finite is `null`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SeriesView {
    /// `__name__`, `instance`, `peer` (the server's name) and `site`, or
    /// none once aggregated.
    pub labels: BTreeMap<String, String>,
    /// `[unix seconds, value]`, oldest first.
    pub points: Vec<(f64, Option<f64>)>,
}

/// Body of both query endpoints.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct QueryResult {
    /// The PromQL the API ran, filters included.
    pub query: String,
    /// At most 500.
    pub series: Vec<SeriesView>,
}

/// One metric of a server and the instances seen for it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct MetricInfo {
    /// Full name, `monitorflow_<sensor metric>`, for `metric` of the
    /// query routes.
    pub name: String,
    /// What the sensor watches, sorted; `""` for a metric without one.
    pub instances: Vec<String>,
}

/// Body of `GET /api/servers/{id}/metrics`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct MetricList {
    /// By name.
    pub metrics: Vec<MetricInfo>,
    /// The server had more series than discovery reads.
    pub truncated: bool,
}

/// The labels that tie a series to one server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub peer: String,
    pub site: String,
}

impl Target {
    /// The `peer` and `site` matchers of a selector, without braces.
    pub(super) fn matchers(&self) -> String {
        format!("peer={},site={}", quote(&self.peer), quote(&self.site))
    }

    /// `extra_label` parameters, which VictoriaMetrics adds to every
    /// selector of the query.
    pub(super) fn extra_labels(&self) -> [(&'static str, String); 2] {
        [
            ("extra_label", format!("peer={}", self.peer)),
            ("extra_label", format!("site={}", self.site)),
        ]
    }
}

/// A PromQL string literal for `value`.
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Refuses anything but `monitorflow_` and a valid sensor metric name.
pub fn check_metric(metric: &str) -> Result<(), ApiError> {
    let ok = metric
        .strip_prefix(METRIC_PREFIX)
        .is_some_and(|rest| validate::sensor_name(rest).is_ok());
    ok.then_some(()).ok_or_else(|| {
        ApiError::Invalid(format!(
            "metric must be `{METRIC_PREFIX}` followed by a sensor metric name, like `{METRIC_PREFIX}cpu_usage_ratio`"
        ))
    })
}

/// The PromQL for `metric` of `target`, with an optional instance, rollup
/// over a window in seconds, and aggregation. `metric` and `instance`
/// must be checked first.
pub fn build_query(
    metric: &str,
    target: &Target,
    instance: Option<&str>,
    rollup: Option<(Rollup, i64)>,
    agg: Option<Aggregation>,
) -> String {
    let mut selector = format!("{metric}{{{}", target.matchers());
    if let Some(instance) = instance {
        selector.push_str(&format!(",instance={}", quote(instance)));
    }
    selector.push('}');
    if let Some((rollup, window)) = rollup {
        selector = format!("{}({selector}[{window}s])", rollup.function());
    }
    match agg {
        Some(agg) => format!("{}({selector})", agg.as_str()),
        None => selector,
    }
}

/// `(start, end)` of a query: `end` defaults to `now`, `start` to
/// [`DEFAULT_RANGE`] before `end`, and they are at most [`MAX_RANGE`]
/// apart. Shared with the logs (ADR-0091).
pub(super) fn window(
    start: Option<Timestamp>,
    end: Option<Timestamp>,
    now: Timestamp,
) -> Result<(Timestamp, Timestamp), ApiError> {
    let end = end.unwrap_or(now);
    let start = match start {
        Some(start) => start,
        None => end
            .checked_sub(DEFAULT_RANGE)
            .map_err(|_| ApiError::Invalid("end is too far in the past".into()))?,
    };
    if start >= end {
        return Err(ApiError::Invalid("start must be before end".into()));
    }
    if end - start > MAX_RANGE {
        return Err(ApiError::Invalid(format!(
            "range must be at most {} days",
            MAX_RANGE.as_hours() / 24
        )));
    }
    Ok((start, end))
}

/// `(start, end, step)` of a range query, bounded.
pub fn range(params: &RangeParams, now: Timestamp) -> Result<(i64, i64, i64), ApiError> {
    let (start, end) = window(params.start, params.end, now)?;
    let seconds = (end - start).as_secs().max(1);
    let step = params
        .step
        .unwrap_or_else(|| (seconds / DEFAULT_POINTS).max(MIN_STEP));
    if step < MIN_STEP {
        return Err(ApiError::Invalid(format!(
            "step must be at least {MIN_STEP} second"
        )));
    }
    if seconds / step >= MAX_POINTS {
        return Err(ApiError::Invalid(format!(
            "range over step must be under {MAX_POINTS} points"
        )));
    }
    Ok((start.as_second(), end.as_second(), step))
}

fn check_lookback(lookback: Option<i64>) -> Result<(), ApiError> {
    match lookback {
        Some(s) if !(1..=MAX_LOOKBACK).contains(&s) => Err(ApiError::Invalid(format!(
            "lookback must be 1 to {MAX_LOOKBACK} seconds"
        ))),
        _ => Ok(()),
    }
}

fn check_instance(instance: Option<&str>) -> Result<(), ApiError> {
    match instance {
        Some(i) => validate::instance(i).map_err(|e| ApiError::Invalid(e.to_string())),
        None => Ok(()),
    }
}

fn query_params<T>(params: Result<Query<T>, QueryRejection>) -> Result<T, ApiError> {
    params
        .map(|Query(p)| p)
        .map_err(|rejection| ApiError::Invalid(rejection.body_text()))
}

/// The `peer`/`site` of `server` if the user may read it. Shared with
/// the logs (ADR-0091).
pub(super) async fn server_target(
    state: &ApiState,
    user: &CurrentUser,
    server: Uuid,
) -> Result<Target, ApiError> {
    let row: Option<(String, Uuid, String)> = sqlx::query_as(
        "SELECT s.peer_id, s.site_id, si.name FROM servers s
         JOIN sites si ON si.id = s.site_id WHERE s.id = $1",
    )
    .bind(server)
    .fetch_optional(&state.pool)
    .await?;
    authorize(user, row.as_ref().map(|r| r.1), false)?;
    let (peer, _, site) = row.ok_or(ApiError::NotFound)?;
    Ok(Target { peer, site })
}

/// The backend and the `peer`/`site` of `server` if the user may read it.
async fn target(
    state: &ApiState,
    user: &CurrentUser,
    server: Uuid,
) -> Result<(VmQuery, Target), ApiError> {
    let target = server_target(state, user, server).await?;
    let vm = state
        .metrics
        .clone()
        .ok_or_else(|| ApiError::MetricsUnavailable("no VictoriaMetrics configured".into()))?;
    Ok((vm, target))
}

pub(super) fn backend_error(error: QueryError) -> ApiError {
    match error {
        QueryError::Timeout => ApiError::MetricsTimeout,
        QueryError::Rejected(message) => {
            tracing::warn!(%message, "VictoriaMetrics rejected a query");
            ApiError::Invalid(
                "metrics backend rejected the query; narrow the range or filter by instance".into(),
            )
        }
        other => ApiError::MetricsUnavailable(other.to_string()),
    }
}

/// Converts a `vector` or `matrix` result, refusing more than
/// [`MAX_SERIES`] series.
pub(super) fn series(data: Value) -> Result<Vec<SeriesView>, ApiError> {
    let malformed = || ApiError::MetricsUnavailable("unexpected query result".into());
    let Value::Array(results) = &data["result"] else {
        return Err(malformed());
    };
    if results.len() > MAX_SERIES {
        return Err(ApiError::Invalid(format!(
            "query returns more than {MAX_SERIES} series; filter by instance or aggregate"
        )));
    }
    let point = |p: &Value| -> Option<(f64, Option<f64>)> {
        let time = p.get(0)?.as_f64()?;
        let value = p.get(1)?.as_str()?.parse::<f64>().ok();
        Some((time, value.filter(|v| v.is_finite())))
    };
    results
        .iter()
        .map(|r| {
            let labels = serde_json::from_value(r["metric"].clone()).map_err(|_| malformed())?;
            let points = match (&r["values"], &r["value"]) {
                (Value::Array(values), _) => values.iter().map(point).collect(),
                (_, value @ Value::Array(_)) => point(value).map(|p| vec![p]),
                _ => None,
            };
            Ok(SeriesView {
                labels,
                points: points.ok_or_else(malformed)?,
            })
        })
        .collect()
}

/// The newest series of one metric and instance: its last value, when it
/// was written, in unix seconds, and its labels.
#[derive(Debug, Clone, Default)]
pub(super) struct Last {
    pub(super) value: f64,
    pub(super) at: f64,
    pub(super) labels: BTreeMap<String, String>,
}

/// By `(metric, instance)`, the newest series.
pub(super) type Newest = BTreeMap<(String, String), Last>;

/// Joins the values and times of the same series, keeping the newest per
/// `(metric, instance)`: a label that changed leaves an older series in
/// the window.
pub(super) fn newest(values: Vec<SeriesView>, times: Vec<SeriesView>) -> Newest {
    let last = |s: &SeriesView| s.points.last().and_then(|p| p.1);
    let times: BTreeMap<BTreeMap<String, String>, f64> = times
        .iter()
        .filter_map(|s| Some((s.labels.clone(), last(s)?)))
        .collect();
    let mut newest = Newest::new();
    for series in values {
        let (Some(value), Some(&at)) = (last(&series), times.get(&series.labels)) else {
            continue;
        };
        let key = (
            series.labels.get("__name__").cloned().unwrap_or_default(),
            series.labels.get("instance").cloned().unwrap_or_default(),
        );
        let entry = newest.entry(key).or_default();
        if entry.labels.is_empty() || at > entry.at {
            *entry = Last {
                value,
                at,
                labels: series.labels,
            };
        }
    }
    newest
}

/// The newest series of `selector`, a selector of `target`'s series,
/// within `lookback` seconds of now: two instant queries, the last values
/// and their times, one after the other.
pub(super) async fn last_values(
    vm: &VmQuery,
    target: &Target,
    selector: &str,
    lookback: i64,
) -> Result<Newest, ApiError> {
    let now = Timestamp::now().as_second().to_string();
    let mut results = Vec::new();
    for function in ["last_over_time", "tlast_over_time"] {
        let params: Vec<(&str, String)> = [
            (
                "query",
                format!("{function}({selector}[{lookback}s]) keep_metric_names"),
            ),
            ("time", now.clone()),
        ]
        .into_iter()
        .chain(target.extra_labels())
        .collect();
        let data = vm
            .get("/api/v1/query", &params)
            .await
            .map_err(backend_error)?;
        results.push(series(data)?);
    }
    let times = results.pop().unwrap_or_default();
    let values = results.pop().unwrap_or_default();
    Ok(newest(values, times))
}

/// `GET /api/metrics/query`: the value of one metric of one server at
/// `time`.
pub async fn query(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<InstantParams>, QueryRejection>,
) -> Result<Json<QueryResult>, ApiError> {
    let params = query_params(params)?;
    check_metric(&params.metric)?;
    check_instance(params.instance.as_deref())?;
    check_lookback(params.lookback)?;
    let (vm, target) = target(&state, &user, params.server_id).await?;
    let promql = build_query(
        &params.metric,
        &target,
        params.instance.as_deref(),
        params.lookback.map(|window| (Rollup::Last, window)),
        params.agg,
    );
    let time = params.time.unwrap_or_else(Timestamp::now).as_second();
    let mut query = vec![("query", promql.clone()), ("time", time.to_string())];
    query.extend(target.extra_labels());
    let data = vm
        .get("/api/v1/query", &query)
        .await
        .map_err(backend_error)?;
    Ok(Json(QueryResult {
        query: promql,
        series: series(data)?,
    }))
}

/// `GET /api/metrics/query_range`: one metric of one server over a range.
pub async fn query_range(
    State(state): State<ApiState>,
    user: CurrentUser,
    params: Result<Query<RangeParams>, QueryRejection>,
) -> Result<Json<QueryResult>, ApiError> {
    let params = query_params(params)?;
    check_metric(&params.metric)?;
    check_instance(params.instance.as_deref())?;
    let (start, end, step) = range(&params, Timestamp::now())?;
    let (vm, target) = target(&state, &user, params.server_id).await?;
    // A window of one step: consecutive points cover the range exactly.
    let promql = build_query(
        &params.metric,
        &target,
        params.instance.as_deref(),
        params.rollup.map(|rollup| (rollup, step)),
        params.agg,
    );
    let mut query = vec![
        ("query", promql.clone()),
        ("start", start.to_string()),
        ("end", end.to_string()),
        ("step", step.to_string()),
    ];
    query.extend(target.extra_labels());
    let data = vm
        .get("/api/v1/query_range", &query)
        .await
        .map_err(backend_error)?;
    Ok(Json(QueryResult {
        query: promql,
        series: series(data)?,
    }))
}

/// `GET /api/servers/{id}/metrics`: the `monitorflow_*` metrics the server
/// wrote in the last day and their instances, sorted.
pub async fn discover(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<MetricList>, ApiError> {
    let server = id.parse().map_err(|_| ApiError::NotFound)?;
    let (vm, target) = target(&state, &user, server).await?;
    let now = Timestamp::now();
    let matcher = format!(
        "{{__name__=~{},{}}}",
        quote(&format!("{METRIC_PREFIX}.+")),
        target.matchers()
    );
    let mut query = vec![
        ("match[]", matcher),
        ("start", (now - DISCOVERY_WINDOW).as_second().to_string()),
        ("end", now.as_second().to_string()),
        ("limit", MAX_DISCOVERY_SERIES.to_string()),
    ];
    query.extend(target.extra_labels());
    let data = vm
        .get("/api/v1/series", &query)
        .await
        .map_err(backend_error)?;
    let Value::Array(list) = data else {
        return Err(ApiError::MetricsUnavailable(
            "unexpected series result".into(),
        ));
    };
    let mut metrics: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for labels in list.iter().take(MAX_DISCOVERY_SERIES) {
        let Some(name) = labels["__name__"].as_str() else {
            continue;
        };
        // Defense in depth: the backend applied the same filters.
        if labels["peer"] != target.peer.as_str() || !name.starts_with(METRIC_PREFIX) {
            continue;
        }
        let instances = metrics.entry(name.to_owned()).or_default();
        if let Some(instance) = labels["instance"].as_str() {
            instances.insert(instance.to_owned());
        }
    }
    Ok(Json(MetricList {
        truncated: list.len() >= MAX_DISCOVERY_SERIES,
        metrics: metrics
            .into_iter()
            .map(|(name, instances)| MetricInfo {
                name,
                instances: instances.into_iter().collect(),
            })
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target() -> Target {
        Target {
            peer: "agent-1".into(),
            site: "o\"brien\\paris".into(),
        }
    }

    #[test]
    fn dates_at_the_edge_of_time_are_refused_not_a_panic() {
        let end: Timestamp = serde_json::from_value(json!(Timestamp::MIN)).unwrap();
        assert!(serde_json::from_value::<Timestamp>(json!("-262143-01-01T00:00:00Z")).is_err());
        let params = RangeParams {
            server_id: Uuid::nil(),
            metric: "monitorflow_cpu".into(),
            instance: None,
            start: None,
            end: Some(end),
            step: None,
            agg: None,
            rollup: None,
        };
        assert!(range(&params, Timestamp::now()).is_err());
    }

    #[test]
    fn queries_carry_escaped_peer_and_site_matchers() {
        assert_eq!(quote("a\"b\\c\nd\u{1}"), r#""a\"b\\c\nd\u0001""#);
        assert_eq!(
            build_query("monitorflow_cpu_usage_ratio", &target(), None, None, None),
            r#"monitorflow_cpu_usage_ratio{peer="agent-1",site="o\"brien\\paris"}"#
        );
        assert_eq!(
            build_query(
                "monitorflow_disk_used_ratio",
                &target(),
                Some("/\"}or{"),
                None,
                Some(Aggregation::Max)
            ),
            r#"max(monitorflow_disk_used_ratio{peer="agent-1",site="o\"brien\\paris",instance="/\"}or{"})"#
        );
    }

    #[test]
    fn lookbacks_are_bounded() {
        assert!(check_lookback(None).is_ok());
        assert!(check_lookback(Some(1)).is_ok());
        assert!(check_lookback(Some(7_200)).is_ok());
        assert!(check_lookback(Some(MAX_LOOKBACK)).is_ok());
        for bad in [0, -1, MAX_LOOKBACK + 1] {
            assert!(check_lookback(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn rollups_wrap_the_selector_with_a_window_of_one_step() {
        let selector = r#"monitorflow_cpu_usage_ratio{peer="agent-1",site="o\"brien\\paris"}"#;
        for (rollup, function) in [
            (Rollup::Avg, "avg_over_time"),
            (Rollup::Max, "max_over_time"),
            (Rollup::Min, "min_over_time"),
            (Rollup::Last, "last_over_time"),
        ] {
            assert_eq!(
                build_query(
                    "monitorflow_cpu_usage_ratio",
                    &target(),
                    None,
                    Some((rollup, 300)),
                    None
                ),
                format!("{function}({selector}[300s])")
            );
        }
        // The aggregation across series comes after the rollup in time.
        assert_eq!(
            build_query(
                "monitorflow_cpu_usage_ratio",
                &target(),
                Some("total"),
                Some((Rollup::Max, 60)),
                Some(Aggregation::Avg)
            ),
            r#"avg(max_over_time(monitorflow_cpu_usage_ratio{peer="agent-1",site="o\"brien\\paris",instance="total"}[60s]))"#
        );
    }

    #[test]
    fn only_monitorflow_metric_names_pass() {
        for ok in ["monitorflow_cpu_usage_ratio", "monitorflow_port"] {
            assert!(check_metric(ok).is_ok(), "{ok}");
        }
        for bad in [
            "up",
            "monitorflow_",
            "monitorflow_Cpu",
            "monitorflow_cpu{peer=\"x\"}",
            "monitorflow_cpu or up",
            "sum(monitorflow_cpu)",
        ] {
            assert!(check_metric(bad).is_err(), "{bad}");
        }
    }

    fn params(start: Option<i64>, end: Option<i64>, step: Option<i64>) -> RangeParams {
        let at = |s| Timestamp::from_second(s).unwrap();
        RangeParams {
            server_id: Uuid::nil(),
            metric: String::new(),
            instance: None,
            start: start.map(at),
            end: end.map(at),
            step,
            agg: None,
            rollup: None,
        }
    }

    #[test]
    fn ranges_and_steps_are_bounded() {
        let now = Timestamp::from_second(1_000_000).unwrap();
        assert_eq!(
            range(&params(None, None, None), now).unwrap(),
            (1_000_000 - 3_600, 1_000_000, 5)
        );
        assert_eq!(
            range(&params(Some(0), Some(60), None), now).unwrap(),
            (0, 60, 1)
        );
        assert_eq!(
            range(&params(Some(0), Some(600), Some(60)), now).unwrap(),
            (0, 600, 60)
        );
        let day = 86_400;
        for bad in [
            params(Some(10), Some(10), None),
            params(Some(20), Some(10), None),
            params(Some(0), Some(32 * day), None),
            params(Some(0), Some(600), Some(0)),
            params(Some(0), Some(day), Some(1)),
        ] {
            assert!(range(&bad, now).is_err(), "{bad:?}");
        }
        // The default step always fits the point limit.
        assert!(range(&params(Some(0), Some(31 * day), None), now).is_ok());
    }

    #[test]
    fn results_become_series_with_numeric_points() {
        let matrix = json!({"resultType": "matrix", "result": [
            {"metric": {"instance": "total"}, "values": [[1.5, "0.25"], [2, "NaN"]]}
        ]});
        let series = series(matrix).unwrap();
        assert_eq!(series[0].labels["instance"], "total");
        assert_eq!(series[0].points, [(1.5, Some(0.25)), (2.0, None)]);
        let vector =
            json!({"resultType": "vector", "result": [{"metric": {}, "value": [3, "+Inf"]}]});
        assert_eq!(super::series(vector).unwrap()[0].points, [(3.0, None)]);
        assert!(super::series(json!({"result": "x"})).is_err());
        let many: Vec<_> = (0..=MAX_SERIES)
            .map(|i| json!({"metric": {"instance": i.to_string()}, "value": [1, "1"]}))
            .collect();
        let error = super::series(json!({ "result": many })).unwrap_err();
        assert!(matches!(error, ApiError::Invalid(_)), "{error}");
    }
}
