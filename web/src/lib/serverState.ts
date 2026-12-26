import type { Server, ServerState } from "./api";
import type { Tone } from "@/components/ui/tone";
import { t } from "@/i18n";

/**
 * Whether an agent runs there and takes commands: not on a network device,
 * nor on a server still waiting for its agent.
 */
export const runsAgent = (server: Pick<Server, "kind" | "awaiting_agent">): boolean =>
  server.kind !== "device" && !server.awaiting_agent;

/** The states in the order of the status strip (ADR-0130). */
export const SERVER_STATES: readonly ServerState[] = [
  "critical",
  "warning",
  "acknowledged",
  "silenced",
  "unreachable",
  "offline",
  "ok",
  "waiting",
];

/** The tint of each state. OK is the quiet one. */
export const STATE_TONES: Record<ServerState, Tone> = {
  critical: "bad",
  warning: "warn",
  offline: "bad",
  acknowledged: "info",
  silenced: "neutral",
  // Its parent's incident says what is wrong (ADR-0152).
  unreachable: "neutral",
  ok: "ok",
  waiting: "neutral",
};

/** The word of a state, in the active language. */
export const stateWord = (state: ServerState): string => t(`common.state.${state}`);

export function isServerState(value: string | null): value is ServerState {
  return value !== null && (SERVER_STATES as readonly string[]).includes(value);
}

/**
 * The server's state, or for a central server older than it, a guess from
 * the other fields: it cannot tell a warning from a critical one, nor an
 * acknowledged one. A state this interface has no word for, from a newer
 * central server, is guessed the same way: shown as is, it would be a raw
 * catalog key, as `common.state.waiting` was before this page knew it.
 */
export function serverState(server: Pick<Server, "state" | "status" | "open_incidents" | "silenced_until">): ServerState {
  const { state } = server;
  if (state && isServerState(state)) return state;
  if (server.silenced_until) return "silenced";
  if (server.status === "offline") return "offline";
  return server.open_incidents > 0 ? "warning" : "ok";
}

/** Link to the fleet showing the servers in `state`; the status strip opens the incidents for Critical and Warning (ADR-0224). */
export const stateHref = (state: ServerState) => `/?state=${state}`;

/**
 * What the fleet says of a server (ADR-0197): whether it can be reached,
 * its incidents left to the Incidents page. `unreachable` is behind
 * something that is down (ADR-0152); `waiting`, made by an import and
 * waiting for its agent (ADR-0146). Words and tints are the catalog's
 * `ui.status.server.*`.
 */
export type Presence = "offline" | "unreachable" | "waiting" | "online";

/** Offline first, as the fleet lists them. */
export const PRESENCES: readonly Presence[] = ["offline", "unreachable", "waiting", "online"];

export function isPresence(value: string | null): value is Presence {
  return value !== null && (PRESENCES as readonly string[]).includes(value);
}

/**
 * Whether `server` can be reached: an agent while it is connected, a
 * device while its ping answers. A device without a ping check, or from a
 * central server older than ADR-0197, counts as online, as the central
 * server counts it.
 */
export function presence(
  server: Pick<Server, "state" | "status" | "awaiting_agent" | "unreachable" | "kind" | "ping_failing">,
): Presence {
  if (server.awaiting_agent || server.state === "waiting") return "waiting";
  if (server.unreachable || server.state === "unreachable") return "unreachable";
  if (server.kind === "device" || server.status === "device") return server.ping_failing ? "offline" : "online";
  return server.status === "offline" ? "offline" : "online";
}

/** Link to the fleet showing the servers in `presence`. */
export const presenceHref = (presence: Presence) => `/?show=${presence}`;
