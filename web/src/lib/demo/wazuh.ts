// Wazuh in the demo (ADR-0247): a made-up installation beside the made-up
// fleet. Most servers have an agent; one lost it, two never had one, one
// is to confirm. The CVE identifiers are public ones, their hosts are not.

import type { WazuhAgent, WazuhAlerts, WazuhConnection, WazuhReading, WazuhServer, WazuhServerList, WazuhServerState, WazuhState, WazuhVulnerabilities, WazuhVulnerability } from "../api";

import { SERVERS } from "./fleet";
import { DAY, HOUR, ago } from "./time";

const VERSION = "4.14.12";
const DASHBOARD = "https://wazuh.example.com";

const STATES: Record<string, WazuhState> = {
  "app-04": "disconnected",
  "build-01": "disconnected",
  "print-01": "missing",
  "br-backup-01": "missing",
  "br-web-01": "to_confirm",
  "log-01": "excluded",
};

const known = (hostname: string) => STATES[hostname] ?? "connected";
const agentId = (n: number) => String(n + 1).padStart(3, "0");

const cve = (id: string, severity: string, score: number, name: string, version: string, fixed: string, days: number): WazuhVulnerability => ({
  id,
  severity,
  score,
  package: name,
  version,
  condition: `Package less than ${fixed}`,
  detected_at: ago(days * DAY),
  published_at: null,
  reference: `https://nvd.nist.gov/vuln/detail/${id}`,
});

const FOUND: Record<string, WazuhVulnerability[]> = {
  "git-01": [
    cve("CVE-2023-38408", "critical", 9.8, "openssh", "8.7p1-29.el9", "8.7p1-30.el9_2", 40),
    cve("CVE-2024-6387", "high", 8.1, "openssh", "8.7p1-29.el9", "8.7p1-38.el9_4.1", 40),
    cve("CVE-2023-4911", "high", 7.8, "glibc", "2.34-60.el9", "2.34-60.el9_2.7", 40),
  ],
  "api-01": [
    cve("CVE-2024-6387", "high", 8.1, "openssh-server", "1:8.9p1-3ubuntu0.6", "1:8.9p1-3ubuntu0.10", 12),
    cve("CVE-2023-48795", "medium", 5.9, "openssh-server", "1:8.9p1-3ubuntu0.3", "1:8.9p1-3ubuntu0.6", 12),
  ],
  "web-02": [cve("CVE-2023-44487", "high", 7.5, "nginx", "1.22.1-9", "1.22.1-9+deb12u1", 6)],
  "mail-01": [cve("CVE-2023-51764", "medium", 5.3, "postfix", "2:3.5.9-19.el9", "2:3.5.9-24.el9", 21)],
};

function countsOf(hostname: string) {
  const counts = { critical: 0, high: 0, medium: 0, low: 0 };
  for (const v of FOUND[hostname] ?? []) counts[v.severity as keyof typeof counts] += 1;
  return counts;
}

const reading = (): WazuhReading => ({
  enabled: true,
  read_at: ago(1),
  failing_since: null,
  indexer: true,
  indexer_failing_since: null,
  outage_since: null,
  dashboard_url: DASHBOARD,
});

const ROWS: WazuhServer[] = SERVERS.map((s, n) => {
  const state = known(s.hostname);
  const agent = { id: agentId(n), name: s.hostname, version: VERSION, last_keep_alive: state === "disconnected" ? ago(14) : ago(0) };
  const sure = state === "connected" || state === "disconnected";
  return {
    server_id: s.id,
    hostname: s.hostname,
    site_id: s.site_id,
    site_name: s.site_name,
    customer_id: s.customer_id,
    customer_name: s.customer_name,
    state,
    chosen: state === "excluded",
    agent: sure ? agent : null,
    candidate: state === "to_confirm" ? agent : null,
    vulnerabilities: sure ? countsOf(s.hostname) : null,
    alerts: sure ? { critical: 0, high: 0 } : null,
  };
});

export function wazuhConnection(): WazuhConnection {
  const side = (port: number) => ({
    url: `${DASHBOARD}:${port}`,
    user: "monitorflow",
    fingerprint: null,
    password_error: null,
    last_success_at: ago(1),
    error: null,
    error_reason: null,
    failing_since: null,
  });
  return {
    enabled: true,
    api: side(55000),
    indexer: side(9200),
    dashboard_url: DASHBOARD,
    version: VERSION,
    outage_since: null,
    created_at: ago(90 * DAY),
    updated_at: ago(90 * DAY),
  };
}

export const wazuhServers = (): WazuhServerList => ({ ...reading(), servers: ROWS });

export const wazuhServer = (id: string): WazuhServerState => ({ ...reading(), server: ROWS.find((r) => r.server_id === id) ?? null });

export function wazuhAgents(): { agents: WazuhAgent[] } {
  const agents = SERVERS.flatMap((s, n) => {
    const state = known(s.hostname);
    if (state === "missing" || state === "excluded") return [];
    return {
      id: agentId(n),
      name: s.hostname,
      addresses: [s.address],
      status: state === "disconnected" ? "disconnected" : "active",
      version: VERSION,
      platform: s.os_family,
      last_keep_alive: ago(state === "disconnected" ? 14 : 0),
      server_id: state === "to_confirm" ? null : s.id,
      server_name: state === "to_confirm" ? null : s.hostname,
    };
  });
  return { agents };
}

const hostnameOf = (id: string) => ROWS.find((r) => r.server_id === id)?.hostname ?? "";

export function wazuhVulnerabilities(id: string): WazuhVulnerabilities {
  const vulnerabilities = FOUND[hostnameOf(id)] ?? [];
  return { vulnerabilities, total: vulnerabilities.length };
}

export function wazuhAlerts(id: string): WazuhAlerts {
  const alerts =
    hostnameOf(id) === "git-01"
      ? [
          {
            at: ago(20 * HOUR),
            severity: "high",
            level: 12,
            title: "Multiple authentication failures followed by a success.",
            rule_id: "40112",
            techniques: ["T1078", "T1110"],
          },
        ]
      : [];
  return { alerts, total: alerts.length, days: 7 };
}
