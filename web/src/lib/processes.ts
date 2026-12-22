import type { ProcessEntry, ServerDetail } from "./api";
import { acceptance, type Acceptance } from "./commandKinds";

/** The Processes tab refreshes this often while it is shown and the page is visible (ADR-0241). */
export const PROCESSES_REFRESH_MS = 5_000;

/** What the agent does with the Processes tab, as it last reported. */
export const processesAcceptance = (server: Pick<ServerDetail, "command_kinds">): Acceptance =>
  acceptance(server.command_kinds?.remote_processes);

/**
 * Whether the server's page has a Processes tab: where the agent accepts it and the person's role
 * may open terminals, as for Files; never for devices or removed servers.
 */
export const hasProcessesTab = (
  server: Pick<ServerDetail, "kind" | "remote_terminal" | "revoked_at" | "command_kinds">,
): boolean =>
  server.kind !== "device" &&
  !server.revoked_at &&
  !!server.remote_terminal?.can_open &&
  processesAcceptance(server) === "accepted";

/** Names one process: an ID is used again once its process ends. */
export const processKey = (p: Pick<ProcessEntry, "pid" | "started_at_ms">): string => `${p.pid}@${p.started_at_ms}`;

/** The busiest first, then the largest, then by ID: the tab's own order. */
export const busiestFirst = (a: ProcessEntry, b: ProcessEntry): number =>
  b.cpu_percent - a.cpu_percent || b.memory_bytes - a.memory_bytes || a.pid - b.pid;

/** Whether `filter` is in the process's name, user or command line, ignoring case. */
export function matchesProcess(p: ProcessEntry, filter: string): boolean {
  const wanted = filter.trim().toLowerCase();
  if (!wanted) return true;
  return [p.name, p.user, p.command_line].some((text) => text?.toLowerCase().includes(wanted));
}
