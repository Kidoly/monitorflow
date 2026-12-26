//! Dashboards (ADR-0095): pages of panels built by picking from lists,
//! kept for one user or shared with a site or a customer.
//!
//! A dashboard's panels are a versioned JSON [`Spec`], validated on every
//! write. Who sees and edits one follows the roles: its owner for "only
//! me", readers and operators of the site or of the customer as a whole
//! for shared ones. On save, everything a panel names must be readable by
//! the editor and lie within the sharing; on display, `dashboard_data`
//! resolves the servers again for the viewer, so a stored dashboard never
//! shows more than the viewer may read.

use std::collections::BTreeSet;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use monitorflow_common::time::Timestamp;
use monitorflow_sensors::validate;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgExecutor;
use uuid::Uuid;

use super::auth::CurrentUser;
use super::dashboard_data::low_is_bad;
use super::metrics::check_metric;
use super::roles::Role;
use super::sensors::{body, parse_id};
use super::{ApiError, ApiState};

/// The spec version this server writes and reads.
pub const SCHEMA_VERSION: u32 = 1;
/// Most panels on one dashboard.
pub const MAX_PANELS: usize = 24;
/// Longest dashboard name and panel title, in characters.
pub const MAX_NAME: usize = 80;
/// Most servers a panel names one by one.
pub const MAX_NAMED_SERVERS: usize = 50;
/// Most rows of a top list, alerts panel or heatmap.
pub const MAX_COUNT: u32 = 20;
/// Most rows of a table.
pub const MAX_TABLE_ROWS: u32 = 50;
/// Most columns of a table.
pub const MAX_TABLE_COLUMNS: usize = 6;
/// Longest text of a text panel, in characters.
pub const MAX_TEXT: usize = 4_000;

/// Time ranges, as on the sensor pages (ADR-0020).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = DashboardRange)]
pub enum TimeRange {
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "6h")]
    SixHours,
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
}

impl TimeRange {
    pub fn seconds(self) -> i64 {
        match self {
            Self::Hour => 3_600,
            Self::SixHours => 21_600,
            Self::Day => 86_400,
            Self::Week => 604_800,
            Self::Month => 2_592_000,
        }
    }

    /// Seconds between points, a few hundred points per range.
    pub fn step(self) -> i64 {
        match self {
            Self::Hour => 30,
            Self::SixHours => 120,
            Self::Day => 300,
            Self::Week => 1_800,
            Self::Month => 7_200,
        }
    }

    /// Long ranges summarize each step instead of sampling it.
    pub fn rolls_up(self) -> bool {
        matches!(self, Self::Day | Self::Week | Self::Month)
    }
}

/// Which servers a panel shows, within the dashboard's sharing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PanelServers)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Servers {
    /// Every server of the dashboard.
    #[default]
    All,
    Site {
        id: Uuid,
    },
    Customer {
        id: Uuid,
    },
    /// Chosen servers.
    List {
        ids: Vec<Uuid>,
    },
    /// The servers with a tag at each view (ADR-0240). Once the tag is
    /// removed, the panel shows none and says so.
    Tag {
        id: Uuid,
    },
}

/// What a panel draws (ADR-0095, ADR-0178). Several kinds draw the same
/// data differently, so the data answer names its shape, the
/// [`PanelKind::base`] kind: `chart` for `chart`, `area` and `columns`,
/// `figure` for `figure` and `gauge`, `top` for `top` and `bars`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum PanelKind {
    /// Lines over the range.
    Chart,
    /// One number now.
    Figure,
    /// The highest or lowest servers now.
    Top,
    /// Open incidents.
    Alerts,
    /// One number now on a dial between `min` and `max`.
    Gauge,
    /// The highest or lowest servers now, as horizontal bars.
    Bars,
    /// Areas over the range, stacked when there is one per server.
    Area,
    /// Columns over the range, one per step, stacked when there is one
    /// per server.
    Columns,
    /// A row per server over the range, coloured by value: the worst
    /// `count` servers.
    Heatmap,
    /// A row per server and a column per metric, now.
    Table,
    /// Text in Markdown, no data.
    Text,
    /// A square per server, coloured by its state, or by its value of
    /// `metric` against the thresholds.
    States,
    /// The servers by state, or each server's share of `metric`.
    Pie,
    /// When each server had open alerts over the range, from its incidents.
    Timeline,
    /// A network map (ADR-0185), live: `map_id` names it.
    Map,
}

impl PanelKind {
    /// The kind whose data this one draws.
    pub fn base(self) -> Self {
        match self {
            Self::Area | Self::Columns | Self::Heatmap => Self::Chart,
            Self::Gauge => Self::Figure,
            Self::Bars => Self::Top,
            other => other,
        }
    }

    /// Whether it draws over time, with a legend.
    fn over_time(self) -> bool {
        matches!(self, Self::Chart | Self::Area | Self::Columns)
    }
}

/// How values are written, when the metric's name does not say it well:
/// `ratio` is shown as a percentage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PanelUnit)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Ratio,
    Bytes,
    BytesPerSecond,
    BitsPerSecond,
    PerSecond,
    Seconds,
    Celsius,
    Number,
}

/// One column of a table: a metric, of one instance or the worst of all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PanelColumn)]
#[serde(deny_unknown_fields)]
pub struct TableColumn {
    /// Full name, `monitorflow_…`.
    pub metric: String,
    /// Only this instance; the worst of the server's instances when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
}

/// Values at which a panel turns orange and red, in the metric's unit (a
/// ratio from 0 to 1 for `_ratio` metrics). Above them, or below for
/// metrics where low is bad (available, free, up).
///
/// Checked when a dashboard is saved (ADR-0221): when the panel's values
/// are a ratio (its `unit` is `ratio`, or it has none and the metric's
/// name ends in `_ratio`), each threshold is within 0 to 1, except on a
/// figure or gauge counting servers; with both set, `warning` is below
/// `critical`, or above it where low is bad. Dashboards saved before
/// still read, but are refused on their next save until fixed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PanelThresholds)]
#[serde(deny_unknown_fields)]
pub struct Thresholds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub critical: Option<f64>,
}

/// How the servers' series become what a chart or figure shows: `each`
/// (one line per series, the 8 worst; charts only), `avg`, `max`, `min`,
/// `sum`, or `count` of servers reporting it (figures only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PanelCombine)]
#[serde(rename_all = "lowercase")]
pub enum Combine {
    /// One line per series, the 8 worst (charts only).
    Each,
    Avg,
    Max,
    Min,
    Sum,
    /// How many servers report the metric, or are online without a metric
    /// (figures only).
    Count,
}

/// The order of a top list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = PanelOrder)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    Highest,
    Lowest,
}

/// One panel. Fields that do not apply to its kind must be absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    /// Unique within the dashboard, chosen by the client: 1 to 36
    /// letters, digits, `-` and `_`.
    pub id: String,
    /// 1 to 80 characters.
    pub title: String,
    pub kind: PanelKind,
    /// Columns of the three-column grid, 1 to 3; 1 when absent.
    #[serde(default = "one")]
    pub width: u8,
    /// Every server of the dashboard when absent.
    #[serde(default)]
    pub servers: Servers,
    /// Full name, `monitorflow_…`; not for alerts. Without one, states and
    /// pie panels show the servers' states, and a figure with `count` how
    /// many are online.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<String>,
    /// Only this instance (a disk, a core); every one when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// Charts and figures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combine: Option<Combine>,
    /// Top lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Order>,
    /// Rows of a top list or alerts panel, 1 to 20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// How values are written; from the metric's name when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<Unit>,
    /// The low end of the scale; from the values when absent (0 to 1 for
    /// ratios).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// The high end of the scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Lines on charts, colours of figures, gauges and bars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thresholds: Option<Thresholds>,
    /// Whether a chart names its lines; `true` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legend: Option<bool>,
    /// The first colour of the palette it uses, 1 to 8; 1 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u8>,
    /// A table's columns, 1 to 6, sorted by the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<TableColumn>>,
    /// A text panel's Markdown, up to 4000 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The network map a map panel shows (ADR-0185).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_id: Option<Uuid>,
}

fn one() -> u8 {
    1
}

/// The stored content of a dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = DashboardSpec)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    /// Format of the spec: 1.
    pub version: u32,
    /// What the dashboard opens with.
    pub range: TimeRange,
    /// At most 24, in the order shown.
    pub panels: Vec<Panel>,
}

impl Spec {
    /// Reads and validates a spec. Older versions would be upgraded here;
    /// newer ones are refused.
    pub fn parse(value: Value) -> Result<Self, String> {
        match value.get("version").and_then(Value::as_u64) {
            Some(v) if v == u64::from(SCHEMA_VERSION) => {}
            Some(v) if v > u64::from(SCHEMA_VERSION) => {
                return Err(
                    "This dashboard was saved by a newer version of MonitorFlow.".to_owned(),
                )
            }
            _ => return Err(format!("version must be {SCHEMA_VERSION}")),
        }
        let spec: Spec = serde_json::from_value(value).map_err(|e| e.to_string())?;
        check_panels(&spec.panels)?;
        Ok(spec)
    }
}

/// Checks panels on their own, without the database: kinds, fields,
/// lengths and counts. The error is a sentence for the form.
pub fn check_panels(panels: &[Panel]) -> Result<(), String> {
    if panels.len() > MAX_PANELS {
        return Err(format!("A dashboard has at most {MAX_PANELS} panels."));
    }
    let mut ids = BTreeSet::new();
    for panel in panels {
        let ok_id = (1..=36).contains(&panel.id.len())
            && panel
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !ok_id || !ids.insert(panel.id.as_str()) {
            return Err("Each panel needs its own id of up to 36 letters and digits.".into());
        }
        check_panel(panel).map_err(|e| format!("{} {e}", describe(panel)))?;
    }
    Ok(())
}

fn describe(panel: &Panel) -> String {
    let title = panel.title.trim();
    if title.is_empty() {
        "A panel:".to_owned()
    } else {
        format!(
            "Panel “{}”:",
            title.chars().take(MAX_NAME).collect::<String>()
        )
    }
}

fn check_panel(panel: &Panel) -> Result<(), String> {
    let title = panel.title.trim();
    if title.is_empty() || title.chars().count() > MAX_NAME {
        return Err(format!("give it a title of up to {MAX_NAME} characters."));
    }
    if !(1..=3).contains(&panel.width) {
        return Err("its width is 1, 2 or 3 columns.".into());
    }
    if let Servers::List { ids } = &panel.servers {
        if ids.is_empty() || ids.len() > MAX_NAMED_SERVERS {
            return Err(format!("choose 1 to {MAX_NAMED_SERVERS} servers."));
        }
    }
    let count_ok = |count: Option<u32>| count.is_some_and(|c| (1..=MAX_COUNT).contains(&c));
    check_options(panel)?;
    if panel.columns.is_some() && panel.kind != PanelKind::Table {
        return Err("only a table has columns.".into());
    }
    if panel.text.is_some() && panel.kind != PanelKind::Text {
        return Err("only a text panel has text.".into());
    }
    if panel.map_id.is_some() && panel.kind != PanelKind::Map {
        return Err("only a map panel shows a map.".into());
    }
    match panel.kind {
        PanelKind::Map => {
            if panel.map_id.is_none() {
                return Err("choose a map.".into());
            }
            if panel.servers != Servers::All
                || panel.metric.is_some()
                || panel.instance.is_some()
                || panel.combine.is_some()
                || panel.order.is_some()
                || panel.count.is_some()
                || has_options(panel)
            {
                return Err("a map panel takes its map only.".into());
            }
            return Ok(());
        }
        PanelKind::States | PanelKind::Pie => {
            if panel.combine.is_some() || panel.order.is_some() || panel.count.is_some() {
                return Err("it takes servers and, if you like, a metric.".into());
            }
            if panel.metric.is_none() {
                if panel.instance.is_some() || has_options(panel) {
                    return Err("without a metric it shows states: it takes servers only.".into());
                }
                return Ok(());
            }
        }
        PanelKind::Timeline => {
            if panel.metric.is_some()
                || panel.instance.is_some()
                || panel.combine.is_some()
                || panel.order.is_some()
                || has_options(panel)
            {
                return Err("a timeline takes servers and a count only.".into());
            }
            if !count_ok(panel.count) {
                return Err(format!("show 1 to {MAX_COUNT} servers."));
            }
            return Ok(());
        }
        PanelKind::Text => {
            let text = panel.text.as_deref().unwrap_or_default();
            if text.trim().is_empty() || text.chars().count() > MAX_TEXT {
                return Err(format!("write a text of up to {MAX_TEXT} characters."));
            }
            if panel.servers != Servers::All
                || panel.metric.is_some()
                || panel.instance.is_some()
                || panel.combine.is_some()
                || panel.order.is_some()
                || panel.count.is_some()
                || has_options(panel)
            {
                return Err("a text panel takes its text only.".into());
            }
            return Ok(());
        }
        PanelKind::Table => {
            if panel.metric.is_some()
                || panel.instance.is_some()
                || panel.combine.is_some()
                || has_options(panel)
            {
                return Err("a table takes servers, columns, an order and a count.".into());
            }
            if panel.order.is_none() {
                return Err("say which end of its first column comes first.".into());
            }
            if !panel
                .count
                .is_some_and(|c| (1..=MAX_TABLE_ROWS).contains(&c))
            {
                return Err(format!("show 1 to {MAX_TABLE_ROWS} rows."));
            }
            let columns = panel.columns.as_deref().unwrap_or_default();
            if columns.is_empty() || columns.len() > MAX_TABLE_COLUMNS {
                return Err(format!("give it 1 to {MAX_TABLE_COLUMNS} columns."));
            }
            for column in columns {
                check_metric(&column.metric).map_err(|e| e.to_string())?;
                if let Some(instance) = &column.instance {
                    validate::instance(instance).map_err(|e| e.to_string())?;
                }
            }
            return Ok(());
        }
        PanelKind::Heatmap => {
            if panel.combine.is_some() || panel.order.is_some() {
                return Err(
                    "a heatmap shows the worst servers: it takes no combine or order.".into(),
                );
            }
            if !count_ok(panel.count) {
                return Err(format!("show 1 to {MAX_COUNT} rows."));
            }
        }
        PanelKind::Alerts => {
            if panel.metric.is_some()
                || panel.instance.is_some()
                || panel.combine.is_some()
                || panel.order.is_some()
                || has_options(panel)
            {
                return Err("an alerts panel takes servers and a count only.".into());
            }
            if !count_ok(panel.count) {
                return Err(format!("show 1 to {MAX_COUNT} alerts."));
            }
            return Ok(());
        }
        PanelKind::Chart | PanelKind::Area | PanelKind::Columns => {
            if panel.order.is_some() || panel.count.is_some() {
                return Err("a chart takes no order or count.".into());
            }
            if matches!(panel.combine, None | Some(Combine::Count)) {
                return Err("say how servers combine: each, avg, max, min or sum.".into());
            }
        }
        PanelKind::Figure | PanelKind::Gauge => {
            if panel.order.is_some() || panel.count.is_some() {
                return Err("a figure takes no order or count.".into());
            }
            if matches!(panel.combine, None | Some(Combine::Each)) {
                return Err("say how servers combine: avg, max, min, sum or count.".into());
            }
            // How many servers are online, whatever they report.
            if panel.kind == PanelKind::Figure && panel.metric.is_none() {
                if panel.combine != Some(Combine::Count)
                    || panel.instance.is_some()
                    || has_options(panel)
                {
                    return Err(
                        "without a metric it counts the servers online: it takes `count` and servers only."
                            .into(),
                    );
                }
                return Ok(());
            }
        }
        PanelKind::Top | PanelKind::Bars => {
            if panel.combine.is_some() || panel.order.is_none() {
                return Err("a top list takes an order, highest or lowest.".into());
            }
            if !count_ok(panel.count) {
                return Err(format!("show 1 to {MAX_COUNT} rows."));
            }
        }
    }
    let metric = panel.metric.as_deref().ok_or("choose a metric.")?;
    check_metric(metric).map_err(|e| e.to_string())?;
    if let Some(instance) = &panel.instance {
        validate::instance(instance).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Whether any display option is set.
fn has_options(panel: &Panel) -> bool {
    panel.unit.is_some()
        || panel.min.is_some()
        || panel.max.is_some()
        || panel.thresholds.is_some()
        || panel.legend.is_some()
        || panel.color.is_some()
}

/// Checks the display options on their own: finite numbers, a scale that
/// goes up, a colour of the palette, a legend only over time.
fn check_options(panel: &Panel) -> Result<(), String> {
    let numbers = [
        panel.min,
        panel.max,
        panel.thresholds.and_then(|t| t.warning),
        panel.thresholds.and_then(|t| t.critical),
    ];
    if numbers.iter().flatten().any(|v| !v.is_finite()) {
        return Err("its scale and thresholds are plain numbers.".into());
    }
    if let (Some(min), Some(max)) = (panel.min, panel.max) {
        if min >= max {
            return Err("the low end of its scale is below the high end.".into());
        }
    }
    if panel
        .thresholds
        .is_some_and(|t| t.warning.is_none() && t.critical.is_none())
    {
        return Err("give a warning or critical threshold, or none.".into());
    }
    if panel.color.is_some_and(|c| !(1..=8).contains(&c)) {
        return Err("its colour is 1 to 8.".into());
    }
    if panel.legend.is_some() && !panel.kind.over_time() {
        return Err("only charts over time have a legend.".into());
    }
    Ok(())
}

/// Refuses thresholds a panel's values can never reach in a sensible
/// order (ADR-0221). Only when a dashboard is saved: [`Spec::parse`] and
/// the data request leave them alone, so a dashboard saved before still
/// reads and draws. Run after [`check_panels`].
fn check_thresholds(panels: &[Panel]) -> Result<(), String> {
    for panel in panels {
        check_panel_thresholds(panel).map_err(|e| format!("{} {e}", describe(panel)))?;
    }
    Ok(())
}

fn check_panel_thresholds(panel: &Panel) -> Result<(), String> {
    let Some(Thresholds { warning, critical }) = panel.thresholds else {
        return Ok(());
    };
    let metric = panel.metric.as_deref().unwrap_or_default();
    if values_are_ratios(panel)
        && [warning, critical]
            .into_iter()
            .flatten()
            .any(|v| !(0.0..=1.0).contains(&v))
    {
        return Err("its values are ratios: give thresholds from 0 to 1 (0.8 for 80%).".into());
    }
    if let (Some(warning), Some(critical)) = (warning, critical) {
        if low_is_bad(metric) {
            if warning <= critical {
                return Err(
                    "low values are the bad ones here: its warning threshold is above the critical one."
                        .into(),
                );
            }
        } else if warning >= critical {
            return Err("its warning threshold is below the critical one.".into());
        }
    }
    Ok(())
}

/// Whether a panel's values are a ratio, as the web interface writes
/// them: its unit, else the metric's name. A figure or gauge counting
/// servers shows a count whatever the metric.
fn values_are_ratios(panel: &Panel) -> bool {
    if panel.kind.base() == PanelKind::Figure && panel.combine == Some(Combine::Count) {
        return false;
    }
    match panel.unit {
        Some(unit) => unit == Unit::Ratio,
        None => panel
            .metric
            .as_deref()
            .is_some_and(|m| m.ends_with("_ratio")),
    }
}

/// Who a dashboard is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[schema(as = DashboardSharing)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Sharing {
    /// Only me: its owner.
    Personal,
    Site {
        id: Uuid,
    },
    Customer {
        id: Uuid,
    },
}

/// [`Sharing`] with the name of the site or customer, for display.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = DashboardSharingView)]
pub struct SharingView {
    #[serde(flatten)]
    pub sharing: Sharing,
    /// The site's or customer's name; absent for `personal`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One row of `GET /api/dashboards`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DashboardSummary {
    pub id: Uuid,
    pub name: String,
    pub shared_with: SharingView,
    /// How many panels it has.
    pub panels: usize,
    pub updated_at: Timestamp,
    /// `null` once the user is deleted.
    pub updated_by_username: Option<String>,
    /// Whether the caller may change and delete it.
    pub can_edit: bool,
    /// Whether the user may make display links for it (ADR-0099).
    pub can_link: bool,
}

/// Body of `GET /api/dashboards`, by name.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DashboardList {
    pub dashboards: Vec<DashboardSummary>,
}

/// `GET /api/dashboards/{id}` and the answer to writes.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct DashboardView {
    #[serde(flatten)]
    pub summary: DashboardSummary,
    pub spec: Spec,
    /// Pass back on `PUT`.
    pub revision: i64,
}

/// Body of `POST /api/dashboards` and `PUT /api/dashboards/{id}`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DashboardRequest {
    /// 1 to 80 characters.
    pub name: String,
    pub shared_with: Sharing,
    #[schema(value_type = Spec)]
    pub spec: Value,
    /// The revision the edit started from; `PUT` only.
    #[serde(default)]
    pub revision: Option<i64>,
}

#[derive(Debug, sqlx::FromRow)]
pub(super) struct Row {
    pub(super) id: Uuid,
    pub(super) name: String,
    pub(super) owner_id: Option<Uuid>,
    site_id: Option<Uuid>,
    customer_id: Option<Uuid>,
    place_name: Option<String>,
    pub(super) spec: Value,
    revision: i64,
    updated_at: Timestamp,
    updated_by_username: Option<String>,
}

impl Row {
    pub(super) fn sharing(&self) -> Sharing {
        match (self.site_id, self.customer_id) {
            (Some(id), _) => Sharing::Site { id },
            (None, Some(id)) => Sharing::Customer { id },
            (None, None) => Sharing::Personal,
        }
    }
}

pub(super) const SELECT: &str = "SELECT d.id, d.name, d.owner_id, d.site_id, d.customer_id,
        COALESCE(si.name, c.name) AS place_name, d.spec, d.revision, d.updated_at,
        u.username AS updated_by_username
    FROM dashboards d
    LEFT JOIN sites si ON si.id = d.site_id
    LEFT JOIN customers c ON c.id = d.customer_id
    LEFT JOIN users u ON u.id = d.updated_by";

/// The dashboards a user sees: its own, its sites', and its customers'
/// as a whole. Binds `$1` to `$5`.
const VISIBLE: &str = "(d.owner_id = $1
        OR (d.site_id IS NOT NULL AND ($2 OR d.site_id = ANY($3)))
        OR (d.customer_id IS NOT NULL AND ($4 OR d.customer_id = ANY($5))))";

pub(super) fn may_see(user: &CurrentUser, owner: Option<Uuid>, sharing: Sharing) -> bool {
    user.can_read()
        && match sharing {
            Sharing::Personal => owner == Some(user.id),
            Sharing::Site { id } => user.readable_sites().contains(id),
            Sharing::Customer { id } => user.visible_customers().contains(id),
        }
}

/// Whether `user` may create, change or delete a dashboard so shared.
fn may_edit(user: &CurrentUser, owner: Option<Uuid>, sharing: Sharing) -> bool {
    user.can_read()
        && match sharing {
            Sharing::Personal => owner.is_none_or(|o| o == user.id),
            Sharing::Site { id } => user.modifiable_sites().contains(id),
            Sharing::Customer { id } => user.modifiable_customers().contains(id),
        }
}

/// Whether `user` may make display links for a dashboard so shared, and
/// whether a link made by `user` still shows it (ADR-0099): an
/// administrator of its site or customer, or of anything for their own
/// dashboard.
pub(super) fn may_link(user: &CurrentUser, owner: Option<Uuid>, sharing: Sharing) -> bool {
    may_see(user, owner, sharing)
        && match sharing {
            Sharing::Personal => user.is_administrator(),
            Sharing::Site { id } => user.sites_with(Role::Administrator).contains(id),
            Sharing::Customer { id } => user.administered_customers().contains(id),
        }
}

fn summary(user: &CurrentUser, row: &Row, panels: usize) -> DashboardSummary {
    let sharing = row.sharing();
    DashboardSummary {
        id: row.id,
        name: row.name.clone(),
        shared_with: SharingView {
            sharing,
            name: row.place_name.clone(),
        },
        panels,
        updated_at: row.updated_at,
        updated_by_username: row.updated_by_username.clone(),
        can_edit: may_edit(user, row.owner_id, sharing),
        can_link: may_link(user, row.owner_id, sharing),
    }
}

fn view(user: &CurrentUser, row: Row) -> Result<DashboardView, ApiError> {
    let spec = Spec::parse(row.spec.clone()).map_err(ApiError::Internal)?;
    Ok(DashboardView {
        summary: summary(user, &row, spec.panels.len()),
        revision: row.revision,
        spec,
    })
}

/// The dashboard `id` if `user` sees it; 404 otherwise.
async fn visible_row(
    db: impl PgExecutor<'_>,
    user: &CurrentUser,
    id: Uuid,
) -> Result<Row, ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    // SQL-safe: interpolates only the constant SELECT.
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE d.id = $1")))
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or(ApiError::NotFound)?;
    if !may_see(user, row.owner_id, row.sharing()) {
        return Err(ApiError::NotFound);
    }
    Ok(row)
}

/// The sites, customers and servers the panels name.
pub(super) fn named(spec: &Spec) -> (Vec<Uuid>, Vec<Uuid>, Vec<Uuid>) {
    let (mut sites, mut customers, mut servers) = (Vec::new(), Vec::new(), Vec::new());
    for panel in &spec.panels {
        match &panel.servers {
            Servers::All => {}
            Servers::Site { id } => sites.push(*id),
            Servers::Customer { id } => customers.push(*id),
            Servers::List { ids } => servers.extend(ids),
            Servers::Tag { .. } => {}
        }
    }
    for list in [&mut sites, &mut customers, &mut servers] {
        list.sort();
        list.dedup();
    }
    (sites, customers, servers)
}

/// The tags the panels name.
pub(super) fn named_tags(spec: &Spec) -> Vec<Uuid> {
    let tags: BTreeSet<Uuid> = spec
        .panels
        .iter()
        .filter_map(|p| match p.servers {
            Servers::Tag { id } => Some(id),
            _ => None,
        })
        .collect();
    tags.into_iter().collect()
}

/// Refuses a spec naming a tag the editor cannot see, or another
/// customer's than the one the dashboard is shared within: a global tag
/// fits any sharing.
async fn check_tags(
    db: &sqlx::PgPool,
    user: &CurrentUser,
    sharing: Sharing,
    spec: &Spec,
) -> Result<(), ApiError> {
    let tags = named_tags(spec);
    if tags.is_empty() {
        return Ok(());
    }
    let mut conn = db.acquire().await?;
    let within: Option<Uuid> = match sharing {
        Sharing::Personal => None,
        Sharing::Customer { id } => Some(id),
        Sharing::Site { id } => {
            sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?
        }
    };
    for tag in tags {
        let ok = match super::tags::reach(&mut conn, user, tag, false).await {
            Ok(None) => true,
            Ok(owner) => sharing == Sharing::Personal || owner == within,
            Err(ApiError::NotFound) => false,
            Err(error) => return Err(error),
        };
        if !ok {
            return Err(ApiError::Invalid(
                "A panel names a tag that does not exist, or that this dashboard's sharing does not cover.".into(),
            ));
        }
    }
    Ok(())
}

/// Refuses a spec naming a site, customer or server that the editor
/// cannot read or that the sharing does not cover, with one message for
/// both so it reveals nothing.
async fn check_targets(
    db: &sqlx::PgPool,
    user: &CurrentUser,
    sharing: Sharing,
    spec: &Spec,
) -> Result<(), ApiError> {
    let (sites, customers, servers) = named(spec);
    // `(site, customer)` of each named site and of each named server's site.
    let site_rows: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, customer_id FROM sites WHERE id = ANY($1)")
            .bind(&sites)
            .fetch_all(db)
            .await?;
    let server_rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT s.site_id, si.customer_id FROM servers s
         JOIN sites si ON si.id = s.site_id WHERE s.id = ANY($1)",
    )
    .bind(&servers)
    .fetch_all(db)
    .await?;
    // Customers of which the user reads at least one site.
    let (all, readable) = user.readable_sites().bind();
    let customer_rows: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT customer_id FROM sites
         WHERE customer_id = ANY($1) AND ($2 OR id = ANY($3))",
    )
    .bind(&customers)
    .bind(all)
    .bind(&readable)
    .fetch_all(db)
    .await?;
    let place_ok = |site: Uuid, customer: Uuid| {
        user.readable_sites().contains(site)
            && match sharing {
                Sharing::Personal => true,
                Sharing::Site { id } => site == id,
                Sharing::Customer { id } => customer == id,
            }
    };
    let ok = site_rows.len() == sites.len()
        && server_rows.len() == servers.len()
        && customer_rows.len() == customers.len()
        && site_rows.iter().all(|&(s, c)| place_ok(s, c))
        && server_rows.iter().all(|&(s, c)| place_ok(s, c))
        && customers.iter().all(|&c| match sharing {
            Sharing::Personal => true,
            Sharing::Site { .. } => false,
            Sharing::Customer { id } => c == id,
        });
    if !ok {
        return Err(ApiError::Invalid(
            "A panel names a site, customer or server that does not exist, or that this dashboard's sharing does not cover.".into(),
        ));
    }
    check_tags(db, user, sharing, spec).await?;
    check_maps(db, user, sharing, spec).await
}

/// Refuses a map panel of a map the editor cannot see or that lies
/// outside the dashboard's sharing (ADR-0185), with one message for both.
async fn check_maps(
    db: &sqlx::PgPool,
    user: &CurrentUser,
    sharing: Sharing,
    spec: &Spec,
) -> Result<(), ApiError> {
    use super::maps::Place;
    let maps: BTreeSet<Uuid> = spec.panels.iter().filter_map(|p| p.map_id).collect();
    for map in maps {
        let ok = match super::maps::place_of(db, map).await? {
            None => false,
            Some((place, customer)) => {
                super::maps::may_see(user, place)
                    && match (sharing, place) {
                        (Sharing::Personal, _) => true,
                        (Sharing::Site { id }, Place::Site { id: site }) => site == id,
                        (Sharing::Site { .. }, Place::Customer { .. }) => false,
                        (Sharing::Customer { id }, _) => customer == id,
                    }
            }
        };
        if !ok {
            return Err(ApiError::Invalid(
                "A panel shows a map that does not exist, or that this dashboard's sharing does not cover.".into(),
            ));
        }
    }
    Ok(())
}

/// The name trimmed and the spec, or why not.
fn validate_request(request: &DashboardRequest) -> Result<(String, Spec), ApiError> {
    let name = request.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(ApiError::Invalid(format!(
            "Give the dashboard a name of up to {MAX_NAME} characters."
        )));
    }
    let spec = Spec::parse(request.spec.clone()).map_err(ApiError::Invalid)?;
    check_thresholds(&spec.panels).map_err(ApiError::Invalid)?;
    Ok((name.to_owned(), spec))
}

/// 404 for a site or customer the user cannot see, 403 for one it may
/// only read: the same answers as elsewhere.
fn authorize_sharing(user: &CurrentUser, sharing: Sharing) -> Result<(), ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    let seen = match sharing {
        Sharing::Personal => true,
        Sharing::Site { id } => user.readable_sites().contains(id),
        // Seen as a whole, as for who sees its dashboards.
        Sharing::Customer { id } => user.visible_customers().contains(id),
    };
    if !seen {
        return Err(ApiError::NotFound);
    }
    if !may_edit(user, None, sharing) {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

fn columns(user: &CurrentUser, sharing: Sharing) -> (Option<Uuid>, Option<Uuid>, Option<Uuid>) {
    match sharing {
        Sharing::Personal => (Some(user.id), None, None),
        Sharing::Site { id } => (None, Some(id), None),
        Sharing::Customer { id } => (None, None, Some(id)),
    }
}

async fn record(
    db: impl PgExecutor<'_>,
    user: &CurrentUser,
    action: &str,
    id: Uuid,
    name: &str,
    sharing: Sharing,
    panels: usize,
) -> Result<(), sqlx::Error> {
    super::sensors::audit_by(
        db,
        user,
        action,
        ("dashboard", &id.to_string()),
        json!({ "name": name, "shared_with": sharing, "panels": panels }),
    )
    .await
}

/// `GET /api/dashboards`: those the user sees, by name.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<Json<DashboardList>, ApiError> {
    if !user.can_read() {
        return Err(ApiError::Forbidden);
    }
    let (all_sites, sites) = user.readable_sites().bind();
    let (all_customers, customers) = user.visible_customers().bind();
    // SQL-safe: interpolates only the constants SELECT and VISIBLE.
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE {VISIBLE} ORDER BY lower(d.name), d.id"
    )))
    .bind(user.id)
    .bind(all_sites)
    .bind(&sites)
    .bind(all_customers)
    .bind(&customers)
    .fetch_all(&state.pool)
    .await?;
    let dashboards = rows
        .iter()
        .map(|row| {
            let panels = row.spec["panels"].as_array().map_or(0, Vec::len);
            summary(&user, row, panels)
        })
        .collect();
    Ok(Json(DashboardList { dashboards }))
}

/// `GET /api/dashboards/{id}`.
pub async fn detail(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<DashboardView>, ApiError> {
    let id = parse_id(&id)?;
    let row = visible_row(&state.pool, &user, id).await?;
    Ok(Json(view(&user, row)?))
}

/// `POST /api/dashboards`.
pub async fn create(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<DashboardRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<DashboardView>), ApiError> {
    let request = body(request)?;
    authorize_sharing(&user, request.shared_with)?;
    let (name, spec) = validate_request(&request)?;
    check_targets(&state.pool, &user, request.shared_with, &spec).await?;
    let (owner, site, customer) = columns(&user, request.shared_with);
    let mut tx = state.pool.begin().await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO dashboards (name, owner_id, site_id, customer_id, schema_version, spec,
                                 created_by, updated_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $7) RETURNING id",
    )
    .bind(&name)
    .bind(owner)
    .bind(site)
    .bind(customer)
    .bind(SCHEMA_VERSION as i32)
    .bind(serde_json::to_value(&spec).map_err(|e| ApiError::Internal(e.to_string()))?)
    .bind(user.id)
    .fetch_one(&mut *tx)
    .await?;
    let panels = spec.panels.len();
    record(
        &mut *tx,
        &user,
        "dashboard.create",
        id,
        &name,
        request.shared_with,
        panels,
    )
    .await?;
    let row = visible_row(&mut *tx, &user, id).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(view(&user, row)?)))
}

/// `PUT /api/dashboards/{id}`: replaces name, sharing and spec; 409 when
/// someone saved since `revision`.
pub async fn update(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: Result<Json<DashboardRequest>, JsonRejection>,
) -> Result<Json<DashboardView>, ApiError> {
    let id = parse_id(&id)?;
    let request = body(request)?;
    let current = visible_row(&state.pool, &user, id).await?;
    if !may_edit(&user, current.owner_id, current.sharing()) {
        return Err(ApiError::Forbidden);
    }
    if request.shared_with != current.sharing() {
        authorize_sharing(&user, request.shared_with)?;
    }
    let revision = request
        .revision
        .ok_or_else(|| ApiError::Invalid("Say which revision this edit started from.".into()))?;
    let (name, spec) = validate_request(&request)?;
    check_targets(&state.pool, &user, request.shared_with, &spec).await?;
    let (owner, site, customer) = columns(&user, request.shared_with);
    let mut tx = state.pool.begin().await?;
    let done = sqlx::query(
        "UPDATE dashboards SET name = $3, owner_id = $4, site_id = $5, customer_id = $6,
                schema_version = $7, spec = $8, revision = revision + 1,
                updated_by = $9, updated_at = now()
         WHERE id = $1 AND revision = $2",
    )
    .bind(id)
    .bind(revision)
    .bind(&name)
    .bind(owner)
    .bind(site)
    .bind(customer)
    .bind(SCHEMA_VERSION as i32)
    .bind(serde_json::to_value(&spec).map_err(|e| ApiError::Internal(e.to_string()))?)
    .bind(user.id)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::Conflict(
            "Someone changed this dashboard since you opened it. Reload it to see their changes."
                .into(),
        ));
    }
    let panels = spec.panels.len();
    record(
        &mut *tx,
        &user,
        "dashboard.update",
        id,
        &name,
        request.shared_with,
        panels,
    )
    .await?;
    let row = visible_row(&mut *tx, &user, id).await?;
    tx.commit().await?;
    Ok(Json(view(&user, row)?))
}

/// `DELETE /api/dashboards/{id}`.
pub async fn delete(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id(&id)?;
    let current = visible_row(&state.pool, &user, id).await?;
    let sharing = current.sharing();
    if !may_edit(&user, current.owner_id, sharing) {
        return Err(ApiError::Forbidden);
    }
    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM dashboards WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let panels = current.spec["panels"].as_array().map_or(0, Vec::len);
    record(
        &mut *tx,
        &user,
        "dashboard.delete",
        id,
        &current.name,
        sharing,
        panels,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(value: Value) -> Result<(), String> {
        let spec = json!({ "version": 1, "range": "6h", "panels": [value] });
        Spec::parse(spec).map(|_| ())
    }

    #[test]
    fn panels_of_each_kind_validate() {
        let id = Uuid::from_u128(1);
        for ok in [
            json!({"id": "a", "title": "CPU", "kind": "chart", "metric": "monitorflow_cpu_usage_ratio",
                   "instance": "total", "combine": "each", "width": 2}),
            json!({"id": "a", "title": "Servers", "kind": "figure", "metric": "monitorflow_cpu_usage_ratio",
                   "combine": "count", "servers": {"kind": "site", "id": id}}),
            json!({"id": "a", "title": "Online", "kind": "figure", "combine": "count"}),
            json!({"id": "a", "title": "Disks", "kind": "top", "metric": "monitorflow_disk_used_ratio",
                   "order": "highest", "count": 5, "servers": {"kind": "list", "ids": [id]}}),
            json!({"id": "a", "title": "Alerts", "kind": "alerts", "count": 10,
                   "servers": {"kind": "customer", "id": id}}),
            json!({"id": "a", "title": "CPU", "kind": "gauge", "metric": "monitorflow_cpu_usage_ratio",
                   "combine": "max", "thresholds": {"warning": 0.8, "critical": 0.95}, "color": 3}),
            json!({"id": "a", "title": "Disks", "kind": "bars", "metric": "monitorflow_disk_used_ratio",
                   "order": "highest", "count": 8, "unit": "ratio", "min": 0, "max": 1}),
            json!({"id": "a", "title": "Memory", "kind": "area", "metric": "monitorflow_memory_used_bytes",
                   "combine": "each", "legend": false, "unit": "bytes"}),
            json!({"id": "a", "title": "Heat", "kind": "heatmap", "metric": "monitorflow_cpu_usage_ratio",
                   "count": 12, "thresholds": {"warning": 0.8}}),
            json!({"id": "a", "title": "Servers", "kind": "table", "order": "highest", "count": 50,
                   "columns": [{"metric": "monitorflow_cpu_usage_ratio", "instance": "total"},
                               {"metric": "monitorflow_disk_used_ratio"}]}),
            json!({"id": "a", "title": "Read me", "kind": "text", "text": "# On call\nCall **Bob**."}),
            json!({"id": "a", "title": "States", "kind": "states"}),
            json!({"id": "a", "title": "CPU", "kind": "states", "metric": "monitorflow_cpu_usage_ratio",
                   "instance": "total", "thresholds": {"warning": 0.8}}),
            json!({"id": "a", "title": "States", "kind": "pie", "servers": {"kind": "site", "id": id}}),
            json!({"id": "a", "title": "Traffic", "kind": "pie", "metric": "monitorflow_network_receive_bytes_per_second"}),
            json!({"id": "a", "title": "Alerts", "kind": "timeline", "count": 10}),
            json!({"id": "a", "title": "Traffic", "kind": "columns", "metric": "monitorflow_network_receive_bytes_per_second",
                   "combine": "sum", "thresholds": {"critical": 1e9}}),
        ] {
            assert_eq!(panel(ok.clone()), Ok(()), "{ok}");
        }
        let parsed: Panel =
            serde_json::from_value(json!({"id": "a", "title": "x", "kind": "alerts", "count": 1}))
                .unwrap();
        assert_eq!((parsed.width, parsed.servers), (1, Servers::All));
    }

    #[test]
    fn wrong_panels_are_refused_with_a_sentence() {
        let chart = |extra: Value| {
            let mut base = json!({"id": "a", "title": "CPU", "kind": "chart",
                                  "metric": "monitorflow_cpu_usage_ratio", "combine": "avg"});
            for (k, v) in extra.as_object().unwrap() {
                base[k] = v.clone();
            }
            base
        };
        for bad in [
            chart(json!({"title": " "})),
            chart(json!({"title": "x".repeat(81)})),
            chart(json!({"width": 4})),
            chart(json!({"combine": "count"})),
            chart(json!({"combine": null})),
            chart(json!({"count": 5})),
            chart(json!({"metric": "up"})),
            chart(json!({"metric": "sum(monitorflow_cpu_usage_ratio)"})),
            chart(json!({"metric": null})),
            chart(json!({"instance": "a\nb"})),
            chart(json!({"id": "a b"})),
            chart(json!({"query": "up"})),
            chart(json!({"kind": "pizza"})),
            chart(json!({"min": 1.0, "max": 1.0})),
            chart(json!({"color": 9})),
            chart(json!({"unit": "furlongs"})),
            chart(json!({"thresholds": {}})),
            chart(json!({"thresholds": {"warning": 1, "info": 2}})),
            json!({"id": "a", "title": "x", "kind": "gauge", "metric": "monitorflow_cpu_usage_ratio", "combine": "each"}),
            json!({"id": "a", "title": "x", "kind": "gauge", "metric": "monitorflow_cpu_usage_ratio", "combine": "avg", "legend": true}),
            json!({"id": "a", "title": "x", "kind": "bars", "metric": "monitorflow_cpu_usage_ratio", "count": 5}),
            json!({"id": "a", "title": "x", "kind": "area", "metric": "monitorflow_cpu_usage_ratio", "combine": "count"}),
            json!({"id": "a", "title": "x", "kind": "alerts", "count": 5, "color": 2}),
            json!({"id": "a", "title": "x", "kind": "heatmap", "metric": "monitorflow_cpu_usage_ratio", "count": 5, "combine": "each"}),
            json!({"id": "a", "title": "x", "kind": "heatmap", "metric": "monitorflow_cpu_usage_ratio"}),
            json!({"id": "a", "title": "x", "kind": "table", "order": "highest", "count": 5, "columns": []}),
            json!({"id": "a", "title": "x", "kind": "table", "order": "highest", "count": 51,
                   "columns": [{"metric": "monitorflow_cpu_usage_ratio"}]}),
            json!({"id": "a", "title": "x", "kind": "table", "count": 5,
                   "columns": [{"metric": "monitorflow_cpu_usage_ratio"}]}),
            json!({"id": "a", "title": "x", "kind": "table", "order": "highest", "count": 5,
                   "columns": [{"metric": "up"}]}),
            json!({"id": "a", "title": "x", "kind": "text", "text": " "}),
            json!({"id": "a", "title": "x", "kind": "states", "color": 2}),
            json!({"id": "a", "title": "x", "kind": "states", "count": 2}),
            json!({"id": "a", "title": "x", "kind": "pie", "instance": "total"}),
            json!({"id": "a", "title": "x", "kind": "pie", "metric": "monitorflow_cpu_usage_ratio", "order": "highest"}),
            json!({"id": "a", "title": "x", "kind": "timeline"}),
            json!({"id": "a", "title": "x", "kind": "timeline", "count": 3, "metric": "monitorflow_cpu_usage_ratio"}),
            json!({"id": "a", "title": "x", "kind": "text", "text": "x".repeat(4001)}),
            json!({"id": "a", "title": "x", "kind": "text", "text": "hi", "servers": {"kind": "site", "id": Uuid::nil()}}),
            json!({"id": "a", "title": "x", "kind": "chart", "metric": "monitorflow_cpu_usage_ratio", "combine": "avg", "text": "hi"}),
            chart(json!({"servers": {"kind": "list", "ids": []}})),
            chart(json!({"servers": {"kind": "list", "ids": vec![Uuid::nil(); 51]}})),
            chart(json!({"servers": {"kind": "tag", "name": "db"}})),
            chart(json!({"servers": {"kind": "site", "id": Uuid::nil(), "extra": 1}})),
            json!({"id": "a", "title": "x", "kind": "figure", "metric": "monitorflow_cpu_usage_ratio", "combine": "each"}),
            json!({"id": "a", "title": "x", "kind": "figure", "combine": "avg"}),
            json!({"id": "a", "title": "x", "kind": "figure", "combine": "count", "color": 2}),
            json!({"id": "a", "title": "x", "kind": "gauge", "combine": "count"}),
            json!({"id": "a", "title": "x", "kind": "top", "metric": "monitorflow_cpu_usage_ratio", "count": 5}),
            json!({"id": "a", "title": "x", "kind": "top", "metric": "monitorflow_cpu_usage_ratio", "order": "lowest", "count": 21}),
            json!({"id": "a", "title": "x", "kind": "alerts", "count": 0}),
            json!({"id": "a", "title": "x", "kind": "alerts", "count": 5, "metric": "monitorflow_cpu_usage_ratio"}),
        ] {
            assert!(panel(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn specs_have_a_version_unique_ids_and_a_panel_limit() {
        let alert = |id: &str| json!({"id": id, "title": "x", "kind": "alerts", "count": 1});
        assert!(Spec::parse(json!({"version": 1, "range": "7d", "panels": []})).is_ok());
        assert!(Spec::parse(json!({"range": "7d", "panels": []})).is_err());
        assert!(Spec::parse(json!({"version": 0, "range": "7d", "panels": []})).is_err());
        let newer = Spec::parse(json!({"version": 2, "range": "7d", "panels": []})).unwrap_err();
        assert!(newer.contains("newer"), "{newer}");
        assert!(Spec::parse(json!({"version": 1, "range": "2h", "panels": []})).is_err());
        assert!(Spec::parse(json!({"version": 1, "range": "1h", "panels": [], "x": 1})).is_err());
        let twice = json!({"version": 1, "range": "1h", "panels": [alert("a"), alert("a")]});
        assert!(Spec::parse(twice).is_err());
        let many: Vec<Value> = (0..=MAX_PANELS).map(|i| alert(&i.to_string())).collect();
        assert!(Spec::parse(json!({"version": 1, "range": "1h", "panels": many})).is_err());
        // What is stored is what was sent, absent fields left out.
        let spec = json!({"version": 1, "range": "1h", "panels": [
            {"id": "a", "title": "x", "kind": "alerts", "count": 1, "width": 1, "servers": {"kind": "all"}}
        ]});
        assert_eq!(
            serde_json::to_value(Spec::parse(spec.clone()).unwrap()).unwrap(),
            spec
        );
    }

    #[test]
    fn ranges_match_the_sensor_pages() {
        for (range, seconds, step, rollup) in [
            ("1h", 3_600, 30, false),
            ("6h", 21_600, 120, false),
            ("24h", 86_400, 300, true),
            ("7d", 604_800, 1_800, true),
            ("30d", 2_592_000, 7_200, true),
        ] {
            let parsed: TimeRange = serde_json::from_value(json!(range)).unwrap();
            assert_eq!(
                (parsed.seconds(), parsed.step(), parsed.rolls_up()),
                (seconds, step, rollup)
            );
        }
    }

    /// What saving a dashboard of this one panel answers: `Ok`, or the
    /// sentence of the 400.
    fn saved(panel: Value) -> Result<(), String> {
        let request = DashboardRequest {
            name: "Fleet".into(),
            shared_with: Sharing::Personal,
            spec: json!({ "version": 1, "range": "6h", "panels": [panel] }),
            revision: None,
        };
        match validate_request(&request) {
            Ok(_) => Ok(()),
            Err(ApiError::Invalid(message)) => Err(message),
            Err(other) => panic!("{other:?}"),
        }
    }

    /// A gauge of `metric`, with `extra` fields over the defaults.
    fn gauge(metric: &str, thresholds: Value, extra: Value) -> Value {
        let mut panel = json!({"id": "a", "title": "Now", "kind": "gauge", "metric": metric,
                               "combine": "avg", "thresholds": thresholds});
        for (k, v) in extra.as_object().unwrap() {
            panel[k] = v.clone();
        }
        panel
    }

    const CPU: &str = "monitorflow_cpu_usage_ratio";
    const AVAILABLE: &str = "monitorflow_memory_available_ratio";
    const SWAP_FREE: &str = "monitorflow_swap_free_bytes";
    const TRAFFIC: &str = "monitorflow_network_receive_bytes_per_second";
    const LOAD: &str = "monitorflow_cpu_load1";

    #[test]
    fn thresholds_are_saved_in_the_order_values_get_worse() {
        for ok in [
            // High is bad: warning below critical.
            gauge(CPU, json!({"warning": 0.8, "critical": 0.95}), json!({})),
            gauge(TRAFFIC, json!({"warning": 5e8, "critical": 1e9}), json!({})),
            // Low is bad: warning above critical.
            gauge(
                AVAILABLE,
                json!({"warning": 0.2, "critical": 0.1}),
                json!({}),
            ),
            gauge(
                SWAP_FREE,
                json!({"warning": 2e9, "critical": 5e8}),
                json!({}),
            ),
            gauge(
                "monitorflow_service_web_up",
                json!({"warning": 1, "critical": 0}),
                json!({}),
            ),
            // One alone has no order.
            gauge(CPU, json!({"critical": 0.5}), json!({})),
            gauge(AVAILABLE, json!({"warning": 0.9}), json!({})),
        ] {
            assert_eq!(saved(ok.clone()), Ok(()), "{ok}");
        }
        for (bad, words) in [
            (
                gauge(CPU, json!({"warning": 0.95, "critical": 0.8}), json!({})),
                "warning threshold is below the critical one",
            ),
            (
                gauge(CPU, json!({"warning": 0.8, "critical": 0.8}), json!({})),
                "below the critical one",
            ),
            (
                gauge(TRAFFIC, json!({"warning": 2e9, "critical": 1e9}), json!({})),
                "below the critical one",
            ),
            (
                gauge(
                    AVAILABLE,
                    json!({"warning": 0.1, "critical": 0.2}),
                    json!({}),
                ),
                "low values are the bad ones here",
            ),
            (
                gauge(
                    AVAILABLE,
                    json!({"warning": 0.1, "critical": 0.1}),
                    json!({}),
                ),
                "above the critical one",
            ),
            (
                gauge(
                    SWAP_FREE,
                    json!({"warning": 5e8, "critical": 2e9}),
                    json!({}),
                ),
                "above the critical one",
            ),
        ] {
            let error = saved(bad.clone()).unwrap_err();
            assert!(error.starts_with("Panel “Now”: "), "{error}");
            assert!(error.contains(words), "{bad}: {error}");
        }
    }

    #[test]
    fn ratio_thresholds_are_from_0_to_1() {
        for ok in [
            gauge(CPU, json!({"warning": 0, "critical": 1}), json!({})),
            gauge(AVAILABLE, json!({"warning": 1, "critical": 0}), json!({})),
            // Other units have no bounds.
            gauge(TRAFFIC, json!({"warning": -1, "critical": 1e12}), json!({})),
            gauge(LOAD, json!({"warning": 4, "critical": 8}), json!({})),
            // A unit says how values are written, whatever the name.
            gauge(
                CPU,
                json!({"warning": 80, "critical": 95}),
                json!({"unit": "number"}),
            ),
            // Counting servers is a count.
            gauge(
                CPU,
                json!({"warning": 10, "critical": 20}),
                json!({"combine": "count"}),
            ),
            json!({"id": "a", "title": "Now", "kind": "figure", "metric": CPU, "combine": "count",
                   "thresholds": {"critical": 3}}),
        ] {
            assert_eq!(saved(ok.clone()), Ok(()), "{ok}");
        }
        for bad in [
            gauge(CPU, json!({"warning": 80, "critical": 95}), json!({})),
            gauge(CPU, json!({"warning": 0.8, "critical": 1.5}), json!({})),
            gauge(CPU, json!({"critical": -0.1}), json!({})),
            gauge(AVAILABLE, json!({"warning": 20}), json!({})),
            // A ratio by its unit.
            gauge(
                LOAD,
                json!({"warning": 4, "critical": 8}),
                json!({"unit": "ratio"}),
            ),
            gauge(TRAFFIC, json!({"critical": 1.01}), json!({"unit": "ratio"})),
            // Other kinds that take thresholds.
            json!({"id": "a", "title": "Now", "kind": "chart", "metric": CPU, "combine": "each",
                   "thresholds": {"warning": 80}}),
            json!({"id": "a", "title": "Now", "kind": "bars", "metric": CPU, "order": "highest",
                   "count": 5, "thresholds": {"critical": 95}}),
            json!({"id": "a", "title": "Now", "kind": "states", "metric": CPU,
                   "thresholds": {"warning": 2}}),
        ] {
            let error = saved(bad.clone()).unwrap_err();
            assert!(error.contains("from 0 to 1"), "{bad}: {error}");
        }
        assert_eq!(
            saved(gauge(
                LOAD,
                json!({"warning": 0.4, "critical": 0.8}),
                json!({"unit": "ratio"})
            )),
            Ok(())
        );
    }

    #[test]
    fn impossible_thresholds_stored_before_still_read() {
        // Saved before the check (ADR-0221): out of bounds and backwards.
        let stored = json!({ "version": 1, "range": "6h", "panels": [
            gauge(CPU, json!({"warning": 95, "critical": 80}), json!({})),
            gauge(AVAILABLE, json!({"warning": 0.1, "critical": 0.2}), json!({"id": "b"})),
        ]});
        let spec = Spec::parse(stored.clone()).expect("read as before");
        let kept: Vec<_> = spec.panels.iter().map(|p| p.thresholds).collect();
        let pair = |warning, critical| {
            Some(Thresholds {
                warning: Some(warning),
                critical: Some(critical),
            })
        };
        assert_eq!(kept, [pair(95.0, 80.0), pair(0.1, 0.2)]);
        // The data request checks panels the same way, so they still draw.
        assert_eq!(check_panels(&spec.panels), Ok(()));
        // Saving it again, as a copy does, is refused until fixed.
        let request = DashboardRequest {
            name: "Copy of Fleet".into(),
            shared_with: Sharing::Personal,
            spec: stored,
            revision: None,
        };
        assert!(matches!(
            validate_request(&request),
            Err(ApiError::Invalid(e)) if e.contains("from 0 to 1")
        ));
    }
}
