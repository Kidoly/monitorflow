// Network scans of the demo (ADR-0154): a daily scan of the datacenter
// from the central server, done, and a weekly scan of the branch office
// from its relay, running. Addresses are in documentation ranges.

import type {
  NetworkScan,
  NetworkScanHost,
  NetworkScanPreview,
  NetworkScanPreviewRequest,
  NetworkScanProposal,
  NetworkScanResults,
  NetworkScanRun,
  Probe,
  SiteNetwork,
} from "../api";

import { MAX_ADDRESSES, countAddresses } from "../addresses";

import { BRANCH, DATACENTER, RELAY, SERVERS, demoId, serverByName } from "./fleet";
import { DAY, HOUR, ago } from "./time";

const DEFAULT_PORTS = [22, 23, 80, 135, 139, 443, 445, 3389, 5985, 8080, 8443];

function run(n: number, fields: Partial<NetworkScanRun>): NetworkScanRun {
  return {
    id: demoId(20, n),
    state: "done",
    trigger: "schedule",
    queued_at: ago(0),
    started_at: null,
    finished_at: null,
    addresses: 254,
    scanned: 254,
    answered: 0,
    compared: true,
    new: 0,
    gone: [],
    dropped: 0,
    ping_error: null,
    error: null,
    ...fields,
  };
}

type HostSpec = Partial<Omit<NetworkScanHost, "proposal">> & { address: string; proposal: Partial<NetworkScanProposal> };

function host({ proposal, ...spec }: HostSpec): NetworkScanHost {
  return {
    ping: true,
    rtt_seconds: 0.0008,
    ports: [],
    name: null,
    mac: null,
    snmp: false,
    snmp_description: null,
    snmp_name: null,
    snmp_object_id: null,
    snmp_groups: [],
    new: false,
    ...spec,
    proposal: {
      action: "device",
      os: null,
      monitored_by: null,
      name: spec.name ?? spec.snmp_name ?? spec.address,
      template: null,
      checks: [],
      ...proposal,
    },
  };
}

const ping = { kind: "ping", name: "ping", port: null } as const;
const port = (n: number) => ({ kind: "port", name: `port_${n}`, port: n }) as const;
const snmp = (name: string) => ({ kind: "snmp", name, port: null }) as const;

/** A server of the fleet, recognised as monitored. */
function watched(hostname: string, address: string, ports: number[], by: "mac" | "name"): NetworkScanHost {
  const server = serverByName(hostname);
  return host({
    address,
    ports,
    name: `${hostname}.example.com`,
    mac: by === "mac" ? `52:54:00:12:34:${address.split(".")[3]!.padStart(2, "0").slice(-2)}` : null,
    proposal: { action: "monitored", monitored_by: { server_id: server.id, name: hostname, matched_by: by } },
  });
}

const DATACENTER_HOSTS: NetworkScanHost[] = [
  host({
    address: "192.0.2.2",
    ports: [22, 443],
    snmp: true,
    snmp_description: "Layer 3 switch, 48 ports, firmware 17.9.4",
    snmp_name: "sw-core-01",
    snmp_object_id: "1.3.6.1.4.1.9.1.2494",
    snmp_groups: ["interfaces", "temperature"],
    proposal: { action: "snmp_device", template: "switch", checks: [ping, snmp("snmp"), snmp("snmp_if"), snmp("snmp_temp")] },
  }),
  host({
    address: "192.0.2.5",
    ports: [80],
    snmp: true,
    snmp_description: "UPS network card, 3 kVA",
    snmp_name: "ups-rack-a",
    snmp_groups: ["ups"],
    proposal: { action: "snmp_device", template: "ups", checks: [ping, snmp("snmp"), snmp("snmp_ups")] },
  }),
  host({
    address: "192.0.2.60",
    ports: [22, 80],
    name: "staging-01.example.com",
    new: true,
    proposal: { action: "agent", os: "linux", checks: [ping, port(22), port(80)] },
  }),
  host({
    address: "192.0.2.61",
    ports: [135, 139, 445, 3389],
    name: "ts-01.example.com",
    proposal: { action: "agent", os: "windows", checks: [ping, port(135), port(139), port(445), port(3389)] },
  }),
  host({
    address: "192.0.2.70",
    ports: [80, 443],
    name: "printer-2f.example.com",
    snmp: true,
    snmp_description: "Laser printer, 45 pages a minute",
    snmp_name: "printer-2f",
    snmp_groups: ["interfaces", "printer"],
    proposal: { action: "snmp_device", template: "printer", checks: [ping, snmp("snmp"), snmp("snmp_printer")] },
  }),
  host({
    address: "192.0.2.80",
    ports: [80, 443],
    name: "cam-lobby.example.com",
    new: true,
    proposal: { action: "device", checks: [ping, port(80), port(443)] },
  }),
  host({
    address: "192.0.2.90",
    ping: false,
    rtt_seconds: null,
    ports: [8080],
    name: "display-room-3.example.com",
    proposal: { action: "dismissed", checks: [port(8080)] },
  }),
  watched("web-01", "192.0.2.10", [22, 80, 443], "mac"),
  watched("db-01", "192.0.2.16", [22], "mac"),
  watched("git-01", "192.0.2.25", [22, 80, 443], "name"),
  watched("dc-01", "192.0.2.31", [135, 139, 445, 3389, 5985], "mac"),
  watched("files-01", "192.0.2.33", [135, 139, 445, 3389, 5985], "mac"),
];

const DATACENTER_RUN = run(1, {
  queued_at: ago(3 * HOUR + 3),
  started_at: ago(3 * HOUR + 3),
  finished_at: ago(3 * HOUR),
  answered: DATACENTER_HOSTS.length,
  new: DATACENTER_HOSTS.filter((h) => h.new).length,
  gone: ["192.0.2.88"],
});

const BRANCH_HOSTS: NetworkScanHost[] = [
  watched("br-dc-01", "198.51.100.46", [135, 139, 445, 3389, 5985], "mac"),
  watched("br-web-01", "198.51.100.48", [22, 80, 443], "mac"),
  host({
    address: "198.51.100.30",
    ports: [80, 443],
    snmp: true,
    snmp_description: "Multifunction printer",
    snmp_name: "br-printer-01",
    snmp_groups: ["printer"],
    proposal: { action: "snmp_device", template: "printer", checks: [ping, snmp("snmp"), snmp("snmp_printer")] },
  }),
];

const BRANCH_DONE = run(2, {
  queued_at: ago(7 * DAY + 4),
  started_at: ago(7 * DAY + 4),
  finished_at: ago(7 * DAY),
  answered: BRANCH_HOSTS.length,
});

const BRANCH_RUNNING = run(3, {
  state: "running",
  queued_at: ago(2),
  started_at: ago(2),
  scanned: 96,
  compared: false,
});

export const SCANS: NetworkScan[] = [
  {
    id: demoId(21, 1),
    site_id: DATACENTER.id,
    site_name: DATACENTER.name,
    name: "Datacenter network",
    targets: ["192.0.2.0/24"],
    addresses: 254,
    ports: DEFAULT_PORTS,
    probe: "central",
    probe_relay_id: null,
    probe_key: "central",
    every: "day",
    notify: true,
    snmp: null,
    created_at: ago(40 * DAY),
    updated_at: ago(40 * DAY),
    last_run: DATACENTER_RUN,
  },
  {
    id: demoId(21, 2),
    site_id: BRANCH.id,
    site_name: BRANCH.name,
    name: "Branch office network",
    targets: ["198.51.100.0/24"],
    addresses: 254,
    ports: DEFAULT_PORTS,
    probe: "relay",
    probe_relay_id: RELAY.id,
    probe_key: RELAY.peer_id,
    every: "week",
    notify: false,
    snmp: { version: "v3", port: 161, user: "monitor", auth_protocol: "sha256", priv_protocol: "aes" },
    created_at: ago(30 * DAY),
    updated_at: ago(30 * DAY),
    last_run: BRANCH_RUNNING,
  },
];

const RESULTS: Record<string, NetworkScanResults> = {
  [SCANS[0]!.id]: { run: DATACENTER_RUN, current: null, hosts: DATACENTER_HOSTS },
  [SCANS[1]!.id]: { run: BRANCH_DONE, current: BRANCH_RUNNING, hosts: BRANCH_HOSTS },
};

/** The results of scan `id`, or `undefined` when there is no such scan. */
export const scanResults = (id: string): NetworkScanResults | undefined => RESULTS[id];

/** Where checks and scans of site `id` can run from: the central server, then its relay. */
export function probesOf(id: string): Probe[] {
  const central: Probe = { probe: "central", relay_id: null, key: "central", name: null, online: true, default: true };
  if (id !== RELAY.site_id) return [central];
  return [
    { ...central, default: false },
    { probe: "relay", relay_id: RELAY.id, key: RELAY.peer_id, name: RELAY.name, online: true, default: true },
  ];
}

/**
 * The networks of site `id`'s servers: one /24 per site. The demo's are
 * documentation ranges, which a real central server would leave out as
 * not private.
 */
export function networksOf(id: string): SiteNetwork[] {
  const servers = SERVERS.filter((s) => s.site_id === id);
  if (servers.length === 0) return [];
  const network = id === BRANCH.id ? "198.51.100.0/24" : "192.0.2.0/24";
  const names = servers.map((s) => s.hostname).sort();
  return [{ network, servers: servers.length, devices: 0, names: names.slice(0, 3), assumed: false }];
}

/**
 * What the server's preview would answer, worked out as netscan::estimate
 * does: chunks of 16 addresses, 50 tries a second, 4 s per set of SNMP
 * credentials on a silent address. The demo's devices have none, so only
 * the scan's own set counts.
 */
export function previewOf(body: NetworkScanPreviewRequest): NetworkScanPreview {
  const counted = countAddresses(body.targets);
  const addresses = counted ? Number(counted.count) : 0;
  const ports = body.ports ?? DEFAULT_PORTS;
  const sets = body.snmp ? 1 : 0;
  const per = 1 + ports.length + sets;
  const problem = !counted
    ? "an entry is not an IP address, block or range"
    : addresses > MAX_ADDRESSES
      ? `a scan tries at most ${MAX_ADDRESSES} addresses, a /22`
      : null;
  const chunk = (n: number) => Math.max((n * per) / 50, 4 * sets) + 1;
  const seconds = Math.floor(addresses / 16) * chunk(16) + (addresses % 16 ? chunk(addresses % 16) : 0);
  return {
    addresses,
    max_addresses: MAX_ADDRESSES,
    ports,
    snmp_sets: sets,
    tries_per_address: per,
    tries: addresses * per,
    rate: 50,
    seconds: problem ? null : Math.ceil(seconds),
    problem,
  };
}
