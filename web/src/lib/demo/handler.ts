// The static demo's API (docs/demo.md): `request` in api.ts hands every call
// here when the build sets NEXT_PUBLIC_MONITORFLOW_DEMO=1. Reads answer from
// the made-up data; writes are refused with `demoRefusal`, which pages show
// like any other API error. A read the demo does not know answers 404, which
// pages show as an error rather than crashing on a wrong shape.

import {
  type CampaignWindow,
  ApiError,
  demoRefusal,
  type AgentInstall,
  type CreatedInstallKey,
  type ImportSource,
  type InstallKey,
  type InstallKeyRequest,
  type AutoUpdatePeerList,
  type AutoUpdateStatus,
  type AutoUpdateVersionPeerList,
  type BackupsView,
  type CertificateAuthorityView,
  type DashboardData,
  type Dependency,
  type DependencyEnd,
  type DependencyPage,
  type EffectiveThreshold,
  type IncidentList,
  type NetworkScanPreviewRequest,
  type Panel,
  type PanelData,
  type Preferences,
  type PublicAddress,
  type RepositoryKeyLookup,
  type RemoteAccessSettings,
  type RequestOptions,
  type Server,
  type ServerDetail,
  type ServerState,
  type ServerSettings,
  type ServerUpdateView,
  type Site,
  type SourcesStatus,
  type Within,
} from "../api";

import {
  API_KEYS,
  APPROVAL,
  AUDIT,
  CAMPAIGNS,
  CHANNELS,
  DASHBOARD,
  INCIDENTS,
  INTEGRATIONS,
  MAINTENANCE_WINDOWS,
  MIRRORS,
  MIRROR_CATALOG,
  REMEDIATIONS,
  SILENCES,
  SOFTWARE,
  campaignRow,
  commandsOf,
  fakeHash,
  followUp,
  incidentRow,
  logsOf,
  mirrorDetail,
  onCallSchedule,
  reportSchedule,
  inventoryOf,
  packagesOf,
} from "./data";
import {
  AGENT_VERSION,
  CUSTOMER,
  PREVIOUS_AGENT_VERSION,
  DEMO_USER,
  type DemoServer,
  IDENTITY_PROVIDER,
  RELAY,
  SERVERS,
  SERVER_VERSION,
  SITES,
  USERS,
  isWindows,
  serverRow,
  summary,
} from "./fleet";
import { REPOSITORIES, TEMPLATES, readKey } from "./repositories";
import { SCANS, networksOf, previewOf, probesOf, scanResults } from "./scans";
import { RULES, RULE_DETAILS, RUNS, RUN_DETAILS, SCRIPTS, SCRIPT_DETAILS } from "./scripts";
import { SNMP_LOOKUPS } from "./snmp";
import { baseKind } from "../dashboards";
import { ALL_METRICS, instancesOf, rangeSeries, sensorValues, sensorsOf, valueAt } from "./series";
import { presence } from "../serverState";
import { DAY, HOUR, ago, later } from "./time";
import { FILES_HOSTS, filesListing, filesPreview, filesRoots } from "./files";
import { processesList } from "./processes";
import { registryKey } from "./registry";
import { servicesList } from "./services";
import { repositoriesOf, siteRepositoriesOf } from "./serverRepositories";
import { wazuhAgents, wazuhAlerts, wazuhConnection, wazuhServer, wazuhServers, wazuhVulnerabilities } from "./wazuh";

/** Writes that only read, answered like a GET. */
const READ_POSTS = new Set([
  "/api/dashboard-data",
  "/api/display/data",
  "/api/settings/ai/models",
  "/api/network-scans/preview",
  "/api/repositories/key",
  "/api/campaigns/next-window",
  "/api/acknowledge-link",
]);

/**
 * The campaign form's next window, roughly: the next day a weekly window opens, at its start
 * in the browser's time zone, or a one-off window still to come. The server follows each
 * window's own time zone and rule (ADR-0199).
 */
function demoNextWindow(body: unknown): { next_window: { starts_at: string; ends_at: string } | null } {
  const windows = (body as { windows?: CampaignWindow[] } | undefined)?.windows ?? [];
  const now = new Date();
  const found: { starts_at: string; ends_at: string }[] = [];
  for (const w of windows) {
    if (w.kind === "once") {
      if (new Date(w.ends_at) > now) found.push({ starts_at: w.starts_at, ends_at: w.ends_at });
      continue;
    }
    const [h, m] = w.start.split(":").map(Number);
    const [eh, em] = w.end.split(":").map(Number);
    for (let day = 0; day < 31; day++) {
      const start = new Date(now.getFullYear(), now.getMonth(), now.getDate() + day, h, m);
      const iso = ((start.getDay() + 6) % 7) + 1;
      const opens = w.kind === "weekly" ? w.weekdays.includes(iso) : w.month_day ? start.getDate() === w.month_day : iso === w.weekday;
      const end = new Date(start.getFullYear(), start.getMonth(), start.getDate() + (eh! * 60 + em! <= h! * 60 + m! ? 1 : 0), eh, em);
      if (opens && end > now) {
        found.push({ starts_at: start.toISOString(), ends_at: end.toISOString() });
        break;
      }
    }
  }
  found.sort((a, b) => a.starts_at.localeCompare(b.starts_at));
  return { next_window: found[0] ?? null };
}

/** The person's preferences, kept for the tab's life so the theme and language switch. */
let preferences: Preferences = {};

class NotFound extends Error {}

const found = <T>(value: T | undefined): T => {
  if (value === undefined) throw new NotFound();
  return value;
};

const server = (id: string): DemoServer => found(SERVERS.find((s) => s.id === id));

/** The API row with a fresh heartbeat while online, so "last seen" stays a few seconds ago. */
const live = (s: DemoServer) => {
  const row = serverRow(s);
  return s.status === "online" ? { ...row, last_heartbeat: new Date().toISOString() } : row;
};
const site = (id: string): Site => found(SITES.find((s) => s.id === id));

/** Answers `path` as the API would, or throws an `ApiError`. */
export async function demoRequest<T>(path: string, options: RequestOptions = {}): Promise<T> {
  const method = options.method ?? "GET";
  // A short wait, so pages show their loading state as they would.
  await new Promise((resolve) => setTimeout(resolve, 60));
  if (options.signal?.aborted) throw new DOMException("The request was aborted.", "AbortError");

  const url = new URL(path, "http://demo.invalid");
  if (method === "PUT" && url.pathname === "/api/me/preferences") {
    preferences = (options.body as Preferences | undefined) ?? {};
    return structuredClone(preferences) as T;
  }
  // A made-up install command, so Add servers shows one; nothing is kept.
  if (method === "POST" && url.pathname === "/api/install-keys") {
    return demoInstallKey(options.body as InstallKeyRequest) as T;
  }
  if (method !== "GET" && !READ_POSTS.has(url.pathname)) {
    throw demoRefusal();
  }
  try {
    const answer = route(url, options.body);
    return (answer === undefined ? undefined : structuredClone(answer)) as T;
  } catch (e) {
    if (e instanceof NotFound) throw new ApiError(404, "not found");
    throw e;
  }
}

type Params = URLSearchParams;
type Handler = (match: string[], query: Params, body: unknown) => unknown;

const ROUTES: [RegExp, Handler][] = [
  [/^\/api\/health$/, () => ({ status: "ok" })],
  [/^\/api\/setup$/, () => ({ pending: false })],
  [/^\/api\/auth\/me$/, () => DEMO_USER],
  [/^\/api\/auth\/providers$/, () => ({ providers: [] })],
  [/^\/api\/identity-providers$/, () => ({
    providers: [IDENTITY_PROVIDER],
    redirect_uri: "https://monitor.example.com/api/auth/oidc/callback",
    local_administrators: 1,
  })],
  [/^\/api\/me\/preferences$/, () => preferences],
  // The phone pages (ADR-0186): no phone yet; adding one is a write the demo refuses.
  [/^\/api\/me\/phones$/, () => ({ phones: [], push_key: "BA", session_days: 90, idle_days: 30 })],

  // Fleet
  [/^\/api\/servers$/, (_, q) => {
    const siteId = q.get("site_id");
    const servers = SERVERS.filter((s) => !siteId || s.site_id === siteId).map(live);
    return { servers, next_cursor: null };
  }],
  [/^\/api\/servers\/summary$/, (_, q) => {
    const siteId = q.get("site_id");
    return summary(SERVERS.filter((s) => !siteId || s.site_id === siteId));
  }],
  [/^\/api\/servers\/([^/]+)$/, ([id]) => serverDetail(server(id!))],
  [/^\/api\/servers\/([^/]+)\/sensor-values$/, ([id]) => {
    const now = Date.now() / 1000;
    const end = Math.floor(now / 60) * 60;
    return { start: end - 3600, end, step: 60, sensors: sensorValues(server(id!), now) };
  }],
  [/^\/api\/servers\/([^/]+)\/sensors$/, ([id]) => {
    const s = server(id!);
    return {
      server_id: s.id, site_id: s.site_id, revision: 12, applied_revision: 12, applied_at: ago(6 * DAY), in_sync: true,
      sensors: sensorsOf(s), check_interval_ms: 60_000, check_interval_origin: "default",
    };
  }],
  [/^\/api\/servers\/([^/]+)\/packages$/, ([id]) => {
    const s = server(id!);
    return { reboot_required: false, reported_at: ago(2 * HOUR), packages: packagesOf(s), next_cursor: null };
  }],
  [/^\/api\/servers\/([^/]+)\/inventory$/, ([id]) => inventoryOf(server(id!))],
  // Files (ADR-0198): read only, as everything here.
  [/^\/api\/servers\/([^/]+)\/files\/roots$/, ([id]) => filesRoots(server(id!).hostname)],
  [/^\/api\/servers\/([^/]+)\/files$/, ([id], q) => filesListing(server(id!).hostname, q.get("path") ?? "/")],
  [/^\/api\/servers\/([^/]+)\/files\/preview$/, (_, q) => filesPreview(q.get("path") ?? "")],
  // Processes (ADR-0241): listed; ending one is refused like every write.
  [/^\/api\/servers\/([^/]+)\/processes$/, ([id]) => processesList(server(id!).hostname)],
  // Services (ADR-0241): listed; every action is refused like every write.
  [/^\/api\/servers\/([^/]+)\/services$/, ([id]) => servicesList(server(id!).hostname)],
  // Registry (ADR-0241): files-01's made-up keys; every change is refused like every write.
  [/^\/api\/servers\/([^/]+)\/registry$/, (_, q) => found(registryKey(q.get("key") ?? "") ?? undefined)],
  [/^\/api\/servers\/([^/]+)\/remote-sessions$/, () => []],
  [/^\/api\/servers\/([^/]+)\/inventory\/changes$/, () => ({ changes: [], next_cursor: null })],
  [/^\/api\/inventory$/, () => ({ hits: [], truncated: false })],
  [/^\/api\/servers\/([^/]+)\/third-party$/, () => ({ reported: false, managers: [], packages: [], next_cursor: null })],
  [/^\/api\/servers\/([^/]+)\/update-exclusions$/, () => ({ exclusions: [], site_exclusions: [] })],
  [/^\/api\/sites\/([^/]+)\/update-exclusions$/, () => ({ exclusions: [] })],
  [/^\/api\/servers\/([^/]+)\/repositories$/, ([id]) => repositoriesOf(server(id!))],
  [/^\/api\/sites\/([^/]+)\/repositories$/, ([id]) => siteRepositoriesOf(site(id!).id)],
  [/^\/api\/servers\/([^/]+)\/proxmox$/, ([id]) => ({
    server_id: server(id!).id, mapping: null, snapshots: { available: false, reason: "disabled" }, clusters: [], candidates: [],
  })],
  [/^\/api\/servers\/([^/]+)\/proxmox\/guests$/, () => ({ guests: [] })],
  [/^\/api\/servers\/([^/]+)\/thresholds\/effective$/, ([id]) => {
    const s = server(id!);
    // A rule changed since an incident opened is the server's own, as the incident's page says (web-03's lowered warning).
    const own: EffectiveThreshold[] = INCIDENTS.filter((i) => i.server_id === s.id && i.state === "open" && i.threshold_now?.warning !== i.threshold.warning).map((i, n) => ({
      ...i.threshold_now!,
      origin: "server",
      threshold_id: `00000000-0000-4000-8027-${(n + 1).toString(16).padStart(12, "0")}`,
      instance: i.instance || null,
      enabled: true,
    }));
    return { server_id: s.id, site_id: s.site_id, revision: 4, thresholds: [...own, ...THRESHOLDS, ...(s.containers.length ? [DOCKER_RUNNING] : [])] };
  }],
  [/^\/api\/sites\/([^/]+)\/thresholds\/effective$/, ([id]) => ({ site_id: site(id!).id, thresholds: THRESHOLDS })],
  [/^\/api\/sites\/([^/]+)\/sensors$/, ([id]) => ({
    site_id: site(id!).id, sensors: sensorsOf(SERVERS.find((s) => s.site_id === id)!).slice(0, 4),
    check_interval_ms: 60_000, check_interval_origin: "default",
  })],
  [/^\/api\/(?:sites|servers)\/([^/]+)\/(?:thresholds|sensor_configs)$/, () => ({ entries: [] })],
  [/^\/api\/servers\/([^/]+)\/recommendations$/, ([id]) => ({
    reported_at: ago(HOUR),
    recommendations: server(id!).role === "db" && !isWindows(server(id!))
      ? [{
          key: "port:5432", title: "PostgreSQL listens on port 5432", evidence: ["postgres listens on 0.0.0.0:5432"],
          checks: [{
            kind: "port", params: { port: "5432" }, interval_ms: null,
            alerts: [{ metric: "up", comparison: "<", warning: null, critical: 1, duration_s: 60 }], asks: [],
          }],
          note: null, dismissed_by: null, dismissed_at: null,
        }]
      : [],
  })],
  [/^\/api\/servers\/([^/]+)\/rollback$/, ([id]) => ({
    server_id: server(id!).id,
    snapshots: isWindows(server(id!))
      ? { available: false, reason: "not_mapped", detail: "Windows servers take no local snapshot" }
      : { available: true, reason: null, method: "lvm", detail: "an LVM snapshot of every system volume, kept 3 days" },
    not_covered: [], local_snapshots: [], reported_at: ago(HOUR),
  })],
  [/^\/api\/sites\/([^/]+)\/discovery-interval$/, ([id]) => (site(id!), { interval_s: 300 })],
  [/^\/api\/servers\/([^/]+)\/discovery$/, ([id]) => ({
    interval_s: 300, takes_settings: !isWindows(server(id!)), scan: null,
  })],
  [/^\/api\/servers\/([^/]+)\/sources$/, ([id]) => sourcesOf(server(id!))],
  [/^\/api\/servers\/([^/]+)\/commands$/, ([id]) => ({ commands: commandsOf(server(id!)), next_cursor: null })],
  [/^\/api\/servers\/([^/]+)\/logs$/, ([id], q) => {
    const level = q.get("level");
    const text = q.get("q")?.toLowerCase();
    const unit = q.get("unit");
    const all = logsOf(server(id!));
    const lines = all.filter(
      (l) => (level !== "error" || (l.priority ?? 7) <= 3) && (!unit || l.unit === unit) && (!text || l.message.toLowerCase().includes(text)),
    );
    return { lines, more: false, units: [...new Set(all.map((l) => l.unit!))].sort() };
  }],
  [/^\/api\/sites$/, () => ({ sites: SITES })],
  [/^\/api\/sites\/([^/]+)\/sources$/, ([id]) => ({
    servers: SERVERS.filter((s) => s.site_id === site(id!).id).map((s) => ({ ...sourcesOf(s), id: s.id, hostname: s.hostname, os_family: s.os_family })),
  })],
  [/^\/api\/sites\/([^/]+)\/probes$/, ([id]) => ({ probes: probesOf(site(id!).id) })],
  [/^\/api\/sites\/([^/]+)\/networks$/, ([id]) => ({ networks: networksOf(site(id!).id) })],
  // Network scans (ADR-0154): one done, one running.
  [/^\/api\/network-scans$/, (_, q) => {
    const siteId = q.get("site_id");
    return { scans: SCANS.filter((s) => !siteId || s.site_id === siteId) };
  }],
  [/^\/api\/network-scans\/preview$/, (_, __, body) => previewOf(body as NetworkScanPreviewRequest)],
  [/^\/api\/network-scans\/([^/]+)$/, ([id]) => found(SCANS.find((s) => s.id === id))],
  [/^\/api\/network-scans\/([^/]+)\/results$/, ([id]) => found(scanResults(id!))],
  [/^\/api\/network-scans\/([^/]+)\/runs$/, ([id]) => {
    const results = found(scanResults(id!));
    return { runs: [results.current, results.run].filter(Boolean) };
  }],
  [/^\/api\/customers$/, () => ({ customers: [CUSTOMER] })],
  [/^\/api\/relays$/, () => ({ relays: [{ ...RELAY, last_heartbeat: new Date().toISOString() }], next_cursor: null })],
  [/^\/api\/relays\/([^/]+)$/, ([id]) => {
    if (id !== RELAY.id) throw new NotFound();
    return {
      ...RELAY,
      last_heartbeat: new Date().toISOString(),
      certificate: certificate(RELAY.id),
      servers: SERVERS.filter((s) => s.relay_id === RELAY.id).map((s) => ({ id: s.id, peer_id: s.peer_id, hostname: s.hostname, status: s.status })),
      updates: [],
    };
  }],
  // Dependencies (ADR-0152): the demo's are its relay's, automatic, and the web servers' ports
  // behind nginx, which MonitorFlow linked (ADR-0249).
  [/^\/api\/dependencies$/, () => ({ dependencies: SERVERS.flatMap(linkedChecks) })],
  [/^\/api\/servers\/([^/]+)\/dependencies$/, ([id]) => {
    const me = server(id!);
    const links = linkedChecks(me);
    return { ...noDependencies(), parents: [...(me.relay_id === RELAY.id ? [behindRelay(me)] : []), ...links], children: links };
  }],
  [/^\/api\/relays\/([^/]+)\/dependencies$/, ([id]) => {
    if (id !== RELAY.id) throw new NotFound();
    const behind = SERVERS.filter((s) => s.relay_id === RELAY.id);
    return { ...noDependencies(), children: behind.map(behindRelay), behind: behind.map(endOf) };
  }],
  [/^\/api\/maintenance-windows$/, (_, q) => {
    const site = q.get("site_id") ?? SERVERS.find((s) => s.id === q.get("server_id"))?.site_id;
    return { windows: MAINTENANCE_WINDOWS.filter((w) => !site || w.site_id === site) };
  }],
  // Availability (ADR-0155): the outages the uptime page shows, those of the period.
  [/^\/api\/availability$/, (_, q) => {
    const now = new Date();
    const from = q.get("from") ?? now.toISOString();
    const to = q.get("to") ?? now.toISOString();
    const counted = Math.max(0, (Date.parse(to) - Date.parse(from)) / 1000);
    const machines = SERVERS.map((s) => {
      const outage_list = outagesOf(s, now).filter((o) => o.start >= from && o.start < to);
      const down = outage_list.reduce((sum, o) => sum + o.seconds, 0);
      return {
        id: s.id, name: s.hostname, device: false, site_id: s.site_id, site_name: s.site_name, customer_id: s.customer_id, outage_list,
        numbers: {
          availability: counted ? Math.round((1 - down / counted) * 100_000) / 1000 : null, counted_seconds: counted, down_seconds: down,
          maintenance_seconds: 0, outages: outage_list.length, longest_seconds: Math.max(0, ...outage_list.map((o) => o.seconds)),
        },
      };
    });
    const total = (of: "outages" | "down_seconds") => machines.reduce((sum, m) => sum + m.numbers[of], 0);
    return {
      customer_id: null, customer_name: null, from, to, generated_at: now.toISOString(),
      summary: {
        services: 0, services_met: 0, services_missed: 0, machines: machines.length,
        outages: total("outages"), down_seconds: total("down_seconds"), maintenance_seconds: 0,
      },
      services: [], machines, checks: [], maintenance: [],
    };
  }],
  // Uptime (ADR-0180): the same servers, up most days, with a few outages.
  [/^\/api\/availability\/uptime$/, (_, q) => {
    const today = new Date();
    return {
      at: today.toISOString(), time_zone: q.get("time_zone") ?? "UTC",
      rows: SERVERS.map((s) => ({ kind: "server", id: s.id, name: s.hostname, check: null, site_name: s.site_name, ...uptimeOf(s.hostname, today) })),
    };
  }],
  [/^\/api\/report-schedules$/, () => ({ schedules: [reportSchedule()] })],
  [/^\/api\/business-services$/, () => ({ services: [] })],
  [/^\/api\/tags$/, () => ({ tags: [] })],
  [/^\/api\/silences$/, (_, q) => {
    const target = q.get("server_id") ?? q.get("relay_id") ?? q.get("site_id");
    return { silences: SILENCES.filter((s) => !target || s.target_id === target || s.site_id === target) };
  }],

  // Incidents
  [/^\/api\/incidents$/, (_, q) => incidents(q)],
  [/^\/api\/incidents\/([^/]+)$/, ([id]) => found(INCIDENTS.find((i) => i.id === id))],
  // What the link of a personal notification acknowledges: the open critical alerts nobody took.
  [/^\/api\/acknowledge-link$/, () => ({
    username: DEMO_USER.username,
    expires_at: later(24 * 60),
    used_at: null,
    incidents: INCIDENTS.filter((i) => i.state === "open" && i.severity === "critical").map((i) => ({
      id: i.id,
      text: `Critical: ${i.hostname} (${i.site_name}): ${i.reason}`,
      state: i.state,
      acknowledged_by: i.acknowledged_by,
      acknowledged_at: i.acknowledged_at,
    })),
  })],
  [/^\/api\/follow-up\/policies$/, () => followUp()],

  // AI remediation and its audit log
  [/^\/api\/remediation\/approvals$/, () => ({ approvals: [APPROVAL] })],
  [/^\/api\/remediation\/scripts$/, () => ({ scripts: SCRIPTS })],
  [/^\/api\/remediation\/scripts\/([^/]+)$/, ([id]) => found(SCRIPT_DETAILS.find((d) => d.script.id === id))],
  [/^\/api\/remediation\/script-runs$/, (_, q) => {
    const runs = RUNS.filter((r) => (!q.get("state") || r.state === q.get("state")) && (!q.get("script_id") || r.script_id === q.get("script_id")));
    return { runs: runs.slice(0, Number(q.get("limit")) || runs.length) };
  }],
  [/^\/api\/remediation\/script-runs\/([^/]+)$/, ([id]) => found(RUN_DETAILS.find((d) => d.run.id === id))],
  [/^\/api\/remediation\/automation-rules$/, () => ({ rules: RULES })],
  [/^\/api\/remediation\/automation-rules\/([^/]+)$/, ([id]) => found(RULE_DETAILS.find((d) => d.rule.id === id))],
  [/^\/api\/remediation\/incidents$/, (_, q) => {
    const alert = q.get("alert_incident_id");
    const list = REMEDIATIONS.filter((r) => !alert || r.alert_incident_id === alert);
    // eslint-disable-next-line @typescript-eslint/no-unused-vars
    return { incidents: list.map(({ events, chain, site_name, customer_name, ...row }) => row), next_cursor: null };
  }],
  [/^\/api\/remediation\/incidents\/([^/]+)$/, ([id]) => found(REMEDIATIONS.find((r) => r.id === id))],
  [/^\/api\/remediation\/alerts\/([^/]+)$/, ([id]) => {
    const alert = found(INCIDENTS.find((i) => i.id === id));
    const list = REMEDIATIONS.filter((r) => r.alert_incident_id === id);
    const latest = list[0] ?? null;
    const busy = latest !== null && !["resolved", "escalated", "failed"].includes(latest.state);
    const blocked = alert.state !== "open" ? "alert_resolved" : busy ? "in_progress" : null;
    // Offered, so the page shows "Run AI again"; starting it is refused like every change in the demo.
    return {
      alert_incident_id: id, attempts: list.length, latest_id: latest?.id ?? null, latest_state: latest?.state ?? null,
      can_run: blocked === null, blocked, reason: null, refusal: null,
      // The two cleanups run without a person (ADR-0181).
      runs_alone: "cleanups",
    };
  }],
  [/^\/api\/remediation\/events$/, (_, q) => {
    const events = AUDIT.filter(
      (e) =>
        (!q.get("incident_id") || e.incident_id === q.get("incident_id")) &&
        (!q.get("server_id") || e.server_id === q.get("server_id")) &&
        (!q.get("site_id") || e.site_id === q.get("site_id")) &&
        (!q.get("kind") || e.kind === q.get("kind")) &&
        (!q.get("actor_kind") || e.actor_kind === q.get("actor_kind")),
    );
    return { events, next_cursor: null };
  }],
  // The whole audit log's hash chain (ADR-0236), intact.
  [/^\/api\/audit-log\/chain$/, () => ({
    valid: true, entries: 1840, anchored: 0, anchored_at: ago(90 * DAY), reason: null, broken_at: null,
    head_hash: "5f1d0c3a9e2b47d86c1f0a3e5b7d9c2e4f6a8b0c1d3e5f7a9b2c4d6e8f0a1b3c", checked_at: ago(0),
  })],
  [/^\/api\/commands\/([^/]+)$/, ([id]) => {
    const command = SERVERS.flatMap(commandsOf).find((c) => c.id === id);
    return { ...found(command), stdout: command?.state === "succeeded" ? "Done.\n" : null, stderr: null };
  }],

  // Updates
  [/^\/api\/campaigns$/, () => ({ campaigns: CAMPAIGNS.map(campaignRow), next_cursor: null })],
  [/^\/api\/campaigns\/next-window$/, (_m, _q, body) => demoNextWindow(body)],
  [/^\/api\/campaigns\/([^/]+)$/, ([id]) => found(CAMPAIGNS.find((c) => c.id === id))],
  [/^\/api\/software$/, () => ({ software: SOFTWARE })],
  [/^\/api\/repositories$/, () => ({ repositories: REPOSITORIES })],
  [/^\/api\/repositories\/templates$/, () => ({ templates: TEMPLATES })],
  [/^\/api\/repositories\/key$/, (_m, _q, body) => readKey(body as RepositoryKeyLookup)],
  [/^\/api\/repositories\/([^/]+)$/, ([id]) => found(REPOSITORIES.find((r) => r.id === id))],
  [/^\/api\/mirrors$/, () => ({ mirrors: MIRRORS, keep_snapshots: 5 })],
  [/^\/api\/mirrors\/catalog$/, () => ({
    tools: { available: true, problem: null },
    disk: { free_bytes: 410e9, total_bytes: 500e9 },
    distributions: MIRROR_CATALOG,
  })],
  [/^\/api\/mirrors\/cache$/, () => ({
    cap_bytes: 50e9, default_cap_bytes: 50e9, cap_set: false, used_bytes: 7.2e9, index_bytes: 1.9e9, package_bytes: 5.3e9, packages: 4812, over_cap: false,
  })],
  [/^\/api\/mirrors\/([^/]+)$/, ([id]) => mirrorDetail(found(MIRRORS.find((m) => m.id === id)))],
  [/^\/api\/auto-update$/, () => autoUpdate()],
  [/^\/api\/auto-update\/(agent|relay)\/peers$/, ([kind], q) => updatePeers(kind!, q)],
  [/^\/api\/auto-update\/(agent|relay)\/versions\/peers$/, ([kind], q) => versionPeers(kind!, q)],
  // No server of the demo runs a release with a known next one (ADR-0182).
  [/^\/api\/major-upgrades$/, () => ({ servers: [] })],
  [/^\/api\/agent-releases$/, () => ({ versions: [AGENT_VERSION, PREVIOUS_AGENT_VERSION, "0.13.2"], latest: AGENT_VERSION })],

  // Alerting
  [/^\/api\/notifications\/channels$/, () => ({ channels: CHANNELS })],
  [/^\/api\/on-call\/schedules$/, () => ({ schedules: [onCallSchedule()] })],
  [/^\/api\/on-call\/people$/, () => ({
    people: USERS.filter((u) => u.state === "active").map((u) => ({ id: u.id, username: u.username, has_contact: true })),
  })],
  [/^\/api\/on-call\/contact$/, () => ({
    email: "demo@example.com", kind: null, settings: null, has_secret: false, last_sent_at: null, last_error: null, last_error_at: null,
  })],
  [/^\/api\/integrations$/, () => INTEGRATIONS],
  [/^\/api\/snmp-lookups$/, () => ({ lookups: SNMP_LOOKUPS })],
  [/^\/api\/snmp-mibs$/, () => ({ mibs: [] })],
  [/^\/api\/psa\/connection$/, () => ({ connection: null })],
  // Wazuh (ADR-0247): made up like the rest; choosing an agent is refused like every write.
  [/^\/api\/wazuh\/connection$/, () => ({ connection: wazuhConnection() })],
  [/^\/api\/wazuh\/servers$/, () => wazuhServers()],
  [/^\/api\/wazuh\/agents$/, () => wazuhAgents()],
  [/^\/api\/servers\/([^/]+)\/wazuh$/, ([id]) => wazuhServer(server(id!).id)],
  [/^\/api\/servers\/([^/]+)\/wazuh\/vulnerabilities$/, ([id]) => wazuhVulnerabilities(server(id!).id)],
  [/^\/api\/servers\/([^/]+)\/wazuh\/alerts$/, ([id]) => wazuhAlerts(server(id!).id)],
  [/^\/api\/integrations\/([^/]+)\/deliveries$/, () => ({
    deliveries: INCIDENTS.slice(0, 4).map((incident, i) => ({
      id: 100 - i, event_id: fakeHash(incident.id).slice(0, 32), event: "incident.opened", occurred_at: incident.opened_at,
      state: "delivered", replay: false, attempts: 1, last_status: 200, last_error: null,
      last_attempt_at: incident.opened_at, next_at: null, finished_at: incident.opened_at,
    })),
    next_before: null,
  })],

  // Dashboards
  [/^\/api\/dashboards$/, () => {
    // eslint-disable-next-line @typescript-eslint/no-unused-vars
    const { spec, revision, ...summaryRow } = DASHBOARD;
    return { dashboards: [summaryRow] };
  }],
  [/^\/api\/dashboards\/([^/]+)$/, ([id]) => {
    if (id !== DASHBOARD.id) throw new NotFound();
    return DASHBOARD;
  }],
  [/^\/api\/dashboards\/([^/]+)\/display-links$/, () => ({ links: [] })],
  [/^\/api\/maps$/, () => ({ maps: [] })],
  [/^\/api\/dashboard-data$/, (_, __, body) => {
    const request = body as { range: string; within: Within; panels: Panel[] };
    return dashboardData(request.range, request.panels);
  }],
  [/^\/api\/display\/data$/, () => dashboardData(DASHBOARD.spec.range, DASHBOARD.spec.panels)],
  [/^\/api\/dashboard-metrics$/, (_, q) => {
    const metric = q.get("metric");
    const instances = metric ? [...new Set(SERVERS.flatMap((s) => instancesOf(s, metric)).filter(Boolean))].sort() : [];
    return { metrics: ALL_METRICS, instances };
  }],
  [/^\/api\/metrics\/query_range$/, (_, q) => {
    const s = server(q.get("server_id") ?? "");
    const metric = q.get("metric") ?? "";
    const instance = q.get("instance") ?? undefined;
    const start = Date.parse(q.get("start") ?? "") / 1000;
    const end = Date.parse(q.get("end") ?? "") / 1000;
    const step = Math.max(15, Number(q.get("step")) || 60);
    return { query: `${metric}{server_id="${s.id}"}`, series: rangeSeries(s, metric, instance, start, end, step) };
  }],

  // Administration
  [/^\/api\/users$/, () => ({ users: USERS })],
  [/^\/api\/tokens$/, () => ({ tokens: [], next_cursor: null })],
  [/^\/api\/install-keys$/, () => ({ keys: INSTALL_KEYS, pending_hosts: PENDING_HOSTS })],
  [/^\/api\/imports\/sources$/, () => ({ sources: IMPORT_SOURCES })],
  [/^\/api\/imports$/, () => ({ imports: [] })],
  [/^\/api\/settings\/agent-install$/, () => AGENT_INSTALL],
  [/^\/api\/settings\/public-address$/, () => PUBLIC_ADDRESS],
  [/^\/api\/settings\/server$/, () => SERVER_SETTINGS],
  [/^\/api\/settings\/ai$/, () => ({
    enabled: true, from_config: false, provider: "anthropic", has_key: true, base_url: null, model: "claude-opus-5-5",
    models: [
      { id: "claude-opus-5-5", name: "Claude Opus 5.5", note: "Recommended", fit: "recommended" },
      { id: "claude-sonnet-5-5", name: "Claude Sonnet 5.5", note: "Half the price", fit: "half_price" },
      { id: "claude-haiku-5-5", name: "Claude Haiku 5.5", note: "Cheapest", fit: "cheapest" },
    ],
    language: null, effective_language: "en",
  })],
  [/^\/api\/settings\/remote-access$/, () => REMOTE_ACCESS],
  [/^\/api\/settings\/ai\/models$/, () => ({ models: ["local-model"], error: null })],
  // A Claude plan before its sign-in: the page shows the one command that sets it up (ADR-0222).
  [/^\/api\/settings\/ai\/subscription$/, () => ({
    installed: false, version: null, signed_in: false, subscription: false, plan: null, email: null, error: null,
    login_command: "sudo docker exec -it monitorflow-server-1 monitorflow-server claude-login",
  })],
  [/^\/api\/plugins$/, () => ({ plugins: [] })],
  [/^\/api\/plugins\/usable$/, () => ({ plugins: [] })],
  [/^\/api\/plugins\/publishers$/, () => ({ publishers: [], official: [] })],
  [/^\/api\/checks\/usage$/, () => ({ checks: [] })],
  [/^\/api\/api-keys$/, () => ({ keys: API_KEYS })],
  [/^\/api\/v1\/openapi\.json$/, () => ({
    info: { title: "MonitorFlow API", version: SERVER_VERSION, description: "The demo leaves the API reference out." },
    paths: {},
    tags: [],
  })],
  [/^\/api\/server-update$/, () => SERVER_UPDATE],
  [/^\/api\/server-update\/automatic$/, (_, __, body) => ({ ...SERVER_UPDATE.automatic, ...(body as object) })],
  [/^\/api\/server-update\/history$/, () => ({
    updates: [{
      id: SERVER_UPDATE.update!.id, from: PREVIOUS_AGENT_VERSION, to: SERVER_VERSION, requested_by: "alex", started_at: ago(10 * DAY + 10),
      finished_at: ago(10 * DAY + 3), result: "succeeded", error: null, inferred: false,
    }],
  })],
  // A Community server: no license key, nothing added (ADR-0147).
  [/^\/api\/license$/, () => ({
    available: true, state: "none", license: null, problem: null, installed_at: null, installed_by: null, added: [],
    managed_servers_in_use: SERVERS.length,
  })],
  [/^\/api\/backups$/, () => BACKUPS],
  [/^\/api\/certificate-authority$/, () => CERTIFICATE_AUTHORITY],
];

function route(url: URL, body: unknown): unknown {
  for (const [pattern, handler] of ROUTES) {
    const match = pattern.exec(url.pathname);
    if (match) return handler(match.slice(1).map(decodeURIComponent), url.searchParams, body);
  }
  throw new NotFound();
}

function certificate(seed: string) {
  return {
    serial: fakeHash(seed).slice(0, 32), not_before: ago(30 * DAY), not_after: later(335 * DAY), issued_at: ago(30 * DAY),
    revoked: false, revoked_at: null, revocation_reason: null,
  };
}

function serverDetail(s: DemoServer): ServerDetail {
  const remote = FILES_HOSTS.has(s.hostname)
    ? {
        remote_terminal: {
          can_open: true, can_review: true, recorded: true, idle_timeout_minutes: 15,
          desktop_clipboard: true, desktop_files: false, files_max_bytes: 1 << 30,
        },
      }
    : {};
  return { ...live(s), certificate: certificate(s.id), ai_commands_change: null, software_off_change: null, ...remote };
}

function sourcesOf(s: DemoServer): SourcesStatus {
  if (isWindows(s)) {
    return {
      using: "own", mirrors: [], changing_to: null, failed: null, campaign: false, distribution: null, problem: null, add_mirror: false,
      windows_update_source: {
        origin: "microsoft", wsus_url: null, status_url: null, download_url: null, managed: true, automatic: "download",
        no_internet: false, quality_from_microsoft: false, feature_from_microsoft: false, quality_deferral_days: 7, feature_deferral_days: 0,
      },
    };
  }
  const mirrorNames =
    s.os_family === "rhel" ? [] : s.os_version?.startsWith("Ubuntu 24") ? ["ubuntu-24.04", "ubuntu-24.04-updates", "ubuntu-24.04-security"] : s.os_version?.startsWith("Debian") ? ["debian-12", "debian-12-updates", "debian-12-security"] : [];
  const mirrors = MIRRORS.filter((m) => mirrorNames.includes(m.name)).map((m) => ({ name: m.name, snapshot: m.current_snapshot! }));
  return {
    using: mirrors.length ? "mirror" : "own", mirrors, changing_to: null, failed: null, campaign: false,
    distribution: s.distribution, problem: null, add_mirror: false, windows_update_source: null,
  };
}

function incidents(q: Params): IncidentList {
  const list = INCIDENTS.filter(
    (i) =>
      (!q.get("state") || i.state === q.get("state")) &&
      (!q.get("severity") || i.severity === q.get("severity")) &&
      (!q.get("server_id") || i.server_id === q.get("server_id")) &&
      (!q.get("site_id") || i.site_id === q.get("site_id")) &&
      (!q.get("group") || i.notification_groups?.some((g) => g.id === q.get("group"))),
  );
  return { incidents: list.map(incidentRow), next_cursor: null };
}

const THRESHOLDS: EffectiveThreshold[] = [
  { origin: "default", threshold_id: null, metric: "monitorflow_cpu_usage_ratio", instance: null, enabled: true, comparison: ">", warning: 0.85, critical: 0.95, duration_s: 600, hysteresis: 0.05 },
  { origin: "default", threshold_id: null, metric: "monitorflow_memory_available_ratio", instance: null, enabled: true, comparison: "<", warning: 0.1, critical: 0.05, duration_s: 600, hysteresis: 0.02 },
  { origin: "default", threshold_id: null, metric: "monitorflow_disk_used_ratio", instance: null, enabled: true, comparison: ">", warning: 0.85, critical: 0.95, duration_s: 300, hysteresis: 0.02 },
  { origin: "site", threshold_id: "00000000-0000-4000-8019-000000000001", metric: "monitorflow_services_active", instance: null, enabled: true, comparison: "<", warning: null, critical: 1, duration_s: 120, hysteresis: 0 },
];

/** The alert added with a server's Docker check (ADR-0183). */
const DOCKER_RUNNING: EffectiveThreshold = {
  origin: "server", threshold_id: "00000000-0000-4000-8030-000000000002", metric: "monitorflow_docker_container_running", instance: null,
  enabled: true, comparison: "<", warning: null, critical: 1, duration_s: 120, hysteresis: 0,
};

/** The servers a panel covers. */
function panelServers(panel: Panel): DemoServer[] {
  switch (panel.servers.kind) {
    case "all":
      return SERVERS;
    case "site": {
      const id = panel.servers.id;
      return SERVERS.filter((s) => s.site_id === id);
    }
    case "customer":
      return SERVERS;
    case "list": {
      const ids = panel.servers.ids;
      return SERVERS.filter((s) => ids.includes(s.id));
    }
    case "tag": {
      const id = panel.servers.id;
      return SERVERS.filter((s) => s.tags?.some((g) => g.id === id));
    }
  }
}

const RANGE_SECONDS: Record<string, number> = { "1h": 3600, "6h": 6 * 3600, "24h": 86_400, "7d": 7 * 86_400, "30d": 30 * 86_400 };

function dashboardData(range: string, panels: Panel[]): DashboardData {
  const now = Math.floor(Date.now() / 1000);
  const span = RANGE_SECONDS[range] ?? 86_400;
  const step = Math.max(60, Math.round(span / 240 / 60) * 60);
  const end = Math.floor(now / step) * step;
  const start = end - span;
  const latest = (s: DemoServer, metric: string, instance?: string): { instance: string; value: number | null }[] =>
    (instance ? [instance] : instancesOf(s, metric)).map((i) => ({ instance: i, value: valueAt(s, metric, i, now - 60) }));

  return {
    start, end, step, at: now, now,
    panels: panels.map((panel): PanelData => {
      const servers = panelServers(panel);
      const metric = panel.metric ?? "";
      const base = { id: panel.id, servers: servers.length, unavailable: 0 };
      switch (baseKind(panel.kind)) {
        case "alerts":
          return {
            ...base, kind: "alerts",
            alerts: INCIDENTS.filter((i) => i.state === "open" && servers.some((s) => s.id === i.server_id)).map((i) => ({
              id: i.id, server_id: i.server_id!, hostname: i.hostname, metric: i.metric, instance: i.instance, severity: i.severity, opened_at: i.opened_at,
            })),
          };
        case "figure": {
          if (!metric) return { ...base, kind: "figure", value: servers.filter((s) => presence(s) === "online").length };
          const values = servers.flatMap((s) => latest(s, metric, panel.instance)).map((v) => v.value).filter((v): v is number => v !== null);
          return { ...base, kind: "figure", value: combine(values, panel.combine ?? "avg") };
        }
        case "top": {
          const rows = servers
            .flatMap((s) => latest(s, metric, panel.instance).map((v) => ({ server_id: s.id, hostname: s.hostname, instance: v.instance || null, value: v.value })))
            .filter((r) => r.value !== null)
            .sort((a, b) => (panel.order === "lowest" ? a.value! - b.value! : b.value! - a.value!))
            .slice(0, panel.count ?? 5);
          return { ...base, kind: "top", rows };
        }
        case "text":
          return { ...base, kind: "text" };
        case "map":
          return { ...base, kind: "error", error: "Network maps are not in the demo." };
        case "states":
          return {
            ...base,
            kind: "states",
            cells: servers.map((s) => {
              if (!panel.metric) return { server_id: s.id, hostname: s.hostname, state: demoState(s.id) };
              const values = latest(s, metric, panel.instance).map((v) => v.value).filter((v): v is number => v !== null);
              return { server_id: s.id, hostname: s.hostname, value: values.length ? Math.max(...values) : null };
            }),
          };
        case "pie": {
          const counts = new Map<ServerState, number>();
          for (const s of servers) counts.set(demoState(s.id), (counts.get(demoState(s.id)) ?? 0) + 1);
          return { ...base, kind: "pie", slices: [...counts].map(([state, value]) => ({ label: state, state, value })) };
        }
        case "timeline":
          return {
            ...base,
            kind: "timeline",
            rows: servers.slice(0, panel.count ?? 10).map((s) => ({
              server_id: s.id,
              hostname: s.hostname,
              spans: INCIDENTS.filter((i) => i.server_id === s.id).map((i) => ({
                start: Math.max(start, Math.floor(Date.parse(i.opened_at) / 1000)),
                end: i.resolved_at ? Math.floor(Date.parse(i.resolved_at) / 1000) : now,
                severity: i.severity,
              })).filter((x) => x.end > x.start),
            })),
          };
        case "table": {
          const columns = panel.columns ?? [];
          const worst = (s: DemoServer, metric: string, instance?: string) => {
            const values = latest(s, metric, instance).map((v) => v.value).filter((v): v is number => v !== null);
            return values.length ? Math.max(...values) : null;
          };
          const rows = servers
            .map((s) => ({ server_id: s.id, hostname: s.hostname, values: columns.map((c) => worst(s, c.metric, c.instance)) }))
            .filter((r) => r.values[0] !== null)
            .sort((a, b) => (panel.order === "lowest" ? a.values[0]! - b.values[0]! : b.values[0]! - a.values[0]!))
            .slice(0, panel.count ?? 20);
          return { ...base, kind: "table", rows };
        }
        case "chart": {
          const lines = servers.flatMap((s) =>
            rangeSeries(s, metric, panel.instance, start, end, step).map((series) => ({
              label: series.labels.instance && !panel.instance ? `${s.hostname} ${series.labels.instance}` : s.hostname,
              server_id: s.id,
              points: series.points,
            })),
          );
          if (panel.kind === "heatmap") return { ...base, kind: "chart", series: lines.slice(0, panel.count ?? 10) };
          if ((panel.combine ?? "each") === "each") return { ...base, kind: "chart", series: lines };
          const points = lines[0]?.points.map(([t], i) => {
            const values = lines.map((l) => l.points[i]?.[1]).filter((v): v is number => typeof v === "number");
            return [t, combine(values, panel.combine!)] as [number, number | null];
          }) ?? [];
          return { ...base, kind: "chart", series: [{ label: panel.title, points }] };
        }
      }
    }),
  };
}

/** A demo server's state: its worst open incident, else OK. */
function demoState(serverId: string): ServerState {
  const open = INCIDENTS.filter((i) => i.state === "open" && i.server_id === serverId);
  return open.some((i) => i.severity === "critical") ? "critical" : open.length ? "warning" : "ok";
}

function combine(values: number[], how: string): number | null {
  if (values.length === 0) return null;
  switch (how) {
    case "max":
      return Math.max(...values);
    case "min":
      return Math.min(...values);
    case "sum":
      return values.reduce((a, b) => a + b, 0);
    case "count":
      return values.length;
    default:
      return values.reduce((a, b) => a + b, 0) / values.length;
  }
}

const PUBLIC_ADDRESS: PublicAddress = {
  address: "monitorflow.example.com",
  default: "monitorflow.example.com",
  names: ["monitorflow.example.com"],
  certified: true,
  upstream_url: "https://monitorflow.example.com:7443",
  enroll_url: "https://monitorflow.example.com:7445",
};

const AGENT_INSTALL: AgentInstall = {
  source: "central",
  custom_url: null,
  source_from_config: false,
  custom_url_from_config: false,
  github_url: "https://github.com/Kidoly/monitorflow/releases",
  central: {
    version: AGENT_VERSION, path: `/agent/${AGENT_VERSION}`, sums_sha256: fakeHash("sums"), installer_sha256: fakeHash("installer"), msi_sha256: fakeHash("msi"),
  },
};

/** One install command of each kind: unlimited, with approval, and one revoked. */
const installKey = (n: number, site: Site, fields: Partial<InstallKey>): InstallKey => ({
  id: `00000000-0000-4000-8018-00000000000${n}`, role: "agent", site_id: site.id, site_name: site.name,
  customer_id: CUSTOMER.id, customer_name: CUSTOMER.name, created_by_username: "alex", created_at: ago(20 * DAY),
  expires_at: later(10 * DAY), max_hosts: null, host_count: 0, require_approval: false, revoked_at: null, state: "active",
  ...fields,
});

const INSTALL_KEYS: InstallKey[] = [
  installKey(1, SITES[1]!, { host_count: 16, created_at: ago(44 * DAY), expires_at: later(321 * DAY) }),
  installKey(2, SITES[1]!, { max_hosts: 10, host_count: 3, require_approval: true }),
  installKey(3, SITES[0]!, { host_count: 2, revoked_at: ago(5 * DAY), state: "revoked", created_at: ago(60 * DAY) }),
];

/** A server that ran the command asking for approval. */
const PENDING_HOSTS = [{
  peer_id: "web-07", hostname: "web-07", site_id: SITES[1]!.id, site_name: SITES[1]!.name, customer_name: CUSTOMER.name,
  install_key_id: INSTALL_KEYS[1]!.id, source: "192.0.2.47", created_at: ago(2 * HOUR),
}];

/**
 * The command just created, for the example address. The static demo serves
 * no release files, so it downloads the agent from GitHub.
 */
function demoInstallKey(body: InstallKeyRequest): CreatedInstallKey {
  const s = site(body.site_id);
  return {
    ...installKey(9, s, {
      // The API counts seconds, the demo's clock minutes.
      created_at: ago(0), expires_at: later(Math.round((body.ttl_s ?? 30 * 86_400) / 60)),
      max_hosts: body.max_hosts ?? null, require_approval: body.require_approval,
    }),
    token: `demo-${fakeHash("install-key").slice(0, 40)}`,
    upstream_url: PUBLIC_ADDRESS.upstream_url,
    enroll_url: PUBLIC_ADDRESS.enroll_url,
    install: { ...AGENT_INSTALL, source: "github" },
    address: PUBLIC_ADDRESS,
  };
}

/** The tools an import reads, as the server lists them (ADR-0146). */
const IMPORT_SOURCES: ImportSource[] = [
  {
    id: "zabbix", name: "Zabbix", extensions: ["yaml", "yml", "xml", "json"], many_files: true, max_bytes: 64 * 1024 * 1024,
    connect: [
      { key: "url", secret: false, optional: false, placeholder: "https://zabbix.example.com" },
      { key: "token", secret: true, optional: false, placeholder: "" },
    ],
  },
  {
    id: "prometheus", name: "Prometheus", extensions: ["yml", "yaml", "json", "rules"], many_files: true, max_bytes: 64 * 1024 * 1024,
    connect: [
      { key: "url", secret: false, optional: false, placeholder: "http://prometheus.example.com:9090" },
      { key: "alertmanager_url", secret: false, optional: true, placeholder: "http://alertmanager.example.com:9093" },
      { key: "token", secret: true, optional: true, placeholder: "" },
    ],
  },
  {
    id: "prtg", name: "PRTG", extensions: ["dat", "xml", "ovl"], many_files: true, max_bytes: 512 * 1024 * 1024,
    connect: [
      { key: "url", secret: false, optional: false, placeholder: "https://prtg.example.com" },
      { key: "apitoken", secret: true, optional: true, placeholder: "" },
      { key: "username", secret: false, optional: true, placeholder: "prtgadmin" },
      { key: "passhash", secret: true, optional: true, placeholder: "" },
      { key: "proxy_user", secret: false, optional: true, placeholder: "" },
      { key: "proxy_password", secret: true, optional: true, placeholder: "" },
    ],
  },
];

const SERVER_SETTINGS: ServerSettings = {
  session_lifetime: { value: 12 * 3600, default: 7 * 86_400, locked: false },
  session_idle_timeout: { value: 30 * 60, default: 8 * 3600, locked: false },
  mirror_public_url: { value: null, default: null, locked: false },
  retention: {
    metrics: { value: "90d", locked: false }, logs: { value: "30d", locked: false }, default_metrics: "90d", default_logs: "30d",
    max_days: 3650, updater_alive: true, applying: false, error: null,
  },
};

const SERVER_UPDATE: ServerUpdateView = {
  running_version: SERVER_VERSION,
  enabled: true,
  source: "registry.example.com/monitorflow",
  updater: {
    version: SERVER_VERSION, heartbeat_at: ago(0), alive: true,
    running: { version: SERVER_VERSION, server_image: null, web_image: null, updater_image: null, database: "19.0" },
  },
  update: {
    id: "00000000-0000-4000-801a-000000000001", from: PREVIOUS_AGENT_VERSION, to: SERVER_VERSION, requested_by: "alex", state: "succeeded",
    steps: [
      { at: ago(10 * DAY + 10), message: `release ${SERVER_VERSION} verified: server, web and updater images` },
      { at: ago(10 * DAY + 9), message: "images pulled" },
      { at: ago(10 * DAY + 8), message: `database and server data saved to monitorflow-update-${PREVIOUS_AGENT_VERSION}.dump` },
      { at: ago(10 * DAY + 7), message: "new images pinned; migrating the database" },
      { at: ago(10 * DAY + 6), message: "recreating server and web" },
      { at: ago(10 * DAY + 4), message: `server ${SERVER_VERSION} is healthy` },
      { at: ago(10 * DAY + 3), message: `agent release ${SERVER_VERSION} cached for agents` },
    ],
    error: null, backup: `monitorflow-update-${PREVIOUS_AGENT_VERSION}.dump`, migrated: true, started_at: ago(10 * DAY + 10), finished_at: ago(10 * DAY + 3),
  },
  milestones: [
    { kind: "verified", done_at: ago(10 * DAY + 10) },
    { kind: "images_pulled", done_at: ago(10 * DAY + 9) },
    { kind: "backed_up", done_at: ago(10 * DAY + 8) },
    { kind: "database_migrated", done_at: ago(10 * DAY + 6) },
    { kind: "server_restarted", done_at: ago(10 * DAY + 4) },
    { kind: "agents_ready", done_at: ago(10 * DAY + 3) },
  ],
  requested: false,
  database: null,
  automatic: { enabled: false, time: "03:00", time_zone: "UTC", next_at: null },
  available: null,
};

/** Who may open remote terminals and desktops (ADR-0190). */
const REMOTE_ACCESS: RemoteAccessSettings = {
  min_role: "administrator", record: true, idle_timeout_minutes: 15, retention_days: 90,
  desktop_clipboard: true, desktop_files: false, files_max_bytes: 1024 * 1024 * 1024,
};

const BACKUPS: BackupsView = {
  enabled: true, downloads: true, host_dir: false, updater_alive: true, requested: false, keep: 7,
  last: {
    id: "00000000-0000-4000-801b-000000000001", kind: "update", requested_by: "", state: "succeeded", error: null, warning: null,
    file: "monitorflow-update-1.dump", started_at: ago(5 * HOUR), finished_at: ago(5 * HOUR - 2),
  },
  last_success_at: ago(5 * HOUR - 2),
  next_at: later(19 * HOUR),
  // Two taken before updates, then the daily ones.
  files: [0, 1, 2, 3, 4, 5, 6].map((d) => ({
    name: `monitorflow-${d < 2 ? "update" : "daily"}-${d + 1}.dump`,
    size: (d < 2 ? 87 : 85.6) * 1024 * 1024,
    created_at: ago(d * DAY + 5 * HOUR),
    kind: d < 2 ? ("update" as const) : ("daily" as const),
  })),
};

const CERTIFICATE_AUTHORITY: CertificateAuthorityView = {
  fingerprint: fakeHash("certificate-authority"),
  created_at: ago(220 * DAY),
  expires_at: later(9 * 365 * DAY),
  expires_soon: false,
  auto_change_at: later(8 * 365 * DAY),
  restored_retired_at: null,
  cut_off: [],
  rotation: null,
};

/** Every demo agent and relay runs the target, but the offline server waits for it. */
function autoUpdate(): AutoUpdateStatus {
  const behind = (site: string) => SERVERS.filter((s) => s.site_id === site && s.agent_version !== AGENT_VERSION).length;
  const totals = (n: number, waiting = 0) => ({
    up_to_date: n - waiting, waiting, waiting_for_relay: 0, waiting_offline: waiting, pending: 0, succeeded: n - waiting, failed: 0,
  });
  const sites = SITES.map((s) => ({
    id: s.id, name: s.name, customer_name: CUSTOMER.name, auto_update: null, enabled: true, phase: null,
    totals: totals(s.server_count, behind(s.id)),
  }));
  const relaySites = SITES.map((s) => ({ ...sites.find((v) => v.id === s.id)!, totals: totals(s.relay_count) }));
  const history = [{
    kind: "agent" as const, version: AGENT_VERSION, state: "rolling" as const, started_at: ago(9 * DAY), halted_at: null, reason: null, counted_from: ago(9 * DAY),
    outcome: "rolling" as const,
  }];
  const waiting = SERVERS.length - SERVERS.filter((s) => s.agent_version === AGENT_VERSION).length;
  const notes = `https://github.com/Kidoly/monitorflow/releases/tag/v${AGENT_VERSION}`;
  return {
    settings: { enabled: true, enabled_locked: false, paused: false, failure_threshold: 3 },
    server_version: SERVER_VERSION,
    next_check_at: later(3),
    agents: {
      latest: AGENT_VERSION, target: AGENT_VERSION, release_notes_url: notes, rollout: history[0]!, last_batch_at: ago(9 * DAY - 40),
      next_batch_at: null, totals: totals(SERVERS.length, waiting), sites, history,
      versions: [
        { version: AGENT_VERSION, count: SERVERS.length - waiting, up_to_date: true },
        { version: PREVIOUS_AGENT_VERSION, count: waiting, up_to_date: false },
      ],
    },
    relays: {
      latest: AGENT_VERSION, target: AGENT_VERSION, release_notes_url: notes, rollout: null, last_batch_at: ago(9 * DAY),
      next_batch_at: null, totals: totals(1), sites: relaySites, history: [],
      versions: [{ version: AGENT_VERSION, count: 1, up_to_date: true }],
    },
  };
}

/** The demo agents or relays behind one total: only the offline server waits. */
function updatePeers(kind: string, q: URLSearchParams): AutoUpdatePeerList {
  const state = q.get("state");
  const site = q.get("site_id");
  const rows = kind === "relay"
    ? [{ id: RELAY.id, name: RELAY.name, site_id: RELAY.site_id, version: AGENT_VERSION, online: true, last_contact: RELAY.last_heartbeat }]
    : SERVERS.map((s) => ({ id: s.id, name: s.hostname, site_id: s.site_id, version: s.agent_version, online: s.status === "online", last_contact: s.last_heartbeat }));
  const peers = rows
    .map((p) => ({ ...p, state: p.version === AGENT_VERSION ? ("up_to_date" as const) : ("waiting" as const) }))
    .filter((p) => p.state === state && (!site || p.site_id === site))
    .map((p) => ({
      ...p, site_name: SITES.find((s) => s.id === p.site_id)?.name ?? "", customer_id: CUSTOMER.id, customer_name: CUSTOMER.name,
      waiting_for_relay: false, error: null, finished_at: null, reason: p.state === "waiting" ? ("offline" as const) : null,
    }));
  return { target: AGENT_VERSION, total: peers.length, peers };
}

/** Who runs each version. */
function versionPeers(kind: string, q: URLSearchParams): AutoUpdateVersionPeerList {
  const version = q.get("version");
  const site = (id: string) => SITES.find((s) => s.id === id)?.name ?? "";
  const peers = kind === "relay"
    ? [{ id: RELAY.id, name: RELAY.name, site_id: RELAY.site_id, version: AGENT_VERSION }]
    : SERVERS.map((s) => ({ id: s.id, name: s.hostname, site_id: s.site_id, version: s.agent_version }));
  const on = peers.filter((p) => p.version === version);
  return {
    version,
    target: AGENT_VERSION,
    total: on.length,
    peers: on.map(({ version: v, ...p }) => ({
      ...p, site_name: site(p.site_id), customer_id: CUSTOMER.id, customer_name: CUSTOMER.name,
      state: v === AGENT_VERSION ? ("up_to_date" as const) : ("waiting" as const),
    })),
  };
}

/** A demo server as an end of a dependency. */
function endOf(s: Server): DependencyEnd {
  return { kind: s.kind === "device" ? "device" : "server", server_id: s.id, relay_id: null, name: s.hostname, site_id: s.site_id, check: null };
}

/** A demo server behind the demo relay, automatically. */
function behindRelay(s: Server): Dependency {
  const parent: DependencyEnd = { kind: "relay", server_id: null, relay_id: RELAY.id, name: RELAY.name, site_id: RELAY.site_id, check: null };
  return { id: null, automatic: true, child: endOf(s), parent, created_at: null, created_by: null, reason: null, can_change: false };
}

/** The port check of a demo web server behind its nginx, as MonitorFlow links them. */
function linkedChecks(s: Server): Dependency[] {
  const names = new Set(sensorsOf(s as DemoServer).filter((c) => c.kind === "port" || c.instance === "nginx.service").map((c) => c.kind));
  if (!names.has("port") || !names.has("systemd")) return [];
  return [{
    id: `link-${s.id}`,
    automatic: false,
    child: { ...endOf(s), check: { name: "port", instance: "" } },
    parent: { ...endOf(s), check: { name: "services", instance: "nginx.service" } },
    created_at: new Date(Date.now() - 12 * 86_400_000).toISOString(),
    created_by: null,
    reason: "same_service",
    can_change: false,
  }];
}

function noDependencies(): DependencyPage {
  return { parents: [], children: [], behind: [], suggestions: [], unreachable: null, unreachable_checks: [], can_change: false };
}


/** Seconds down, by days ago (0 is today), of the demo servers that had an outage. */
const OUTAGES: Record<string, Record<number, number>> = {
  "web-02": { 2: 180 },
  "web-03": { 31: 2_400 },
  "proxy-01": { 9: 300 },
  "db-02": { 40: 4_800 },
  "app-04": { 0: 2_520 },
  "mail-01": { 63: 360 },
  "files-01": { 12: 1_500, 47: 900 },
  "br-web-01": { 18: 7_200 },
  "br-files-01": { 18: 7_200 },
};

/** A demo server's outages of `OUTAGES`, each from 02:00 UTC of its day, over by `now`. */
function outagesOf(server: { id: string; hostname: string }, now: Date) {
  return Object.entries(OUTAGES[server.hostname] ?? {}).map(([ago, seconds]) => {
    const day = Date.parse(`${now.toISOString().slice(0, 10)}T02:00:00Z`) - Number(ago) * 86_400_000;
    const end = Math.min(day + seconds * 1000, now.getTime());
    return {
      start: new Date(end - seconds * 1000).toISOString(), end: new Date(end).toISOString(), seconds, ongoing: false,
      causes: [{ kind: "offline", server_id: server.id, server_name: server.hostname, check: null, instance: "", via: null }],
    };
  });
}

/** A demo server's 90 days and its four windows, worked out from `OUTAGES`. */
export function uptimeOf(hostname: string, today: Date) {
  const outages = OUTAGES[hostname] ?? {};
  const percent = (down: number, counted: number) => Math.round((1 - down / counted) * 100_000) / 1000;
  const days = Array.from({ length: 90 }, (_, i) => {
    const ago = 89 - i;
    const down = outages[ago] ?? 0;
    const date = new Date(today.getTime() - ago * 86_400_000).toISOString().slice(0, 10);
    return { date, availability: percent(down, 86_400), down_seconds: down, maintenance_seconds: 0 };
  });
  const over = (n: number) => {
    const last = days.slice(-n);
    return percent(last.reduce((sum, d) => sum + d.down_seconds, 0), n * 86_400);
  };
  return {
    windows: { day: over(1), week: over(7), month: over(30), quarter: over(90) },
    outages: Object.keys(outages).length,
    days,
  };
}
