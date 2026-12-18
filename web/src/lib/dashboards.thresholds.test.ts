import { describe, expect, it } from "vitest";

import { chartThresholds, thresholdHint } from "@/components/DashboardPanel";

import type { Panel } from "./api";
import { levelOf, panelScale, panelThresholds, thresholdBands } from "./dashboards";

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
const memory: Panel = { ...cpu, metric: "monitorflow_memory_available_ratio", instance: undefined };
const warn = "var(--threshold-warn)";
const crit = "var(--threshold-crit)";

describe("thresholds saved before ADR-0214", () => {
  // 80 typed for 80 %, stored as is: the gauge went from 0 to 8 000 %.
  const old: Panel = { ...cpu, thresholds: { warning: 80, critical: 0.005 } };

  it("leave out a threshold impossible for the unit", () => {
    expect(panelThresholds(old)).toEqual({ critical: 0.005 });
    expect(panelThresholds({ ...cpu, thresholds: { warning: -0.1, critical: 1.5 } })).toEqual({});
    // Any finite value is possible for other units.
    expect(panelThresholds({ ...cpu, metric: "monitorflow_cpu_load15", thresholds: { warning: 80 } })).toEqual({ warning: 80 });
  });

  it("do not stretch the scale", () => {
    expect(panelScale(old, [0.86])).toEqual({ min: 0, max: 1 });
    expect(panelScale({ ...old, thresholds: { warning: 80, critical: 90 } }, [0.4])).toEqual({ min: 0, max: 1 });
  });

  it("colour by the possible ones only", () => {
    expect(levelOf(old, 0.86)).toBe("critical");
    expect(levelOf({ ...cpu, thresholds: { warning: 80 } }, 0.86)).toBe("ok");
    expect(chartThresholds(old).map((l) => [l.severity, l.value])).toEqual([["critical", 0.005]]);
    expect(thresholdHint({ ...cpu, kind: "bars", thresholds: { warning: 80 } })).toBeNull();
  });

  it("leave valid dashboards as they were", () => {
    const valid = { ...cpu, thresholds: { warning: 0.8, critical: 0.9 } };
    expect(panelScale(valid, [0.4])).toEqual({ min: 0, max: 1 });
    expect(thresholdBands(valid, 0, 1)).toEqual([
      { from: 0.8, to: 0.9, color: warn },
      { from: 0.9, to: 1, color: crit },
    ]);
    expect(chartThresholds(valid).map((l) => l.value)).toEqual([0.8, 0.9]);
    const bytes: Panel = { ...cpu, metric: "monitorflow_memory_used_bytes", thresholds: { critical: 50 } };
    expect(panelScale(bytes, [10])).toEqual({ min: 0, max: 50 });
  });
});

describe("thresholdBands", () => {
  it("never runs backwards for a pair saved in the wrong order", () => {
    // Values at 0.8 and above are critical already: no amber stretch.
    expect(thresholdBands({ ...cpu, thresholds: { warning: 0.9, critical: 0.8 } }, 0, 1)).toEqual([{ from: 0.8, to: 1, color: crit }]);
    expect(thresholdBands({ ...memory, thresholds: { warning: 0.1, critical: 0.2 } }, 0, 1)).toEqual([{ from: 0, to: 0.2, color: crit }]);
  });

  it("keeps each stretch within the scale", () => {
    const scaled = { ...cpu, min: 0.5, max: 0.85, thresholds: { warning: 0.3, critical: 0.9 } };
    expect(thresholdBands(scaled, 0.5, 0.85)).toEqual([{ from: 0.5, to: 0.85, color: warn }]);
    expect(thresholdBands({ ...memory, thresholds: { warning: 0.2, critical: 0.1 } }, 0.15, 1)).toEqual([{ from: 0.15, to: 0.2, color: warn }]);
    // A threshold at the top of the scale draws nothing.
    expect(thresholdBands({ ...cpu, thresholds: { critical: 1 } }, 0, 1)).toEqual([]);
  });
});
