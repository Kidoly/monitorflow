import { afterEach, describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { row, side, wazuh } from "@/test/wazuh";

import { reasonText, timeSince, wazuhReason, wazuhStatus, worstFirst } from "./wazuh";

describe("wazuhStatus", () => {
  it("says off, silent, half silent, connected or not read yet", () => {
    expect(wazuhStatus(null)).toBeUndefined();
    expect(wazuhStatus(wazuh({ enabled: false }))?.text).toBe("Off");
    const failing = side({ failing_since: "2026-12-24T09:00:00Z" });
    expect(wazuhStatus(wazuh({ api: failing }))).toEqual({ text: "Not answering", tone: "bad" });
    expect(wazuhStatus(wazuh({ indexer: failing }))).toEqual({ text: "Indexer not answering", tone: "warn" });
    expect(wazuhStatus(wazuh())?.text).toBe("Connected");
    expect(wazuhStatus(wazuh({ api: side({ last_success_at: null }) }))?.tone).toBe("info");
  });
});

describe("worstFirst", () => {
  it("puts lost agents, then uncovered servers, then what Wazuh sees as worst", () => {
    const rows = [
      row("calm"),
      row("excluded", { state: "excluded" }),
      row("holed", { vulnerabilities: { critical: 2, high: 0, medium: 0, low: 0 } }),
      row("attacked", { alerts: { critical: 1, high: 0 } }),
      row("bare", { state: "missing", agent: null }),
      row("lost", { state: "disconnected" }),
    ];
    expect(rows.sort(worstFirst).map((r) => r.hostname)).toEqual(["lost", "bare", "attacked", "holed", "calm", "excluded"]);
  });
});

describe("words", () => {
  afterEach(() => setActiveLocale("en"));

  it("translates the server's sentences about Wazuh and leaves the others", () => {
    setActiveLocale("fr");
    expect(wazuhReason("3 serious Wazuh alerts in the last hour")).toBe("3 alertes Wazuh graves dans la dernière heure");
    expect(wazuhReason("Peaked at 1 serious Wazuh alert in an hour")).toBe("Jusqu’à 1 alerte Wazuh grave en une heure");
    expect(wazuhReason("The Wazuh agent is disconnected while the server runs")).toMatch(/^L’agent Wazuh est déconnecté/);
    expect(wazuhReason("Offline for 5 min")).toBe("Offline for 5 min");
    expect(reasonText("login")).toMatch(/refusé/);
    expect(reasonText("something new")).toBe("La lecture a échoué.");
  });

  it("says how long ago in a duration", () => {
    expect(timeSince("2026-12-24T09:00:00Z", new Date("2026-12-24T09:12:00Z"))).toBe("12 min");
  });
});
