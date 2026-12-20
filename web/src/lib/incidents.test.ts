import { describe, expect, it } from "vitest";

import {
  INCIDENT_MARGINS,
  NO_FILTERS,
  apiQuery,
  filtersFromQuery,
  filtersToQuery,
  incidentTitle,
  incidentWindow,
  MAX_RANGE_S,
  isOffline,
  isValueThreshold,
  breaches,
  resolveLevel,
  resolvesWhen,
  ruleInForce,
  thresholdsChanged,
} from "./incidents";
import { incidentPeerHref, incidentsHref } from "./routes";

const SITE = "0b8d2f6e-1c4a-4f7e-9d2b-3a5c6e7f8a90";
const SERVER = "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a01";
const GROUP = "9a3e2c1b-7d4f-4e6a-8b5c-1d2e3f4a5b6c";

describe("incident filters", () => {
  it("round-trip through the query string", () => {
    const filters = { state: "open", severity: "critical", siteId: SITE, serverId: SERVER, groupId: GROUP } as const;
    const query = filtersToQuery(filters);
    expect(query).toBe(`state=open&severity=critical&site=${SITE}&server=${SERVER}&group=${GROUP}`);
    expect(filtersFromQuery(new URLSearchParams(query))).toEqual(filters);
  });

  it("leave defaults out of the query string", () => {
    expect(filtersToQuery(NO_FILTERS)).toBe("");
    expect(filtersToQuery({ ...NO_FILTERS, state: "resolved" })).toBe("state=resolved");
    // A notification's incidents are all of them by default.
    expect(filtersFromQuery(new URLSearchParams(`group=${GROUP}`)).state).toBe("all");
    expect(filtersToQuery({ ...NO_FILTERS, state: "all", groupId: GROUP })).toBe(`group=${GROUP}`);
  });

  it("ignore unknown and malformed values", () => {
    const params = new URLSearchParams("state=closed&severity=Critical&site=paris&server=1&group=x&sort=asc");
    expect(filtersFromQuery(params)).toEqual(NO_FILTERS);
    expect(filtersFromQuery(new URLSearchParams(`server=${SERVER.toUpperCase()}`)).serverId).toBe(SERVER);
  });

  it("map to the API's parameters", () => {
    // Open incidents unless the History tab says otherwise.
    expect(apiQuery(NO_FILTERS)).toEqual({ state: "open" });
    expect(apiQuery({ ...NO_FILTERS, state: "all" })).toEqual({});
    expect(apiQuery({ state: "resolved", severity: "warning", siteId: SITE, serverId: SERVER, groupId: GROUP })).toEqual({
      state: "resolved",
      severity: "warning",
      site_id: SITE,
      server_id: SERVER,
      group: GROUP,
    });
  });

  it("build links to the list", () => {
    expect(incidentsHref()).toBe("/incidents/");
    expect(incidentsHref({ state: "open", serverId: SERVER })).toBe(`/incidents/?server=${SERVER}`);
    expect(incidentsHref({ groupId: GROUP })).toBe(`/incidents/?group=${GROUP}`);
  });
});

describe("incidentWindow", () => {
  const now = new Date("2026-10-19T12:00:00Z");
  const at = (iso: string) => Date.parse(iso) / 1000;

  it("frames an open incident from a margin before it to now", () => {
    expect(incidentWindow("2026-10-19T11:50:00Z", null, now)).toEqual({
      start: at("2026-10-19T11:35:00Z"),
      end: at("2026-10-19T12:00:00Z"),
      step: 30,
    });
  });

  it("frames a resolved incident with a margin on both sides", () => {
    // 4 h long: a 1 h margin on each side, 6 h at 2 min steps.
    expect(incidentWindow("2026-10-18T10:00:00Z", "2026-10-18T14:00:00Z", now)).toEqual({
      start: at("2026-10-18T09:00:00Z"),
      end: at("2026-10-18T15:00:00Z"),
      step: 120,
    });
  });

  it("keeps long incidents to a few hundred points", () => {
    const { start, end, step } = incidentWindow("2026-09-19T12:00:00Z", null, now);
    expect((end - start) / step).toBeLessThanOrEqual(360);
    expect(start % step).toBe(0);
  });

  it("shows the last 31 days of a longer incident, which the API answers", () => {
    // Open 45 days: with its margin, 56 days, more than the metrics API's 31.
    const open = incidentWindow("2026-09-04T12:00:00Z", null, now);
    expect(open.end - open.start).toBeLessThanOrEqual(MAX_RANGE_S);
    expect(open.end).toBeGreaterThanOrEqual(at("2026-10-19T12:00:00Z"));
    expect(open.start % open.step).toBe(0);
    // A wide margin chosen with the buttons is cut the same way.
    const wide = incidentWindow("2026-09-20T12:00:00Z", null, now, 3 * 86_400);
    expect(wide.end - wide.start).toBeLessThanOrEqual(MAX_RANGE_S);
    // So is a resolved one: its end and the margin after it stay.
    const resolved = incidentWindow("2026-08-01T00:00:00Z", "2026-10-01T00:00:00Z", now);
    expect(resolved.end).toBeGreaterThanOrEqual(at("2026-10-01T00:00:00Z"));
    expect(resolved.end - resolved.start).toBeLessThanOrEqual(MAX_RANGE_S);
  });
});

describe("incident window margins and recovery", () => {
  const now = new Date("2026-10-19T12:00:00Z");

  it("uses the margin chosen with the window buttons", () => {
    const window = incidentWindow("2026-10-19T11:00:00Z", "2026-10-19T11:10:00Z", now, 3 * 3600);
    expect(window.start).toBeLessThanOrEqual(Date.parse("2026-10-19T08:00:00Z") / 1000);
    expect(window.end).toBeGreaterThanOrEqual(now.getTime() / 1000 - window.step);
    expect(INCIDENT_MARGINS.map((m) => m.label)).toEqual(["± 3 h", "± 12 h", "± 3 d"]);
  });

  it("says when the engine resolves, past the lowest threshold by the hysteresis", () => {
    const pct = (v: number) => `${Math.round(v * 100)}%`;
    const threshold = { metric: "m", instance: null, comparison: ">" as const, warning: 0.85, critical: 0.95, duration_s: 300, hysteresis: 0.02 };
    expect(resolvesWhen(threshold, pct)).toBe("the value is at or below 83%");
    expect(resolvesWhen({ ...threshold, warning: null }, pct)).toBe("the value is at or below 93%");
    expect(resolvesWhen({ ...threshold, comparison: "<", warning: 0.1, critical: null }, pct)).toBe("the value is at or above 12%");
    expect(resolvesWhen({ ...threshold, warning: null, critical: null }, pct)).toBeNull();
  });

  it("finds where the engine resolves, past the lowest threshold by the hysteresis", () => {
    const threshold = { metric: "m", instance: null, comparison: ">" as const, warning: 0.85, critical: 0.95, duration_s: 300, hysteresis: 0.02 };
    expect(resolveLevel(threshold)).toEqual({ severity: "warning", starts: 0.85, limit: expect.closeTo(0.83) });
    expect(resolveLevel({ ...threshold, warning: null })).toEqual({ severity: "critical", starts: 0.95, limit: expect.closeTo(0.93) });
    expect(resolveLevel({ ...threshold, comparison: "<", warning: 0.1, critical: null })).toEqual({
      severity: "warning",
      starts: 0.1,
      limit: expect.closeTo(0.12),
    });
    expect(resolveLevel({ ...threshold, warning: null, critical: null })).toBeNull();
  });

  it("tells a breach on the alarm side of each comparison, the level included or not as the engine does", () => {
    expect([0.79, 0.8, 0.81].map((v) => breaches(">", 0.8, v))).toEqual([false, false, true]);
    expect([0.79, 0.8, 0.81].map((v) => breaches(">=", 0.8, v))).toEqual([false, true, true]);
    expect([0.09, 0.1, 0.11].map((v) => breaches("<", 0.1, v))).toEqual([true, false, false]);
    expect([0.09, 0.1, 0.11].map((v) => breaches("<=", 0.1, v))).toEqual([true, true, false]);
  });

  it("judges by the rule in force, or the copy taken at opening without one", () => {
    const threshold = { metric: "m", instance: null, comparison: ">" as const, warning: 0.85, critical: 0.95, duration_s: 300, hysteresis: 0.02 };
    const lowered = { ...threshold, warning: 0.8, critical: 0.9 };
    expect(ruleInForce({ threshold, threshold_now: lowered })).toBe(lowered);
    expect(ruleInForce({ threshold, threshold_now: null })).toBe(threshold);
    expect(thresholdsChanged(threshold, lowered)).toBe(true);
    expect(thresholdsChanged(threshold, { ...threshold, critical: null })).toBe(true);
    expect(thresholdsChanged(threshold, { ...threshold, comparison: ">=" })).toBe(true);
    // The duration and the recovery margin do not move the lines.
    expect(thresholdsChanged(threshold, { ...threshold, duration_s: 0, hysteresis: 0 })).toBe(false);
  });

  it("knows a plain value threshold from richer rules and offline incidents", () => {
    const threshold = { metric: "m", instance: null, comparison: ">" as const, warning: 0.85, critical: 0.95, duration_s: 300, hysteresis: 0.02 };
    expect(isValueThreshold({ metric: "m", threshold })).toBe(true);
    expect(isValueThreshold({ metric: "m", kind: "forecast", threshold })).toBe(false);
    expect(isValueThreshold({ metric: "m", threshold: { ...threshold, conditions: [{ metric: "n", instance: null, function: "value", comparison: ">", value: 1 }] } })).toBe(false);
    expect(isValueThreshold({ metric: "offline", threshold })).toBe(false);
  });
});

describe("offline incidents", () => {
  it("are titled and linked to their server or relay", () => {
    expect(isOffline({ metric: "offline" })).toBe(true);
    expect(incidentTitle({ metric: "offline", instance: "" })).toBe("Offline");
    expect(incidentTitle({ metric: "monitorflow_disk_used_ratio", instance: "/var" })).toBe("Disk used /var");
    expect(incidentPeerHref({ server_id: "s1" })).toBe("/servers/view/?id=s1");
    expect(incidentPeerHref({ server_id: null, relay_id: "r1" })).toBe("/settings/relays/view/?id=r1");
  });
});
