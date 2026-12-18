import { afterEach, describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import type { Panel } from "./api";
import { lowIsBad } from "./dashboards";
import { type LimitTexts, checkLimits, fieldText, inPercent, limitTexts, parseField, swapped, withLimits } from "./panelThresholds";

const cpu: Panel = {
  id: "a",
  title: "CPU",
  kind: "gauge",
  width: 1,
  servers: { kind: "all" },
  metric: "monitorflow_cpu_usage_ratio",
  instance: "total",
  combine: "max",
};
const memory: Panel = { ...cpu, title: "Memory", metric: "monitorflow_memory_available_ratio", instance: undefined };
const diskFree: Panel = { ...cpu, title: "Free", metric: "monitorflow_disk_free_bytes", instance: "/" };
const load: Panel = { ...cpu, title: "Load", metric: "monitorflow_cpu_load15", instance: undefined };

const texts = (values: Partial<LimitTexts>): LimitTexts => ({ warning: "", critical: "", min: "", max: "", ...values });
/** Spaces as a plain space: French puts a narrow no-break space before "%". */
const plain = (text: string | undefined) => text?.replace(/[\u00a0\u202f]/g, " ");

afterEach(() => setActiveLocale("en"));

describe("percent to ratio and back", () => {
  it("stores a percentage as a ratio", () => {
    expect(parseField("80", true)).toBe(0.8);
    expect(parseField("0,5", true)).toBe(0.005);
    expect(parseField("0.5", true)).toBe(0.005);
    expect(parseField(" 80 % ", true)).toBe(0.8);
    expect(parseField("8 000", true)).toBe(80);
    // 1.1 / 100 is 0.011000000000000001 in floating point.
    expect(parseField("1,1", true)).toBe(0.011);
    expect(parseField("57", true)).toBe(0.57);
  });

  it("keeps other units as typed", () => {
    expect(parseField("80", false)).toBe(80);
    expect(parseField("-5", false)).toBe(-5);
    expect(parseField("2,5", false)).toBe(2.5);
    expect(parseField("80%", false)).toBeNull();
  });

  it("tells an empty field from one that is not a number", () => {
    expect(parseField("", true)).toBeUndefined();
    expect(parseField("  ", false)).toBeUndefined();
    for (const text of ["abc", "8O", "1,2,3", "-", "1e999", "0x10"]) expect(parseField(text, false), text).toBeNull();
  });

  it("shows a stored ratio in percent without float noise, in the language's decimals", () => {
    expect(fieldText(0.07, true)).toBe("7");
    expect(fieldText(0.29, true)).toBe("29");
    expect(fieldText(0.005, true)).toBe("0.5");
    expect(fieldText(80, true)).toBe("8000");
    expect(fieldText(undefined, true)).toBe("");
    expect(fieldText(1234.5, false)).toBe("1234.5");
    setActiveLocale("fr");
    expect(fieldText(0.005, true)).toBe("0,5");
    expect(fieldText(0.123, true)).toBe("12,3");
  });

  it("gives back the same percentage after a round trip", () => {
    for (let tenths = 0; tenths <= 1000; tenths++) {
      const shown = String(tenths / 10);
      expect(fieldText(parseField(shown, true)!, true), shown).toBe(shown);
    }
  });
});

describe("which side is bad", () => {
  it("is high for CPU and low for available memory and free space", () => {
    expect([cpu, memory, diskFree].map((p) => lowIsBad(p.metric!))).toEqual([false, true, true]);
  });

  it("types ratios in percent, other units as they are", () => {
    expect([cpu, memory, diskFree, load].map(inPercent)).toEqual([true, true, false, false]);
    expect(inPercent({ ...load, unit: "ratio" })).toBe(true);
  });
});

describe("checkLimits", () => {
  it("accepts thresholds in order for the metric's bad side", () => {
    expect(checkLimits(cpu, texts({ warning: "80", critical: "90" }))).toMatchObject({
      values: { warning: 0.8, critical: 0.9 },
      errors: {},
      thresholdsOk: true,
    });
    expect(checkLimits(memory, texts({ warning: "20", critical: "10" })).thresholdsOk).toBe(true);
    expect(checkLimits(diskFree, texts({ warning: "20000000000", critical: "5000000000" })).thresholdsOk).toBe(true);
    // One threshold alone has no order.
    expect(checkLimits(memory, texts({ critical: "95" })).thresholdsOk).toBe(true);
  });

  it("refuses a critical value below the warning where high is bad, naming both", () => {
    const check = checkLimits(cpu, texts({ warning: "90", critical: "80" }));
    expect(check.thresholdsOk).toBe(false);
    expect(check.order).toEqual({ kind: "inverted", message: "Critical (80%) must be higher than warning (90%), since above is bad here." });
  });

  it("refuses a critical value above the warning where low is bad, in French too", () => {
    expect(checkLimits(memory, texts({ warning: "10", critical: "20" })).order?.message).toBe(
      "Critical (20%) must be lower than warning (10%), since below is bad here.",
    );
    setActiveLocale("fr");
    expect(plain(checkLimits(memory, texts({ warning: "10", critical: "20" })).order?.message)).toBe(
      "Le seuil critique (20 %) doit être plus bas que l’avertissement (10 %), puisqu’en dessous, c’est mauvais.",
    );
    expect(plain(checkLimits(diskFree, texts({ warning: "1073741824", critical: "2147483648" })).order?.message)).toMatch(
      /^Le seuil critique \(2 Gio\) doit être plus bas que l’avertissement \(1 Gio\)/,
    );
  });

  it("refuses equal values, with nothing to swap", () => {
    expect(checkLimits(cpu, texts({ warning: "80", critical: "80" })).order).toEqual({
      kind: "equal",
      message: "Warning and critical are both 80%: critical must be higher.",
    });
    expect(checkLimits(memory, texts({ warning: "0,5", critical: "0.5" })).order?.message).toBe(
      "Warning and critical are both 0.5%: critical must be lower.",
    );
  });

  it("keeps percentages from 0 to 100", () => {
    expect(checkLimits(cpu, texts({ warning: "0", critical: "100" })).thresholdsOk).toBe(true);
    const check = checkLimits(cpu, texts({ warning: "8000", critical: "-1" }));
    expect(check.errors).toEqual({
      warning: "8,000% is not possible: a percentage goes from 0 to 100%.",
      critical: "-1% is not possible: a percentage goes from 0 to 100%.",
    });
    // An impossible value is not compared with the other.
    expect(check.order).toBeUndefined();
    expect(check.thresholdsOk).toBe(false);
    // Other units take any finite number.
    expect(checkLimits(load, texts({ warning: "8000", critical: "9000" })).thresholdsOk).toBe(true);
    expect(checkLimits({ ...cpu, metric: "monitorflow_temperature_celsius" }, texts({ warning: "-10", critical: "-5" })).thresholdsOk).toBe(true);
  });

  it("says when a field is not a number", () => {
    expect(checkLimits(cpu, texts({ warning: "eighty" })).errors).toEqual({ warning: "Enter a number." });
    expect(checkLimits(load, texts({ max: "1e999" })).errors).toEqual({ max: "Enter a number." });
  });

  it("wants the scale to go up, past 100 % for ratios if asked", () => {
    expect(checkLimits(cpu, texts({ min: "0", max: "200" }))).toMatchObject({ values: { min: 0, max: 2 }, scaleOk: true });
    const check = checkLimits(cpu, texts({ min: "50", max: "10" }));
    expect(check.scale).toBe("The scale must go up: 10% is not above 50%.");
    expect(check.scaleOk).toBe(false);
    expect(check.thresholdsOk).toBe(true);
    expect(checkLimits(load, texts({ min: "5", max: "5" })).scaleOk).toBe(false);
  });
});

describe("withLimits", () => {
  it("stores valid values in the metric's unit", () => {
    expect(withLimits(cpu, texts({ warning: "80", critical: "90", max: "50" }))).toEqual({
      ...cpu,
      thresholds: { warning: 0.8, critical: 0.9 },
      max: 0.5,
    });
    expect(withLimits(load, texts({ critical: "4" }))).toEqual({ ...load, thresholds: { critical: 4 } });
  });

  it("leaves out what cannot be kept, until it is fixed", () => {
    const saved = { ...cpu, thresholds: { warning: 0.5, critical: 0.6 }, min: 0, max: 1 };
    expect(withLimits(saved, texts({ warning: "90", critical: "80", min: "0", max: "100" }))).toEqual({ ...cpu, min: 0, max: 1 });
    expect(withLimits(saved, texts({ warning: "80", critical: "x", min: "50", max: "10" }))).toEqual(cpu);
    expect(withLimits(saved, texts({}))).toEqual(cpu);
  });

  it("leaves panels without values alone", () => {
    const states: Panel = { id: "s", title: "States", kind: "states", width: 1, servers: { kind: "all" } };
    expect(withLimits(states, texts({ warning: "80" }))).toBe(states);
    const table: Panel = { ...cpu, kind: "table", columns: [{ metric: cpu.metric! }] };
    expect(withLimits(table, texts({ warning: "80" }))).toBe(table);
  });

  it("shows a stored threshold impossible for its unit as it is, converted, so it can be fixed", () => {
    const old = { ...cpu, thresholds: { warning: 80, critical: 0.9 } };
    const shown = limitTexts(old);
    expect(shown).toEqual({ warning: "8000", critical: "90", min: "", max: "" });
    expect(checkLimits(old, shown).errors.warning).toBe("8,000% is not possible: a percentage goes from 0 to 100%.");
    expect(withLimits(old, swapped(swapped(shown))).thresholds).toBeUndefined();
    expect(withLimits(old, { ...shown, warning: "80" }).thresholds).toEqual({ warning: 0.8, critical: 0.9 });
  });

  it("swaps warning and critical", () => {
    expect(swapped(texts({ warning: "90", critical: "80", min: "1" }))).toEqual(texts({ warning: "80", critical: "90", min: "1" }));
  });
});
