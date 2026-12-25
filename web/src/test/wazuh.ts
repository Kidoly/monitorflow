import type { WazuhConnection, WazuhServer, WazuhServerList, WazuhSide } from "@/lib/api";

/** A service of Wazuh that answers. */
export const side = (overrides: Partial<WazuhSide> = {}): WazuhSide => ({
  url: "https://wazuh.example.com:55000",
  user: "monitorflow",
  fingerprint: null,
  password_error: null,
  last_success_at: "2026-12-24T09:00:00Z",
  error: null,
  error_reason: null,
  failing_since: null,
  ...overrides,
});

/** A saved Wazuh connection that works. */
export const wazuh = (overrides: Partial<WazuhConnection> = {}): WazuhConnection => ({
  enabled: true,
  api: side(),
  indexer: side({ url: "https://wazuh.example.com:9200" }),
  dashboard_url: null,
  version: "4.14.12",
  outage_since: null,
  created_at: "2026-12-24T08:00:00Z",
  updated_at: "2026-12-24T08:00:00Z",
  ...overrides,
});

/** A server whose agent is connected. */
export const row = (hostname: string, overrides: Partial<WazuhServer> = {}): WazuhServer => ({
  server_id: `id-${hostname}`,
  hostname,
  site_id: "site-1",
  site_name: "Paris",
  customer_id: "c1",
  customer_name: "acme",
  state: "connected",
  chosen: false,
  agent: { id: "001", name: hostname, version: "4.14.12", last_keep_alive: "2026-12-24T09:00:00Z" },
  candidate: null,
  vulnerabilities: { critical: 0, high: 0, medium: 0, low: 0 },
  alerts: { critical: 0, high: 0 },
  ...overrides,
});

export const list = (servers: WazuhServer[], overrides: Partial<WazuhServerList> = {}): WazuhServerList => ({
  enabled: true,
  read_at: "2026-12-24T09:00:00Z",
  failing_since: null,
  indexer: true,
  indexer_failing_since: null,
  outage_since: null,
  dashboard_url: null,
  servers,
  ...overrides,
});
