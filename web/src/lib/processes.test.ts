import { describe, expect, it } from "vitest";

import type { ProcessEntry } from "./api";
import { processesList } from "./demo/processes";
import { busiestFirst, hasProcessesTab, matchesProcess, processKey } from "./processes";

const proc = (pid: number, cpu: number, extra: Partial<ProcessEntry> = {}): ProcessEntry => ({
  pid,
  parent_pid: 1,
  name: "nginx",
  user: "www-data",
  cpu_percent: cpu,
  memory_bytes: 1024,
  command_line: "nginx: worker process",
  started_at_ms: 1_766_000_000_000,
  ...extra,
});

describe("processes", () => {
  it("shows the tab only where the agent accepts it and the role may open terminals", () => {
    const access = { can_open: true, can_review: true, recorded: true, idle_timeout_minutes: 15, desktop_clipboard: true, desktop_files: false };
    const base = { kind: "agent" as const, revoked_at: null, remote_terminal: access, command_kinds: { remote_processes: "accepted" } };
    expect(hasProcessesTab(base)).toBe(true);
    expect(hasProcessesTab({ ...base, command_kinds: { remote_processes: "off" } })).toBe(false);
    // Another tool's consent is not this one's.
    expect(hasProcessesTab({ ...base, command_kinds: { remote_files: "accepted" } })).toBe(false);
    expect(hasProcessesTab({ ...base, remote_terminal: { ...access, can_open: false } })).toBe(false);
    expect(hasProcessesTab({ ...base, revoked_at: "2026-12-01T00:00:00Z" })).toBe(false);
    expect(hasProcessesTab({ ...base, kind: "device" })).toBe(false);
  });

  it("names a process by its ID and start, and puts the busiest first", () => {
    expect(processKey(proc(812, 0))).not.toBe(processKey(proc(812, 0, { started_at_ms: 1 })));
    const rows = [proc(3, 1), proc(2, 40), proc(1, 1, { memory_bytes: 4096 })];
    expect(rows.sort(busiestFirst).map((p) => p.pid)).toEqual([2, 1, 3]);
  });

  it("filters on the name, user and command line, ignoring case", () => {
    const p = proc(812, 0, { name: "php-fpm8.2", user: "www-data", command_line: "php-fpm: pool www" });
    expect(matchesProcess(p, "")).toBe(true);
    expect(matchesProcess(p, "PHP")).toBe(true);
    expect(matchesProcess(p, "www-data")).toBe(true);
    expect(matchesProcess(p, "pool ")).toBe(true);
    expect(matchesProcess(p, "nginx")).toBe(false);
    // What the agent may not see matches nothing.
    expect(matchesProcess(proc(4, 0, { name: "System", user: null, command_line: null }), "www")).toBe(false);
  });

  it("gives the demo's servers lists of their own system", () => {
    const linux = processesList("web-01");
    const windows = processesList("files-01");
    expect(linux.account).toBe("monitorflow");
    expect(windows.account).toBe("NT SERVICE\\MonitorFlowAgent");
    expect(windows.processes.some((p) => p.name === "System" && p.user === null)).toBe(true);
    for (const p of [...linux.processes, ...windows.processes]) {
      expect(p.cpu_percent).toBeGreaterThanOrEqual(0);
      expect(p.cpu_percent).toBeLessThanOrEqual(100);
    }
  });
});
