import { t } from "@/i18n";

import type { Comparison, Incident, IncidentDetail, IncidentQuery, IncidentSeverity, IncidentState, ThresholdSnapshot } from "./api";
import { seriesTitle, sensorOfCheck } from "./sensors";
import { UUID } from "./uuid";

/** Silence before a server or relay opens an offline incident, the server's built-in rule (ADR-0072). */
export const OFFLINE_AFTER_S = 300;

/** Time between two checks of that rule (`OfflineSettings::poll`): a server still silent opens a new incident at the next one. */
export const OFFLINE_CHECK_S = 30;

/** Whether the server or relay stopped reporting, rather than a threshold firing. */
export function isOffline(incident: Pick<Incident, "metric">): boolean {
  return incident.metric === "offline";
}

/**
 * Whether the incident is shown on its sensor's page (ADR-0227): a server's,
 * other than offline. Offline incidents have a page of their own.
 */
export function onSensorPage(incident: Pick<Incident, "metric" | "server_id">): incident is Pick<Incident, "metric"> & { server_id: string } {
  return !isOffline(incident) && incident.server_id !== null;
}

/** "Offline", or the series' title for a threshold incident, named after its check: "Port 80". */
export function incidentTitle(incident: Pick<Incident, "metric" | "instance" | "check">): string {
  if (isOffline(incident)) return t("incidents.offline");
  const sensor = incident.check ? sensorOfCheck(incident.check, incident.instance) : undefined;
  return seriesTitle(sensor, incident.metric, incident.instance);
}

/**
 * What the incidents list shows; reflected in its query string. Open
 * incidents by default; `resolved` is the History tab, and `all` what one
 * notification sent together, resolved or not.
 */
export interface IncidentFilters {
  state: IncidentState | "all";
  severity: IncidentSeverity | null;
  siteId: string | null;
  serverId: string | null;
  /** The incidents one notification sent together (ADR-0080). */
  groupId: string | null;
}

export const NO_FILTERS: IncidentFilters = { state: "open", severity: null, siteId: null, serverId: null, groupId: null };

const STATES = ["open", "resolved", "all"] as const;
const SEVERITIES = ["warning", "critical"] as const;

function oneOf<T extends string>(values: readonly T[], value: string | null): T | null {
  return values.find((v) => v === value) ?? null;
}

function uuid(value: string | null): string | null {
  return value !== null && UUID.test(value) ? value.toLowerCase() : null;
}

/**
 * Filters from the page's query string. Unknown or malformed values are
 * ignored rather than sent to the API, which would refuse them.
 */
export function filtersFromQuery(params: URLSearchParams): IncidentFilters {
  const groupId = uuid(params.get("group"));
  return {
    // A notification's incidents, whether they resolved since or not.
    state: oneOf(STATES, params.get("state")) ?? (groupId ? "all" : "open"),
    severity: oneOf(SEVERITIES, params.get("severity")),
    siteId: uuid(params.get("site")),
    serverId: uuid(params.get("server")),
    groupId,
  };
}

/** The page's query string for `filters`, without defaults; `""` when unfiltered. */
export function filtersToQuery(filters: IncidentFilters): string {
  const params = new URLSearchParams();
  if (filters.state !== (filters.groupId ? "all" : "open")) params.set("state", filters.state);
  if (filters.severity) params.set("severity", filters.severity);
  if (filters.siteId) params.set("site", filters.siteId);
  if (filters.serverId) params.set("server", filters.serverId);
  if (filters.groupId) params.set("group", filters.groupId);
  return params.toString();
}

/** The API filters for `filters`. */
export function apiQuery(filters: IncidentFilters): IncidentQuery {
  return {
    ...(filters.state !== "all" && { state: filters.state }),
    ...(filters.severity && { severity: filters.severity }),
    ...(filters.serverId && { server_id: filters.serverId }),
    ...(filters.siteId && { site_id: filters.siteId }),
    ...(filters.groupId && { group: filters.groupId }),
  };
}

/** Steps for an incident's chart, the graphs' ones first (ADR-0020). */
const CHART_STEPS = [30, 120, 300, 1_800, 3_600, 21_600];
/** Most points in an incident's chart. */
const MAX_POINTS = 360;
/** Longest range the metrics and logs APIs answer: 31 days. */
export const MAX_RANGE_S = 31 * 86_400;

/**
 * The time range of an incident's chart, in unix seconds: from a margin
 * before it opened (`marginS`, by default a quarter of its duration and at
 * least 15 minutes) to as long after it resolved, or to now. The step
 * keeps it to a few hundred points and the ends are aligned to it. The
 * APIs answer at most 31 days: a longer one shows its last 31 days.
 */
export function incidentWindow(
  openedAt: string,
  resolvedAt: string | null,
  now: Date,
  marginS?: number,
): { start: number; end: number; step: number } {
  const opened = Date.parse(openedAt) / 1000;
  const until = Math.max(opened, (resolvedAt ? Date.parse(resolvedAt) : now.getTime()) / 1000);
  const margin = marginS ?? Math.max(900, (until - opened) / 4);
  const to = resolvedAt ? Math.min(until + margin, now.getTime() / 1000) : until;
  const from = Math.max(opened - margin, to - MAX_RANGE_S);
  const step = CHART_STEPS.find((s) => (to - from) / s <= MAX_POINTS) ?? 86_400;
  const end = Math.ceil(to / step) * step;
  // Aligning the start down to the step must not take it past 31 days.
  const start = Math.max(Math.floor(from / step) * step, end - Math.floor(MAX_RANGE_S / step) * step);
  return { start, end, step };
}

/**
 * Margins of the incident chart's window buttons, "± 3 h" and so on;
 * `param` is the `?window=` value, the same in every language.
 */
export const INCIDENT_MARGINS = [
  {
    param: "3h",
    get label() {
      return t("incidents.margin.3h");
    },
    seconds: 10_800,
  },
  {
    param: "12h",
    get label() {
      return t("incidents.margin.12h");
    },
    seconds: 43_200,
  },
  {
    param: "3d",
    get label() {
      return t("incidents.margin.3d");
    },
    seconds: 259_200,
  },
] as const;

/** Whether a plain value threshold opened the incident: one comparison, no richer rule (ADR-0153). */
export function isValueThreshold(incident: Pick<Incident, "metric" | "kind" | "threshold">): boolean {
  const kind = incident.kind ?? incident.threshold.kind ?? "value";
  return !isOffline(incident) && kind === "value" && !incident.threshold.conditions?.length;
}

/**
 * Where the engine resolves an incident under `threshold` (ADR-0017): past
 * `limit`, the lowest threshold set (`starts`) moved back by the recovery
 * margin. Null without a threshold.
 */
export function resolveLevel(
  threshold: ThresholdSnapshot,
): { severity: IncidentSeverity; starts: number; limit: number } | null {
  const above = threshold.comparison === ">" || threshold.comparison === ">=";
  const severity = threshold.warning === null ? "critical" : "warning";
  const starts = threshold[severity];
  if (starts === null) return null;
  return { severity, starts, limit: above ? starts - threshold.hysteresis : starts + threshold.hysteresis };
}

/** Whether `value` is past `level` on the alarm side of `comparison`, as the engine judges it (ADR-0017). */
export function breaches(comparison: Comparison, level: number, value: number): boolean {
  switch (comparison) {
    case ">":
      return value > level;
    case ">=":
      return value >= level;
    case "<":
      return value < level;
    case "<=":
      return value <= level;
  }
}

/**
 * The rule the engine judges an incident's series by now, of which
 * `threshold` is a copy taken at opening; that copy when the server does not
 * say, or no rule judges it any more.
 */
export function ruleInForce(incident: Pick<IncidentDetail, "threshold" | "threshold_now">): ThresholdSnapshot {
  return incident.threshold_now ?? incident.threshold;
}

/** Whether the comparison or a level of a rule changed between `opened` and `now`. */
export function thresholdsChanged(opened: ThresholdSnapshot, now: ThresholdSnapshot): boolean {
  return opened.comparison !== now.comparison || opened.warning !== now.warning || opened.critical !== now.critical;
}
