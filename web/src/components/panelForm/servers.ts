import { t } from "@/i18n";
import type { PanelServers, Server, ServerTag, Within } from "@/lib/api";
import { MAX_NAMED_SERVERS, placesOf } from "@/lib/dashboards";

/** How a panel picks its servers: the kinds the API knows. */
export type ServersChoice = PanelServers["kind"];

/** Why the chosen servers cannot make a panel: none chosen, or more than the API takes. */
export type ServersProblem = "none" | "tooMany";

/** What stops these servers from making a panel, or null when nothing does. */
export function serversProblem(servers: PanelServers): ServersProblem | null {
  if (servers.kind !== "list") return null;
  if (servers.ids.length === 0) return "none";
  return servers.ids.length > MAX_NAMED_SERVERS ? "tooMany" : null;
}

/** The tags the dashboard's servers carry, by name (ADR-0240). */
export function tagsOf(servers: readonly Server[]): ServerTag[] {
  return [...new Map(servers.flatMap((s) => s.tags ?? []).map((g) => [g.id, g])).values()].sort((a, b) => a.name.localeCompare(b.name));
}

/**
 * The kinds offered: every server, one site when the dashboard spans
 * several, one customer when it spans several customers, a tag its
 * servers carry, chosen servers.
 */
export function serverChoices(servers: Server[], within: Within, multiCustomer: boolean): ServersChoice[] {
  const places = placesOf(servers);
  return [
    "all",
    ...(within.kind !== "site" && places.sites.length > 1 ? (["site"] as const) : []),
    ...(multiCustomer && within.kind === "all" && places.customers.length > 1 ? (["customer"] as const) : []),
    ...(tagsOf(servers).length > 0 ? (["tag"] as const) : []),
    "list",
  ];
}

/** The error shown by the list, naming the wider choices offered for more servers. */
export function serversMessage(problem: ServersProblem, choices: readonly ServersChoice[]): string {
  if (problem === "none") return t("dashboards.form.chooseOne");
  if (choices.includes("customer")) return t("dashboards.form.atMostPlaces", { max: MAX_NAMED_SERVERS });
  if (choices.includes("site")) return t("dashboards.form.atMostSite", { max: MAX_NAMED_SERVERS });
  return t("dashboards.form.atMost", { max: MAX_NAMED_SERVERS });
}

/**
 * The chosen ids after adding every match not chosen yet, in the list's
 * order, stopping at the limit; `leftOut` counts the matches that did not fit.
 */
export function addMatches(chosen: readonly string[], matches: readonly Server[], max = MAX_NAMED_SERVERS): { ids: string[]; leftOut: number } {
  const taken = new Set(chosen);
  const fresh = matches.map((s) => s.id).filter((id) => !taken.has(id));
  const room = Math.max(0, max - chosen.length);
  return { ids: [...chosen, ...fresh.slice(0, room)], leftOut: Math.max(0, fresh.length - room) };
}

/** Servers whose host name holds the search, ignoring case. */
export function matchServers(servers: readonly Server[], search: string): Server[] {
  const wanted = search.trim().toLowerCase();
  return servers.filter((s) => s.hostname.toLowerCase().includes(wanted));
}
