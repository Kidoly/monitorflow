import { t } from "@/i18n";

import type { CheckRef, EffectiveSensor, Incident, SensorSeries, SensorValueList } from "./api";
import { checkTitle } from "./alerts";
import { formatValue, unitOf } from "./format";
import { METRIC_PREFIX, hasOwnTitle, measureTitle, metricTitle, metricTitleOn, serviceName, shortMetric } from "./metrics";

/**
 * The metric that stands for a sensor in the server's sensor list, by
 * kind (ADR-0015): its suffix, and the one instance to keep when the
 * sensor writes several (CPU usage per core and in total).
 */
const PRIMARY: Record<string, { suffix: string; instance?: string }> = {
  cpu: { suffix: "usage_ratio", instance: "total" },
  memory: { suffix: "available_ratio" },
  disk: { suffix: "used_ratio" },
  diskio: { suffix: "busy_ratio" },
  net: { suffix: "receive_bytes_per_second" },
  systemd: { suffix: "active" },
  windows_service: { suffix: "active" },
  port: { suffix: "up" },
  ping: { suffix: "up" },
  log: { suffix: "matches" },
  eventlog: { suffix: "matches" },
  script: { suffix: "status" },
  http: { suffix: "up" },
};

/** The full name of the metric shown for `sensor`, and the instance to query, if any. */
/** What an SNMP check stands for, by group (ADR-0149); interfaces, sensors and supplies name their own instances. */
const SNMP_PRIMARY: Record<string, { suffix: string; own?: boolean }> = {
  system: { suffix: "up" },
  interfaces: { suffix: "oper_up", own: true },
  host: { suffix: "cpu_usage_ratio" },
  ups: { suffix: "battery_charge_ratio" },
  temperature: { suffix: "celsius", own: true },
  printer: { suffix: "supply_level_ratio", own: true },
};

/** A channel name's metric suffix, as the probe makes it (ADR-0157): "RAID state" is `raid`. */
export function channelKey(name: string): string {
  let key = "";
  for (const c of name.toLowerCase()) {
    if (/[a-z0-9]/.test(c)) key += c;
    else if (key && !key.endsWith("_")) key += "_";
  }
  key = key.replace(/_+$/, "");
  if (/^[0-9]/.test(key)) key = `v${key}`;
  key = key.slice(0, 32).replace(/_+$/, "");
  if (key.endsWith("_state")) key = key.slice(0, -"_state".length);
  return /^[a-z][a-z0-9_]*$/.test(key) ? key : "channel1";
}

/** What an application check measures several of (ADR-0235), in words. */
export interface PerWords {
  /** "container", for "every container on web-01". */
  noun: string;
  /** "a container", for "Critical when a container is not running". */
  any: string;
  /** "Container web": a row's title. */
  title: (instance: string) => string;
  /** "container web", in a sentence. */
  named: (instance: string) => string;
  /** "3 containers". */
  count: (count: number) => string;
}

/** The nouns the interface knows, by a template's `per`. */
const PER: Record<string, () => PerWords> = {
  container: () => ({
    noun: t("sensors.noun.container"),
    any: t("sensors.noun.aContainer"),
    title: (instance) => t("sensors.title.container", { instance }),
    named: (instance) => t("sensors.noun.containerNamed", { instance }),
    count: (count) => t("sensors.count.container", { count }),
  }),
  node: () => ({
    noun: t("sensors.noun.node"),
    any: t("sensors.noun.aNode"),
    title: (instance) => t("sensors.title.node", { instance }),
    named: (instance) => t("sensors.noun.nodeNamed", { instance }),
    count: (count) => t("sensors.count.node", { count }),
  }),
  // A backup job of a backup check (ADR-0242).
  job: () => ({
    noun: t("sensors.noun.job"),
    any: t("sensors.noun.aJob"),
    title: (instance) => t("sensors.title.job", { instance }),
    named: (instance) => t("sensors.noun.jobNamed", { instance }),
    count: (count) => t("sensors.count.job", { count }),
  }),
};

/** The words for a template's `per`; another one as the template writes it. */
export function perWords(per: string): PerWords {
  const known = Object.prototype.hasOwnProperty.call(PER, per) ? PER[per] : undefined;
  if (known) return known();
  const capital = per.charAt(0).toUpperCase() + per.slice(1);
  return {
    noun: per,
    any: per,
    title: (instance) => `${capital} ${instance}`,
    named: (instance) => `${per} ${instance}`,
    count: (count) => t("sensors.count.other", { noun: per, count }),
  };
}

/** A container's or node's state, 1 or 0 (ADR-0235), unlike a count such as `containers_running` or `nodes_online`. */
export function stateOf(shortMetric: string): "running" | "ready" | "online" | null {
  if (/[^s]_running$/.test(shortMetric)) return "running";
  if (/[^s]_ready$/.test(shortMetric)) return "ready";
  // A Proxmox VE node in its cluster (ADR-0233).
  if (/[^s]_online$/.test(shortMetric)) return "online";
  return null;
}

export function primaryMetric(sensor: EffectiveSensor): { metric: string; instance?: string } {
  // An application check stands for its template's metric; containers and nodes name their own instances.
  if (sensor.primary) {
    const metric = `${METRIC_PREFIX}${sensor.name}_${sensor.primary.suffix}`;
    return sensor.primary.per || !sensor.instance ? { metric } : { metric, instance: sensor.instance };
  }
  // A custom SNMP check stands for its first channel, its state for a text or a lookup.
  if (sensor.kind === "snmp_custom") {
    const p = sensor.params;
    const key = p.key1 || channelKey(p.name1 || "Channel 1");
    const state = p.type1 === "text" || Boolean(p.lookup1);
    const metric = `${METRIC_PREFIX}${sensor.name}_${key}${state ? "_state" : ""}`;
    return p.table || !sensor.instance ? { metric } : { metric, instance: sensor.instance };
  }
  if (sensor.kind === "snmp") {
    const group = SNMP_PRIMARY[sensor.params.what ?? "system"] ?? SNMP_PRIMARY.system!;
    const metric = `${METRIC_PREFIX}${sensor.name}_${group.suffix}`;
    return group.own || !sensor.instance ? { metric } : { metric, instance: sensor.instance };
  }
  const primary = PRIMARY[sensor.kind];
  const metric = `${METRIC_PREFIX}${sensor.name}${primary ? `_${primary.suffix}` : ""}`;
  const instance = sensor.instance || primary?.instance;
  return instance ? { metric, instance } : { metric };
}

/**
 * The sensor that writes `metric`: the one with the longest name that
 * prefixes it (`disk_data_used_ratio` comes from `disk_data`, not `disk`).
 */
export function sensorOf(sensors: EffectiveSensor[], metric: string): EffectiveSensor | undefined {
  const short = shortMetric(metric);
  return sensors
    .filter((s) => short === s.name || short.startsWith(`${s.name}_`))
    .sort((a, b) => b.name.length - a.name.length)[0];
}

/** The check an incident is about, as the sensor of its titles: `instance` is the incident's. */
export function sensorOfCheck(check: CheckRef, instance: string): EffectiveSensor {
  return { origin: "server", entry_id: null, interval_ms: 0, timeout_ms: null, instance: check.probe ? instance : "", ...check };
}

/** A row's title: "Disk used /var", "Service nginx", "Port 443". */
export function seriesTitle(sensor: EffectiveSensor | undefined, metric: string, instance: string): string {
  const shown = instance === "total" ? "" : instance;
  const primary = sensor && primaryMetric(sensor).metric === metric;
  // Wazuh's counts, whose instance is a severity (ADR-0247).
  if (shortMetric(metric) === "wazuh_alerts" && (instance === "critical" || instance === "high")) return t(`wazuh.series.alerts.${instance}`);
  // A check from the central server or a relay says which (ADR-0148);
  // an SNMP check with instances of its own names them (ADR-0149).
  if (sensor && primary && sensor.kind === "snmp" && SNMP_PRIMARY[sensor.params.what ?? ""]?.own) {
    return `${metricTitle(metric)} ${shown}`.trim();
  }
  // One container or node of an application check (ADR-0235), else the check.
  const per = sensor?.primary?.per;
  if (sensor && primary && per && shown) return perWords(per).title(shown);
  if (sensor && primary && sensor.primary) return checkTitle(sensor);
  if (sensor && primary && sensor.probe) return checkTitle(sensor);
  if (sensor && primary) {
    switch (sensor.kind) {
      case "cpu":
        return t("sensors.title.cpu");
      case "memory":
        return t("sensors.title.memory");
      case "disk":
        return shown ? t("sensors.title.diskOn", { instance: shown }) : t("sensors.title.disk");
      case "diskio":
        return shown ? t("sensors.title.diskioOn", { instance: shown }) : t("sensors.title.diskio");
      case "systemd":
      case "windows_service":
        return shown ? t("checks.title.service", { name: serviceName(shown) }) : checkTitle(sensor);
      case "port":
      case "http":
      case "log":
      case "eventlog":
      case "script":
        return checkTitle(sensor);
    }
  }
  // Another metric of a check: "Port 80 · connection time".
  const short = shortMetric(metric);
  if (sensor && !primary && !hasOwnTitle(metric) && short.startsWith(`${sensor.name}_`)) {
    const service = shown && (sensor.kind === "systemd" || sensor.kind === "windows_service");
    const title = measureTitle(
      service ? t("checks.title.service", { name: serviceName(shown) }) : checkTitle(sensor),
      short.slice(sensor.name.length + 1),
    );
    return service || !shown || shown === sensor.instance ? title : `${title} ${shown}`;
  }
  return metricTitleOn(metric, shown);
}

/** The words of a metric that is a state, for 0 and for 1: "closed" and "open"; null for a metric that is a quantity. */
export function stateWords(metric: string): [zero: string, one: string] | null {
  const short = shortMetric(metric);
  if (short === "wazuh_agent_connected") return [t("sensors.value.disconnected"), t("sensors.value.connected")];
  if (short.endsWith("_active")) return [t("sensors.value.inactive"), t("sensors.value.active")];
  if (short.endsWith("oper_up") || short.endsWith("admin_up")) return [t("sensors.value.down"), t("sensors.value.up")];
  if (short.endsWith("_on_battery") || short.endsWith("_battery_low")) return [t("sensors.value.no"), t("sensors.value.yes")];
  if ((short.startsWith("ping") || short.startsWith("snmp")) && short.endsWith("_up")) return [t("sensors.value.noAnswer"), t("sensors.value.answers")];
  // A website check: "http_shop_example_com_up" (ADR-0150).
  if (short.startsWith("http_") && short.endsWith("_up")) return [t("sensors.value.fails"), t("sensors.value.answers")];
  if (short.endsWith("_up")) return [t("sensors.value.closed"), t("sensors.value.open")];
  if (short.endsWith("_loaded")) return [t("sensors.value.notLoaded"), t("sensors.value.loaded")];
  if (short.endsWith("_installed")) return [t("sensors.value.notInstalled"), t("sensors.value.installed")];
  // One container's or node's state (ADR-0235).
  switch (stateOf(short)) {
    case "running":
      return [t("sensors.value.stopped"), t("sensors.value.running")];
    case "ready":
      return [t("sensors.value.notReady"), t("sensors.value.ready")];
    case "online":
      return [t("sensors.value.offline"), t("sensors.value.online")];
    case null:
      return null;
  }
}

/** Whether `metric` is one of two states, 0 or 1, not a quantity. */
export const isState = (metric: string): boolean => stateWords(metric) !== null;

/** A value as a sensor list shows it: unit states in words, others in their unit. */
export function formatSensorValue(metric: string, value: number | null | undefined): string {
  if (value === null || value === undefined) return "–";
  const words = stateWords(metric);
  // A container's or node's metric with another value is a number of its own (ADR-0235).
  if (words && (value === 0 || value === 1 || stateOf(shortMetric(metric)) === null)) return words[value === 1 ? 1 : 0];
  return formatValue(value, unitOf(metric));
}

export type SensorStatus = "critical" | "warning" | "unknown" | "ok";

/** One line of the server's sensor list. */
export interface SensorRow {
  key: string;
  sensor: EffectiveSensor;
  /** The metric shown: the sensor's primary one, or the one an incident is open on. */
  metric: string;
  instance: string;
  title: string;
  value: number | null;
  /** The last hour of the shown metric; empty when unknown. */
  points: SensorSeries["points"];
  /** Why the sensor is not OK, in the server's words: an incident's reason or late data. */
  reason: string | null;
  /** Why there is no value: the metrics backend failed. */
  error: string | null;
  /** No sample yet, as for a check just added: not a failure. */
  waiting: boolean;
  /** The check does not work, and `reason` says why: its agent cannot read it, or no value ever came. */
  failing: boolean;
  /** The worst open incident on the sensor's metrics for this instance. */
  incident: Incident | undefined;
  status: SensorStatus;
  /** The row of an application check with a row per container or node (ADR-0235): how many, in words. */
  group?: { count: number; label: string };
  /** A container's or node's row, under its check's. */
  nested?: boolean;
}

/** The recent values of a sensor's primary metric, or why they could not be read. */
export type SensorValues = { series: SensorSeries[]; reason: string | null; failing?: boolean } | { error: string };

/** Each sensor's entry of `list`, by name and configured instance. */
export function valuesBySensor(sensors: EffectiveSensor[], list: SensorValueList): Map<EffectiveSensor, SensorValues> {
  return new Map(
    sensors.map((sensor) => {
      const found = list.sensors.find((v) => v.name === sensor.name && v.instance === sensor.instance);
      return [sensor, found ? { series: found.series, reason: found.reason, ...(found.failing && { failing: true }) } : { series: [], reason: null }];
    }),
  );
}

const RANK: Record<SensorStatus, number> = { critical: 0, warning: 1, unknown: 2, ok: 3 };
const byTitle = new Intl.Collator("en", { numeric: true });

/** The worse of two open incidents: critical first, then the older one. */
function worse(a: Incident | undefined, b: Incident): Incident {
  if (!a) return b;
  if (a.severity !== b.severity) return a.severity === "critical" ? a : b;
  return Date.parse(a.opened_at) <= Date.parse(b.opened_at) ? a : b;
}

const order = (a: SensorRow, b: SensorRow) => RANK[a.status] - RANK[b.status] || byTitle.compare(a.title, b.title);

/**
 * The sensor list: one row per sensor and instance of its primary metric
 * (one per mount for a disk sensor), with the worst open incident of the
 * sensor's metrics on that instance. Sorted by status, then title.
 *
 * An application check with a row per container or node (ADR-0235) comes
 * first as a row of its own: how many, the worst status of its rows and
 * of its incidents on none of them (the engine not answering). Its rows
 * follow it, sorted the same way, and it sorts as its own row does.
 */
export function sensorRows(
  sensors: EffectiveSensor[],
  values: Map<EffectiveSensor, SensorValues>,
  openIncidents: Incident[],
): SensorRow[] {
  const blocks: SensorRow[][] = [];
  for (const sensor of sensors) {
    const { metric, instance: queried } = primaryMetric(sensor);
    const result = values.get(sensor);
    const series = result && "series" in result ? result.series : [];
    const incidents = openIncidents.filter((i) => sensorOf(sensors, i.metric) === sensor);
    const per = sensor.primary?.per;
    const error = result && "error" in result ? result.error : null;
    const failing = Boolean(result && "failing" in result && result.failing);
    const reason = result && "reason" in result ? result.reason : null;
    const instances = series.length > 0 ? series.map((s) => s.instance) : per ? [] : [queried ?? ""];
    const rows: SensorRow[] = [];
    for (const instance of instances) {
      const shown = series.find((s) => s.instance === instance);
      const value = shown?.last_value ?? null;
      // A sensor with one row owns all its incidents (load average under CPU usage).
      const own = instances.length === 1 && !per ? incidents : incidents.filter((i) => i.instance === instance);
      const incident = own.reduce<Incident | undefined>(worse, undefined);
      // A container's row keeps its own reason: its check's row says why the check fails.
      const late = shown && (per || !failing) ? shown.reason : reason;
      rows.push({
        key: `${sensor.name}/${sensor.instance}/${instance}`,
        sensor,
        metric: incident?.metric ?? metric,
        instance: incident?.instance ?? instance,
        title: seriesTitle(sensor, metric, instance),
        value: incident ? incident.last_value : value,
        points: shown?.points ?? [],
        reason: incident ? (incident.reason ?? null) : late,
        error: incident ? null : error,
        // Never reported: no series at all, as for a check just added.
        waiting: !incident && !error && !failing && value === null && !shown,
        failing: !incident && !error && !per && failing,
        incident,
        status: incident ? incident.severity : error || late || value === null ? "unknown" : "ok",
        ...(per && { nested: true }),
      });
    }
    if (!per) {
      blocks.push(...rows.map((row) => [row]));
      continue;
    }
    rows.sort(order);
    const own = incidents.filter((i) => !instances.includes(i.instance));
    const incident = own.reduce<Incident | undefined>(worse, undefined);
    const worst = rows[0]?.status;
    const head: SensorRow = {
      key: `${sensor.name}/${sensor.instance}`,
      sensor,
      metric: incident?.metric ?? metric,
      instance: incident?.instance ?? "",
      title: checkTitle(sensor),
      value: incident ? incident.last_value : null,
      points: [],
      reason: incident ? (incident.reason ?? null) : rows.length === 0 || failing ? reason : null,
      error: incident || rows.length > 0 ? null : error,
      waiting: !incident && !error && !failing && rows.length === 0,
      failing: !incident && !error && failing,
      incident,
      status: [incident?.severity, worst, rows.length === 0 || failing ? "unknown" : "ok"]
        .filter((s): s is SensorStatus => s !== undefined)
        .reduce((a, b) => (RANK[a] <= RANK[b] ? a : b)),
      group: { count: rows.length, label: perWords(per).count(rows.length) },
    };
    blocks.push([head, ...rows]);
  }
  return blocks.sort((a, b) => order(a[0]!, b[0]!)).flat();
}
