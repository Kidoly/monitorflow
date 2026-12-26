import { describe, expect, it } from "vitest";

import type { EffectiveSensor } from "./api";
import { incidentTitle } from "./incidents";
import { type SensorValues, formatSensorValue, perWords, primaryMetric, sensorOf, sensorRows, seriesTitle, valuesBySensor } from "./sensors";
import { incident } from "@/test/incidents";

const sensor = (kind: string, name = kind, instance = "", interval_ms = 30_000): EffectiveSensor => ({
  origin: "default",
  entry_id: null,
  kind,
  name,
  instance,
  interval_ms,
  timeout_ms: kind === "disk" ? 10_000 : null,
  params: {},
});

const cpu = sensor("cpu", "cpu", "", 15_000);
const disk = sensor("disk");
const diskData = sensor("disk", "disk_data", "data");
const nginx = sensor("systemd", "systemd", "nginx.service");

const at = 1_800_000_000;
const values = (entries: [EffectiveSensor, Record<string, number | null> | string][]) =>
  new Map<EffectiveSensor, SensorValues>(
    entries.map(([s, v]): [EffectiveSensor, SensorValues] => [
      s,
      typeof v === "string"
        ? { error: v }
        : {
            reason: Object.keys(v).length === 0 ? "No data yet" : null,
            series: Object.entries(v).map(([instance, value]) => ({
              instance,
              points: [[at, value]] as [number, number | null][],
              last_value: value,
              last_at: null,
              reason: value === null ? "No data for 15 minutes" : null,
            })),
          },
    ]),
  );

describe("sensor metrics", () => {
  it("stands a custom SNMP check for its first channel, as the server does", () => {
    const custom = (params: Record<string, string>, instance = "central") => ({ ...sensor("snmp_custom", "snmp_fw", instance), params });
    expect(primaryMetric(custom({ oid1: "1.3.6.1.4.1.1.0", name1: "Sessions" }))).toEqual({ metric: "monitorflow_snmp_fw_sessions", instance: "central" });
    expect(primaryMetric(custom({ oid1: "1.3.6.1.4.1.1.0", name1: "RAID state", lookup1: "builtin:if_status", table: "1.3.6.1.4.1.1" }))).toEqual({
      metric: "monitorflow_snmp_fw_raid_state",
    });
    expect(primaryMetric(custom({ oid1: "1.3.6.1.4.1.1.0", name1: "Firmware", type1: "text" })).metric).toBe("monitorflow_snmp_fw_firmware_state");
    expect(primaryMetric(custom({ oid1: "1.3.6.1.4.1.1.0", key1: "in_bits" })).metric).toBe("monitorflow_snmp_fw_in_bits");
    expect(primaryMetric(custom({ oid1: "1.3.6.1.4.1.1.0", name1: "5 min load" })).metric).toBe("monitorflow_snmp_fw_v5_min_load");
  });

  it("picks the metric that stands for each kind", () => {
    expect(primaryMetric(cpu)).toEqual({ metric: "monitorflow_cpu_usage_ratio", instance: "total" });
    expect(primaryMetric(disk)).toEqual({ metric: "monitorflow_disk_used_ratio" });
    expect(primaryMetric(diskData)).toEqual({ metric: "monitorflow_disk_data_used_ratio", instance: "data" });
    expect(primaryMetric(nginx)).toEqual({ metric: "monitorflow_systemd_active", instance: "nginx.service" });
    expect(primaryMetric(sensor("custom", "backup"))).toEqual({ metric: "monitorflow_backup" });
    expect(primaryMetric(sensor("windows_service", "services", "W32Time"))).toEqual({
      metric: "monitorflow_services_active",
      instance: "W32Time",
    });
    expect(primaryMetric(sensor("eventlog", "app_errors"))).toEqual({ metric: "monitorflow_app_errors_matches" });
    expect(primaryMetric(sensor("diskio", "diskio"))).toEqual({ metric: "monitorflow_diskio_busy_ratio" });
  });

  it("finds the sensor of a metric by its longest prefix", () => {
    const all = [disk, diskData, cpu];
    expect(sensorOf(all, "monitorflow_disk_data_used_ratio")).toBe(diskData);
    expect(sensorOf(all, "monitorflow_disk_used_ratio")).toBe(disk);
    expect(sensorOf(all, "monitorflow_cpu_load5")).toBe(cpu);
    expect(sensorOf(all, "monitorflow_memory_used_bytes")).toBeUndefined();
  });

  it("titles rows and formats their values", () => {
    expect(seriesTitle(disk, "monitorflow_disk_used_ratio", "/var")).toBe("Disk used /var");
    expect(seriesTitle(cpu, "monitorflow_cpu_usage_ratio", "total")).toBe("CPU usage");
    expect(seriesTitle(nginx, "monitorflow_systemd_active", "nginx.service")).toBe("Service nginx");
    const w32time = sensor("windows_service", "services");
    expect(seriesTitle(w32time, "monitorflow_services_active", "W32Time")).toBe("Service W32Time");
    expect(seriesTitle(sensor("eventlog", "app_errors"), "monitorflow_app_errors_matches", "")).toBe("app_errors");
    expect(formatSensorValue("monitorflow_services_installed", 0)).toBe("not installed");
    expect(seriesTitle(undefined, "monitorflow_cpu_load5", "")).toBe("Load average, 5 min");
    expect(formatSensorValue("monitorflow_systemd_active", 1)).toBe("active");
    expect(formatSensorValue("monitorflow_port_up", 0)).toBe("closed");
    expect(formatSensorValue("monitorflow_disk_used_ratio", 0.942)).toBe("94.2%");
    expect(formatSensorValue("monitorflow_disk_used_ratio", null)).toBe("–");
    const diskio = sensor("diskio", "diskio");
    expect(seriesTitle(diskio, "monitorflow_diskio_busy_ratio", "nvme0n1")).toBe("Disk busy nvme0n1");
    expect(seriesTitle(diskio, "monitorflow_diskio_wait_seconds", "sda")).toBe("Disk wait sda");
    expect(formatSensorValue("monitorflow_diskio_read_bytes_per_second", 3 * 1024 ** 2)).toBe("3 MiB/s");
    expect(formatSensorValue("monitorflow_diskio_reads_per_second", 2.25)).toBe("2.3/s");
  });
});

describe("names of checks", () => {
  const port = { ...sensor("port", "port_80"), params: { port: "80" } };

  it("says a check's target, not its technical name", () => {
    expect(seriesTitle(port, "monitorflow_port_80_up", "")).toBe("Port 80");
    expect(seriesTitle(port, "monitorflow_port_80_connect_seconds", "")).toBe("Port 80 · connection time");
    const site = { ...sensor("http", "http"), params: { url: "http://127.0.0.1/" } };
    expect(seriesTitle(site, "monitorflow_http_up", "")).toBe("Website 127.0.0.1");
    expect(seriesTitle(nginx, "monitorflow_systemd_failed", "nginx.service")).toBe("Service nginx · failure");
  });

  it("names an incident after its check, the same as the sensor", () => {
    const check = { kind: "http", name: "http", params: { url: "https://my-shop.example.com" }, probe: null };
    expect(incidentTitle({ metric: "monitorflow_http_up", instance: "", check })).toBe("Website my-shop.example.com");
  });

  it("reads the name of a metric whose check is gone", () => {
    const title = (metric: string, instance = "") => incidentTitle({ metric: `monitorflow_${metric}`, instance });
    expect(title("port_80_up")).toBe("Port 80");
    expect(title("udp_53_up")).toBe("UDP port 53");
    expect(title("service_nginx_active", "nginx.service")).toBe("Service nginx");
    expect(title("service_nginx_active")).toBe("Service nginx");
    // The built-in check of a Windows server's services.
    expect(title("services_active", "DFSR")).toBe("Service DFSR");
    expect(title("services_active")).toBe("Service");
    expect(title("http_127_0_0_1_up")).toBe("Website 127.0.0.1");
    expect(title("http_up")).toBe("Website");
    expect(title("backup_age_seconds")).toBe("backup_age_seconds");
  });
});

describe("sensorRows", () => {
  it("makes one row per instance, with the worst open incident, sorted by status then title", () => {
    const rows = sensorRows(
      [cpu, disk, nginx],
      values([
        [cpu, { total: 0.38 }],
        [disk, { "/": 0.61, "/var": 0.942 }],
        [nginx, "The metrics backend is unavailable."],
      ]),
      [
        incident({ metric: "monitorflow_disk_used_ratio", instance: "/var", severity: "warning" }),
        incident({ id: "b", metric: "monitorflow_disk_used_ratio", instance: "/var", severity: "critical", last_value: 0.95, reason: "95% used is above the critical limit of 95%" }),
        // Load average belongs to the CPU sensor's single row.
        incident({ id: "c", metric: "monitorflow_cpu_load5", instance: "", severity: "warning", last_value: 6.8 }),
      ],
    );
    expect(rows.map((r) => [r.title, r.status])).toEqual([
      ["Disk used /var", "critical"],
      ["CPU usage", "warning"],
      ["Service nginx", "unknown"],
      ["Disk used /", "ok"],
    ]);
    expect(rows[0]).toMatchObject({ value: 0.95, error: null, metric: "monitorflow_disk_used_ratio", reason: "95% used is above the critical limit of 95%" });
    expect(rows[3]).toMatchObject({ reason: null, points: [[at, 0.61]] });
    expect(rows[1]).toMatchObject({ value: 6.8, metric: "monitorflow_cpu_load5" });
    expect(rows[2]).toMatchObject({ value: null, error: "The metrics backend is unavailable.", waiting: false });
  });

  it("marks a sensor without samples unknown", () => {
    const [row] = sensorRows([disk], values([[disk, {}]]), []);
    expect(row).toMatchObject({ title: "Disk used", status: "unknown", waiting: true, reason: "No data yet", error: null });
  });

  it("says a check does not work, and why, rather than waiting for ever", () => {
    const why = "systemctl show failed";
    const [row] = sensorRows([nginx], new Map([[nginx, { series: [], reason: why, failing: true }]]), []);
    expect(row).toMatchObject({ title: "Service nginx", status: "unknown", failing: true, waiting: false, reason: why });
    // Its last value is still there, but no longer says it is fine.
    const last = { instance: "nginx.service", points: [], last_value: 1, last_at: null, reason: null };
    const [old] = sensorRows([nginx], new Map([[nginx, { series: [last], reason: why, failing: true }]]), []);
    expect(old).toMatchObject({ status: "unknown", failing: true, reason: why, value: 1 });
    // An open incident says more.
    const open = incident({ metric: "monitorflow_systemd_active", instance: "nginx.service", severity: "critical" });
    const [hurt] = sensorRows([nginx], new Map([[nginx, { series: [last], reason: why, failing: true }]]), [open]);
    expect(hurt).toMatchObject({ status: "critical", failing: false });
  });

  it("marks a late series unknown with the server's reason", () => {
    const [row] = sensorRows([disk], values([[disk, { "/": null }]]), []);
    expect(row).toMatchObject({ title: "Disk used /", status: "unknown", reason: "No data for 15 minutes", waiting: false });
  });

  it("matches the batched values to sensors by name and instance", () => {
    const list = { start: 0, end: 3600, step: 120, sensors: [{ name: "disk_data", instance: "data", metric: "m", series: [], reason: "No data yet" }] };
    const map = valuesBySensor([disk, diskData], list);
    expect(map.get(diskData)).toEqual({ series: [], reason: "No data yet" });
    expect(map.get(disk)).toEqual({ series: [], reason: null });
  });
});

describe("application checks (ADR-0235)", () => {
  const docker: EffectiveSensor = { ...sensor("docker"), primary: { suffix: "container_running", per: "container" } };
  const pg: EffectiveSensor = { ...sensor("postgresql", "pg", "central"), primary: { suffix: "connections_ratio", per: null } };
  const nodes: EffectiveSensor = { ...sensor("kubernetes", "k8s", "central"), primary: { suffix: "node_ready", per: "node" } };

  it("stand for their template's metric, containers and nodes naming their own instances", () => {
    expect(primaryMetric(docker)).toEqual({ metric: "monitorflow_docker_container_running" });
    expect(primaryMetric(nodes)).toEqual({ metric: "monitorflow_k8s_node_ready" });
    expect(primaryMetric(pg)).toEqual({ metric: "monitorflow_pg_connections_ratio", instance: "central" });
  });

  it("title a container by its noun and read states in words, not counts", () => {
    expect(seriesTitle(docker, "monitorflow_docker_container_running", "web")).toBe("Container web");
    expect(seriesTitle(nodes, "monitorflow_k8s_node_ready", "worker-1")).toBe("Node worker-1");
    expect(seriesTitle(docker, "monitorflow_docker_container_running", "")).toBe("Docker containers");
    const storage: EffectiveSensor = { ...docker, primary: { suffix: "storage_used_ratio", per: "storage" } };
    expect(seriesTitle(storage, "monitorflow_docker_storage_used_ratio", "local")).toBe("Storage local");
    expect(perWords("storage").count(3)).toBe("storage: 3");
    expect(perWords("container").count(1)).toBe("1 container");
    expect(perWords("job").count(2)).toBe("2 backup jobs");
    expect(formatSensorValue("monitorflow_docker_container_running", 0)).toBe("stopped");
    expect(formatSensorValue("monitorflow_k8s_node_ready", 1)).toBe("ready");
    // A Proxmox VE node (ADR-0233): its state in words, the cluster's count as a number.
    const proxmox: EffectiveSensor = { ...sensor("proxmox", "proxmox"), primary: { suffix: "node_online", per: "node" } };
    expect(seriesTitle(proxmox, "monitorflow_proxmox_node_online", "pve-02")).toBe("Node pve-02");
    expect(formatSensorValue("monitorflow_proxmox_node_online", 0)).toBe("offline");
    expect(formatSensorValue("monitorflow_proxmox_node_online", 1)).toBe("online");
    expect(formatSensorValue("monitorflow_proxmox_nodes_online", 2)).toBe("2");
    expect(formatSensorValue("monitorflow_docker_containers_running", 1)).toBe("1");
  });

  it("puts a row for the check above one per container, with their count and worst status", () => {
    const restarted = incident({
      metric: "monitorflow_docker_container_restarts",
      instance: "worker",
      severity: "warning",
      last_value: 2,
    });
    const rows = sensorRows([cpu, docker], values([[cpu, { total: 0.2 }], [docker, { web: 1, worker: 1, api: null }]]), [restarted]);
    expect(rows.map((r) => [r.title, r.status, r.nested ?? false])).toEqual([
      ["Docker containers", "warning", false],
      ["Container worker", "warning", true],
      ["Container api", "unknown", true],
      ["Container web", "ok", true],
      ["CPU usage", "ok", false],
    ]);
    const [check, worker] = rows;
    expect(check!.group).toEqual({ count: 3, label: "3 containers" });
    expect(check!.incident).toBeUndefined();
    expect([check!.metric, check!.instance, check!.key]).toEqual(["monitorflow_docker_container_running", "", "docker/"]);
    expect([worker!.metric, worker!.instance, worker!.incident]).toEqual(["monitorflow_docker_container_restarts", "worker", restarted]);
  });

  it("gives the check's row an incident on none of its containers, and waits before the first", () => {
    const down = incident({ metric: "monitorflow_docker_up", instance: "", reason: "The engine did not answer" });
    const [check, web] = sensorRows([docker], values([[docker, { web: 1 }]]), [down]);
    expect([check!.status, check!.metric, check!.reason]).toEqual(["critical", "monitorflow_docker_up", "The engine did not answer"]);
    expect([web!.status, web!.incident]).toEqual(["ok", undefined]);

    const waiting = sensorRows([docker], values([[docker, {}]]), []);
    expect(waiting.map((r) => [r.title, r.status, r.waiting, r.group?.count])).toEqual([["Docker containers", "unknown", true, 0]]);
  });
});
