import { describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import type { EffectiveSensor, EffectiveThreshold } from "./api";
import {
  CHECK_TYPES,
  DEVICE_CHECK_TYPES,
  onSystem,
  checkErrors,
  checkName,
  checkRequests,
  checkTitle,
  describeThreshold,
  formOf,
  pluginCheckTypes,
  shapeFor,
  shapeOf,
  thresholdRequest,
} from "./alerts";

const DISK = "monitorflow_disk_used_ratio";

const rule = (overrides: Partial<EffectiveThreshold> = {}): EffectiveThreshold => ({
  origin: "default",
  threshold_id: null,
  metric: DISK,
  instance: null,
  enabled: true,
  comparison: ">",
  warning: 0.85,
  critical: 0.95,
  duration_s: 300,
  hysteresis: 0.02,
  ...overrides,
});

const sensor = (kind: string, name: string, params: Record<string, string>): EffectiveSensor => ({
  origin: "server",
  entry_id: "e1",
  kind,
  name,
  instance: "",
  interval_ms: 60_000,
  timeout_ms: null,
  params,
});

const type = (kind: string) => CHECK_TYPES.find((t) => t.kind === kind)!;

describe("in French", () => {
  it("reads thresholds, kinds, titles and errors in French, and takes a decimal comma", () => {
    setActiveLocale("fr");
    const say = (r: EffectiveThreshold) => describeThreshold(shapeFor([], r), r);
    expect(say(rule())).toBe("Avertir quand un disque est au-dessus de 85\u00a0% de remplissage, critique au-dessus de 95\u00a0%, pendant 5 min.");
    const port = sensor("port", "port_443", { port: "443", host: "127.0.0.1" });
    const closed = rule({ metric: "monitorflow_port_443_up", comparison: "<", warning: null, critical: 1, duration_s: 60 });
    expect(describeThreshold(shapeFor([port], closed), closed)).toBe("Critique quand le port 443 est fermé pendant 1 min.");
    expect(type("port").label).toBe("Un port répond");
    expect(checkTitle(sensor("systemd", "service_nginx", { units: "nginx" }))).toBe("Service nginx");
    expect(checkTitle(sensor("hyperv", "hyperv", {}))).toBe("Machines virtuelles Hyper-V");
    expect(checkErrors(type("port"), { port: "", host: "127.0.0.1" })).toEqual({ port: "Renseignez le champ «\u00a0port\u00a0»." });
    const shape = shapeFor([], rule());
    expect(thresholdRequest(shape, rule(), { warning: "85,5", critical: "95", severity: "critical", minutes: "5" })).toMatchObject({
      request: { warning: 0.855, critical: 0.95 },
    });
  });
});

describe("thresholds in plain words", () => {
  it("reads the built-in defaults as sentences", () => {
    const say = (r: EffectiveThreshold) => describeThreshold(shapeFor([], r), r);
    expect(say(rule())).toBe("Warn when a disk is over 85% full, critical over 95%, for 5 min.");
    expect(say(rule({ instance: "/data", warning: null, duration_s: 0 }))).toBe("Critical when disk /data is over 95% full.");
    expect(
      say(rule({ metric: "monitorflow_memory_available_ratio", comparison: "<", warning: 0.1, critical: 0.05 })),
    ).toBe("Warn when available memory is under 10%, critical under 5%, for 5 min.");
    expect(say(rule({ metric: "monitorflow_cpu_usage_ratio", instance: "total", warning: 0.9, critical: null, duration_s: 600 }))).toBe(
      "Warn when CPU usage is over 90% for 10 min.",
    );
    expect(say(rule({ enabled: false }))).toBe("No alert on a disk.");
    const wait = rule({ metric: "monitorflow_diskio_wait_seconds", warning: 0.2, critical: null, duration_s: 600 });
    expect(say(wait)).toBe("Warn when the average wait of a disk is over 0.2 s for 10 min.");
    expect(say({ ...wait, instance: "sda" })).toBe("Warn when the average wait of disk sda is over 0.2 s for 10 min.");
    expect(say(rule({ metric: "monitorflow_cpu_load5", warning: 4, critical: null, duration_s: 0 }))).toBe(
      "Warn when Load average, 5 min is over 4.",
    );
  });

  it("reads a check's alert as an event, unless its values were changed by hand", () => {
    const port = sensor("port", "port_443", { port: "443", host: "127.0.0.1" });
    const closed = rule({ metric: "monitorflow_port_443_up", comparison: "<", warning: null, critical: 1, duration_s: 60 });
    expect(describeThreshold(shapeFor([port], closed), closed)).toBe("Critical when port 443 is closed for 1 min.");
    const log = sensor("log", "log_syslog", { path: "/var/log/syslog", pattern: "error" });
    const lines = rule({ metric: "monitorflow_log_syslog_matches", warning: 0, critical: null, duration_s: 0 });
    expect(describeThreshold(shapeFor([log], lines), lines)).toBe("Warning when /var/log/syslog gets a matching line.");
    const many = { ...lines, warning: 5 };
    expect(shapeFor([log], many).type).toBe("number");
  });

  it("reads a container's or node's state as an event, a count as a number (ADR-0235)", () => {
    const docker = { ...sensor("docker", "docker", {}), primary: { suffix: "container_running", per: "container" } };
    const stopped = rule({ metric: "monitorflow_docker_container_running", comparison: "<", warning: null, critical: 1, duration_s: 120 });
    expect(describeThreshold(shapeFor([docker], stopped), stopped)).toBe("Critical when a container is not running for 2 min.");
    expect(describeThreshold(shapeFor([docker], { ...stopped, instance: "web" }), { ...stopped, instance: "web" })).toBe(
      "Critical when container web is not running for 2 min.",
    );
    const nodes = { ...sensor("kubernetes", "k8s", {}), primary: { suffix: "node_ready", per: "node" } };
    expect(shapeOf([nodes], "monitorflow_k8s_node_ready", "worker-1")).toMatchObject({ type: "event", noun: "node worker-1", text: "is not ready" });
    expect(shapeOf([docker], "monitorflow_docker_containers_running", null).type).toBe("number");
    const proxmox = { ...sensor("proxmox", "proxmox", {}), primary: { suffix: "node_online", per: "node" } };
    const offline = rule({ metric: "monitorflow_proxmox_node_online", comparison: "<", warning: null, critical: 1, duration_s: 300 });
    expect(describeThreshold(shapeFor([proxmox], offline), offline)).toBe("Critical when a node is offline for 5 min.");
  });
});

describe("the threshold form", () => {
  const shape = shapeFor([], rule());

  it("prefills percentages and minutes, and builds the request", () => {
    const form = formOf(shape, rule());
    expect(form).toEqual({ warning: "85", critical: "95", severity: "critical", minutes: "5" });
    const result = thresholdRequest(shape, rule(), { ...form, warning: "70 %", critical: "", minutes: "2.5" });
    expect(result).toEqual({
      request: {
        metric: DISK,
        instance: null,
        comparison: ">",
        warning: 0.7,
        critical: null,
        duration_s: 150,
        hysteresis: 0.02,
        enabled: true,
      },
    });
  });

  it("says what is wrong, field by field", () => {
    const form = formOf(shape, rule());
    const errors = (changes: Partial<typeof form>) => {
      const result = thresholdRequest(shape, rule(), { ...form, ...changes });
      return "errors" in result ? result.errors : {};
    };
    expect(errors({ warning: "120" }).warning).toMatch(/0 to 100/);
    expect(errors({ warning: "", critical: "" }).warning).toMatch(/warning level, a critical level, or both/);
    expect(errors({ warning: "90", critical: "80" }).critical).toBe("The critical level must be at or above the warning level.");
    expect(errors({ minutes: "-1" }).minutes).toMatch(/0 to 1440/);
    const memory = rule({ metric: "monitorflow_memory_available_ratio", comparison: "<", warning: 0.1, critical: 0.05 });
    const below = thresholdRequest(shapeFor([], memory), memory, { ...formOf(shape, memory), warning: "5", critical: "10" });
    expect(below).toEqual({ errors: { critical: "The critical level must be at or below the warning level." } });
  });

  it("sets an event's fixed value on the chosen severity", () => {
    const port = sensor("port", "port_22", { port: "22" });
    const closed = rule({ metric: "monitorflow_port_22_up", comparison: "<", warning: null, critical: 1, hysteresis: 0 });
    const event = shapeFor([port], closed);
    const result = thresholdRequest(event, closed, { ...formOf(event, closed), severity: "warning", minutes: "0" });
    expect(result).toMatchObject({ request: { comparison: "<", warning: 1, critical: null, duration_s: 0 } });
  });
});

describe("adding a check", () => {
  it("adds an application check with its template's alerts (ADR-0183)", () => {
    const pg = CHECK_TYPES.find((t) => t.kind === "postgresql")!;
    const values = Object.fromEntries(pg.fields.map((f) => [f.key, f.initial ?? ""]));
    const { sensor, threshold, more } = checkRequests(pg, { ...values, password: "s3cret" }, 60_000);
    expect(sensor).toMatchObject({
      kind: "postgresql",
      name: "postgresql",
      default_alerts: true,
      params: { host: "127.0.0.1", port: "5432", user: "monitorflow", password: "s3cret", database: "postgres", tls: "prefer" },
    });
    expect(threshold).toBeNull();
    expect(more).toEqual([]);
    expect(CHECK_TYPES.find((t) => t.kind === "docker")).toMatchObject({ os: "linux", anyRunner: false, probe: false });
    expect(DEVICE_CHECK_TYPES.filter((t) => t.template).map((t) => t.kind)).toEqual(["postgresql", "mysql", "mssql", "redis", "jmx", "proxmox", "veeam", "kubernetes", "pbs"]);
    const mssql = CHECK_TYPES.find((t) => t.kind === "mssql")!;
    const mssqlValues = Object.fromEntries(mssql.fields.map((f) => [f.key, f.initial ?? ""]));
    expect(checkRequests(mssql, { ...mssqlValues, password: "pw" }, 60_000).sensor).toMatchObject({
      kind: "mssql",
      default_alerts: true,
      params: { host: "127.0.0.1", auth: "sql", password: "pw", tls: "prefer" },
    });
    // A named instance's port from SQL Server Browser, as the agent's
    // Windows account, with strict encryption (ADR-0183).
    const named = checkRequests(mssql, { ...mssqlValues, instance: "SALES", auth: "windows", tls: "strict" }, 60_000).sensor;
    expect(named.params).toEqual({ host: "127.0.0.1", instance: "SALES", auth: "windows", tls: "strict" });
    expect(mssql.fields.find((f) => f.key === "tls")!.options!.map((o) => o.value)).toEqual(["prefer", "verify", "strict", "off"]);
    const auth = (os: "linux" | "windows") => onSystem(mssql, os).fields.find((f) => f.key === "auth")!;
    expect(auth("windows").options!.map((o) => o.value)).toEqual(["sql", "windows"]);
    expect(auth("linux").options!.map((o) => o.value)).toEqual(["sql"]);
    // A device's check runs from a probe, which cannot sign in to Windows.
    expect(DEVICE_CHECK_TYPES.find((t) => t.kind === "mssql")!.fields.map((f) => f.key)).not.toContain("auth");
    expect(checkErrors(mssql, { ...mssqlValues, port: "0" })).toHaveProperty("port");
  });

  it("reads a restic repository every 10 minutes, its secrets under More options (ADR-0242)", () => {
    const restic = CHECK_TYPES.find((t) => t.kind === "restic")!;
    expect(restic).toMatchObject({ template: true, os: "linux", anyRunner: false, probe: false });
    expect(DEVICE_CHECK_TYPES.some((t) => t.kind === "restic")).toBe(false);
    const values = Object.fromEntries(restic.fields.map((f) => [f.key, f.initial ?? ""]));
    expect(checkErrors(restic, values)).toHaveProperty("repository");
    expect(checkErrors(restic, values)).toHaveProperty("password");
    const given = { ...values, repository: "s3:s3.example.com/backups", password: "pw", storage_user: "AKIA", storage_key: "sk" };
    const { sensor: request, threshold } = checkRequests(restic, given, 60_000);
    expect(request).toEqual({
      kind: "restic",
      name: "restic",
      interval_ms: 600_000,
      timeout_ms: 120_000,
      default_alerts: true,
      params: { repository: "s3:s3.example.com/backups", password: "pw", storage_user: "AKIA", storage_key: "sk", group_by: "host,paths" },
    });
    expect(threshold).toBeNull();
    expect(restic.fields.filter((f) => f.advanced).map((f) => f.key)).toEqual(["storage_user", "storage_key", "group_by"]);
    expect(restic.fields.filter((f) => f.input === "password").map((f) => f.key)).toEqual(["password", "storage_key"]);
    // Other checks keep the interval the form gives, without a timeout.
    expect(checkRequests(CHECK_TYPES.find((t) => t.kind === "redis")!, {}, 60_000).sensor).not.toHaveProperty("timeout_ms");
    expect(checkTitle(sensor("restic", "restic", { repository: "/srv/restic" }))).toBe("restic backups to /srv/restic");
    expect(checkTitle(sensor("restic", "restic", {}))).toBe("restic backups");
  });

  it("reads Windows Server Backup with nothing to fill in (ADR-0242)", () => {
    const type = CHECK_TYPES.find((t) => t.kind === "windows_backup")!;
    expect(type).toMatchObject({ template: true, probe: false, anyRunner: false, os: "windows" });
    expect(type.fields).toEqual([]);
    expect(DEVICE_CHECK_TYPES.some((t) => t.kind === "windows_backup")).toBe(false);
    expect(checkErrors(type, {})).toEqual({});
    const { sensor: request, threshold } = checkRequests(type, {}, 60_000);
    expect(request).toEqual({
      kind: "windows_backup",
      name: "windows_backup",
      interval_ms: 600_000,
      timeout_ms: 120_000,
      default_alerts: true,
      params: {},
    });
    expect(threshold).toBeNull();
    expect(checkTitle(sensor("windows_backup", "windows_backup", {}))).toBe("Windows Server Backup");
  });

  it("reads Veeam Agent for Linux on its own server with nothing to fill in (ADR-0242)", () => {
    const type = CHECK_TYPES.find((t) => t.kind === "veeam_agent")!;
    expect(type).toMatchObject({ template: true, probe: false, anyRunner: false, os: "linux" });
    expect(type.fields).toEqual([]);
    expect(DEVICE_CHECK_TYPES.some((t) => t.kind === "veeam_agent")).toBe(false);
    expect(checkErrors(type, {})).toEqual({});
    const { sensor: request, threshold } = checkRequests(type, {}, 60_000);
    expect(request).toEqual({
      kind: "veeam_agent",
      name: "veeam_agent",
      interval_ms: 600_000,
      timeout_ms: 120_000,
      default_alerts: true,
      params: {},
    });
    expect(threshold).toBeNull();
    expect(checkTitle(sensor("veeam_agent", "veeam_agent", {}))).toBe("Veeam Agent for Linux");
  });

  it("reads a Proxmox Backup Server from a probe, on its device or its server's row (ADR-0242)", () => {
    const onDevice = DEVICE_CHECK_TYPES.find((t) => t.kind === "pbs")!;
    const onServer = CHECK_TYPES.find((t) => t.kind === "pbs")!;
    expect(onDevice).toMatchObject({ template: true, probe: true, anyRunner: false, os: null });
    expect(onServer).toMatchObject({ template: true, probe: true, anyRunner: false, os: "linux" });
    const values = Object.fromEntries(onDevice.fields.map((f) => [f.key, f.initial ?? ""]));
    expect(Object.keys(checkErrors(onDevice, values))).toEqual(["token"]);
    const { sensor: request, threshold } = checkRequests(onDevice, { ...values, token: "s3cret" }, 60_000);
    expect(request).toEqual({
      kind: "pbs",
      name: "pbs",
      interval_ms: 600_000,
      timeout_ms: 120_000,
      default_alerts: true,
      params: { port: "8007", token: "s3cret", token_id: "monitorflow@pbs!monitorflow" },
    });
    expect(threshold).toBeNull();
    expect(onDevice.fields.filter((f) => f.input === "password").map((f) => f.key)).toEqual(["token"]);
    expect(checkTitle(sensor("pbs", "pbs", { host: "pbs.example.com" }))).toBe("Proxmox Backup Server on pbs.example.com");
    const serverValues = Object.fromEntries(onServer.fields.map((f) => [f.key, f.initial ?? ""]));
    expect(Object.keys(checkErrors(onServer, serverValues))).toEqual(["host", "token"]);
    expect(checkErrors(onDevice, { ...values, token: "s3cret", fingerprint: "nope" })).toHaveProperty("fingerprint");
  });

  it("reads Veeam Backup & Replication from its agent or a probe, with a Backup Viewer account (ADR-0242)", () => {
    const onServer = CHECK_TYPES.find((t) => t.kind === "veeam")!;
    const onDevice = DEVICE_CHECK_TYPES.find((t) => t.kind === "veeam")!;
    expect(onServer).toMatchObject({ template: true, probe: false, anyRunner: true, os: "windows" });
    expect(onDevice).toMatchObject({ template: true, probe: true, anyRunner: false, os: null });
    const values = Object.fromEntries(onServer.fields.map((f) => [f.key, f.initial ?? ""]));
    expect(Object.keys(checkErrors(onServer, values))).toEqual(["user", "password"]);
    const { sensor: request, threshold } = checkRequests(onServer, { ...values, user: "VBR01\\monitorflow", password: "s3cret" }, 60_000);
    expect(request).toEqual({
      kind: "veeam",
      name: "veeam",
      interval_ms: 600_000,
      timeout_ms: 120_000,
      default_alerts: true,
      params: { host: "127.0.0.1", port: "9419", user: "VBR01\\monitorflow", password: "s3cret" },
    });
    expect(threshold).toBeNull();
    expect(onServer.fields.filter((f) => f.input === "password").map((f) => f.key)).toEqual(["password"]);
    expect(checkErrors(onServer, { ...values, user: "u", password: "p", fingerprint: "nope" })).toHaveProperty("fingerprint");
    expect(checkErrors(onServer, { ...values, user: "u", password: "p", fingerprint: "ab".repeat(32) })).toEqual({});
    // A device's check runs from a probe, which needs its address.
    expect(onDevice.fields.map((f) => f.key)).toEqual(["host", "port", "user", "password", "fingerprint"]);
    expect(checkTitle(sensor("veeam", "veeam", { host: "vbr.example.com" }))).toBe("Veeam Backup & Replication on vbr.example.com");
    expect(checkTitle(sensor("veeam", "veeam", { host: "127.0.0.1" }))).toBe("Veeam Backup & Replication");
  });

  it("reads a Borg repository or one series of its archives, each a check of its own (ADR-0242)", () => {
    const borg = CHECK_TYPES.find((t) => t.kind === "borg")!;
    expect(borg).toMatchObject({ template: true, os: "linux", anyRunner: false, probe: false });
    expect(DEVICE_CHECK_TYPES.some((t) => t.kind === "borg")).toBe(false);
    const values = Object.fromEntries(borg.fields.map((f) => [f.key, f.initial ?? ""]));
    // An unencrypted repository has no passphrase.
    expect(Object.keys(checkErrors(borg, values))).toEqual(["repository"]);
    const repository = "ssh://backup@nas.example.com/./web-1";
    const { sensor: request, threshold } = checkRequests(borg, { ...values, repository, password: "pw", glob: "db-*" }, 60_000);
    expect(request).toEqual({
      kind: "borg",
      name: "borg_db",
      interval_ms: 600_000,
      timeout_ms: 120_000,
      default_alerts: true,
      params: { repository, password: "pw", glob: "db-*" },
    });
    expect(threshold).toBeNull();
    // Named after the series, or else the repository.
    expect(checkName(borg, { repository })).toBe("borg_web_1");
    expect(checkName(borg, { repository: "/srv/" + "very-long-name-".repeat(5) })).toHaveLength(32);
    expect(borg.fields.filter((f) => f.input === "password").map((f) => f.key)).toEqual(["password"]);
    expect(borg.fields.filter((f) => f.advanced).map((f) => f.key)).toEqual(["glob"]);
    expect(checkTitle(sensor("borg", "borg", { repository: "/srv/borg" }))).toBe("Borg backups to /srv/borg");
    expect(checkTitle(sensor("borg", "borg_db", { repository: "/srv/borg", glob: "db-*" }))).toBe("Borg backups db-* to /srv/borg");
  });

  it("reads a JVM through Jolokia, with its template's alerts", () => {
    const jmx = CHECK_TYPES.find((t) => t.kind === "jmx")!;
    expect(jmx).toMatchObject({ template: true, anyRunner: true, os: null });
    const values = Object.fromEntries(jmx.fields.map((f) => [f.key, f.initial ?? ""]));
    const { sensor, threshold } = checkRequests(jmx, values, 60_000);
    expect(sensor).toMatchObject({
      kind: "jmx",
      name: "jmx",
      default_alerts: true,
      params: { host: "127.0.0.1", port: "8778", groups: "tomcat,kafka", path: "/jolokia/", tls: "off" },
    });
    expect(sensor.params).not.toHaveProperty("password");
    expect(threshold).toBeNull();
    expect(jmx.fields.find((f) => f.key === "tls")!.options!.map((o) => o.value)).toEqual(["off", "verify"]);
    // A device's address comes from the device.
    const device = DEVICE_CHECK_TYPES.find((t) => t.kind === "jmx")!;
    expect(device.fields[0]!.initial).toBeUndefined();
  });

  it("adds a Kubernetes cluster to a device, read from a probe (ADR-0183)", () => {
    const k8s = DEVICE_CHECK_TYPES.find((t) => t.kind === "kubernetes")!;
    expect(k8s).toMatchObject({ probe: true, template: true });
    expect(CHECK_TYPES.find((t) => t.kind === "kubernetes")).toBeUndefined();
    const values = Object.fromEntries(k8s.fields.map((f) => [f.key, f.initial ?? ""]));
    const { sensor, threshold } = checkRequests(k8s, { ...values, token: "eyJ.t0ken", ca_certificate: "LS0tLS1CRUdJTg==" }, 300_000);
    expect(sensor).toEqual({
      kind: "kubernetes",
      name: "kubernetes",
      interval_ms: 300_000,
      default_alerts: true,
      params: { port: "6443", token: "eyJ.t0ken", ca_certificate: "LS0tLS1CRUdJTg==" },
    });
    expect(threshold).toBeNull();
    expect(k8s.fields.find((f) => f.key === "token")).toMatchObject({ input: "password" });
    expect(k8s.fields.find((f) => f.key === "token")?.optional).toBeFalsy();
  });

  it("reads a Proxmox node or cluster with a token, its certificate pinned (ADR-0233)", () => {
    const pve = CHECK_TYPES.find((t) => t.kind === "proxmox")!;
    expect(pve).toMatchObject({ template: true, anyRunner: true, os: null });
    const values = Object.fromEntries(pve.fields.map((f) => [f.key, f.initial ?? ""]));
    const print = "AB:".repeat(31) + "AB";
    const { sensor: request, threshold } = checkRequests(pve, { ...values, token: "3f2a7c1e-0000", fingerprint: print }, 60_000);
    expect(request).toEqual({
      kind: "proxmox",
      name: "proxmox",
      interval_ms: 60_000,
      default_alerts: true,
      params: { host: "127.0.0.1", token_id: "monitorflow@pve!monitorflow", token: "3f2a7c1e-0000", fingerprint: print, port: "8006" },
    });
    expect(threshold).toBeNull();
    expect(pve.fields.find((f) => f.key === "token")).toMatchObject({ input: "password" });
    expect(checkErrors(pve, values)).toHaveProperty("token");
    expect(checkErrors(pve, { ...values, token: "x", token_id: "monitorflow" })).toHaveProperty("token_id");
    expect(checkErrors(pve, { ...values, token: "x", fingerprint: "abc" })).toHaveProperty("fingerprint");
    expect(checkErrors(pve, { ...values, token: "x", token_id: "watcher@pam!ro_1" })).toEqual({});
    // From a probe, at the device's address.
    const device = DEVICE_CHECK_TYPES.find((t) => t.kind === "proxmox")!;
    expect(device).toMatchObject({ probe: true });
    expect(device.fields[0]!.initial).toBeUndefined();
    expect(checkTitle(sensor("proxmox", "proxmox", { host: "192.0.2.11" }))).toBe("Proxmox VE on 192.0.2.11");
    expect(checkTitle(sensor("proxmox", "proxmox", { host: "127.0.0.1" }))).toBe("Proxmox VE");
  });

  it("gives a check the texts of the server's system, the shared ones for a site", () => {
    const log = type("log");
    const path = (os?: "linux" | "windows") => (os ? onSystem(log, os) : log).fields[0]!;
    expect(path("windows").placeholder).toBe("C:\\Logs\\app.log");
    expect(path("windows").hint).toMatch(/log_dirs/);
    expect(path("linux").hint).toBe("Under /var/log unless the agent allows more.");
    expect(path().hint).toMatch(/Linux.*Windows/);
    expect(onSystem(type("port"), "windows")).toBe(type("port"));
  });

  it("names the check after what it watches", () => {
    expect(checkName(type("port"), { port: "443" })).toBe("port_443");
    expect(checkName(type("systemd"), { units: "nginx.service" })).toBe("service_nginx");
    expect(checkName(type("log"), { path: "/var/log/nginx/error.log" })).toBe("log_error");
    expect(checkName(type("log"), { path: "D:\\Logs\\App\\Service.log" })).toBe("log_service");
    expect(checkName(type("script"), { script: "check-backup.sh" })).toBe("script_check_backup");
    expect(checkName(type("eventlog"), { channel: "System" })).toBe("eventlog_system");
    expect(checkName(type("script"), { script: "x".repeat(80) })).toHaveLength(64);
  });

  it("checks the fields before sending", () => {
    expect(checkErrors(type("port"), { port: "", host: "127.0.0.1" })).toEqual({ port: "Enter the port." });
    expect(checkErrors(type("port"), { port: "70000", host: "db" })).toEqual({ port: "Enter a port from 1 to 65535." });
    expect(checkErrors(type("systemd"), { units: "a b" }).units).toMatch(/one name/);
    expect(checkErrors(type("log"), { path: "syslog", pattern: "x" }).path).toMatch(/full path/);
    expect(checkErrors(type("log"), { path: "Logs\\app.log", pattern: "x" }).path).toMatch(/full path/);
    expect(checkErrors(type("log"), { path: "C:\\Logs\\app.log", pattern: "x" })).toEqual({});
    expect(checkErrors(type("script"), { script: "../x" }).script).toMatch(/file name only/);
    expect(checkErrors(type("port"), { port: "443", host: "127.0.0.1" })).toEqual({});
  });

  it("builds the sensor row and the alert that comes with it", () => {
    expect(checkRequests(type("port"), { port: " 443 ", host: "127.0.0.1" }, 30_000)).toEqual({
      sensor: { kind: "port", name: "port_443", interval_ms: 30_000, params: { port: "443", host: "127.0.0.1" } },
      threshold: {
        metric: "monitorflow_port_443_up",
        instance: null,
        comparison: "<",
        warning: null,
        critical: 1,
        duration_s: 60,
        hysteresis: 0,
        enabled: true,
      },
      more: [],
    });
    const { sensor: row, threshold } = checkRequests(type("eventlog"), { channel: "System" }, 60_000);
    expect(row.params).toEqual({ channel: "System", levels: "critical,error" });
    expect(threshold).toMatchObject({ metric: "monitorflow_eventlog_system_matches", comparison: ">", warning: 0, critical: null });
  });

  it("adds a website check with its certificate and response time alerts", () => {
    const http = type("http");
    expect(checkName(http, { url: "https://shop.example.com/cart?x=1" })).toBe("http_shop_example_com");
    expect(checkName(http, { url: "http://10.0.0.5:8080/" })).toBe("http_10_0_0_5_8080");
    const values = { url: "https://shop.example.com/", contains: "Add to cart", follow_redirects: "true", method: "GET", ip: "any", password: "" };
    const { sensor: row, threshold, more } = checkRequests(http, values, 60_000);
    expect(row.params).toEqual({ url: "https://shop.example.com/", contains: "Add to cart", follow_redirects: "true", method: "GET", ip: "any" });
    expect(threshold).toMatchObject({ metric: "monitorflow_http_shop_example_com_up", comparison: "<", critical: 1, duration_s: 120 });
    expect(more.map((r) => [r.metric, r.comparison, r.warning, r.critical, r.duration_s])).toEqual([
      ["monitorflow_http_shop_example_com_cert_ok", "<", null, 1, 300],
      ["monitorflow_http_shop_example_com_cert_days_left", "<", 14, 7, 0],
      ["monitorflow_http_shop_example_com_response_seconds", ">", 3, null, 300],
    ]);
    // No certificate over http.
    expect(checkRequests(http, { url: "http://intranet/" }, 60_000).more.map((r) => r.metric)).toEqual([
      "monitorflow_http_intranet_response_seconds",
    ]);
    expect(checkErrors(http, { url: "ftp://x" }).url).toMatch(/http:\/\//);
    expect(checkErrors(http, { url: "https://u:p@x/" }).url).toMatch(/own fields/);
    expect(checkErrors(http, { url: "https://x/", status: "2xx" }).status).toMatch(/ranges/);
    expect(checkErrors(http, { url: "https://x/", status: "200, 301-302" })).toEqual({});
    expect(http.fields.filter((f) => !f.advanced).map((f) => f.key)).toEqual(["url", "contains"]);
  });

  it("reads a website's alerts in words", () => {
    const sensors = [sensor("http", "http_shop_example_com", { url: "https://shop.example.com/" })];
    const shape = (suffix: string) => shapeOf(sensors, `monitorflow_http_shop_example_com_${suffix}`, null);
    expect(shape("up")).toMatchObject({ type: "event", noun: "website shop.example.com", text: "does not answer as expected" });
    expect(shape("cert_ok")).toMatchObject({ type: "event", noun: "the certificate of shop.example.com", text: "is not valid" });
    expect(shape("cert_days_left")).toMatchObject({ type: "number", noun: "the number of days left on the certificate of shop.example.com" });
    expect(shape("response_seconds")).toMatchObject({ type: "number", noun: "the response time of shop.example.com", unit: "s" });
    expect(checkTitle(sensors[0]!)).toBe("Website shop.example.com");
  });

  it("titles checks in the list", () => {
    expect(checkTitle(sensor("disk", "disk", {}))).toBe("Disk space");
    expect(checkTitle(sensor("port", "port_5432", { port: "5432", host: "db.lan" }))).toBe("Port 5432 on db.lan");
    expect(checkTitle(sensor("systemd", "service_nginx", { units: "nginx" }))).toBe("Service nginx");
    expect(checkTitle(sensor("hyperv", "hyperv", {}))).toBe("Hyper-V virtual machines");
    expect(checkTitle(sensor("log", "log_syslog", { path: "/var/log/syslog", pattern: "error" }))).toBe("“error” in /var/log/syslog");
  });
});

describe("pluginCheckTypes", () => {
  const web = {
    name: "http-json",
    kind: "check" as const,
    version: "1.0.0",
    title: "Web address",
    description: "",
    capabilities: [],
    settings: [
      { key: "url", label: "Address", type: "url" as const, required: true },
      { key: "field", label: "JSON field", type: "text" as const },
    ],
    everywhere: false,
    customer_ids: [],
    site_ids: ["s1"],
  };

  it("offers check plugins turned on for the site, without an alert", () => {
    expect(pluginCheckTypes([web], "s2", null)).toEqual([]);
    expect(pluginCheckTypes([{ ...web, kind: "channel" }], "s1", null)).toEqual([]);
    const [type] = pluginCheckTypes([web], "s1", null);
    expect(type!.label).toBe("Web address");
    expect(checkErrors(type!, { url: "shop.example" })).toEqual({ url: "Enter an address starting with http:// or https://." });
    expect(checkErrors(type!, { url: "https://shop.example/health" })).toEqual({});
    const { sensor, threshold } = checkRequests(type!, { url: "https://shop.example/health", field: "" }, 60_000);
    expect(sensor).toEqual({
      kind: "plugin",
      name: "http_json_health",
      interval_ms: 60_000,
      params: { url: "https://shop.example/health", plugin: "http-json" },
    });
    expect(threshold).toBeNull();
  });
});
