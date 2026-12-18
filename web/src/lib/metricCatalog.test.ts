import { describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import { COMMON_METRICS } from "./dashboards";
import { ALL_METRICS } from "./demo/series";
import {
  allInstancesLabel,
  familyOf,
  humanize,
  instanceFieldLabel,
  instanceKind,
  instanceLabel,
  metricGroups,
  metricLabel,
  showsInstanceField,
  sortInstances,
} from "./metricCatalog";

const m = (short: string) => `monitorflow_${short}`;

/** What a fleet reports: built-in sensors, a website check, a service check and a lone custom metric. */
const FLEET = [
  ...["cpu_usage_ratio", "cpu_load1", "cpu_load15", "memory_available_ratio", "memory_available_bytes", "memory_used_bytes"],
  ...["disk_used_ratio", "diskio_busy_ratio", "net_receive_bytes_per_second", "systemd_active", "ping_rtt_seconds"],
  ...["authentik_up", "authentik_response_seconds", "authentik_cert_days_left", "backup_age_seconds"],
  ...["snmp_if_in_bytes_per_second", "snmp_host_cpu_usage_ratio"],
].map(m);

const shape = (groups: ReturnType<typeof metricGroups>) => groups.map((g) => [g.label, g.entries.map((e) => `${e.label} ${e.unitLabel}`)]);

describe("metricLabel", () => {
  it("names a built-in metric by its title, without the unit in brackets", () => {
    setActiveLocale("fr");
    expect(metricLabel(m("memory_available_ratio"))).toBe("Mémoire disponible");
    expect(metricLabel(m("memory_available_bytes"))).toBe("Mémoire disponible");
    expect(metricLabel(m("snmp_host_storage_used_bytes"))).toBe("Stockage utilisé");
    expect(metricLabel(m("cpu_load15"))).toBe("Charge moyenne, 15 min");
  });

  it("makes another name readable: no prefix, no unit, spaces, capitals for acronyms", () => {
    expect(metricLabel(m("services_active"))).toBe("Services active");
    expect(metricLabel(m("app_http_requests_per_second"))).toBe("App HTTP requests");
    expect(metricLabel("custom_queue_depth")).toBe("Custom queue depth");
    // Without the name of its check, which its group says.
    expect(metricLabel(m("authentik_response_seconds"), "authentik")).toBe("Response");
    expect(metricLabel(m("authentik_seconds"), "authentik")).toBe("Authentik");
  });
});

describe("humanize", () => {
  it("turns underscores into spaces and writes acronyms in capitals", () => {
    expect(humanize("cert_days_left")).toBe("Cert days left");
    expect(humanize("snmp")).toBe("SNMP");
    expect(humanize("")).toBe("");
  });
});

describe("familyOf", () => {
  it("reads the group from the sensor name at the start of the metric", () => {
    expect(familyOf(m("cpu_load1"))).toBe("cpu");
    expect(familyOf(m("diskio_busy_ratio"))).toBe("disk");
    expect(familyOf(m("windows_service_active"))).toBe("system");
    expect(familyOf(m("ping_up"))).toBe("network");
    expect(familyOf(m("network_errors"))).toBeUndefined();
    expect(familyOf(m("authentik_up"))).toBeUndefined();
  });
});

describe("metricGroups", () => {
  it("groups a fleet's metrics, frequent ones first, checks by name, the rest last", () => {
    setActiveLocale("fr");
    expect(shape(metricGroups(FLEET, COMMON_METRICS))).toEqual([
      ["Fréquentes", ["Utilisation CPU en %", "Mémoire disponible en %", "Disque utilisé en %", "Charge moyenne, 15 min nombre", "Occupation du disque en %", "Aller-retour secondes"]],
      ["Système", ["Systemd active nombre"]],
      ["Processeur", ["Charge moyenne, 1 min nombre", "Charge moyenne, 15 min nombre", "Utilisation CPU en %"]],
      // The same label twice, told apart by the unit, the percentage first.
      ["Mémoire", ["Mémoire disponible en %", "Mémoire disponible en octets", "Mémoire utilisée en octets"]],
      ["Disque", ["Disque utilisé en %", "Occupation du disque en %"]],
      ["Réseau", ["Aller-retour secondes", "Trafic entrant octets/s"]],
      ["Authentik (contrôles)", ["Cert days left nombre", "Response secondes", "Up nombre"]],
      ["SNMP (contrôles)", ["Trafic entrant octets/s", "Utilisation CPU en %"]],
      // A check with one metric is not worth a group.
      ["Autres", ["Backup age secondes"]],
    ]);
  });

  it("names a check's metric with the check once chosen, and keeps the technical name", () => {
    setActiveLocale("fr");
    const authentik = metricGroups(FLEET).find((g) => g.key === "check:authentik")!;
    expect(authentik.entries.map((e) => [e.chosenLabel, e.metric, e.unit])).toEqual([
      ["Authentik\u00a0: Cert days left", m("authentik_cert_days_left"), "number"],
      ["Authentik\u00a0: Response", m("authentik_response_seconds"), "seconds"],
      ["Authentik\u00a0: Up", m("authentik_up"), "number"],
    ]);
    const memory = metricGroups(FLEET).find((g) => g.key === "memory")!;
    expect(memory.entries[0]).toMatchObject({ label: "Mémoire disponible", chosenLabel: "Mémoire disponible", unitLabel: "en %" });
  });

  it("writes every unit at the right, in English too", () => {
    setActiveLocale("en");
    const units = metricGroups([...FLEET, m("snmp_temp_celsius"), m("flow_bits_per_second"), m("diskio_reads_per_second")])
      .flatMap((g) => g.entries)
      .map((e) => e.unitLabel);
    expect([...new Set(units)].sort()).toEqual(["bits/s", "bytes/s", "in %", "in bytes", "number", "per second", "seconds", "°C"].sort());
  });

  it("lists each of the demo's metrics once outside the frequent group, none raw", () => {
    setActiveLocale("fr");
    const groups = metricGroups(ALL_METRICS, COMMON_METRICS);
    const listed = groups.filter((g) => g.key !== "common").flatMap((g) => g.entries.map((e) => e.metric));
    expect([...listed].sort()).toEqual([...ALL_METRICS].sort());
    expect(groups.flatMap((g) => g.entries).every((e) => !e.label.includes("_") && !e.label.includes("monitorflow"))).toBe(true);
    expect(groups.map((g) => g.label)).toEqual(["Fréquentes", "Système", "Processeur", "Mémoire", "Disque", "Réseau"]);
  });

  it("is empty without metrics and lists a metric once however often it comes", () => {
    expect(metricGroups([], COMMON_METRICS)).toEqual([]);
    expect(metricGroups([m("cpu_load1"), m("cpu_load1")]).flatMap((g) => g.entries)).toHaveLength(1);
  });
});

describe("the Watches field", () => {
  it("is named after what the instances are", () => {
    setActiveLocale("fr");
    expect(instanceKind(m("cpu_usage_ratio"))).toBe("cpu");
    expect(instanceKind(m("disk_used_ratio"))).toBe("mount");
    expect(instanceKind(m("diskio_busy_ratio"))).toBe("device");
    expect(instanceKind(m("net_receive_bytes_per_second"))).toBe("interface");
    expect(instanceKind(m("snmp_if_oper_up"))).toBe("interface");
    expect(instanceKind(m("services_active"))).toBe("other");
    expect(["cpu", "mount", "device", "interface", "other"].map((k) => instanceFieldLabel(k as never))).toEqual([
      "Cœur CPU",
      "Point de montage",
      "Disque",
      "Interface",
      "Surveille",
    ]);
    expect(allInstancesLabel("cpu")).toBe("Tous les cœurs");
    expect(allInstancesLabel("mount")).toBe("Tous les points de montage");
    expect(allInstancesLabel("other")).toBe("Tout");
  });

  it("names the total and the cores, the rest as written", () => {
    setActiveLocale("fr");
    expect(instanceLabel("cpu", "total")).toBe("Total");
    expect(instanceLabel("cpu", "3")).toBe("Cœur 3");
    expect(instanceLabel("mount", "/var")).toBe("/var");
    expect(instanceLabel("other", "nginx.service")).toBe("nginx.service");
  });

  it("lists the total first, then in natural order", () => {
    expect(sortInstances(["10", "2", "total", "0", "2"])).toEqual(["total", "0", "2", "10"]);
    expect(sortInstances(["/var", "/", "/home"])).toEqual(["/", "/home", "/var"]);
  });

  it("shows only when there is a choice or the panel already watches one", () => {
    expect(showsInstanceField(null, undefined)).toBe(false);
    expect(showsInstanceField([], undefined)).toBe(false);
    expect(showsInstanceField(["total"], undefined)).toBe(false);
    expect(showsInstanceField(["/", "/var"], undefined)).toBe(true);
    expect(showsInstanceField(["total"], "total")).toBe(true);
    expect(showsInstanceField(null, "/data")).toBe(true);
  });
});
