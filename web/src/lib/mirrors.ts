// Mirror display helpers without React (ADR-0030).

import { formatMinute } from "@/components/ui/time";
import { t } from "@/i18n";
import { activeLocale } from "@/i18n/locale";

import type { Mirror, MirrorRunSummary } from "./api";
import { formatHourMinute } from "./clock";

/** `https://deb.debian.org/debian/` reads `deb.debian.org/debian`. */
export function upstreamText(url: string): string {
  return url.replace(/^https?:\/\//, "").replace(/\/+$/, "");
}

/** What retention keeps (ADR-0074), for the Linux mirrors pages. */
export function retentionText(keep: number): string {
  return t("mirrors.retention", { keep });
}

/** "every 12 h", "every 15 min"; null is manual syncs only. */
export function intervalText(seconds: number | null): string {
  if (seconds === null) return t("mirrors.manualOnly");
  for (const [size, unit] of [
    [86_400, "day"],
    [3_600, "hour"],
    [60, "minute"],
  ] as const) {
    if (seconds >= size && seconds % size === 0) {
      return t("mirrors.every", { amount: `${seconds / size} ${t(`format.unit.${unit}`)}` });
    }
  }
  return t("mirrors.every", { amount: `${Math.round(seconds / 60)} ${t("format.unit.minute")}` });
}

/**
 * "apt · deb.debian.org/debian · main contrib · amd64 arm64"; with
 * `distribution`, the suite follows the upstream as on the detail page.
 */
export function describeMirror(mirror: Mirror, { distribution = false } = {}): string {
  return [
    mirror.family,
    upstreamText(mirror.upstream_url),
    distribution && mirror.distribution,
    mirror.components.join(" "),
    mirror.architectures.length > 0 ? mirror.architectures.join(" ") : t("mirrors.allArchitectures"),
  ]
    .filter(Boolean)
    .join(" · ");
}

/**
 * When the scheduler starts the next sync: the interval after the last
 * sync started (`store::due`). Null without an interval, while a run is
 * going, or when the last sync is unknown (`lastSync` undefined); `now` or
 * earlier means at the next poll.
 */
export function nextSync(
  mirror: Pick<Mirror, "sync_interval_s">,
  lastSync: Pick<MirrorRunSummary, "started_at"> | null | undefined,
  running: boolean,
): Date | null {
  if (mirror.sync_interval_s === null || running || lastSync === undefined) return null;
  if (lastSync === null) return new Date(0);
  return new Date(new Date(lastSync.started_at).getTime() + mirror.sync_interval_s * 1000);
}

const pad = (n: number) => String(n).padStart(2, "0");

/** "20:30" today, "23 Oct 02:00" another day ("23 oct. 02:00" in French), in local time. */
export function shortTime(date: Date, now: Date): string {
  const time = formatHourMinute(date);
  if (date.toDateString() === now.toDateString()) return time;
  // American English abbreviates every month to three letters; British English says "Sept".
  const locale = activeLocale() === "en" ? "en-US" : activeLocale();
  const month = date.toLocaleString(locale, { month: "short" });
  return `${t("format.shortDate", { day: String(date.getDate()), month })} ${time}`;
}

/** "22 Oct 2026 08:00", local. */
export function minuteText(iso: string): string {
  return formatMinute(new Date(iso));
}

/** "42 s", "4 min 12 s", "9 min 02 s", "1 h 05 min". */
export function durationText(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  const [sec, min, hour] = [t("format.unit.second"), t("format.unit.minute"), t("format.unit.hour")];
  if (s < 60) return `${s} ${sec}`;
  if (s < 3600) return `${Math.floor(s / 60)} ${min} ${pad(s % 60)} ${sec}`;
  return `${Math.floor(s / 3600)} ${hour} ${pad(Math.floor((s % 3600) / 60))} ${min}`;
}

/** What Sync now does to `mirror`, as a tooltip: a snapshot follows unless the mirror publishes them by hand. */
export function syncHint(mirror: Pick<Mirror, "auto_snapshot">): string {
  return mirror.auto_snapshot ? t("mirrors.syncNow.hint") : t("mirrors.syncNow.hintManual");
}

/** The catalog's repositories of a distribution: its ID, then one of these suffixes (`mirror/catalog.rs`). */
const ROLES = [
  ["", "main"],
  ["-security", "security"],
  ["-updates", "updates"],
  ["-baseos", "baseos"],
  ["-appstream", "appstream"],
] as const;

export type MirrorRole = (typeof ROLES)[number][1];

/** `debian-13-security` is the security repository of `debian-13`; a name without a known suffix is a main one. */
export function mirrorRole(name: string): { distribution: string; role: MirrorRole } {
  for (const [suffix, role] of ROLES) {
    if (suffix && name.endsWith(suffix) && name.length > suffix.length) {
      return { distribution: name.slice(0, -suffix.length), role };
    }
  }
  return { distribution: name, role: "main" };
}

/** The mirrors of one distribution, as the Linux mirrors page shows them together. */
export interface MirrorGroup<M extends Mirror = Mirror> {
  /** The catalog's distribution ID, or the mirror's name outside the catalog. */
  id: string;
  /** "Debian 13" */
  title: string;
  /** "trixie", when the catalog's name has one. */
  codename: string | null;
  mirrors: M[];
}

/**
 * Mirrors by distribution, named after `catalog` ("Debian 13 (trixie)")
 * when it knows them, main repository first in each.
 */
export function groupMirrors<M extends Mirror>(
  mirrors: readonly M[],
  catalog: readonly { id: string; name: string }[] = [],
): MirrorGroup<M>[] {
  const groups = new Map<string, MirrorGroup<M>>();
  for (const mirror of mirrors) {
    const { distribution } = mirrorRole(mirror.name);
    let group = groups.get(distribution);
    if (!group) {
      const name = catalog.find((d) => d.id === distribution)?.name;
      const parts = name?.match(/^(.*) \((.*)\)$/);
      group = { id: distribution, title: parts?.[1] ?? name ?? distribution, codename: parts?.[2] ?? null, mirrors: [] };
      groups.set(distribution, group);
    }
    group.mirrors.push(mirror);
  }
  const rank = (m: Mirror) => ROLES.findIndex(([, role]) => role === mirrorRole(m.name).role);
  for (const group of groups.values()) group.mirrors.sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
  return [...groups.values()];
}

/** "apt · amd64 · main non-free-firmware": what a group's mirrors copy. */
export function describeGroup(mirrors: readonly Mirror[]): string {
  const union = (pick: (m: Mirror) => string[]) => [...new Set(mirrors.flatMap(pick))];
  const families = union((m) => [m.family]);
  // One mirror copying every architecture makes the group copy them all.
  const architectures = mirrors.some((m) => m.architectures.length === 0) ? [] : union((m) => m.architectures);
  return [
    families.join(" "),
    architectures.length > 0 ? architectures.join(" ") : t("mirrors.allArchitectures"),
    union((m) => m.components).join(" "),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** When a snapshot with the default name (`20261023T090000Z`, UTC) was made; null for any other name. */
export function snapshotTime(name: string): Date | null {
  const parts = name.match(/^(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})Z$/);
  if (!parts) return null;
  const [, y, mo, d, h, mi, s] = parts.map(Number) as [number, number, number, number, number, number, number];
  const date = new Date(Date.UTC(y, mo - 1, d, h, mi, s));
  return Number.isNaN(date.getTime()) ? null : date;
}
