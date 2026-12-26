// The demo's additional repositories (ADR-0238): Grafana for the whole
// datacenter, Docker on the servers that run containers, and one that failed.

import type { AssignedRepository, RepositoryStatus, ServerRepositories, SiteRepositories } from "../api";

import { DATACENTER, type DemoServer, SERVERS, isWindows } from "./fleet";
import { REPOSITORIES } from "./repositories";

/** The one of the Repositories page called `name`, as an assignment shows it. */
function assigned(name: string): AssignedRepository {
  const r = REPOSITORIES.find((one) => one.name === name)!;
  return {
    repository_id: r.id,
    name,
    delivery: r.delivery,
    family: r.family,
    url: r.url,
    suite: r.suite,
    components: r.components,
    key_fingerprint: r.key.fingerprint,
    credentials: r.credentials,
  };
}

const GRAFANA = assigned("Grafana");
const DOCKER = assigned("Docker CE, Ubuntu 24.04");
const POSTGRESQL = assigned("PostgreSQL, Debian 12");
const INTERNAL = assigned("Internal tools");

const APPLIED: RepositoryStatus = { state: "applied", code: null, message: null };

/** Each server's own, by host name. */
const OWN: Record<string, [AssignedRepository, RepositoryStatus][]> = {
  "app-01": [[DOCKER, APPLIED]],
  "db-01": [[POSTGRESQL, APPLIED]],
  "db-02": [[POSTGRESQL, { state: "pending", code: "sending", message: "The change is on its way to the server." }]],
  "log-01": [[INTERNAL, {
    state: "failed",
    code: "failed",
    message: "E: Failed to fetch https://packages.example.com/debian/dists/bookworm/InRelease  Could not resolve 'packages.example.com'",
  }]],
};

/** Where Grafana, the datacenter's, stands on `s`. */
function onSite(s: DemoServer): RepositoryStatus {
  if (isWindows(s)) return { state: "impossible", code: "windows", message: "Windows servers don't use apt or dnf repositories." };
  if (s.os_family === "rhel") return { state: "impossible", code: "other_family", message: "This server doesn't use apt, which this repository is for." };
  if (s.status === "offline") return { state: "pending", code: "offline", message: "The server was offline. The change is sent again when it connects." };
  return APPLIED;
}

export function repositoriesOf(s: DemoServer): ServerRepositories {
  const own = (OWN[s.hostname] ?? []).map(([r, status]) => ({ ...r, ...status, assigned_to: "server" as const }));
  const site = s.site_id === DATACENTER.id ? [{ ...GRAFANA, ...onSite(s), assigned_to: "site" as const }] : [];
  return { repositories: [...own, ...site].sort((a, b) => a.name.localeCompare(b.name)), leaving: [] };
}

export function siteRepositoriesOf(siteId: string): SiteRepositories {
  if (siteId !== DATACENTER.id) return { repositories: [] };
  const servers = SERVERS.filter((s) => s.site_id === siteId)
    .map((s) => ({ id: s.id, hostname: s.hostname, ...onSite(s) }))
    .sort((a, b) => a.hostname.localeCompare(b.hostname));
  return { repositories: [{ ...GRAFANA, servers }] };
}
