import { describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import type { EffectiveSensor, EffectiveThreshold, SensorConfigEntry } from "./api";
import { shapeOf } from "./alerts";
import {
  LEVEL_LABELS,
  applyToChoices,
  applyToFor,
  ownOverrides,
  levelLabel,
  perInstance,
  ruleLabel,
  ruleLevel,
  ruleOf,
  ruleCompact,
  ruleMeasure,
  ruleSummary,
  rowRule,
  thresholdInstance,
} from "./sensorRules";

const sensor = (s: Partial<EffectiveSensor>): EffectiveSensor => ({
  origin: "default",
  entry_id: null,
  kind: "disk",
  name: "disk",
  instance: "",
  interval_ms: 60_000,
  timeout_ms: null,
  params: {},
  ...s,
});
const disk = sensor({});
const cpu = sensor({ kind: "cpu", name: "cpu" });
const diskio = sensor({ kind: "diskio", name: "diskio" });
const port = sensor({ kind: "port", name: "port_443", origin: "server", entry_id: "p1", params: { port: "443" } });

const rule = (t: Partial<EffectiveThreshold>): EffectiveThreshold => ({
  origin: "default",
  threshold_id: null,
  metric: "monitorflow_disk_used_ratio",
  instance: null,
  enabled: true,
  comparison: ">",
  warning: 0.85,
  critical: 0.95,
  duration_s: 300,
  hysteresis: 0.02,
  ...t,
});

describe("sensor rules", () => {
  it("tells one disk of several from the one instance a sensor shows", () => {
    expect(perInstance(disk, "/var")).toBe(true);
    expect(perInstance(disk, "")).toBe(false);
    expect(perInstance(cpu, "total")).toBe(false);
    expect(perInstance(sensor({ instance: "/data", name: "disk_data" }), "/data")).toBe(false);
  });

  it("singles out one container or node, even of a check run from a probe (ADR-0235)", () => {
    const nodes = sensor({ kind: "kubernetes", name: "k8s", instance: "central", primary: { suffix: "node_ready", per: "node" } });
    expect(perInstance(nodes, "worker-1")).toBe(true);
    expect(perInstance(nodes, "")).toBe(false);
    const docker = sensor({ kind: "docker", name: "docker", primary: { suffix: "container_running", per: "container" } });
    expect(applyToChoices(docker, "web", "app-01", "paris").map((c) => c.label)).toEqual([
      "this sensor only (web)",
      "every container on app-01",
      "every server of paris (site default)",
    ]);
    const pg = sensor({ kind: "postgresql", name: "pg", instance: "central", primary: { suffix: "connections_ratio", per: null } });
    expect(perInstance(pg, "central")).toBe(false);
  });

  it("finds the exact instance's threshold first, muted or not", () => {
    const all = rule({ threshold_id: "a" });
    const muted = rule({ threshold_id: "b", instance: "/boot", enabled: false });
    expect(ruleOf([all, muted], "monitorflow_disk_used_ratio", "/boot")).toBe(muted);
    expect(ruleOf([all, muted], "monitorflow_disk_used_ratio", "/")).toBe(all);
  });

  it("shows disk activity's wait alert on its busy row", () => {
    const wait = rule({ metric: "monitorflow_diskio_wait_seconds", warning: 0.2, critical: null });
    expect(rowRule([diskio], [wait], diskio, "monitorflow_diskio_busy_ratio", "sda")).toBe(wait);
    // The row shows how busy the disk is, in %: the rule says it is about its wait.
    const measure = ruleMeasure(wait, "monitorflow_diskio_busy_ratio");
    const shape = shapeOf([diskio], wait.metric, null);
    expect(ruleCompact(shape, wait, 60_000, measure)).toBe("1 min · disk wait > 200 ms · 5 min");
    expect(ruleSummary(shape, wait, 60_000, measure)).toBe("every 1 min · disk wait · warn > 200 ms · for 5 min");
    expect(ruleMeasure(wait, wait.metric)).toBe("");
  });

  it("badges the most specific level of the timing and the alert", () => {
    expect(ruleLevel(disk, rule({}), true)).toBe("builtin");
    expect(ruleLevel(disk, rule({ origin: "site" }), true)).toBe("site");
    expect(ruleLevel(sensor({ origin: "server" }), rule({ origin: "site" }), true)).toBe("server");
    expect(ruleLevel(disk, rule({ origin: "server", instance: "/var" }), true)).toBe("sensor");
    expect(ruleLevel(cpu, rule({ origin: "server", instance: "total" }), false)).toBe("server");
    expect(ruleLevel(port, undefined, false)).toBe("server");
  });

  it("puts a tag's value between the site's and the server's, and names the tag", () => {
    const databases = { id: "g1", name: "databases" };
    const fromTag = rule({ origin: "tag", threshold_id: "t1", tag: databases });
    expect(ruleLevel(disk, fromTag, true)).toBe("tag");
    expect(ruleLevel(sensor({ origin: "site" }), fromTag, true)).toBe("tag");
    expect(ruleLevel(sensor({ origin: "server" }), fromTag, true)).toBe("server");
    expect(ruleLabel(disk, fromTag, true)).toBe("Tag databases");
    // The check's timing from a tag, its alert built in: the sensor's tag is named.
    expect(ruleLabel(sensor({ origin: "tag", tag: { id: "g2", name: "linux" } }), rule({}), true)).toBe("Tag linux");
    expect(levelLabel("tag", undefined)).toBe("A tag");
    expect(levelLabel("site", databases)).toBe("Site default");
    setActiveLocale("fr");
    expect(ruleLabel(disk, fromTag, true)).toBe("Étiquette databases");
    setActiveLocale("en");
  });

  it("sums a rule up in plain words", () => {
    const percent = shapeOf([disk], "monitorflow_disk_used_ratio", null);
    expect(ruleSummary(percent, rule({ warning: 0.7, critical: 0.8 }), 60_000)).toBe(
      "every 1 min · warn > 70% · crit > 80% · for 5 min",
    );
    expect(ruleSummary(percent, rule({ enabled: false }), 30_000)).toBe("every 30 s · alert turned off");
    expect(ruleSummary(percent, undefined, 300_000)).toBe("every 5 min · no alert");
    expect(ruleCompact(percent, rule({ warning: 0.7, critical: 0.8 }), 60_000)).toBe("1 min · > 70% / 80% · 5 min");
    expect(ruleCompact(percent, rule({ warning: null, critical: 0.8 }), 30_000)).toBe("30 s · > 80% · 5 min");
    expect(ruleCompact(percent, rule({ enabled: false }), 30_000)).toBe("30 s · alert turned off");
    const event = shapeOf([port], "monitorflow_port_443_up", null);
    const up = rule({ metric: "monitorflow_port_443_up", comparison: "<", warning: null, critical: 1, duration_s: 0 });
    expect(ruleSummary(event, up, 60_000)).toBe("every 1 min · critical when it fails");
  });

  it("speaks French", () => {
    setActiveLocale("fr");
    const percent = shapeOf([disk], "monitorflow_disk_used_ratio", null);
    expect(ruleSummary(percent, rule({ warning: 0.7, critical: 0.8 }), 60_000)).toBe(
      "toutes les 1 min · avert. > 70\u00a0% · crit. > 80\u00a0% · pendant 5 min",
    );
    expect(applyToChoices(disk, "/var", "web-1", "paris").map((c) => c.label)).toEqual([
      "ce capteur uniquement (/var)",
      "chaque disque sur web-1",
      "chaque serveur de paris (valeur du site)",
    ]);
    expect(LEVEL_LABELS.site).toBe("Valeur du site");
  });

  it("offers this sensor only where it has several instances, and preselects the level in effect", () => {
    expect(applyToChoices(disk, "/var", "web-1", "paris").map((c) => c.label)).toEqual([
      "this sensor only (/var)",
      "every disk on web-1",
      "every server of paris (site default)",
    ]);
    expect(applyToChoices(cpu, "total", "web-1", "paris").map((c) => c.value)).toEqual(["server", "site"]);
    expect(applyToFor("builtin", true)).toBe("server");
    expect(applyToFor("site", true)).toBe("site");
    expect(applyToFor("sensor", true)).toBe("sensor");
  });

  it("writes one instance's threshold for this sensor, every instance's otherwise, and keeps CPU's total", () => {
    const place = { serverId: "s", siteId: "site", sensor: disk, instance: "/var" };
    expect(thresholdInstance("sensor", place, null)).toBe("/var");
    expect(thresholdInstance("server", place, "/var")).toBeNull();
    expect(thresholdInstance("site", { ...place, sensor: cpu, instance: "total" }, "total")).toBe("total");
  });

  it("resets the most specific override first, and never a check added on the server", () => {
    const place = { serverId: "s", siteId: "site", sensor: sensor({ origin: "server", entry_id: "r1" }), instance: "/var" };
    const row = { id: "r1", name: "disk", instance: "", enabled: true } as SensorConfigEntry;
    const own = rule({ origin: "server", threshold_id: "t1", instance: "/var" });
    expect(ownOverrides(place, own, [row], [disk])).toEqual({ thresholdId: "t1", sensorRowId: null, level: "sensor" });
    const server = rule({ origin: "server", threshold_id: "t2" });
    expect(ownOverrides(place, server, [row], [disk])).toEqual({ thresholdId: "t2", sensorRowId: "r1", level: "server" });
    expect(ownOverrides(place, rule({ origin: "site", threshold_id: "t3" }), [], [disk]).level).toBeNull();
    const added = { ...place, sensor: port, instance: "" };
    expect(ownOverrides(added, rule({ origin: "server", threshold_id: "t4" }), [], []).level).toBeNull();
  });
});
