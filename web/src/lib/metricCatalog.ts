import { t } from "@/i18n";

import { type Unit, unitOf } from "./format";
import { BUILTIN_METRICS, metricTitle, shortMetric } from "./metrics";

/**
 * The metrics a panel can show, named, grouped and searched for people
 * (ADR-0217): "Mémoire disponible, en %" under "Mémoire", not
 * `monitorflow_memory_available_ratio`. The technical name stays a detail.
 */

/** The groups of built-in sensors, in the order the picker lists them. */
export const FAMILIES = ["system", "cpu", "memory", "disk", "network"] as const;
export type Family = (typeof FAMILIES)[number];

/**
 * Sensor names (the start of a metric's short name) and their group. A
 * sensor keeps its kind as name by default (ADR-0015), so these cover the
 * built-in sensors and the agent's own checks of the system.
 */
const SENSOR_FAMILY: [string, Family][] = [
  ["cpu", "cpu"],
  ["memory", "memory"],
  ["disk", "disk"],
  ["diskio", "disk"],
  ["net", "network"],
  ["ping", "network"],
  ["port", "network"],
  ["flow", "network"],
  ["systemd", "system"],
  ["windows_service", "system"],
  ["services", "system"],
  ["eventlog", "system"],
  ["log", "system"],
  ["script", "system"],
  ["scheduler", "system"],
  ["hyperv", "system"],
  ["virt", "system"],
  ["uptime", "system"],
  ["wazuh", "system"],
];

/** Units in the order two metrics of the same label are listed: the percentage first. */
const UNIT_ORDER: Unit[] = ["ratio", "bytes", "bytes_per_second", "bits_per_second", "per_second", "seconds", "celsius", "number"];

/** Words written in capitals when a name is made readable. */
const ACRONYMS = new Set(["api", "cpu", "db", "dns", "gc", "gpu", "http", "https", "io", "ip", "ntp", "raid", "ram", "rtt", "smtp", "snmp", "ssh", "ssl", "tcp", "tls", "udp", "ups", "url", "vm", "vms", "wal"]);

/** The end of a name that says its unit (ADR-0015), longest first. */
const UNIT_SUFFIX = /_(bytes_per_second|bits_per_second|per_second|ratio|bytes|seconds|celsius)$/;

/** "en %", "octets/s": the unit of `metric` as the picker writes it at the right. */
export function unitLabel(unit: Unit): string {
  return t(`dashboards.metricUnit.${unit}`);
}

/** The built-in group of `metric` from its sensor name, or undefined for a check of its own. */
export function familyOf(metric: string): Family | undefined {
  const short = shortMetric(metric);
  return SENSOR_FAMILY.find(([name]) => short === name || short.startsWith(`${name}_`))?.[1];
}

/** `cert_days_left` gives "Cert days left"; `snmp` gives "SNMP". */
export function humanize(name: string): string {
  const words = name.split("_").filter(Boolean);
  const text = words.map((w) => (ACRONYMS.has(w) ? w.toUpperCase() : w)).join(" ");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

const isBuiltin = (short: string) => (BUILTIN_METRICS as readonly string[]).includes(short);

/** The name without its unit: `authentik_response_seconds` gives `authentik_response`. */
const withoutUnit = (short: string) => short.replace(UNIT_SUFFIX, "");

/**
 * A readable label without the unit, which the picker shows apart: a
 * built-in metric's title ("Mémoire disponible", not "Mémoire disponible
 * (octets)"), else the name made readable, without the prefix of its
 * check when `check` is given.
 */
export function metricLabel(metric: string, check?: string): string {
  const short = shortMetric(metric);
  if (isBuiltin(short)) return metricTitle(metric).replace(/\s*\([^()]*\)$/, "");
  const bare = withoutUnit(short);
  const rest = check && bare.startsWith(`${check}_`) ? bare.slice(check.length + 1) : bare;
  return humanize(rest) || humanize(check ?? short);
}

export interface MetricEntry {
  /** The full name, as stored in a panel. */
  metric: string;
  /** "Mémoire disponible": what the picker lists. */
  label: string;
  /** "Authentik : Response": what the field shows once chosen, the check's name included. */
  chosenLabel: string;
  unit: Unit;
  /** "en %". */
  unitLabel: string;
}

export interface MetricGroup {
  /** `common`, a family, `check:<name>` or `other`. */
  key: string;
  label: string;
  entries: MetricEntry[];
}

/** The start of a check's metric names: `authentik` for `authentik_up`, undefined for a name without one. */
const checkOf = (short: string) => (short.includes("_") ? short.slice(0, short.indexOf("_")) : undefined);

function entry(metric: string, check?: string): MetricEntry {
  const unit = unitOf(shortMetric(metric));
  const label = metricLabel(metric, check);
  const chosenLabel = check ? t("dashboards.metricLabel.inCheck", { check: humanize(check), label }) : label;
  return { metric, label, chosenLabel, unit, unitLabel: unitLabel(unit) };
}

/** By label, then the same label by unit, the percentage first. */
const byLabel = (a: MetricEntry, b: MetricEntry) =>
  a.label.localeCompare(b.label) || UNIT_ORDER.indexOf(a.unit) - UNIT_ORDER.indexOf(b.unit) || a.metric.localeCompare(b.metric);

/**
 * `metrics` in groups: the `common` ones first, as "Fréquentes" (they are
 * in their own group too); then the built-in families; then one group per
 * check, named after the start of the metric names it writes, for a check
 * with two metrics or more; then "Autres" for the rest.
 */
export function metricGroups(metrics: readonly string[], common: readonly string[] = []): MetricGroup[] {
  const unique = [...new Set(metrics)];
  const families = new Map<Family, MetricEntry[]>();
  const checks = new Map<string, string[]>();
  const others: MetricEntry[] = [];
  for (const metric of unique) {
    const family = familyOf(metric);
    const check = checkOf(shortMetric(metric));
    if (family) families.set(family, [...(families.get(family) ?? []), entry(metric)]);
    else if (check) checks.set(check, [...(checks.get(check) ?? []), metric]);
    else others.push(entry(metric));
  }
  const checkGroups: MetricGroup[] = [];
  for (const [check, names] of checks) {
    if (names.length < 2) others.push(...names.map((m) => entry(m)));
    else {
      const label = t("dashboards.metricGroup.check", { name: humanize(check) });
      checkGroups.push({ key: `check:${check}`, label, entries: names.map((m) => entry(m, check)).sort(byLabel) });
    }
  }
  const frequent = common.filter((m) => unique.includes(m)).map((m) => entry(m));
  return [
    ...(frequent.length ? [{ key: "common", label: t("dashboards.metricGroup.common"), entries: frequent }] : []),
    ...FAMILIES.filter((f) => families.has(f)).map((f) => ({
      key: f,
      label: t(`dashboards.metricGroup.${f}`),
      entries: families.get(f)!.sort(byLabel),
    })),
    ...checkGroups.sort((a, b) => a.label.localeCompare(b.label)),
    ...(others.length ? [{ key: "other", label: t("dashboards.metricGroup.other"), entries: others.sort(byLabel) }] : []),
  ];
}

/** What the instances of a metric are, which names its Watches field. */
export type InstanceKind = "cpu" | "mount" | "device" | "interface" | "other";

export function instanceKind(metric: string): InstanceKind {
  const short = shortMetric(metric);
  if (short.startsWith("cpu_")) return "cpu";
  if (short.startsWith("diskio_")) return "device";
  if (short.startsWith("disk_")) return "mount";
  if (short.startsWith("net_") || short.startsWith("snmp_if_")) return "interface";
  return "other";
}

/** The Watches field's label: "Cœur CPU", "Point de montage", "Interface", "Surveille". */
export function instanceFieldLabel(kind: InstanceKind): string {
  return kind === "other" ? t("dashboards.form.watches") : t(`dashboards.watches.${kind}`);
}

/** The choice of no instance, every one of them: "Tous les cœurs". */
export function allInstancesLabel(kind: InstanceKind): string {
  return kind === "other" ? t("dashboards.form.all") : t(`dashboards.watches.${kind}All`);
}

/** One instance as a choice: `total` is "Total", a core "Cœur 0", the rest as written. */
export function instanceLabel(kind: InstanceKind, instance: string): string {
  if (instance === "total") return t("dashboards.watches.total");
  if (kind === "cpu" && /^\d+$/.test(instance)) return t("dashboards.watches.core", { n: instance });
  return instance;
}

/** The total first, then in natural order: core 2 before core 10. */
export function sortInstances(instances: readonly string[]): string[] {
  return [...new Set(instances)].sort((a, b) =>
    a === "total" ? -1 : b === "total" ? 1 : a.localeCompare(b, undefined, { numeric: true }),
  );
}

/**
 * Whether the Watches field is worth showing: the metric has several
 * instances to pick from, or the panel already watches one.
 */
export function showsInstanceField(instances: readonly string[] | null, current: string | undefined): boolean {
  return current !== undefined || (instances !== null && new Set(instances).size > 1);
}
