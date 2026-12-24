import { t } from "@/i18n";
import { activeLocale } from "@/i18n/locale";
import { formatDuration } from "@/components/ui/time";
import type { Tone } from "@/components/ui/tone";

import type { WazuhConnection, WazuhReason, WazuhServer, WazuhState } from "./api";

/** How to set Wazuh up, commands included. */
export const wazuhGuide = (): string =>
  `https://github.com/Kidoly/monitorflow/blob/main/docs/guides/${activeLocale() === "fr" ? "fr/" : ""}wazuh.md`;

/** How often the central server reads Wazuh. */
export const WAZUH_READ_MS = 120_000;

const TONES: Record<WazuhState, Tone> = {
  connected: "ok",
  disconnected: "bad",
  never_connected: "bad",
  missing: "warn",
  ambiguous: "info",
  to_confirm: "info",
  excluded: "neutral",
};

export const stateTone = (state: WazuhState): Tone => TONES[state];

const REASONS: readonly WazuhReason[] = ["connect", "timeout", "certificate", "login", "permission", "no_agents", "answer", "secret"];

/** Why Wazuh could not be read, in the page's language; the server's sentence is English. */
export function reasonText(reason: string | null): string {
  const known = REASONS.find((r) => r === reason);
  return known ? t(`wazuh.reason.${known}`) : t("wazuh.reason.unknown");
}

/** The quick filters of the servers: states that ask for the same work are together. */
export const WAZUH_FILTERS = ["disconnected", "missing", "confirm", "connected", "excluded"] as const;
export type WazuhFilter = (typeof WAZUH_FILTERS)[number];

const FILTER_OF: Record<WazuhState, WazuhFilter> = {
  disconnected: "disconnected",
  never_connected: "disconnected",
  missing: "missing",
  ambiguous: "confirm",
  to_confirm: "confirm",
  connected: "connected",
  excluded: "excluded",
};

export const filterOf = (server: Pick<WazuhServer, "state">): WazuhFilter => FILTER_OF[server.state];

/** What needs a look first: lost agents, then uncovered servers, then the worst of what Wazuh sees. */
export function worstFirst(a: WazuhServer, b: WazuhServer): number {
  const rank = (s: WazuhServer) => WAZUH_FILTERS.indexOf(filterOf(s));
  const serious = (s: WazuhServer) => (s.alerts?.critical ?? 0) * 1e6 + (s.vulnerabilities?.critical ?? 0) * 1e3 + (s.vulnerabilities?.high ?? 0);
  return rank(a) - rank(b) || serious(b) - serious(a) || a.hostname.localeCompare(b.hostname);
}

/** How long ago `at` was: "12 min". */
export const timeSince = (at: string, now: Date): string => formatDuration((now.getTime() - new Date(at).getTime()) / 1000);

export interface WazuhStatus {
  text: string;
  tone: Tone;
}

/** What the integration's card says; undefined when not set up. */
export function wazuhStatus(connection: WazuhConnection | null | undefined): WazuhStatus | undefined {
  if (!connection) return undefined;
  if (!connection.enabled) return { text: t("wazuh.status.off"), tone: "neutral" };
  if (connection.api.failing_since || connection.api.password_error) return { text: t("wazuh.status.failing"), tone: "bad" };
  if (connection.indexer?.failing_since || connection.indexer?.password_error) return { text: t("wazuh.status.partial"), tone: "warn" };
  if (connection.api.last_success_at) return { text: t("wazuh.status.connected"), tone: "ok" };
  return { text: t("wazuh.status.waiting"), tone: "info" };
}

/**
 * The server words an incident's reason in English. Those about Wazuh are
 * few and fixed, so they are worded again in the page's language; another
 * sentence comes back as it is.
 */
export function wazuhReason(sentence: string): string {
  if (sentence === "The Wazuh agent is disconnected while the server runs") return t("wazuh.incident.agentOpen");
  if (sentence === "The Wazuh agent was disconnected while the server ran") return t("wazuh.incident.agentClosed");
  const open = /^(\d+) serious Wazuh alerts? in the last hour$/.exec(sentence);
  if (open) return t("wazuh.incident.alertsOpen", { count: Number(open[1]) });
  const closed = /^Peaked at (\d+) serious Wazuh alerts? in an hour$/.exec(sentence);
  if (closed) return t("wazuh.incident.alertsClosed", { count: Number(closed[1]) });
  return sentence;
}
