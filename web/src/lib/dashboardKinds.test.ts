import { afterEach, describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import type { Panel } from "./api";
import { KINDS_FOR, suggestedTitle, withKind } from "./dashboards";
import { KINDS_BY_DATA, dataClassOf, isUpDown, kindChangeNote, kindChoices, switchKind } from "./dashboardKinds";

const panel = (fields: Partial<Panel>): Panel => ({
  id: "p",
  title: "",
  kind: "chart",
  width: 2,
  servers: { kind: "all" },
  metric: "monitorflow_cpu_usage_ratio",
  combine: "each",
  ...fields,
});

/** As the form does: the title follows the choices until it is typed. */
const titled = (p: Panel): Panel => ({ ...p, title: suggestedTitle(p) });

afterEach(() => setActiveLocale("en"));

describe("dataClassOf", () => {
  it("reads the class from the metric's name and the panel's unit", () => {
    expect(dataClassOf(panel({}))).toBe("ratio");
    expect(dataClassOf(panel({ metric: "monitorflow_memory_used_bytes" }))).toBe("additive");
    expect(dataClassOf(panel({ metric: "monitorflow_net_receive_bytes_per_second" }))).toBe("additive");
    expect(dataClassOf(panel({ metric: "monitorflow_disk_inodes_free" }))).toBe("additive");
    expect(dataClassOf(panel({ metric: "monitorflow_snmp_temp_celsius" }))).toBe("measure");
    expect(dataClassOf(panel({ metric: "monitorflow_ping_rtt_seconds" }))).toBe("measure");
    expect(dataClassOf(panel({ metric: "monitorflow_ping_up" }))).toBe("upDown");
    expect(dataClassOf(panel({ metric: "monitorflow_systemd_active" }))).toBe("upDown");
    // A unit chosen under Advanced wins over the name, except for yes or no values.
    expect(dataClassOf(panel({ metric: "custom_level", unit: "ratio" }))).toBe("ratio");
    expect(dataClassOf(panel({ metric: "monitorflow_ping_up", unit: "ratio" }))).toBe("upDown");
  });

  it("reads a table's first column, and nothing for panels without a metric", () => {
    const table = withKind(panel({ metric: "monitorflow_snmp_temp_celsius" }), "table");
    expect(dataClassOf(table)).toBe("measure");
    expect(dataClassOf(panel({ kind: "states", metric: undefined, combine: undefined }))).toBeNull();
    expect(dataClassOf(panel({ kind: "alerts", metric: undefined, combine: undefined }))).toBeNull();
    expect(dataClassOf(panel({ kind: "text", metric: undefined, combine: undefined }))).toBeNull();
  });

  it("knows the yes or no metrics", () => {
    expect(isUpDown("monitorflow_snmp_if_oper_up")).toBe(true);
    expect(isUpDown("monitorflow_package_installed")).toBe(true);
    expect(isUpDown("monitorflow_snmp_uptime_seconds")).toBe(false);
  });
});

describe("kindChoices", () => {
  it("offers only the kinds suited to the data", () => {
    expect(kindChoices(panel({})).kinds).toEqual(["chart", "area", "heatmap", "gauge", "figure", "bars", "top", "states", "table"]);
    expect(kindChoices(panel({ metric: "monitorflow_memory_used_bytes" })).kinds).toEqual([
      "chart",
      "area",
      "columns",
      "heatmap",
      "gauge",
      "figure",
      "bars",
      "top",
      "states",
      "pie",
      "table",
    ]);
    expect(kindChoices(panel({ metric: "monitorflow_snmp_temp_celsius" })).kinds).not.toContain("pie");
    expect(kindChoices(panel({ kind: "states", metric: "monitorflow_ping_up" }))).toEqual({
      kinds: ["states", "chart", "heatmap", "figure", "table"],
      unsuited: [],
      data: "upDown",
    });
  });

  it("keeps the panel's own kind when it does not suit, last and marked", () => {
    const pie = panel({ kind: "pie", combine: undefined });
    expect(kindChoices(pie)).toEqual({ kinds: [...KINDS_BY_DATA.ratio, "pie"], unsuited: ["pie"], data: "ratio" });
    const gauge = panel({ kind: "gauge", metric: "monitorflow_ping_up", combine: "max" });
    expect(kindChoices(gauge).unsuited).toEqual(["gauge"]);
    expect(kindChoices(gauge).kinds.at(-1)).toBe("gauge");
  });

  it("offers every way for what is not a metric", () => {
    expect(kindChoices(panel({ kind: "states", metric: undefined, combine: undefined }))).toEqual({
      kinds: ["states", "pie", "figure"],
      unsuited: [],
      data: null,
    });
    expect(kindChoices(panel({ kind: "timeline", metric: undefined, combine: undefined })).kinds).toEqual(KINDS_FOR.alerts);
  });

  it("only ever offers kinds a metric can be drawn as", () => {
    for (const kinds of Object.values(KINDS_BY_DATA)) {
      for (const kind of kinds) expect(KINDS_FOR.metric).toContain(kind);
      expect(kinds).toContain("chart");
      expect(kinds).toContain("table");
    }
  });
});

describe("kindChangeNote", () => {
  const chart = titled(panel({ instance: "total" }));

  it("says a gauge combines the servers into one value, and the new title", () => {
    const gauge = titled(withKind(chart, "gauge"));
    expect(kindChangeNote(chart, gauge)).toBe("A gauge shows a single value: servers now combine as “Highest”. Title updated.");
    setActiveLocale("fr");
    expect(kindChangeNote(chart, gauge)).toBe(
      "La jauge montre une seule valeur\u00a0: combinaison passée à «\u00a0Le plus haut\u00a0». Titre mis à jour.",
    );
  });

  it("leaves out a typed title, which stays", () => {
    const typed = { ...chart, title: "Busy CPUs" };
    expect(kindChangeNote(typed, withKind(typed, "figure"))).toBe("A figure shows a single value: servers now combine as “Average”.");
  });

  it("names the order a list takes", () => {
    const disk = titled(panel({ metric: "monitorflow_memory_available_ratio" }));
    expect(kindChangeNote(disk, titled(withKind(disk, "bars")))).toBe("Order set to “Lowest first”. Title updated.");
  });

  it("names the settings the new kind drops", () => {
    const set = { ...chart, title: "CPU", thresholds: { warning: 0.8 }, color: 3, max: 2 };
    expect(kindChangeNote(set, withKind(set, "table"))).toBe(
      "Order set to “Highest first”. Settings removed, as “Table” does not use them: thresholds, scale, and colour.",
    );
  });

  it("says nothing when only the kind changes", () => {
    expect(kindChangeNote(chart, titled(withKind(chart, "area")))).toBeNull();
    // From servers listed to one line per server is no news either.
    const bars = titled(withKind(chart, "bars"));
    expect(kindChangeNote(bars, { ...withKind(bars, "chart"), title: bars.title })).toBeNull();
    const figure = titled(panel({ kind: "figure", combine: "max" }));
    expect(kindChangeNote(figure, titled(withKind(figure, "chart")))).toBeNull();
  });

  it("tells when the servers combine another way", () => {
    const count = titled(panel({ kind: "figure", combine: "count" }));
    expect(kindChangeNote(count, titled(withKind(count, "chart")))).toBe(
      "Servers now combine as “One line per server (the 8 worst)”. Title updated.",
    );
  });
});

describe("switchKind", () => {
  it("keeps a table's metric and what it watches", () => {
    const table = withKind(panel({ metric: "monitorflow_disk_used_ratio", instance: "/var" }), "table");
    expect(table.metric).toBeUndefined();
    expect(switchKind(table, "gauge")).toMatchObject({ kind: "gauge", metric: "monitorflow_disk_used_ratio", instance: "/var" });
    expect(switchKind(table, "gauge")).not.toHaveProperty("columns");
    expect(switchKind(table, "states")).toMatchObject({ kind: "states", metric: "monitorflow_disk_used_ratio" });
    expect(switchKind(table, "table")).toEqual(table);
  });

  it("is withKind for every other panel", () => {
    for (const kind of KINDS_FOR.metric) expect(switchKind(panel({}), kind)).toEqual(withKind(panel({}), kind));
  });
});
