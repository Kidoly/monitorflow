import { describe, expect, it } from "vitest";

import { t } from "@/i18n";
import { setActiveLocale } from "@/i18n/locale";
import { WEB1, WEB2, campaign, detail, server } from "@/test/campaigns";

import type { CampaignRequest } from "./api";
import {
  campaignSubline,
  campaignTargets,
  canAct,
  canDelete,
  canRelaunch,
  copyName,
  describeThreshold,
  describeUpdate,
  describeWindow,
  draftFromCampaign,
  editMode,
  emptyDraft,
  excludes,
  failedServers,
  inGroup,
  MAJOR_UPGRADES,
  needsAttention,
  stateLabel,
  newWindow,
  planWaves,
  releaseLabel,
  requestFromCampaign,
  runsRelease,
  searchServers,
  updateSources,
  shortWindow,
  softwareFamilies,
  toRequest,
  validLinuxPackage,
  validMsiValue,
  validateCampaign,
} from "./campaigns";

const ids = (n: number) => Array.from({ length: n }, (_, i) => `s${i + 1}`);

const valid = (overrides: Partial<CampaignRequest> = {}): CampaignRequest => ({
  ...toRequest({ ...emptyDraft("c1"), name: "October", serverIds: ["s1"] }),
  ...overrides,
});

describe("planWaves", () => {
  it("places explicit servers first, then sizes and percentages, the rest last", () => {
    const plan = planWaves(ids(10), [{ servers: ["s10"] }, { size: 2 }, { percent: 25 }]);
    expect(plan).toEqual({ waves: [["s10"], ["s1", "s2"], ["s3", "s4", "s5"], ["s6", "s7", "s8", "s9"]] });
    expect(planWaves(ids(3), [])).toEqual({ waves: [ids(3)] });
  });

  it("refuses what the server refuses", () => {
    expect(planWaves(ids(2), [{ size: 2 }, { size: 1 }])).toEqual({ error: "batch 2 would be empty" });
    expect(planWaves(ids(2), [{ servers: ["s1"] }, { servers: ["s1"] }])).toEqual({
      error: "a server is in more than one batch",
    });
    expect(planWaves(ids(2), [{ servers: ["x"] }])).toEqual({
      error: "a server of batch 1 is not a target of the campaign",
    });
    expect(planWaves(ids(2), [{ percent: 0 }])).toEqual({ error: "a batch percentage is 1 to 100" });
    expect(planWaves(ids(200), Array(101).fill({ size: 1 }))).toEqual({ error: "at most 100 batches" });
  });
});

describe("validateCampaign", () => {
  it("accepts a minimal campaign", () => {
    expect(validateCampaign(valid(), ["s1"])).toEqual([]);
  });

  it("checks the name, targets, packages and threshold like the API", () => {
    expect(validateCampaign(valid({ name: " October" }), ["s1"])[0]).toMatch(/name must be 1 to 64/);
    expect(validateCampaign(valid({ name: "x".repeat(65) }), ["s1"])).toHaveLength(1);
    expect(validateCampaign(valid({ server_ids: [] }), [])).toEqual(["Choose a site or servers to update."]);
    expect(validateCampaign(valid({ site_id: "site-1", server_ids: [] }), [])).toEqual([
      "The campaign targets no server.",
    ]);
    expect(validateCampaign(valid({ packages: ["openssl", "-rf"] }), ["s1"])).toEqual(['Invalid package name "-rf".']);
    expect(validateCampaign(valid({ packages: ["auditd-"] }), ["s1"])).toEqual(['Invalid package name "auditd-".']);
    expect(validateCampaign(valid({ packages: ["auditd-+"] }), ["s1"])).toEqual(['Invalid package name "auditd-+".']);
    expect(validateCampaign(valid({ packages: ["g++", "libstdc++6:amd64", "a"] }), ["s1"])).toEqual([]);
    expect(validateCampaign(valid({ failure_threshold: { value: 101, unit: "percent" } }), ["s1"])).toHaveLength(1);
    expect(validateCampaign(valid({ failure_threshold: { value: 1.5, unit: "count" } }), ["s1"])).toHaveLength(1);
    expect(validateCampaign(valid({ command_ttl_s: 30 }), ["s1"])).toHaveLength(1);
    expect(validateCampaign(valid({ waves: [{ size: 1 }, { size: 1 }] }), ["s1"])).toEqual([
      "Batches: batch 2 would be empty.",
    ]);
  });

  it("checks windows", () => {
    const weekly = { kind: "weekly" as const, weekdays: [6], start: "22:00", end: "04:00", timezone: "Europe/Paris" };
    expect(validateCampaign(valid({ windows: [weekly] }), ["s1"])).toEqual([]);
    // Midnight as an end is the end of the day.
    expect(validateCampaign(valid({ windows: [{ ...weekly, start: "00:00", end: "00:00" }] }), ["s1"])).toEqual([]);
    expect(validateCampaign(valid({ windows: [{ ...weekly, end: "22:00" }] }), ["s1"])).toEqual([
      "Window 1: it must end at a different time than it starts.",
    ]);
    expect(validateCampaign(valid({ windows: [{ ...weekly, weekdays: [], timezone: "" }] }), ["s1"])).toHaveLength(2);
    const once = { kind: "once" as const, starts_at: "2026-11-02T04:00:00Z", ends_at: "2026-11-01T20:00:00Z" };
    expect(validateCampaign(valid({ windows: [once] }), ["s1"])).toEqual(["Window 1: it must end after it starts."]);
    expect(validateCampaign(valid({ windows: [{ ...once, starts_at: "" }] }), ["s1"])).toEqual([
      "Window 1: give a start and an end.",
    ]);
  });
});

describe("toRequest", () => {
  it("builds the API body from the form", () => {
    const request = toRequest({
      ...emptyDraft("c1"),
      name: "October",
      siteId: "site-1",
      waves: [
        { kind: "size", value: "1", servers: [] },
        { kind: "percent", value: "50", servers: [] },
        { kind: "servers", value: "", servers: ["s9"] },
      ],
      update: "packages",
      packages: "openssl,  libssl3\ncurl",
      thresholdValue: "10",
      thresholdUnit: "percent",
      windows: [{ ...newWindow("weekly"), weekdays: [7, 6], timezone: " UTC " }],
    });
    expect(request).toEqual({
      customer_id: "c1",
      name: "October",
      site_id: "site-1",
      server_ids: [],
      waves: [{ size: 1 }, { percent: 50 }, { servers: ["s9"] }],
      packages: ["openssl", "libssl3", "curl"],
      security_only: false,
      allow_reboot: false,
      command_ttl_s: 3600,
      failure_threshold: { value: 10, unit: "percent" },
      windows: [{ kind: "weekly", weekdays: [6, 7], start: "22:00", end: "04:00", timezone: "UTC" }],
      // New campaigns set offline servers aside (ADR-0200).
      retry_offline: true,
    });
    expect(toRequest({ ...emptyDraft("c1"), update: "security", packages: "ignored" })).toMatchObject({
      packages: [],
      security_only: true,
    });
    expect("site_id" in toRequest(emptyDraft("c1"))).toBe(false);
  });

  it("sends a one-time window's local times as ISO times, empty when not given", () => {
    const window = newWindow("once");
    const windows = toRequest({
      ...emptyDraft("c1"),
      windows: [
        { ...window, startsAt: "2026-11-07T22:00", endsAt: "nonsense" },
        { ...window, startsAt: "", endsAt: "" },
      ],
    }).windows;
    expect(windows).toEqual([
      { kind: "once", starts_at: new Date(2026, 10, 7, 22, 0).toISOString(), ends_at: "" },
      { kind: "once", starts_at: "", ends_at: "" },
    ]);
  });

  it("targets the customer's unrevoked servers of the site or the list, by hostname", () => {
    const servers = [
      server({ id: "b", hostname: "web-2" }),
      server({ id: "a", hostname: "web-1" }),
      server({ id: "r", hostname: "web-0", revoked_at: "2026-10-20T10:00:00Z" }),
      server({ id: "o", hostname: "db-1", site_id: "site-2" }),
      server({ id: "x", hostname: "aaa", customer_id: "c2" }),
    ];
    expect(campaignTargets(servers, "c1", "site-1", []).map((s) => s.id)).toEqual(["a", "b"]);
    expect(campaignTargets(servers, "c1", "site-1", ["o", "x"]).map((s) => s.id)).toEqual(["o", "a", "b"]);
    expect(campaignTargets(servers, "c1", "", ["b"]).map((s) => s.id)).toEqual(["b"]);
  });

  it("targets the customer's servers with its tag, and the request names the tag", () => {
    const tag = { id: "t1", name: "databases", color: "teal" as const, by_hand: true, by_rule: false };
    const servers = [server({ id: "a", hostname: "db-1", tags: [tag] }), server({ id: "b", hostname: "web-1" }), server({ id: "x", customer_id: "c2", tags: [tag] })];
    expect(campaignTargets(servers, "c1", "", [], false, null, false, "t1").map((s) => s.id)).toEqual(["a"]);
    expect(campaignTargets(servers, "c1", "", ["b"], false, null, false, "t1").map((s) => s.id)).toEqual(["a", "b"]);
    const request = toRequest({ ...emptyDraft("c1"), name: "Databases", tagId: "t1" });
    expect(request).toMatchObject({ tag_id: "t1", server_ids: [] });
    expect(validateCampaign(request, ["a"])).not.toContain(t("campaigns.check.target"));
  });

  it("leaves out hosts without package updates, unless it updates agents", () => {
    const servers = [server({ id: "a" }), server({ id: "b", package_updates: false })];
    expect(campaignTargets(servers, "c1", "site-1", ["b"]).map((s) => s.id)).toEqual(["a"]);
    expect(campaignTargets(servers, "c1", "site-1", [], true).map((s) => s.id)).toEqual(["a", "b"]);
  });

  it("never targets a network device, even to update agents", () => {
    const servers = [server({ id: "a" }), server({ id: "sw", kind: "device", os_family: "device" })];
    expect(campaignTargets(servers, "c1", "site-1", ["sw"], true).map((s) => s.id)).toEqual(["a"]);
    expect(campaignTargets(servers, "c1", "site-1", [], false, ["flatpak"]).map((s) => s.id)).toEqual(["a"]);
  });
});

describe("third-party apps (ADR-0138)", () => {
  it("adds the chosen managers, and drops OS options without the OS", () => {
    const both = toRequest({ ...emptyDraft("c1"), sources: "both", managers: ["flatpak"], update: "security" });
    expect(both).toMatchObject({ security_only: true, third_party: [{ manager: "flatpak", packages: [] }] });
    expect("include_os" in both).toBe(false);
    const apps = toRequest({ ...emptyDraft("c1"), sources: "apps", update: "packages", packages: "openssl" });
    expect(apps).toMatchObject({
      packages: [],
      security_only: false,
      include_os: false,
      third_party: [
        { manager: "winget", packages: [] },
        { manager: "flatpak", packages: [] },
        { manager: "snap", packages: [] },
      ],
    });
    const os = toRequest(emptyDraft("c1"));
    expect("third_party" in os || "include_os" in os).toBe(false);
    const agent = toRequest({ ...emptyDraft("c1"), sources: "apps", update: "agent", agentVersion: "0.5.0" });
    expect("third_party" in agent || "include_os" in agent).toBe(false);
    expect(validateCampaign(valid({ third_party: [] }), ["s1"])).toEqual(["Choose at least one app manager."]);
  });

  it("targets, without the OS, the servers a chosen manager runs on", () => {
    const servers = [
      server({ id: "w", hostname: "win-1", os_family: "windows" }),
      server({ id: "l", hostname: "web-1", package_updates: false }),
    ];
    expect(campaignTargets(servers, "c1", "site-1", [], false, ["flatpak"]).map((s) => s.id)).toEqual(["l"]);
    expect(campaignTargets(servers, "c1", "site-1", [], false, ["winget"]).map((s) => s.id)).toEqual(["w"]);
    expect(campaignTargets(servers, "c1", "site-1", []).map((s) => s.id)).toEqual(["w"]);
  });

  it("names the sources of a campaign", () => {
    const spec = { packages: [], security_only: false, allow_reboot: false };
    expect(describeUpdate({ ...spec, include_os: false, third_party: [{ manager: "winget", packages: [] }] })).toBe(
      "Third-party apps: winget",
    );
    expect(describeUpdate({ ...spec, security_only: true, third_party: [{ manager: "snap", packages: [] }] })).toBe(
      "Security updates, and third-party apps: Snap",
    );
    expect(campaignSubline(campaign({ spec: { ...spec, include_os: false, third_party: [{ manager: "flatpak", packages: [] }] } }))).toBe(
      "2 batches · apps: Flatpak",
    );
  });
});

describe("offline servers (ADR-0200)", () => {
  it("are set aside by default in new campaigns, never in a major upgrade", () => {
    expect(toRequest({ ...emptyDraft("c1"), name: "x" }).retry_offline).toBe(true);
    expect(toRequest({ ...emptyDraft("c1"), retryOffline: false }).retry_offline).toBeUndefined();
    expect(toRequest({ ...emptyDraft("c1"), update: "major" }).retry_offline).toBeUndefined();
    // A campaign keeps what it had; one made before the option has none.
    expect(draftFromCampaign(detail()).retryOffline).toBe(false);
    expect(draftFromCampaign(detail({ retry_offline: true })).retryOffline).toBe(true);
    expect(requestFromCampaign(detail({ retry_offline: true }), emptyDraft("c1")).retry_offline).toBe(true);
  });
});

describe("campaigns to look at", () => {
  const done = (failed: number, overrides = {}) =>
    campaign({
      state: "completed",
      progress: { total: 4, pending: 0, in_progress: 0, succeeded: 4 - failed, failed, cancelled: 0 },
      ...overrides,
    });

  it("are failed ones, and completed ones with servers to run again or an error", () => {
    expect(needsAttention(done(0))).toBe(false);
    expect(needsAttention(done(2))).toBe(true);
    expect(needsAttention(done(0, { error: "stopped recurring: server revoked" }))).toBe(true);
    expect(needsAttention(done(0, { state: "failed" }))).toBe(true);
    // Stopped on purpose: its cancelled servers wait for nobody.
    expect(needsAttention(done(0, { state: "stopped", progress: { ...done(0).progress, cancelled: 2 } }))).toBe(false);
    expect(needsAttention(campaign())).toBe(false);
  });

  it("group the list's filters", () => {
    expect(inGroup(campaign(), "active")).toBe(true);
    expect(inGroup(campaign({ state: "paused" }), "active")).toBe(true);
    expect(inGroup(campaign({ state: "scheduled" }), "scheduled")).toBe(true);
    expect(inGroup(campaign({ state: "draft" }), "draft")).toBe(true);
    for (const state of ["stopped", "completed", "failed"] as const) expect(inGroup(campaign({ state }), "finished")).toBe(true);
    expect(inGroup(done(1), "attention")).toBe(true);
  });

  it("say Finished rather than Succeeded when servers are left", () => {
    expect(stateLabel(done(0))).toEqual({ word: "Succeeded", tone: "ok" });
    expect(stateLabel(done(2))).toEqual({ word: "Finished", tone: "warn" });
    setActiveLocale("fr");
    expect(stateLabel(done(2)).word).toBe("Terminée");
  });
});

describe("campaign states and labels", () => {
  it("follows the API's state machine", () => {
    expect(canAct("start", "draft")).toBe(true);
    expect(canAct("start", "scheduled")).toBe(false);
    expect(canAct("pause", "running")).toBe(true);
    expect(canAct("resume", "paused")).toBe(true);
    expect(canAct("resume", "running")).toBe(false);
    for (const state of ["stopped", "completed", "failed"] as const) {
      expect(canAct("stop", state)).toBe(false);
    }
  });

  it("describes updates, thresholds and windows", () => {
    expect(describeUpdate({ packages: [], security_only: true, allow_reboot: true })).toBe(
      "Security updates, reboot allowed",
    );
    expect(describeUpdate({ packages: ["curl"], security_only: false, allow_reboot: false })).toBe("Packages: curl");
    expect(describeThreshold({ value: 0, unit: "count" })).toBe("first failure");
    expect(describeThreshold({ value: 10, unit: "percent" })).toBe("more than 10% of a batch fails");
    expect(
      describeWindow({ kind: "weekly", weekdays: [6, 7], start: "22:00", end: "04:00", timezone: "Europe/Paris" }),
    ).toBe("Sat, Sun 22:00–04:00 (Europe/Paris)");
  });

  it("sums a campaign up on one line and windows in a cell", () => {
    expect(campaignSubline(campaign())).toBe("2 batches · security only");
    expect(
      campaignSubline(
        campaign({
          wave_count: 1,
          spec: { packages: [], security_only: false, allow_reboot: true },
          sources: { mode: "replace", mirrors: [{ name: "debian-12", snapshot: "s1" }] },
        }),
      ),
    ).toBe("1 batch · snapshot debian-12/s1 · all packages · reboot allowed");
    expect(shortWindow({ kind: "weekly", weekdays: [6, 7], start: "22:00", end: "04:00", timezone: "UTC" })).toBe(
      "Sat, Sun 22:00–04:00",
    );
    const daily = { kind: "weekly" as const, weekdays: [1, 2, 3, 4, 5, 6, 7], start: "04:00", end: "05:00", timezone: "UTC" };
    expect(shortWindow(daily)).toBe("Every day 04:00–05:00");
    expect(describeWindow(daily)).toBe("Every day 04:00–05:00 (UTC)");
    const once = (a: Date, b: Date) => shortWindow({ kind: "once", starts_at: a.toISOString(), ends_at: b.toISOString() });
    expect(once(new Date(2026, 9, 23, 2, 0), new Date(2026, 9, 23, 5, 0))).toBe("23 Oct 02:00–05:00");
    // Just switched to "Once" in the form: no date is typed yet, or only the first.
    const start = new Date(2026, 9, 23, 2, 0).toISOString();
    for (const starts_at of ["", start]) {
      expect(shortWindow({ kind: "once", starts_at, ends_at: "" })).toBe("Once, dates not chosen yet");
      expect(describeWindow({ kind: "once", starts_at, ends_at: "" })).toBe("Once, dates not chosen yet");
    }
    expect(once(new Date(2026, 9, 23, 22, 0), new Date(2026, 9, 24, 4, 0))).toBe("23 Oct 22:00–24 Oct 04:00");
  });
});

describe("agent update campaigns", () => {
  it("send the version only, and say so", () => {
    const request = toRequest({ ...emptyDraft("c1"), name: "a", update: "agent", agentVersion: "0.3.0", allowReboot: true });
    expect(request).toMatchObject({ packages: [], security_only: false, allow_reboot: false, agent_version: "0.3.0" });
    expect(toRequest(emptyDraft("c1")).agent_version).toBeUndefined();
    expect(validateCampaign({ ...request, agent_version: "" }, ["s1"])).toContain("Choose the agent version to update to.");
    expect(describeUpdate({ packages: [], security_only: false, allow_reboot: false }, "0.3.0")).toBe("Agent update to 0.3.0");
    expect(
      campaignSubline({ wave_count: 2, sources: null, spec: { packages: [], security_only: false, allow_reboot: false }, agent_version: "0.3.0" }),
    ).toBe("2 batches · agent 0.3.0");
  });
});

describe("in French", () => {
  it("describes campaigns and their mistakes", () => {
    setActiveLocale("fr");
    expect(describeThreshold({ value: 1, unit: "count" })).toBe("plus de 1 serveur d’un lot en échec");
    expect(describeThreshold({ value: 10, unit: "percent" })).toBe("plus de 10\u00a0% d’un lot en échec");
    expect(describeUpdate({ packages: [], security_only: true, allow_reboot: true })).toBe(
      "Mises à jour de sécurité, redémarrage autorisé",
    );
    expect(shortWindow({ kind: "weekly", weekdays: [1, 6], start: "22:00", end: "04:00", timezone: "UTC" })).toBe(
      "lun., sam. 22:00–04:00",
    );
    expect(validateCampaign(valid({ server_ids: [] }), [])).toEqual(["Choisissez un site ou des serveurs à mettre à jour."]);
    expect(validateCampaign(valid({ waves: [{ size: 1 }, { size: 1 }] }), ["s1"])).toEqual([
      "Lots\u00a0: le lot 2 serait vide.",
    ]);
  });
});

describe("editing and copying (ADR-0179, ADR-0173)", () => {
  it("edits every campaign, as far as where it is allows, and deletes drafts and finished ones", () => {
    const idle = { ...detail().progress, in_progress: 0 };
    expect(editMode(campaign({ state: "draft", current_wave: null }))).toBe("full");
    expect(editMode(campaign({ state: "scheduled", current_wave: null }))).toBe("full");
    expect(editMode(campaign({ state: "paused", current_wave: 0 }))).toBe("running");
    expect(editMode(campaign({ state: "stopped", current_wave: null, progress: idle }))).toBe("next");
    expect(editMode(campaign({ state: "failed" }))).toBe("busy");
    expect(canDelete(campaign({ state: "draft" }))).toBe(true);
    expect(canDelete(campaign({ state: "completed", progress: idle }))).toBe(true);
    expect(canDelete(campaign({ state: "stopped" }))).toBe(false);
    expect(canDelete(campaign({ state: "running", progress: idle }))).toBe(false);
  });

  it("runs finished campaigns again once their commands ended", () => {
    const ended = { total: 3, pending: 0, in_progress: 0, succeeded: 1, failed: 1, cancelled: 1 };
    expect(canRelaunch(campaign({ state: "failed", progress: ended }))).toBe(true);
    expect(canRelaunch(campaign({ state: "failed" }))).toBe(false);
    expect(canRelaunch(campaign({ state: "running", progress: ended }))).toBe(false);
    expect(failedServers(campaign({ progress: ended }))).toBe(2);
  });

  it("sends what a run under way holds fixed exactly as the campaign has it", () => {
    const pin = { mode: "add" as const, mirrors: [{ name: "debian-12", snapshot: "s1" }] };
    const running = detail({
      site_id: "site-1",
      server_ids: [WEB2],
      wave_specs: [{ size: 1 }],
      spec: { packages: ["openssl"], security_only: false, allow_reboot: true, include_os: true, third_party: [] },
      sources: pin,
    });
    // The form's draft drops the package order and the pin of a non-OS update; the request keeps them.
    const draft = { ...draftFromCampaign(running), packages: "zlib", allowReboot: false };
    const request = requestFromCampaign(running, draft);
    expect(request).toMatchObject({
      site_id: "site-1",
      server_ids: [WEB2],
      waves: [{ size: 1 }],
      packages: ["openssl"],
      allow_reboot: true,
      sources: pin,
      command_ttl_s: 3600,
    });
    expect(request).not.toHaveProperty("include_os");
    expect(request).not.toHaveProperty("third_party");
    // Before the request was kept, the draft's servers stand in.
    expect(requestFromCampaign(detail({ server_ids: null, wave_specs: null }), draft).server_ids).toEqual(
      draft.serverIds,
    );
  });

  it("fills the form from a campaign, the request when kept, else its batches", () => {
    const pin = { mode: "add" as const, mirrors: [{ name: "debian-12", snapshot: "s1" }] };
    const kept = draftFromCampaign(
      detail({ site_id: "site-1", server_ids: [WEB2], wave_specs: [{ servers: [WEB1] }], sources: pin }),
    );
    expect(kept).toMatchObject({ siteId: "site-1", serverIds: [WEB2], update: "security", sources: "os", pin });
    expect(kept.waves).toEqual([{ kind: "servers", value: "1", servers: [WEB1] }]);
    expect(toRequest(kept)).toMatchObject({ waves: [{ servers: [WEB1] }], security_only: true, sources: pin });
    // Before ADR-0179: servers outside the site are named, batches become sizes.
    const older = draftFromCampaign(detail({ site_id: null }));
    expect(older.serverIds).toEqual([WEB1, WEB2]);
    expect(older.waves).toEqual([{ kind: "size", value: "1", servers: [] }]);
    expect(older.windows[0]).toMatchObject({ kind: "weekly", weekdays: [6, 7], timezone: "Europe/Paris" });
    const appsOnly = { packages: [], security_only: false, allow_reboot: true, include_os: false };
    const apps = draftFromCampaign(detail({ spec: { ...appsOnly, third_party: [{ manager: "snap", packages: [] }] } }));
    expect(apps).toMatchObject({ sources: "apps", managers: ["snap"], update: "all", allowReboot: true });
  });

  it("names a copy within the longest name", () => {
    expect(copyName("October")).toBe("Copy of October");
    expect([...copyName("x".repeat(64))]).toHaveLength(64);
  });
});

describe("searchServers", () => {
  it("matches every word in the name, OS or site, in any case", () => {
    const servers = [
      server({ id: "a", hostname: "web-1" }),
      server({ id: "b", hostname: "db-1", os_family: "rhel", os_version: "rocky 9.4", site_name: "lyon" }),
    ];
    const ids = (query: string) => searchServers(servers, query).map((s) => s.id);
    expect(ids("")).toEqual(["a", "b"]);
    expect(ids("WEB")).toEqual(["a"]);
    expect(ids("rocky")).toEqual(["b"]);
    expect(ids("debian 12")).toEqual(["a"]);
    expect(ids("lyon db")).toEqual(["b"]);
    expect(ids("lyon web")).toEqual([]);
  });
});

describe("update sources", () => {
  it("come from two independent choices, and need one", () => {
    expect([updateSources(true, false), updateSources(true, true), updateSources(false, true)]).toEqual(["os", "both", "apps"]);
    const none = toRequest({ ...emptyDraft("c1"), sources: updateSources(false, false) });
    expect(none).toMatchObject({ include_os: false });
    expect(none.third_party).toBeUndefined();
    expect(validateCampaign(none, ["s1"])).toContain("Choose operating system updates, third-party apps or both.");
  });
});

describe("monthly and yearly windows (ADR-0167)", () => {
  const monthly = { start: "22:00", end: "02:00", timezone: "Europe/Paris" };
  it("describe the day they open on", () => {
    const all = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    expect(describeWindow({ kind: "monthly", month_week: 2, weekday: 2, months: all, ...monthly })).toBe(
      "Second Tuesday of each month 22:00–02:00 (Europe/Paris)",
    );
    expect(shortWindow({ kind: "monthly", month_week: 5, weekday: 5, months: [3, 6], ...monthly })).toBe(
      "Last Friday of Mar, Jun 22:00–02:00",
    );
    expect(shortWindow({ kind: "monthly", month_day: 15, month_week: null, weekday: null, months: all, ...monthly })).toBe(
      "Day 15 of each month 22:00–02:00",
    );
    expect(shortWindow({ kind: "monthly", month_day: 31, months: [12], ...monthly })).toBe("Every year on December 31 22:00–02:00");
    expect(shortWindow({ kind: "monthly", month_week: 1, weekday: 1, months: [9], ...monthly })).toBe(
      "First Monday of September 22:00–02:00",
    );
    setActiveLocale("fr");
    try {
      expect(shortWindow({ kind: "monthly", month_week: 2, weekday: 2, months: all, ...monthly })).toBe(
        "Deuxième mardi de chaque mois 22:00–02:00",
      );
      expect(shortWindow({ kind: "monthly", month_day: 1, months: [1], ...monthly })).toBe("Chaque année le 1er janvier 22:00–02:00");
    } finally {
      setActiveLocale("en");
    }
  });

  it("go to the API and back, and are checked", () => {
    const yearly = { ...newWindow("yearly"), months: [12], monthDay: "31" };
    const weekday = { ...newWindow("monthly"), monthMode: "weekday" as const, monthWeek: 5, weekday: 5, months: [3, 1] };
    const request = toRequest({ ...emptyDraft("c1"), windows: [yearly, weekday] });
    expect(request.windows).toEqual([
      { kind: "monthly", month_day: 31, months: [12], start: "22:00", end: "04:00", timezone: expect.any(String) },
      { kind: "monthly", month_week: 5, weekday: 5, months: [1, 3], start: "22:00", end: "04:00", timezone: expect.any(String) },
    ]);
    const back = draftFromCampaign(detail({ windows: request.windows }));
    expect(back.windows[0]).toMatchObject({ kind: "yearly", monthMode: "day", monthDay: "31", months: [12] });
    expect(back.windows[1]).toMatchObject({ kind: "monthly", monthMode: "weekday", monthWeek: 5, weekday: 5 });
    const bad = toRequest({ ...emptyDraft("c1"), windows: [{ ...newWindow("monthly"), monthDay: "0", months: [] }] });
    expect(validateCampaign(bad, ["s1"])).toEqual(
      expect.arrayContaining(["Window 1: the day of the month is 1 to 31.", "Window 1: choose at least one month."]),
    );
  });
});

describe("software and update approvals (ADR-0188)", () => {
  const SEVEN = "1b7c5d6e-1f2a-4b3c-8d4e-5f6a7b8c9d01";
  const software = {
    action: "install" as const,
    packages: [{ catalog_id: SEVEN, name: "7-Zip", manager: "winget" as const, id: "7zip.7zip", source: "winget" }],
  };

  it("sends a software campaign without packages, apps, approvals nor snapshots", () => {
    const request = toRequest({
      ...emptyDraft("c1"),
      update: "software",
      softwareAction: "remove",
      softwareIds: [SEVEN],
      sources: "both",
      classifications: ["Updates"],
      hold: "KB1",
      exclude: "linux-image-*",
      allowReboot: true,
    });
    expect(request).toMatchObject({ packages: [], security_only: false, allow_reboot: true, software: { action: "remove", catalog_ids: [SEVEN] } });
    for (const key of ["third_party", "include_os", "classifications", "hold", "exclude", "sources", "agent_version"]) {
      expect(key in request, key).toBe(false);
    }
  });

  it("sends classifications in Windows order, held updates and held winget apps", () => {
    const request = toRequest({
      ...emptyDraft("c1"),
      sources: "both",
      managers: ["winget", "flatpak"],
      classifications: ["Updates", "Security Updates"],
      hold: "KB5034441, kb5035853",
      appHold: "Mozilla.Firefox",
    });
    expect(request.classifications).toEqual(["Security Updates", "Updates"]);
    expect(request.hold).toEqual(["KB5034441", "kb5035853"]);
    expect(request.third_party).toEqual([
      { manager: "winget", packages: [], hold: ["Mozilla.Firefox"] },
      { manager: "flatpak", packages: [] },
    ]);
    // Named packages take no classifications.
    expect("classifications" in toRequest({ ...emptyDraft("c1"), update: "packages", packages: "KB1", classifications: ["Updates"] })).toBe(false);
    expect("classifications" in toRequest(emptyDraft("c1")) || "hold" in toRequest(emptyDraft("c1"))).toBe(false);
  });

  it("sends the exclusions of what an update includes", () => {
    const typed = { exclude: "linux-image-*, postgresql-16", flatpakExclude: "org.mozilla.firefox", snapExclude: "lxd" };
    const both = toRequest({ ...emptyDraft("c1"), ...typed, sources: "both", managers: ["flatpak", "winget"] });
    expect(both.exclude).toEqual([
      { manager: "os", pattern: "linux-image-*" },
      { manager: "os", pattern: "postgresql-16" },
      { manager: "flatpak", pattern: "org.mozilla.firefox" },
    ]);
    expect(toRequest({ ...emptyDraft("c1"), ...typed, sources: "apps", managers: ["snap"] }).exclude).toEqual([
      { manager: "snap", pattern: "lxd" },
    ]);
    for (const update of ["agent", "major"] as const) {
      expect("exclude" in toRequest({ ...emptyDraft("c1"), ...typed, update, agentVersion: "0.3.0" }), update).toBe(false);
    }
    expect("exclude" in toRequest(emptyDraft("c1"))).toBe(false);
  });

  it("matches exclusions as the server does", () => {
    expect(excludes("linux-image-*", "linux-image-amd64")).toBe(true);
    expect(excludes("linux-image-*", "linux-headers-amd64")).toBe(false);
    expect(excludes("kernel*", "kernel")).toBe(true);
    expect(excludes("*-dev", "libssl-dev")).toBe(true);
    expect(excludes("libc6.1", "libc6x1")).toBe(false);
    expect(excludes("postgresql-16", "postgresql-16")).toBe(true);
    expect(excludes("Postgresql-16", "postgresql-16")).toBe(false);
    expect(excludes("kb5034441", "KB5034441")).toBe(true);
  });

  it("checks exclusions", () => {
    const rule = (pattern: string) => ({ manager: "os" as const, pattern });
    expect(validateCampaign(valid({ exclude: [rule("linux-image-*")] }), ["s1"])).toEqual([]);
    expect(validateCampaign(valid({ exclude: [rule("**")] }), ["s1"])).toEqual(['"**" would exclude everything.']);
    expect(validateCampaign(valid({ packages: ["linux-image-amd64"], exclude: [rule("linux-*")] }), ["s1"])).toEqual([
      '"linux-image-amd64" is both named and excluded.',
    ]);
    const many = Array.from({ length: 201 }, (_, i) => rule(`p${i}`));
    expect(validateCampaign(valid({ exclude: many }), ["s1"])).toEqual(["At most 200 exclusions."]);
  });

  it("checks holds, held apps and the software chosen", () => {
    expect(validateCampaign(valid({ hold: ["KB5034441", "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a01"] }), ["s1"])).toEqual([]);
    expect(validateCampaign(valid({ hold: ["5034441"] }), ["s1"])).toEqual(['"5034441" is not a KB number or update ID.']);
    expect(validateCampaign(valid({ packages: ["KB1"], hold: ["kb1"] }), ["s1"])).toEqual(['"kb1" is both named and held.']);
    const apps = (hold: string[]) => valid({ third_party: [{ manager: "winget", packages: [], hold }] });
    expect(validateCampaign(apps(["7zip.7zip", "Microsoft.VisualStudio.2022.Community"]), ["s1"])).toEqual([]);
    for (const bad of ["7zip", ".7zip.7zip", "a.b.c.d.e.f.g.h.i", "Mozilla.Fire fox", `a.${"b".repeat(33)}`]) {
      expect(validateCampaign(apps([bad]), ["s1"]), bad).toEqual([`Invalid winget ID "${bad}".`]);
    }
    expect(validateCampaign(valid({ software: { action: "install", catalog_ids: [] } }), ["s1"])).toEqual([
      "Choose at least one package of the catalogue.",
    ]);
    expect(validateCampaign(valid({ software: { action: "install", catalog_ids: ids(101) } }), ["s1"])).toEqual([
      "At most 100 packages at once.",
    ]);
  });

  it("targets the servers of the systems its software is for, package updates or not", () => {
    const servers = [
      server({ id: "w", hostname: "win-1", os_family: "windows", package_updates: false }),
      server({ id: "l", hostname: "web-1" }),
      server({ id: "r", hostname: "web-2", os_family: "rhel" }),
    ];
    expect(campaignTargets(servers, "c1", "site-1", [], false, null, true).map((s) => s.id)).toEqual(["l", "r", "w"]);
    const only = (managers: Parameters<typeof softwareFamilies>[0]) =>
      campaignTargets(servers, "c1", "site-1", [], false, null, softwareFamilies(managers)).map((s) => s.id);
    expect(only(["winget"])).toEqual(["w"]);
    expect(only(["apt", "dnf", "apt"])).toEqual(["l", "r"]);
    expect(only([])).toEqual(["l", "r", "w"]);
  });

  it("checks package names of the distribution as the API does", () => {
    for (const ok of ["nginx", "g++", "libstdc++6:amd64", "python3.12"]) expect(validLinuxPackage(ok), ok).toBe(true);
    for (const bad of ["", "-y", "nginx-", "/tmp/x.deb", "ngin*", "@core", "a b", "x".repeat(129)]) {
      expect(validLinuxPackage(bad), bad).toBe(false);
    }
  });

  it("checks MSI property values as the API does: printable ASCII but a quote and a semicolon", () => {
    const printable = Array.from({ length: 0x7f - 0x20 }, (_, i) => String.fromCharCode(0x20 + i));
    for (const c of printable) expect(validMsiValue(`a${c}b`), c).toBe(c !== '"' && c !== ";");
    for (const ok of ["", "x y", String.raw`C:\Program Files\x, y=z`, "#$%&'()*+,-./0123456789:", "x".repeat(256)]) {
      expect(validMsiValue(ok), ok).toBe(true);
    }
    for (const bad of ["a\tb", "a\nb", "a\u007fb", "a\u0000b", "\u00e9", "\u20ac", "x".repeat(257)]) {
      expect(validMsiValue(bad), bad).toBe(false);
    }
  });

  it("runs again at each window only with a recurring window, and never a major upgrade", () => {
    const weekly = newWindow("weekly");
    const draft = { ...emptyDraft("c1"), name: "Nightly", serverIds: ["s1"], recurring: true };
    const request = toRequest({ ...draft, windows: [weekly] });
    expect(request.recurring).toBe(true);
    expect(validateCampaign(request, ["s1"])).toEqual([]);
    expect(validateCampaign(toRequest(draft), ["s1"])).toEqual([
      "A campaign that runs again at each window needs a weekly, monthly or yearly window.",
    ]);
    expect(toRequest({ ...draft, windows: [weekly], update: "major" }).recurring).toBeUndefined();
    expect(validateCampaign({ ...request, major_upgrade: { from: "debian 12", to: "debian 13" } } as CampaignRequest, ["s1"])).toContain(
      "A major upgrade does not run again at each window.",
    );
    const saved = detail({ recurring: true });
    expect(draftFromCampaign(saved).recurring).toBe(true);
    expect(requestFromCampaign(saved, draftFromCampaign(saved)).recurring).toBe(true);
    expect(draftFromCampaign(detail({})).recurring).toBe(false);
  });

  it("round-trips a software campaign and approvals through the draft", () => {
    const saved = detail({ software, spec: { packages: [], security_only: false, allow_reboot: false } });
    const draft = draftFromCampaign(saved);
    expect(draft).toMatchObject({ update: "software", softwareAction: "install", softwareIds: [SEVEN] });
    expect(requestFromCampaign(saved, draft).software).toEqual({ action: "install", catalog_ids: [SEVEN] });
    expect(describeUpdate(saved.spec, null, null, software)).toBe("Install software: 7-Zip");
    expect(campaignSubline(saved)).toBe("2 batches · installs 1 package");

    const approved = detail({
      spec: {
        packages: [],
        security_only: true,
        allow_reboot: false,
        classifications: ["Critical Updates"],
        hold: ["KB1"],
        third_party: [{ manager: "winget", packages: [], hold: ["7zip.7zip"] }],
        exclude: [
          { manager: "os", pattern: "linux-image-*" },
          { manager: "snap", pattern: "lxd" },
        ],
      },
    });
    const back = draftFromCampaign(approved);
    expect(back).toMatchObject({
      classifications: ["Critical Updates"],
      hold: "KB1",
      appHold: "7zip.7zip",
      exclude: "linux-image-*",
      snapExclude: "lxd",
    });
    expect(toRequest(back)).toMatchObject({
      classifications: ["Critical Updates"],
      hold: ["KB1"],
      third_party: [{ manager: "winget", packages: [], hold: ["7zip.7zip"] }],
    });
    expect(requestFromCampaign(approved, back)).toMatchObject({
      classifications: ["Critical Updates"],
      hold: ["KB1"],
      exclude: approved.spec.exclude,
    });
    // A winget exclusion made through the API comes back as a held app.
    const winget = detail({ spec: { ...approved.spec, third_party: [], exclude: [{ manager: "winget", pattern: "Mozilla.Firefox" }] } });
    expect(draftFromCampaign(winget).appHold).toBe("Mozilla.Firefox");
  });
});

describe("major upgrades", () => {
  it("knows Ubuntu LTS and the RHEL family, one release at a time", () => {
    expect(MAJOR_UPGRADES.map((u) => `${u.from} > ${u.to}`)).toEqual([
      "debian 12 > debian 13",
      "ubuntu 22.04 > ubuntu 24.04",
      "ubuntu 24.04 > ubuntu 26.04",
      "rhel 8 > rhel 9",
      "rhel 9 > rhel 10",
      "rocky 8 > rocky 9",
      "almalinux 8 > almalinux 9",
      "almalinux 9 > almalinux 10",
    ]);
    expect(releaseLabel("ubuntu 24.04")).toBe("Ubuntu 24.04 (noble)");
    expect(releaseLabel("rocky 9")).toBe("Rocky Linux 9");
    expect(releaseLabel("slackware 15")).toBe("slackware 15");
    expect(runsRelease("rocky 8.10", "rocky 8")).toBe(true);
    expect(runsRelease("ubuntu 24.10", "ubuntu 24.04")).toBe(false);
  });
});
