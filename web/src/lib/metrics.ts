import { t } from "@/i18n";

import type { EffectiveSensor, Rollup } from "./api";

/** Prefix of every metric MonitorFlow stores (ADR-0015). */
export const METRIC_PREFIX = "monitorflow_";

/** Built-in metrics (ADR-0015) in display order; their titles are in the catalog. */
export const BUILTIN_METRICS = [
  "cpu_usage_ratio",
  "cpu_load1",
  "cpu_load5",
  "cpu_load15",
  "memory_used_bytes",
  "memory_available_ratio",
  "memory_available_bytes",
  "memory_total_bytes",
  "memory_swap_free_bytes",
  "memory_swap_total_bytes",
  "disk_used_ratio",
  "disk_available_bytes",
  "disk_free_bytes",
  "disk_total_bytes",
  "disk_inodes_free",
  "disk_inodes",
  "diskio_busy_ratio",
  "diskio_wait_seconds",
  "diskio_read_bytes_per_second",
  "diskio_written_bytes_per_second",
  "diskio_reads_per_second",
  "diskio_writes_per_second",
  "diskio_queue_depth",
  "ping_up",
  "ping_loss_ratio",
  "ping_rtt_seconds",
  "snmp_up",
  "snmp_uptime_seconds",
  "snmp_if_oper_up",
  "snmp_if_admin_up",
  "snmp_if_if_index",
  "snmp_if_in_bytes_per_second",
  "snmp_if_out_bytes_per_second",
  "snmp_if_in_errors_per_second",
  "snmp_if_out_errors_per_second",
  "snmp_if_in_discards_per_second",
  "snmp_if_out_discards_per_second",
  "snmp_if_in_utilization_ratio",
  "snmp_if_out_utilization_ratio",
  "snmp_if_speed_bits_per_second",
  "snmp_host_cpu_usage_ratio",
  "snmp_host_memory_used_ratio",
  "snmp_host_storage_used_ratio",
  "snmp_host_storage_used_bytes",
  "snmp_host_storage_size_bytes",
  "snmp_ups_battery_charge_ratio",
  "snmp_ups_runtime_seconds",
  "snmp_ups_on_battery",
  "snmp_ups_battery_low",
  "snmp_temp_celsius",
  "snmp_printer_supply_level_ratio",
  "net_receive_bytes_per_second",
  "net_transmit_bytes_per_second",
  "net_receive_errors_per_second",
  "net_transmit_errors_per_second",
  "net_receive_drops_per_second",
  "net_transmit_drops_per_second",
  "flow_bits_per_second",
  "flow_address_bits_per_second",
  "wazuh_agent_connected",
  "wazuh_alerts",
  "wazuh_vulnerabilities",
] as const;

type BuiltinMetric = (typeof BUILTIN_METRICS)[number];

const isBuiltin = (name: string): name is BuiltinMetric => (BUILTIN_METRICS as readonly string[]).includes(name);

/** The metric's name without the prefix: `monitorflow_port_open` gives `port_open`. */
export function shortMetric(metric: string): string {
  return metric.startsWith(METRIC_PREFIX) ? metric.slice(METRIC_PREFIX.length) : metric;
}

/** What a check measures besides its state, by the end of the metric's name. */
const MEASURES = [
  "answered",
  "cert_days_left",
  "cert_name_ok",
  "cert_not_after",
  "cert_ok",
  "connect_seconds",
  "content_ok",
  "duration_seconds",
  "failed",
  "installed",
  "lag_bytes",
  "loaded",
  "matches",
  "response_seconds",
  "restarts",
  "state",
  "state_age_seconds",
  "status",
  "status_code",
] as const;

type Measure = (typeof MEASURES)[number];

/** "Port 80", or "Port 80 · response time" for a metric other than the check's state. */
export function measureTitle(check: string, suffix: string): string {
  if (suffix === "" || suffix === "up" || suffix === "active") return check;
  const known = (MEASURES as readonly string[]).includes(suffix);
  const measure = known ? t(`sensors.measure.${suffix as Measure}`) : suffix.replace(/_/g, " ");
  return t("sensors.title.measure", { check, measure });
}

/** A service without the end systemd gives its name: "nginx" for "nginx.service". */
export const serviceName = (unit: string): string => unit.replace(/\.service$/, "");

/** "127.0.0.1" for `127_0_0_1`, "shop.example.com" for `shop_example_com`. */
const hostOf = (slug: string) => slug.replace(/_/g, ".");

/**
 * The title of a check's metric from its name alone, as the interface
 * names checks (`checkName`): `port_80_up` is "Port 80". For a metric whose
 * check is not known, as one removed since. Null for another name.
 */
function namedAfterCheck(short: string, instance: string): string | null {
  const port = /^(port|udp)_(\d+)_([a-z_]+)$/.exec(short);
  if (port) return measureTitle(port[1] === "udp" ? t("checks.title.udp", { port: port[2]! }) : t("checks.title.port", { port: port[2]! }), port[3]!);
  const service = /^(?:service_(.+?)|services|systemd|windows_service)_(active|failed|installed|loaded|restarts|state|state_age_seconds)$/.exec(short);
  if (service) return measureTitle(t("checks.title.service", { name: serviceName(instance) || (service[1] ?? "") }).trim(), service[2]!);
  const site = /^http(?:_(.+?))?_(up|response_seconds|status_code|content_ok|cert_[a-z_]+)$/.exec(short);
  if (site) return measureTitle(site[1] ? t("checks.title.website", { host: hostOf(site[1]) }) : t("sensors.title.anyWebsite"), site[2]!);
  return null;
}

/**
 * A readable title: a built-in metric's, else the check's its name tells,
 * else its short name.
 */
export function metricTitle(metric: string): string {
  const short = shortMetric(metric);
  return isBuiltin(short) ? t(`server.metric.${short}`) : (namedAfterCheck(short, "") ?? short);
}

/** The title of `metric` on `instance` when its check is not known: "Disk used /var", "Service nginx". */
export function metricTitleOn(metric: string, instance: string): string {
  const short = shortMetric(metric);
  const named = isBuiltin(short) ? null : namedAfterCheck(short, instance);
  return named ?? `${metricTitle(metric)} ${instance}`.trim();
}

/** Whether `metric` has a title of its own, whatever check writes it. */
export const hasOwnTitle = (metric: string): boolean => isBuiltin(shortMetric(metric));

/** Collection interval when the sensor's configuration is not known (ADR-0016). */
export const DEFAULT_INTERVAL_S = 60;

/**
 * How a long range summarizes `metric` per step (ADR-0020): the worst value
 * of the step. Headroom and health (`available`, `free`, `_up`, `_active`,
 * `_loaded`, `_installed`) take the minimum, so a dip or an outage shows; usage and
 * pressure (ratios, used bytes, load, durations, queues, statuses, failures,
 * matches, lag, restarts) take the maximum, so a spike shows. Sizes and
 * custom gauges of unknown meaning take the average.
 */
export function rollupFor(metric: string): Rollup {
  const short = shortMetric(metric);
  if (/available|free|_(up|active|loaded|installed)$/.test(short)) return "min";
  if (/(_ratio|_used_bytes|_seconds|_status|_failed|_matches|_lag_bytes|_lag_events|_restarts|_queue_depth)$|^cpu_load/.test(short)) {
    return "max";
  }
  return "avg";
}

/**
 * The longest collection interval, in seconds, of the sensors that write
 * `metric`: the ones with the longest name that prefixes it
 * (`monitorflow_disk_data_used_ratio` comes from `disk_data`, not `disk`).
 * Undefined when no sensor matches.
 */
export function sensorInterval(sensors: EffectiveSensor[], metric: string): number | undefined {
  const short = shortMetric(metric);
  const matching = sensors.filter((s) => short.startsWith(`${s.name}_`));
  const longest = Math.max(...matching.map((s) => s.name.length));
  const intervals = matching.filter((s) => s.name.length === longest).map((s) => s.interval_ms / 1000);
  return intervals.length > 0 ? Math.max(...intervals) : undefined;
}
