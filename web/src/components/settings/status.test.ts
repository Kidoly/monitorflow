import { describe, expect, it } from "vitest";

import type { BackupsView, InstallKeyList, IntegrationEndpoint, LicenseView, ServerUpdateView } from "@/lib/api";
import { authority } from "@/test/certificateAuthority";
import { relay } from "@/test/admin";
import { setActiveLocale } from "@/i18n/locale";

import {
  addServersStatus,
  aiStatus,
  attention,
  authorityLine,
  backupsStatus,
  integrationsStatus,
  licenseStatus,
  notificationsStatus,
  pressingFirst,
  relaysStatus,
  serverUpdateStatus,
  sitesStatus,
} from "./status";

const NOW = new Date("2026-11-14T10:00:00");

describe("settings status lines", () => {
  it("makes no notification channel a problem, which puts a badge on Settings and says what to do", () => {
    const none = notificationsStatus([]);
    expect(none).toMatchObject({ text: "No channel", tone: "bad" });
    expect(none.alert).toEqual({
      title: "Nobody is told about critical incidents",
      detail: "No notification channel. Add an email, Slack, Teams or a webhook.",
      action: "Add a channel",
    });
    expect(attention({ notifications: none })).toEqual({ count: 1, tone: "bad" });
    const one = { last_error: null } as Parameters<typeof notificationsStatus>[0][number];
    expect(notificationsStatus([one])).toEqual({ text: "1 channel", tone: "neutral" });
    const failing = notificationsStatus([one, { last_error: "HTTP 404" } as typeof one]);
    expect(failing).toMatchObject({ text: "1 failing", tone: "warn", alert: { title: "A notification channel fails to deliver" } });
  });

  it("counts sites, and customers only for someone who sees several", () => {
    const site = (customer_id: string) => ({ customer_id }) as Parameters<typeof sitesStatus>[0][number];
    expect(sitesStatus([site("a"), site("a"), site("b")], true).text).toBe("2 customers · 3 sites");
    expect(sitesStatus([site("a")], false).text).toBe("1 site");
  });

  it("puts relays waiting for confirmation, then offline ones, before the count", () => {
    expect(relaysStatus([])).toEqual({ text: "None", tone: "neutral" });
    expect(relaysStatus([relay(), relay()])).toEqual({ text: "2 connected", tone: "ok" });
    const offline = relaysStatus([relay(), relay({ status: "offline" })]);
    expect(offline).toMatchObject({ text: "1 of 2 connected", tone: "warn", alert: { title: "A relay is not connected" } });
    const waiting = relaysStatus([relay({ pending_names: ["r"] })]);
    expect(waiting).toMatchObject({ text: "1 to confirm", alert: { title: "A relay waits for confirmation" } });
    expect(relaysStatus([relay({ revoked_at: "2026-11-01T00:00:00Z", status: "offline" })]).text).toBe("None");
    setActiveLocale("fr");
    expect(relaysStatus([relay(), relay()]).text).toBe("2 connectés");
    expect(relaysStatus([relay({ pending_names: ["r"] })]).alert?.title).toBe("Un relais attend une confirmation");
  });

  it("asks for approval of waiting servers", () => {
    const list = (pending: number, active: number) =>
      ({ pending_hosts: Array(pending).fill({}), keys: Array(active).fill({ state: "active" }) }) as InstallKeyList;
    expect(addServersStatus(list(2, 1))).toMatchObject({
      text: "2 to approve",
      tone: "warn",
      alert: { title: "2 new servers wait for approval", action: "Review" },
    });
    expect(addServersStatus(list(0, 1))).toEqual({ text: "1 in use", tone: "neutral" });
    expect(addServersStatus(list(0, 0)).text).toBe("None in use");
  });

  it("says the certificate authority is valid, its tile until when, and when machines need a new install", () => {
    const valid = authorityLine(authority());
    expect(valid).toMatchObject({ text: "Valid", tone: "ok" });
    expect(valid.tile).toMatch(/^Valid until \d{4}$/);
    expect(valid.alert).toBeUndefined();
    const cutOff = authorityLine(authority({ cut_off: [{} as never, {} as never] }));
    expect(cutOff).toMatchObject({ text: "2 machines need a new install", tone: "bad" });
    expect(cutOff.alert).toMatchObject({ title: "Servers and relays may stop connecting", action: "See the certificate authority" });
  });

  it("treats a turned-off integration as critical and a failing one as a warning", () => {
    const endpoint = (e: Partial<IntegrationEndpoint>) => ({ state: "on", failing_since: null, ...e }) as IntegrationEndpoint;
    const list = (...endpoints: IntegrationEndpoint[]) => ({ endpoints, events: [] });
    expect(integrationsStatus(list())).toBeUndefined();
    expect(integrationsStatus(list(endpoint({}), endpoint({ state: "disabled" })))).toMatchObject({
      text: "1 turned off",
      tone: "bad",
      alert: { title: "An integration was turned off" },
    });
    expect(integrationsStatus(list(endpoint({ failing_since: "2026-11-14T09:00:00Z" })))?.tone).toBe("warn");
    expect(integrationsStatus(list(endpoint({})))).toEqual({ text: "1 integration", tone: "neutral" });
  });

  it("tells an available release, a failed update, and up to date, the tile naming the version", () => {
    const view = (v: Partial<ServerUpdateView>) =>
      ({ running_version: "0.3.0", update: null, requested: false, available: null, ...v }) as ServerUpdateView;
    expect(serverUpdateStatus(view({}))).toEqual({ text: "Up to date", tone: "ok", tile: "0.3.0 · up to date" });
    const available = { version: "0.3.1", release_notes_url: null, first_seen_at: "" };
    expect(serverUpdateStatus(view({ available }))).toMatchObject({
      text: "0.3.1 available",
      tone: "warn",
      tile: "0.3.0 · 0.3.1 available",
      alert: { title: "MonitorFlow 0.3.1 is available", detail: "This server runs 0.3.0.", action: "Review and update" },
    });
    const failed = serverUpdateStatus(view({ update: { to: "0.3.1", state: "failed" } as never }));
    expect(failed).toMatchObject({ text: "Update failed", tone: "bad", alert: { title: "The update to 0.3.1 failed" } });
    expect(serverUpdateStatus(view({ requested: true }))).toMatchObject({ text: "Updating…", tone: "info" });
  });

  it("tells the last backup, a late one and a failed one", () => {
    const view = (v: Partial<BackupsView>) => ({ enabled: true, last: null, last_success_at: null, ...v }) as BackupsView;
    expect(backupsStatus(view({ enabled: false }), NOW)).toEqual({ text: "Not set up", tone: "neutral", tile: "Not set up" });
    expect(backupsStatus(view({ last_success_at: "2026-11-14T03:00:00" }), NOW)).toEqual({
      text: "OK",
      tone: "ok",
      tile: "03:00 today",
    });
    const late = backupsStatus(view({ last_success_at: "2026-11-12T03:00:00" }), NOW);
    expect(late).toMatchObject({ tone: "warn", alert: { title: expect.stringMatching(/^No backup since /) } });
    expect(backupsStatus(view({ last: { state: "failed" } as never }), NOW)).toMatchObject({
      tone: "bad",
      alert: { title: "The last backup failed", action: "See backups" },
    });
    expect(backupsStatus(view({}), NOW)).toMatchObject({ text: "None yet", tone: "warn" });
    setActiveLocale("fr");
    // At the start of the tile, the day takes a capital.
    expect(backupsStatus(view({ last_success_at: "2026-11-14T03:00:00" }), NOW).tile).toBe("Aujourd’hui 03:00");
  });

  it("says on or off for AI, the tile naming the model", () => {
    expect(aiStatus({ enabled: true, model: "model-x" } as never)).toEqual({ text: "On", tone: "ok", tile: "model-x" });
    expect(aiStatus({ enabled: false, model: "model-x" } as never)).toMatchObject({ text: "Off", tone: "neutral" });
  });

  it("asks about the license only once a central server was added", () => {
    const license = { id: "l", customer: "x", edition: "e", server_instances: 2, issued: "2026-01-01", expires: "2026-11-30" };
    const view = (state: LicenseView["state"], added: number): LicenseView => ({
      available: true,
      state,
      license,
      added: Array(added).fill({ name: "b", admitted_at: "", running: true }),
    });
    expect(licenseStatus({ available: false })).toBeUndefined();
    expect(licenseStatus(view("valid", 0))).toEqual({ text: "Enterprise, valid until 30 November 2026", tone: "ok" });
    expect(licenseStatus(view("expired", 0))?.tone).toBe("neutral");
    expect(licenseStatus(view("expired", 1))).toMatchObject({
      tone: "bad",
      alert: { title: "No other central server can be added", action: "See the license" },
    });
    // A plan without the Enterprise edition no longer covers the central servers added.
    const standard = { ...view("valid", 1), license: { ...license, tier: "standard" as const } };
    expect(licenseStatus(standard)).toMatchObject({ tone: "bad", alert: { title: "No other central server can be added" } });
    expect(licenseStatus(view("none", 0))).toEqual({ text: "Community edition", tone: "neutral" });
    expect(licenseStatus(view("none", 1))).toMatchObject({ text: "No license key", tone: "bad" });
  });

  it("counts what needs someone, critical first", () => {
    expect(attention({ sites: { text: "", tone: "neutral" }, ai: { text: "", tone: "ok" } })).toBeNull();
    expect(attention({ relays: { text: "", tone: "warn" } })).toEqual({ count: 1, tone: "warn" });
    expect(attention({ relays: { text: "", tone: "warn" }, backups: { text: "", tone: "bad" } })).toEqual({
      count: 2,
      tone: "bad",
    });
  });

  it("puts critical pages first, each tone in the order given", () => {
    const statuses = {
      relays: { text: "", tone: "warn" },
      sites: { text: "", tone: "neutral" },
      backups: { text: "", tone: "bad" },
      notifications: { text: "", tone: "warn" },
    } as const;
    expect(pressingFirst(statuses, ["sites", "relays", "notifications", "backups"])).toEqual(["backups", "relays", "notifications"]);
  });
});
