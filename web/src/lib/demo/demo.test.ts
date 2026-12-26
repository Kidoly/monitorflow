import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { t } from "@/i18n";
import { setActiveLocale } from "@/i18n/locale";

import { ApiError, api, describeError } from "../api";
import { presence } from "../serverState";

import { SERVERS } from "./fleet";

describe("static demo", () => {
  beforeEach(() => {
    vi.stubEnv("NEXT_PUBLIC_MONITORFLOW_DEMO", "1");
  });
  afterEach(() => {
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
  });

  it("answers reads from the made-up data, never the network", async () => {
    const fetchMock = vi.fn<typeof fetch>();
    vi.stubGlobal("fetch", fetchMock);
    const me = await api.me();
    expect(me.username).toBe("demo");
    const { servers } = await api.servers();
    expect(servers.length).toBe(SERVERS.length);
    expect(servers.map((s) => s.hostname)).toContain("db-02");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("shows the audit log's hash chain intact", async () => {
    const chain = await api.auditChain();
    expect(chain.valid).toBe(true);
    expect(chain.broken_at).toBeNull();
  });

  it("answers the software catalogue of the campaigns, shared entries included", async () => {
    const { software } = await api.softwareCatalog();
    expect(software.map((e) => e.name)).toEqual(["7-Zip", "nginx", "Firefox"]);
    expect(software.some((e) => e.customer_id === null)).toBe(true);
  });

  it("answers package repositories, their templates and keys", async () => {
    const { repositories } = await api.repositories();
    const { mirrors } = await api.mirrors();
    const mirrored = repositories.filter((r) => r.delivery === "mirror");
    expect(mirrored).toHaveLength(1);
    expect(mirrors.map((m) => m.id)).toContain(mirrored[0]!.mirror_id);
    const { templates } = await api.repositoryTemplates();
    for (const template of templates) {
      expect((await api.readRepositoryKey({ template: template.key })).fingerprint).toBe(template.fingerprint);
    }
    await expect(api.removeRepository(repositories[0]!.id)).rejects.toMatchObject({ status: 405, code: "demo" });
  });

  it("answers the SNMP and HaloPSA settings pages: built-in lookups, no MIB, no connection", async () => {
    const { lookups } = await api.snmpLookups();
    expect(lookups.map((l) => l.name)).toContain("Interface status (IF-MIB)");
    expect(lookups.every((l) => l.builtin && !l.can_change)).toBe(true);
    expect((await api.snmpMibs()).mibs).toEqual([]);
    expect((await api.psaConnection()).connection).toBeNull();
  });

  it("shows a Wazuh whose lists agree with its counts", async () => {
    expect((await api.me()).wazuh).toBe(true);
    const { servers } = await api.wazuhServers();
    expect(servers).toHaveLength(SERVERS.length);
    const states = new Set(servers.map((s) => s.state));
    expect(states).toEqual(new Set(["connected", "disconnected", "missing", "to_confirm", "excluded"]));
    for (const row of servers.filter((s) => s.vulnerabilities)) {
      const { critical, high, medium, low } = row.vulnerabilities!;
      const { total } = await api.serverWazuhVulnerabilities(row.server_id);
      expect(total, row.hostname).toBe(critical + high + medium + low);
    }
    await expect(api.linkWazuhAgent(servers[0]!.server_id, { state: "excluded" })).rejects.toBeInstanceOf(ApiError);
  });

  it("keeps endpoints consistent: the open incidents match the fleet's states", async () => {
    const { incidents } = await api.incidents({ state: "open" });
    const summary = await api.serverSummary({ customerId: null, siteId: null });
    expect(incidents.length).toBe(summary.critical + summary.warning + summary.acknowledged + summary.offline);
    const { approvals } = await api.approvals();
    expect(approvals[0]?.hostname).toBe("db-02");
    expect(incidents.some((i) => i.id === approvals[0]?.alert_incident_id)).toBe(true);
  });

  it("shows on the fleet which servers are offline, their incidents left to the Incidents page", async () => {
    const { servers } = await api.servers();
    const offline = servers.filter((s) => presence(s) !== "online").map((s) => s.hostname);
    expect(offline).toEqual(["app-04"]);
    // db-02 has a critical incident and is online: the fleet says online (ADR-0197).
    expect(presence(servers.find((s) => s.hostname === "db-02")!)).toBe("online");
  });

  it("draws curves relative to now", async () => {
    const end = new Date();
    const start = new Date(end.getTime() - 3600_000);
    const { series } = await api.queryRange({ serverId: SERVERS[0]!.id, metric: "monitorflow_cpu_usage_ratio", start, end, step: 60 });
    const values = series[0]!.points.map(([, v]) => v);
    expect(values.length).toBeGreaterThan(50);
    expect(values.every((v) => v !== null && v > 0 && v < 1)).toBe(true);
  });

  it("shows a report sent every month, next on the first of a month", async () => {
    const [schedule, ...others] = (await api.reportSchedules()).schedules;
    expect(others).toEqual([]);
    expect(new Date(schedule!.next_send_at).getDate()).toBe(1);
    expect(Date.parse(schedule!.next_send_at)).toBeGreaterThan(Date.parse(schedule!.last_sent_at!));
  });

  it("refuses a write in the reader's language, with one full stop wherever a page shows it", async () => {
    setActiveLocale("fr");
    const error = await api.startBackup().then(
      () => null,
      (e: unknown) => e as ApiError,
    );
    const words = "Ceci est une démo : les modifications ne sont pas enregistrées";
    expect(describeError(error)).toBe(`${words}.`);
    // The Backups page puts the message in a sentence of its own.
    expect(t("backups.cannot", { message: error!.message })).toBe(`Sauvegarde impossible : ${words}.`);
  });

  it("refuses every write with the demo message, in the reader's words", async () => {
    const refusals = await Promise.allSettled([
      api.approve("x"),
      api.resolveIncident("x"),
      api.createSilence({ scope: "all", ends_at: new Date().toISOString(), reason: "test" }),
      api.removeUser("x"),
      api.setMirrorMode("x", "full"),
      api.sendRemediationMessage("x", "Is the disk still filling?"),
      api.logout(),
    ]);
    for (const result of refusals) {
      expect(result.status).toBe("rejected");
      const error = (result as PromiseRejectedResult).reason as unknown;
      expect(error).toBeInstanceOf(ApiError);
      expect((error as ApiError).message).toBe("This is a demo: changes are not saved");
      expect(describeError(error)).toBe("This is a demo: changes are not saved.");
    }
  });

  it("makes up an install command for the example address, and keeps nothing", async () => {
    const { keys, pending_hosts } = await api.installKeys();
    expect(keys.filter((k) => k.state === "active")).toHaveLength(2);
    expect(pending_hosts[0]?.source).toBe("192.0.2.47");
    const key = await api.createInstallKey({ site_id: keys[0]!.site_id, ttl_s: 7 * 86_400, require_approval: true });
    expect(key.upstream_url).toBe("https://monitorflow.example.com:7443");
    expect(key.require_approval).toBe(true);
    const days = (Date.parse(key.expires_at) - Date.parse(key.created_at)) / 86_400_000;
    expect(days).toBe(7);
    // No release files in a static demo: the command downloads from GitHub.
    expect(key.install.source).toBe("github");
    expect((await api.installKeys()).keys).toHaveLength(keys.length);
  });

  it("lists the tools an import reads", async () => {
    const { sources } = await api.importSources();
    expect(sources.map((s) => s.name)).toEqual(["Zabbix", "Prometheus", "PRTG"]);
    expect((await api.imports()).imports).toEqual([]);
  });

  it("answers an unknown read with a 404 rather than a wrong shape", async () => {
    await expect(api.server("missing")).rejects.toMatchObject({ status: 404 });
  });
});

describe("without the demo flag", () => {
  it("leaves fetch to the API untouched", async () => {
    vi.stubEnv("NEXT_PUBLIC_MONITORFLOW_DEMO", "");
    const fetchMock = vi.fn<typeof fetch>(async () => new Response(JSON.stringify({ id: "u1", username: "alice", roles: [] }), { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);
    const me = await api.me();
    expect(me.username).toBe("alice");
    expect(fetchMock).toHaveBeenCalledOnce();
    expect(fetchMock.mock.calls[0]![0]).toBe("/api/auth/me");
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
  });
});

describe("static demo uptime", () => {
  beforeEach(() => {
    vi.stubEnv("NEXT_PUBLIC_MONITORFLOW_DEMO", "1");
  });
  afterEach(() => {
    vi.unstubAllEnvs();
  });

  it("shows a few outages on the uptime page, each in its windows and bars", async () => {
    const { rows } = await api.uptime({ time_zone: "UTC" });
    const app = rows.find((r) => r.name === "app-04")!;
    expect(app.outages).toBe(1);
    expect(app.days.at(-1)!.down_seconds).toBe(2_520);
    expect(app.windows.day).toBeLessThan(99);
    expect(app.windows.quarter).toBeGreaterThan(99.9);
    const web = rows.find((r) => r.name === "web-01")!;
    expect(web.windows).toEqual({ day: 100, week: 100, month: 100, quarter: 100 });
    expect(web.days.every((d) => d.down_seconds === 0)).toBe(true);
  });

  it("gives the report the same outages as the uptime", async () => {
    const to = new Date();
    const report = await api.availability({ from: new Date(to.getTime() - 91 * 86_400_000).toISOString(), to: to.toISOString() });
    const { rows } = await api.uptime({ time_zone: "UTC" });
    expect(report.machines.map((m) => [m.name, m.numbers.outages])).toEqual(rows.map((r) => [r.name, r.outages]));
    expect(report.summary.outages).toBe(report.machines.flatMap((m) => m.outage_list).length);
  });
});

describe("static demo network scans", () => {
  beforeEach(() => {
    vi.stubEnv("NEXT_PUBLIC_MONITORFLOW_DEMO", "1");
  });
  afterEach(() => {
    vi.unstubAllEnvs();
  });

  it("lists the scans, their results and where they run from", async () => {
    const { scans } = await api.networkScans();
    expect(scans.map((s) => s.name)).toEqual(["Datacenter network", "Branch office network"]);
    const [datacenter, branch] = scans;
    const done = await api.networkScanResults(datacenter!.id);
    expect(done.current).toBeNull();
    expect(done.run?.answered).toBe(done.hosts.length);
    expect(new Set(done.hosts.map((h) => h.proposal.action))).toEqual(
      new Set(["agent", "snmp_device", "device", "monitored", "dismissed"]),
    );
    const running = await api.networkScanResults(branch!.id);
    expect(running.current?.state).toBe("running");
    const { probes } = await api.siteProbes(branch!.site_id);
    expect(probes.find((p) => p.default)?.relay_id).toBe(branch!.probe_relay_id);
    await expect(api.networkScan("nope")).rejects.toMatchObject({ status: 404 });
  });

  it("previews a scan as the server would, and lists a site's networks", async () => {
    const { scans } = await api.networkScans();
    const preview = await api.previewNetworkScan({ site_id: scans[0]!.site_id, targets: ["192.0.2.0/24"] });
    expect([preview.addresses, preview.tries_per_address, preview.seconds]).toEqual([254, 12, 77]);
    const tooMany = await api.previewNetworkScan({ site_id: scans[0]!.site_id, targets: ["10.0.0.0/8"] });
    expect(tooMany.seconds).toBeNull();
    const { networks } = await api.siteNetworks(scans[0]!.site_id);
    expect(networks[0]?.network).toBe("192.0.2.0/24");
  });
});
