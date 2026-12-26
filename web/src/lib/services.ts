import type { ServerDetail, ServiceAction, ServiceEntry } from "./api";
import { acceptance, type Acceptance } from "./commandKinds";

/** What the agent does with the Services tab, as it last reported. */
export const servicesAcceptance = (server: Pick<ServerDetail, "command_kinds">): Acceptance =>
  acceptance(server.command_kinds?.remote_services);

/**
 * Whether the server's page has a Services tab: where the agent accepts it and the person's role
 * may open terminals, as for Files and Processes; never for devices or removed servers.
 */
export const hasServicesTab = (
  server: Pick<ServerDetail, "kind" | "remote_terminal" | "revoked_at" | "command_kinds">,
): boolean =>
  server.kind !== "device" &&
  !server.revoked_at &&
  !!server.remote_terminal?.can_open &&
  servicesAcceptance(server) === "accepted";

/** The state filter of the tab. */
export type StateFilter = "all" | "running" | "stopped" | "failed";

/** Whether `s` is in `state` and has `text` in its name or description, ignoring case. */
export function matchesService(s: ServiceEntry, text: string, state: StateFilter): boolean {
  if (state !== "all" && s.state !== state) return false;
  const wanted = text.trim().toLowerCase();
  return !wanted || s.name.toLowerCase().includes(wanted) || s.description.toLowerCase().includes(wanted);
}

/**
 * Whether `s` is a unit file rather than a service someone runs: a template (`getty@.service`), an
 * alias of another unit, or a static unit, which others start when they need it. The tab hides them
 * at first, except those that failed. The unit file's own state says which: `generated` and
 * `transient` units also have the start `static`, and are real services.
 */
export const isSupporting = (s: Pick<ServiceEntry, "name" | "state" | "start_detail">): boolean =>
  s.state !== "failed" && (s.name.endsWith("@.service") || s.start_detail === "alias" || s.start_detail === "static");

/** The failed ones first, then in the order the agent gave: by name. */
export const failedFirst = (a: Pick<ServiceEntry, "state">, b: Pick<ServiceEntry, "state">): number =>
  Number(b.state === "failed") - Number(a.state === "failed");

/**
 * The actions that apply to `s`, in menu order (ADR-0241): Start where it does not run and may
 * start, Stop and Restart where it runs (Restart also where it failed), Start at boot where it
 * starts by hand (or, on Windows, never), Do not start at boot where it starts at boot. A
 * protected service keeps only Start and Start at boot.
 */
export function actionsFor(s: ServiceEntry, windows: boolean): ServiceAction[] {
  const actions: ServiceAction[] = [];
  const running = s.state === "running" || s.state === "starting";
  const canStart = s.start !== "disabled";
  if ((s.state === "stopped" || s.state === "failed") && canStart) actions.push("start");
  if (running && !s.protected) actions.push("stop");
  if ((running || s.state === "failed") && !s.protected) actions.push("restart");
  if (s.start === "manual" || (windows && s.start === "disabled")) actions.push("enable");
  if ((s.start === "automatic" || s.start === "delayed") && !s.protected) actions.push("disable");
  return actions;
}

/** The actions that stop a service, asked for on the row first. */
export type Asked = "stop" | "restart";

/** Whether `action` stops the service, so the row asks first. */
export const asks = (action: ServiceAction): action is Asked => action === "stop" || action === "restart";
