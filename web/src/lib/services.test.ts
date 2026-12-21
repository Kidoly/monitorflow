import { describe, expect, it } from "vitest";

import type { ServiceEntry } from "./api";
import { servicesList } from "./demo/services";
import { actionsFor, asks, hasServicesTab, matchesService } from "./services";

const svc = (extra: Partial<ServiceEntry> = {}): ServiceEntry => ({
  name: "nginx.service",
  description: "A high performance web server",
  state: "running",
  detail: "active (running)",
  start: "automatic",
  start_detail: "enabled",
  account: null,
  pid: null,
  protected: false,
  ...extra,
});

describe("services", () => {
  it("shows the tab only where the agent accepts it and the role may open terminals", () => {
    const access = { can_open: true, can_review: true, recorded: true, idle_timeout_minutes: 15, desktop_clipboard: true, desktop_files: false };
    const base = { kind: "agent" as const, revoked_at: null, remote_terminal: access, command_kinds: { remote_services: "accepted" } };
    expect(hasServicesTab(base)).toBe(true);
    expect(hasServicesTab({ ...base, command_kinds: { remote_services: "off" } })).toBe(false);
    // Another tool's consent is not this one's.
    expect(hasServicesTab({ ...base, command_kinds: { remote_processes: "accepted" } })).toBe(false);
    expect(hasServicesTab({ ...base, remote_terminal: { ...access, can_open: false } })).toBe(false);
    expect(hasServicesTab({ ...base, revoked_at: "2026-12-01T00:00:00Z" })).toBe(false);
    expect(hasServicesTab({ ...base, kind: "device" })).toBe(false);
  });

  it("filters on the name and description, and on the state", () => {
    const s = svc();
    expect(matchesService(s, "", "all")).toBe(true);
    expect(matchesService(s, "NGINX", "all")).toBe(true);
    expect(matchesService(s, "web server", "running")).toBe(true);
    expect(matchesService(s, "", "stopped")).toBe(false);
    expect(matchesService(s, "apache", "all")).toBe(false);
    expect(matchesService(svc({ state: "failed" }), "", "failed")).toBe(true);
  });

  it("offers what applies to the service's state and start", () => {
    expect(actionsFor(svc(), false)).toEqual(["stop", "restart", "disable"]);
    expect(actionsFor(svc({ state: "stopped", start: "manual" }), false)).toEqual(["start", "enable"]);
    expect(actionsFor(svc({ state: "failed", start: "delayed" }), true)).toEqual(["start", "restart", "disable"]);
    // A unit another one pulls in has no start of its own to change.
    expect(actionsFor(svc({ state: "stopped", start: "static" }), false)).toEqual(["start"]);
    // A disabled service cannot start; Windows can let it start at boot again, systemd's mask cannot be undone here.
    expect(actionsFor(svc({ state: "stopped", start: "disabled" }), true)).toEqual(["enable"]);
    expect(actionsFor(svc({ state: "stopped", start: "disabled" }), false)).toEqual([]);
    // What the agent may not read offers no start at boot change.
    expect(actionsFor(svc({ state: "stopped", start: null }), false)).toEqual(["start"]);
  });

  it("keeps a protected service running and starting at boot", () => {
    expect(actionsFor(svc({ protected: true }), false)).toEqual([]);
    expect(actionsFor(svc({ protected: true, state: "stopped", start: "manual" }), true)).toEqual(["start", "enable"]);
  });

  it("asks before what stops a service", () => {
    expect(["start", "stop", "restart", "enable", "disable"].filter((a) => asks(a as never))).toEqual(["stop", "restart"]);
  });

  it("gives the demo's servers services of their own system, the agent's own protected", () => {
    const linux = servicesList("web-01");
    const windows = servicesList("files-01");
    expect(linux.services.find((s) => s.name === "monitorflow-agent.service")?.protected).toBe(true);
    expect(windows.services.find((s) => s.name === "WinDefend")?.protected).toBe(true);
    expect(windows.services.every((s) => s.detail === null && s.account !== null)).toBe(true);
    expect(linux.services.map((s) => s.name)).toEqual([...linux.services.map((s) => s.name)].sort((a, b) => a.localeCompare(b)));
  });
});
