import type { Incident } from "./api";
import { type IncidentFilters, NO_FILTERS, filtersToQuery, onSensorPage } from "./incidents";
import { shortMetric } from "./metrics";

/** Link to the page of the server `id` (a query parameter, ADR-0020), on `tab` when given. */
export function serverHref(id: string, tab?: "sensors" | "dependencies" | "updates" | "commands" | "logs" | "inventory" | "wazuh"): string {
  return `/servers/view/?id=${encodeURIComponent(id)}${tab ? `&tab=${tab}` : ""}`;
}

/** The page of a server's live remote desktop, outside the signed-in layout (ADR-0193). */
export const DESKTOP_PATH = "/desktop/";

/** Link to the live remote desktop of the server `id`, for a browser tab of its own. */
export function desktopHref(id: string): string {
  return `${DESKTOP_PATH}?id=${encodeURIComponent(id)}`;
}

/** Margin around an incident in its logs link: 15 minutes. */
const LOG_MARGIN_MS = 15 * 60 * 1000;

/**
 * Link to the logs of the server `id` around an incident: from 15 minutes
 * before it opened to 15 minutes after it resolved, or to now while open.
 */
export function incidentLogsHref(id: string, openedAt: string, resolvedAt: string | null): string {
  const params = new URLSearchParams({ id, tab: "logs" });
  params.set("from", new Date(Date.parse(openedAt) - LOG_MARGIN_MS).toISOString());
  if (resolvedAt) params.set("to", new Date(Date.parse(resolvedAt) + LOG_MARGIN_MS).toISOString());
  return `/servers/view/?${params}`;
}

/** Link to the page of the tag `id`: its rules, servers, checks and alerts (ADR-0240). */
export function tagHref(id: string): string {
  return `/settings/tags/view/?id=${encodeURIComponent(id)}`;
}

/** Link to the page of the site `id`: its alerts and checks. */
export function siteHref(id: string): string {
  return `/sites/view/?id=${encodeURIComponent(id)}`;
}

/**
 * Link to the page of one sensor's metric on the server `id`; `instance`
 * "" is none. `edit` opens its Configuration card's form.
 */
export function sensorHref(id: string, metric: string, instance = "", edit = false): string {
  const params = new URLSearchParams({ id, sensor: shortMetric(metric) });
  if (instance) params.set("instance", instance);
  if (edit) params.set("edit", "1");
  return `/servers/sensor/?${params}`;
}

/** Link to the server or relay of an incident. */
export function incidentPeerHref(incident: { server_id: string | null; relay_id?: string | null }): string {
  return incident.server_id ? serverHref(incident.server_id) : relayHref(incident.relay_id ?? "");
}

/** Link to the incidents list with `filters` (see `lib/incidents.ts`). */
export function incidentsHref(filters: Partial<IncidentFilters> = {}): string {
  // What one notification sent stays whole, resolved incidents included.
  const query = filtersToQuery({ ...NO_FILTERS, ...(filters.groupId && { state: "all" as const }), ...filters });
  return query ? `/incidents/?${query}` : "/incidents/";
}

/**
 * Link to the page of the incident `id` (a query parameter, like servers).
 * A sensor's incident is on the sensor's page, where this page sends it
 * (ADR-0227): prefer `incidentPageHref` when the incident is at hand.
 */
export function incidentHref(id: string): string {
  return `/incidents/view/?id=${encodeURIComponent(id)}`;
}

/** Where an incident is shown: its sensor's page, with it chosen, or its own page when offline. */
export function incidentPageHref(incident: Pick<Incident, "id" | "server_id" | "metric" | "instance">): string {
  if (!onSensorPage(incident)) return incidentHref(incident.id);
  return `${sensorHref(incident.server_id, incident.metric, incident.instance)}&incident=${encodeURIComponent(incident.id)}`;
}

/** Dashboards (ADR-0095). */
export const DASHBOARDS_PATH = "/dashboards/";

/** The editor of a new dashboard (ADR-0215); `/dashboards/view/?new=1` before. */
export const NEW_DASHBOARD_PATH = "/dashboards/new/";

/** Link to the dashboard `id`. */
export function dashboardHref(id: string): string {
  return `/dashboards/view/?id=${encodeURIComponent(id)}`;
}

/** Link to a ready-made dashboard, like `overview`. */
export function readyMadeHref(id: string): string {
  return `/dashboards/view/?ready=${encodeURIComponent(id)}`;
}

/** Network maps (ADR-0185). */
export const MAPS_PATH = "/maps/";

/** Link to the network map `id`. */
export function mapHref(id: string): string {
  return `/maps/view/?id=${encodeURIComponent(id)}`;
}

/** Active and upcoming silences (ADR-0079). */
export const SILENCES_PATH = "/silences/";
/** Availability reports (ADR-0155). */
export const REPORTS_PATH = "/reports/";

/** The fleet's inventory search (ADR-0187). */
export const INVENTORY_PATH = "/inventory/";

/** What Wazuh says of the servers (ADR-0247). */
export const WAZUH_PATH = "/wazuh/";

/** Who is on call, and one's own contact (ADR-0081). */
export const ON_CALL_PATH = "/on-call/";

/**
 * Settings: one page listing the others, which live under it. They were
 * under `/admin/` before; `LEGACY_SETTINGS_PATHS` redirects those.
 */
export const SETTINGS_PATH = "/settings/";
/** The signed-in person's own preferences, for everyone (ADR-0137). */
export const PREFERENCES_PATH = "/settings/preferences/";
/** How this server runs: address, sign-in, packages, retention (ADR-0069). */
export const GENERAL_SETTINGS_PATH = "/settings/general/";

/** Settings pages (ADR-0029). */
export const RELAYS_PATH = "/settings/relays/";
export const SITES_PATH = "/settings/sites/";
/** Tags on servers, by hand or by rules, and the policies they carry (ADR-0240). */
export const TAGS_PATH = "/settings/tags/";
/** Install commands and single-use tokens. */
export const TOKENS_PATH = "/settings/add-servers/";
/** Adding a device watched without the agent (ADR-0148). */
export const ADD_DEVICE_PATH = "/devices/add/";
/** Network scans: what answers on a site's networks (ADR-0154). */
export const DISCOVERY_PATH = "/discovery/";

/** Link to the network scan `id`. */
export function discoveryHref(id: string): string {
  return `/discovery/view/?id=${encodeURIComponent(id)}`;
}

/** The form of a new network scan. */
export const NEW_SCAN_PATH = "/discovery/new/";

/** The form changing the network scan `id`. */
export function discoveryEditHref(id: string): string {
  return `/discovery/edit/?id=${encodeURIComponent(id)}`;
}
/** Moving from another monitoring tool (ADR-0146). */
export const IMPORT_PATH = "/settings/import/";
export const USERS_PATH = "/settings/users/";
/** Sign-in providers: OpenID Connect and LDAP directories (ADR-0145). */
export const SIGN_IN_PATH = "/settings/sign-in/";

/** Where the login page's "Sign in with ..." button goes: the API redirects to the provider. */
export function oidcStartHref(providerId: string): string {
  return `/api/auth/oidc/${encodeURIComponent(providerId)}/start`;
}
/** API keys and the public API's documentation (ADR-0101). */
export const API_KEYS_PATH = "/settings/api-keys/";
export const API_DOCS_PATH = "/settings/api-keys/docs/";

/** Email, chat and webhook notifications (ADR-0060, ADR-0077). */
export const NOTIFICATIONS_PATH = "/settings/notifications/";
/** Lookups and MIB files of custom SNMP checks (ADR-0157). */
export const SNMP_LIBRARY_PATH = "/settings/snmp/";
/** Signed events for other tools, like a PSA (ADR-0102). */
export const INTEGRATIONS_PATH = "/settings/integrations/";
/** The custom webhooks of the integrations catalogue (ADR-0102). */
export const WEBHOOKS_PATH = "/settings/integrations/webhooks/";
/** The HaloPSA connection, global administrators only (ADR-0164). */
export const HALOPSA_PATH = "/settings/integrations/halopsa/";
/** The Wazuh connection, global administrators only (ADR-0247). */
export const WAZUH_SETTINGS_PATH = "/settings/integrations/wazuh/";
/** AI setup, global administrators only (ADR-0064). */
export const AI_SETTINGS_PATH = "/settings/ai/";
/** The id of the AI settings' section that turns AI commands on or off on every server (ADR-0173). */
export const AI_COMMANDS_SECTION = "ai-commands";
export const AI_COMMANDS_HREF = `${AI_SETTINGS_PATH}#${AI_COMMANDS_SECTION}`;

/** Updating the central server (ADR-0056). */
export const SERVER_UPDATE_PATH = "/settings/server-update/";
/** Backups of the server (ADR-0058). */
export const BACKUPS_PATH = "/settings/backups/";
/** Plugins: installing them and trusting their publishers (ADR-0103). */
export const PLUGINS_PATH = "/settings/plugins/";
/** Changing the certificate authority of the server (ADR-0088). */
export const CERTIFICATE_AUTHORITY_PATH = "/settings/certificate-authority/";
/** The Enterprise license key (ADR-0100). */
export const LICENSE_PATH = "/settings/license/";

/** Package mirrors and automatic updates stay under `/admin/`: they belong to Updates, not Settings. */
export const MIRRORS_PATH = "/admin/mirrors/";
/** Package repositories of any vendor (ADR-0238). */
export const REPOSITORIES_PATH = "/repositories/";
/** Adding one: the list of software, then its form (`?product=docker-ce`). */
export const NEW_REPOSITORY_PATH = "/repositories/new/";
/** Automatic agent and relay updates (ADR-0055). */
export const AUTO_UPDATE_PATH = "/admin/updates/";

/**
 * Where each settings page was before it moved under `/settings/`: links in
 * old notifications, bookmarks and guides still lead there, and a static
 * export has no server redirects, so each keeps a page that redirects.
 */
export const LEGACY_SETTINGS_PATHS: Record<string, string> = {
  "/admin/settings/": GENERAL_SETTINGS_PATH,
  "/admin/relays/": RELAYS_PATH,
  "/admin/relays/view/": "/settings/relays/view/",
  "/admin/sites/": SITES_PATH,
  "/admin/tokens/": TOKENS_PATH,
  "/admin/users/": USERS_PATH,
  "/admin/api-keys/": API_KEYS_PATH,
  "/admin/api-keys/docs/": API_DOCS_PATH,
  "/admin/notifications/": NOTIFICATIONS_PATH,
  "/admin/integrations/": INTEGRATIONS_PATH,
  "/admin/ai/": AI_SETTINGS_PATH,
  "/admin/server-update/": SERVER_UPDATE_PATH,
  "/admin/backups/": BACKUPS_PATH,
  "/admin/plugins/": PLUGINS_PATH,
  "/admin/certificate-authority/": CERTIFICATE_AUTHORITY_PATH,
  "/admin/license/": LICENSE_PATH,
};

/** The new place of a moved settings `pathname`, its query and hash kept; null when it did not move. */
export function movedSettingsHref(pathname: string, search = "", hash = ""): string | null {
  const path = pathname.endsWith("/") ? pathname : `${pathname}/`;
  const to = LEGACY_SETTINGS_PATHS[path];
  return to ? `${to}${search}${hash}` : null;
}

/** Where the browser downloads the backup `name`: a plain GET with the session cookie. */
export function backupDownloadHref(name: string): string {
  return `/api/backups/${encodeURIComponent(name)}`;
}

/** Link to the page of the mirror `id`. */
export function mirrorHref(id: string): string {
  return `/admin/mirrors/view/?id=${encodeURIComponent(id)}`;
}

/** Link to the form changing the repository `id`. */
export function repositoryHref(id: string): string {
  return `/repositories/edit/?id=${encodeURIComponent(id)}`;
}

/** The repositories, saying that `id` was just added. */
export function addedRepositoryHref(id: string): string {
  return `${REPOSITORIES_PATH}?added=${encodeURIComponent(id)}`;
}

/** Link to the page of the relay `id`. */
export function relayHref(id: string): string {
  return `/settings/relays/view/?id=${encodeURIComponent(id)}`;
}

/** Update campaigns (ADR-0033). */
export const CAMPAIGNS_PATH = "/campaigns/";
export const NEW_CAMPAIGN_PATH = "/campaigns/new/";
/** The software catalogue software campaigns install from (ADR-0188). */
export const SOFTWARE_CATALOG_PATH = "/campaigns/software/";

/** The campaign form for a major upgrade of the server `id` (ADR-0182). */
export function majorUpgradeHref(id: string): string {
  return `${NEW_CAMPAIGN_PATH}?major=${encodeURIComponent(id)}`;
}

/** The form editing the campaign `id`, which queued nothing yet (ADR-0179). */
export function editCampaignHref(id: string): string {
  return `${NEW_CAMPAIGN_PATH}?edit=${encodeURIComponent(id)}`;
}

/** The creation form, filled with a copy of the campaign `id`. */
export function copyCampaignHref(id: string): string {
  return `${NEW_CAMPAIGN_PATH}?from=${encodeURIComponent(id)}`;
}

/** Link to the page of the campaign `id`. */
export function campaignHref(id: string): string {
  return `/campaigns/view/?id=${encodeURIComponent(id)}`;
}

/** The approval queue and the remediation audit log (ADR-0045). */
export const APPROVALS_PATH = "/remediation/approvals/";
export const AUDIT_PATH = "/remediation/audit/";

/** The script library and automation rules (ADR-0189). */
export const SCRIPTS_PATH = "/remediation/scripts/";
export const AUTOMATION_PATH = "/remediation/automation/";

/** Link to the page of the library script `id`. */
export function scriptHref(id: string): string {
  return `/remediation/scripts/view/?id=${encodeURIComponent(id)}`;
}

/** Link to the page of the script run `id`, with each server's output. */
export function scriptRunHref(id: string): string {
  return `/remediation/runs/view/?id=${encodeURIComponent(id)}`;
}

/** Link to the remediation audit log, filtered to one incident when given. */
export function auditHref(filters: { incident?: string } = {}): string {
  return filters.incident ? `${AUDIT_PATH}?incident=${encodeURIComponent(filters.incident)}` : AUDIT_PATH;
}
