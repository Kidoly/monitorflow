/**
 * Moving from another monitoring tool (ADR-0146): what the preview's items
 * say in words, how they group, and which are left out once some are
 * unticked.
 */

import { formatMinute } from "@/components/ui/time";
import { type MessageKey, t } from "@/i18n";

import { checkTitle, shapeOf } from "./alerts";
import { checkName, describeRule } from "./maintenance";
import { formatTarget } from "./reports";
import { describeRule as describeAlertRule } from "./rules";
import type {
  EffectiveSensor,
  ImportItem,
  ImportList,
  ImportNote,
  ImportResult,
  SilencedCheck,
} from "./api";
import { formatDateTime } from "./format";

/** The lists of the preview, in the order shown. */
export const LISTS: readonly ImportList[] = [
  "exact",
  "approximated",
  "not_movable",
];

/** Kinds of item, in the order shown within a list. */
export const KINDS = [
  "server",
  "check",
  "threshold",
  "silence",
  "window",
  "network_scan",
  "channel",
  "service",
  "dependency",
  "tag",
  "builtin",
  "other",
] as const;

/** What a result counts, in the order said: what it made, then the tags it put on servers. */
const COUNTED: readonly string[] = [...KINDS, "tagged"];

/** `t` for a key built at run time; the key itself when the catalog has none. */
const lookup = t as (key: string, values?: Record<string, string>) => string;

/** The server's "2026-11-20 08:00 UTC" as a local date and time; any other value as it is. */
function readableTime(value: string): string {
  const match = /^(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2}) UTC$/.exec(value);
  return match ? formatMinute(new Date(`${match[1]}T${match[2]}:00Z`)) : value;
}

/** A note in the active language: the catalog's words, or the server's English for a code it does not know. */
export function noteText(note: ImportNote): string {
  const key = `imports.note.${note.code}`;
  const args = Object.fromEntries(Object.entries(note.args ?? {}).map(([name, value]) => [name, readableTime(value)]));
  const text = lookup(key, args);
  return text === key ? note.text : text;
}

/** What an item was in the source ("Trigger"), or the source's own word. */
export function originKind(kind: string): string {
  const key = `imports.origin.${kind}`;
  const text = lookup(key);
  return text === key ? kind : text;
}

/** The checks an import creates, as the sensors that name their alerts, by server. */
function sensorsByServer(items: ImportItem[]): Map<string, EffectiveSensor[]> {
  const byServer = new Map<string, EffectiveSensor[]>();
  for (const { create } of items) {
    if (create?.object !== "check") continue;
    const sensor = {
      origin: "server",
      entry_id: null,
      kind: create.kind,
      name: create.name,
      instance: "",
      interval_ms: create.interval_ms,
      timeout_ms: null,
      params: create.params,
    } as EffectiveSensor;
    const server = create.server.toLowerCase();
    const known = byServer.get(server);
    if (known) known.push(sensor);
    else byServer.set(server, [sensor]);
  }
  return byServer;
}

/**
 * The titles of `items`, each made once, when first asked: an import can
 * have tens of thousands.
 */
export function itemTitles(items: ImportItem[]): (item: ImportItem) => string {
  let sensors: Map<string, EffectiveSensor[]> | null = null;
  const titles = new Map<string, string>();
  return (item) => {
    let title = titles.get(item.id);
    if (title === undefined) {
      const create = item.create;
      const own =
        create?.object === "threshold"
          ? (sensors ??= sensorsByServer(items)).get(create.server.toLowerCase())
          : undefined;
      title = itemTitle(item, own ?? []);
      titles.set(item.id, title);
    }
    return title;
  };
}

/** One line saying what an item is, or creates; `sensors` are the checks the import creates on its server. */
function itemTitle(item: ImportItem, sensors: EffectiveSensor[]): string {
  const create = item.create;
  if (!create) return item.origin.name;
  switch (create.object) {
    case "server":
      return create.hostname;
    case "device":
      return t("devices.importTitle", { name: create.hostname, address: create.address });
    case "check":
      return checkTitle({
        origin: "server",
        entry_id: null,
        kind: create.kind,
        name: create.name,
        instance: "",
        interval_ms: create.interval_ms,
        timeout_ms: null,
        params: create.params,
      } as EffectiveSensor);
    case "threshold": {
      const rule = {
        origin: "server",
        threshold_id: null,
        metric: create.metric,
        instance: create.instance,
        enabled: true,
        comparison: create.comparison,
        warning: create.warning,
        critical: create.critical,
        duration_s: create.duration_s,
        hysteresis: create.hysteresis,
        kind: create.kind,
        function: create.function,
        window_s: create.window_s,
        offset_s: create.offset_s,
        target: create.target,
        conditions: create.conditions,
      } as const;
      return describeAlertRule(
        shapeOf(sensors, create.metric, create.instance),
        rule,
      );
    }
    case "silence":
      return create.checks?.length
        ? t("imports.item.silenceChecks", {
            from: formatDateTime(create.starts_at),
            to: formatDateTime(create.ends_at),
            checks: create.checks.map(checkName).join(", "),
            reason: create.reason,
          })
        : t("imports.item.silence", {
            from: formatDateTime(create.starts_at),
            to: formatDateTime(create.ends_at),
            reason: create.reason,
          });
    case "window": {
      const rule = describeRule(create);
      return create.checks?.length
        ? t("imports.item.windowChecks", { rule, checks: create.checks.map(checkName).join(", "), reason: create.reason })
        : t("imports.item.window", { rule, reason: create.reason });
    }
    case "network_scan": {
      const every = t(`discovery.every.${create.every ?? "none"}`);
      return t("imports.item.networkScan", {
        name: create.name,
        addresses: t("imports.item.addresses", { count: create.addresses }),
        every: every.charAt(0).toLocaleLowerCase() + every.slice(1),
        probe: create.probe === "central" ? t("discovery.view.central") : create.probe,
      });
    }
    case "service": {
      const members = create.members.map((m) => (m.check ? `${m.server} ${checkName(m.check)}` : m.server)).join(", ");
      const rule = create.at_least
        ? t("imports.item.serviceAtLeast", { count: create.at_least, members })
        : t("imports.item.serviceAll", { members });
      return create.target === null ? t("imports.item.service", { name: create.name, rule }) : t("imports.item.serviceTarget", { name: create.name, rule, target: formatTarget(create.target) });
    }
    case "dependency": {
      const end = (name: string, check?: SilencedCheck) =>
        check ? t("dependencies.end.check", { check: checkName(check), name }) : name;
      return t("imports.item.dependency", {
        child: end(item.hosts[0] ?? create.server, create.check),
        parent: end(item.hosts[1] ?? create.parent, create.parent_check),
      });
    }
    case "tag":
      return create.name;
    case "channel": {
      const settings = create.settings;
      const to = Array.isArray(settings.to) ? settings.to.join(", ") : "";
      const target = String(to || settings.url || settings.name || "");
      return t("imports.item.channel", {
        kind: channelKind(create.kind),
        target,
      });
    }
  }
}

/** "Email", "Webhook", "Slack": a channel's kind in words. */
export function channelKind(kind: string): string {
  switch (kind) {
    case "email":
      return t("imports.channel.email");
    case "webhook":
      return t("imports.channel.webhook");
    case "slack":
      return "Slack";
    case "teams":
      return "Teams";
    case "discord":
      return "Discord";
    default:
      return kind;
  }
}

/** Whether a person can tick or untick the item: it would create something. */
export const tickable = (item: ImportItem): boolean =>
  item.create !== undefined && !item.present && item.list !== "not_movable";

/**
 * The items left out: those unticked, and those that need one left out,
 * as the server decides. Items come in the order they are created, so one
 * pass sees each need before what needs it.
 */
export function leftOut(
  items: ImportItem[],
  unticked: ReadonlySet<string>,
): Set<string> {
  const out = new Set<string>();
  for (const item of items) {
    if (unticked.has(item.id) || item.needs.some((need) => out.has(need)))
      out.add(item.id);
  }
  return out;
}

/** How many items a confirmation creates once `out` is left out. */
export function toCreate(
  items: ImportItem[],
  out: ReadonlySet<string>,
): number {
  return items.filter((item) => tickable(item) && !out.has(item.id)).length;
}

/** The items of `list`, grouped by kind in the order shown. */
export function grouped(
  items: ImportItem[],
  list: ImportList,
): { kind: string; items: ImportItem[] }[] {
  const byKind = new Map<string, ImportItem[]>(KINDS.map((kind) => [kind, []]));
  for (const item of items) {
    if (item.list !== list) continue;
    const group = byKind.get(item.kind);
    if (group) group.push(item);
    else byKind.set(item.kind, [item]);
  }
  return [...byKind]
    .map(([kind, group]) => ({ kind, items: group }))
    .filter((group) => group.items.length > 0);
}

/**
 * Finds the items whose title, name in the source, setting or servers have
 * every word of a query, in any case. What it reads of the items is put
 * together once, at the first query.
 */
export function itemSearch(
  items: ImportItem[],
  titleOf: (item: ImportItem) => string,
): (query: string) => ImportItem[] {
  let texts: string[] | null = null;
  return (query) => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    if (words.length === 0) return items;
    const read = (texts ??= items.map((item) =>
      [titleOf(item), item.origin.name, item.origin.detail ?? "", ...item.hosts]
        .join("\n")
        .toLowerCase(),
    ));
    return items.filter((_, i) => words.every((word) => read[i]!.includes(word)));
  };
}

/** A group's heading: "Servers", "Checks", … */
export function kindHeading(kind: string): string {
  const key = `imports.kind.${kind}`;
  const text = lookup(key);
  return text === key ? kind : text;
}

/** "2 servers, 5 checks": what a result created or removed. */
export function countsText(counts: Record<string, number>): string {
  const parts = COUNTED.flatMap((kind) => {
    const count = counts[kind] ?? 0;
    if (count === 0) return [];
    const key = `imports.count.${kind}` as MessageKey;
    return [
      (t as (key: string, values: { count: number }) => string)(key, { count }),
    ];
  });
  return parts.length > 0 ? parts.join(", ") : t("imports.count.nothing");
}

/** Whether the result created anything. */
export const createdAnything = (result: ImportResult): boolean =>
  Object.values(result.created).some((n) => n > 0);
