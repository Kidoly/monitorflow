// The demo's additional repositories (ADR-0238): Grafana for the whole
// datacenter, Docker on the servers that run containers, and one that failed.

import type { AssignedRepository, RepositoryChoice, RepositoryStatus, ServerRepositories, SiteRepositories } from "../api";

import { DATACENTER, type DemoServer, SERVERS, demoId, isWindows } from "./fleet";

const repository = (
  n: number,
  name: string,
  family: "apt" | "dnf",
  url: string,
  suite: string,
  components: string[],
  credentials = false,
): AssignedRepository => ({
  repository_id: demoId(48, n),
  name,
  delivery: "direct",
  family,
  url,
  suite,
  components,
  key_fingerprint: n.toString(16).toUpperCase().padStart(2, "A").repeat(20),
  credentials,
});

const GRAFANA = repository(1, "Grafana", "apt", "https://apt.grafana.com", "stable", ["main"]);
const DOCKER = repository(2, "Docker", "apt", "https://download.docker.com/linux/ubuntu", "noble", ["stable"]);
const POSTGRESQL = repository(3, "PostgreSQL", "apt", "https://apt.postgresql.org/pub/repos/apt", "bookworm-pgdg", ["main"]);
const GITLAB = repository(4, "GitLab Runner", "apt", "https://packages.gitlab.com/runner/gitlab-runner/debian", "bookworm", ["main"]);
const DOCKER_EL = repository(5, "Docker (EL 9)", "dnf", "https://download.docker.com/linux/centos/$releasever/$basearch/stable", "", []);

export const REPOSITORY_CHOICES: RepositoryChoice[] = [DOCKER, DOCKER_EL, GITLAB, GRAFANA, POSTGRESQL].map((r) => ({
  id: r.repository_id,
  name: r.name,
  family: r.family,
  url: r.url,
  suite: r.suite,
}));

const APPLIED: RepositoryStatus = { state: "applied", code: null, message: null };

/** Each server's own, by host name. */
const OWN: Record<string, [AssignedRepository, RepositoryStatus][]> = {
  "app-01": [[DOCKER, APPLIED]],
  "db-01": [[POSTGRESQL, APPLIED]],
  "db-02": [[POSTGRESQL, { state: "pending", code: "sending", message: "The change is on its way to the server." }]],
  "log-01": [[GITLAB, {
    state: "failed",
    code: "failed",
    message: "E: Failed to fetch https://packages.gitlab.com/runner/gitlab-runner/debian/dists/bookworm/InRelease  Could not resolve 'packages.gitlab.com'",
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
