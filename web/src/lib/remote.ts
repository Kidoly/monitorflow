import { type PlainKey, t } from "@/i18n";

import type { DesktopFrame, RemoteSession, ServerDetail } from "./api";
import { acceptance, type Acceptance } from "./commandKinds";

/** What the agent does with remote terminals, as it last reported (ADR-0190). */
export const terminalAcceptance = (server: Pick<ServerDetail, "command_kinds">): Acceptance =>
  acceptance(server.command_kinds?.remote_session);

/** What the agent does with remote desktops, as it last reported (ADR-0190). */
export const desktopAcceptance = (server: Pick<ServerDetail, "command_kinds">): Acceptance =>
  acceptance(server.command_kinds?.remote_desktop);

/** Whether the server's page has a Remote desktop tab: Windows servers, for those who may open sessions or see them. */
export const hasDesktopTab = (server: Pick<ServerDetail, "os_family" | "remote_terminal" | "kind">): boolean =>
  server.kind !== "device" &&
  server.os_family === "windows" &&
  !!server.remote_terminal &&
  (server.remote_terminal.can_open || server.remote_terminal.can_review);

/** The smallest desktop: Windows' dialogs and taskbar stay usable. */
export const DESKTOP_MIN = { width: 1024, height: 576 } as const;
/** The largest desktop: a 4K screen, for the agent's link and the recordings (ADR-0192). */
export const DESKTOP_MAX = { width: 3840, height: 2160 } as const;

/**
 * A size for a desktop in a box of `width` by `height` CSS pixels, so its picture fills the box: one
 * desktop pixel per CSS pixel, from 1024×576 to 3840×2160, even numbers (Display Control asks for an
 * even width), never more than the box within those bounds. The device pixel ratio is left out on
 * purpose: a desktop of device pixels would make Windows' text tiny unless Windows scaled itself, and
 * would send up to four times the pixels through the agent's link and the recorder (ADR-0193).
 */
export function desktopSize(width: number, height: number): { width: number; height: number } {
  const side = (n: number, min: number, max: number) =>
    Math.min(max, Math.max(min, Number.isFinite(n) ? Math.floor(n / 2) * 2 : 0));
  return {
    width: side(width, DESKTOP_MIN.width, DESKTOP_MAX.width),
    height: side(height, DESKTOP_MIN.height, DESKTOP_MAX.height),
  };
}

/** Why no desktop can open on a server, or null when one can. */
export type DesktopRefusal = "forbidden" | "removed" | "unsupported" | "notYet" | "notAllowed";

/**
 * Whether the person may open a desktop on `server` (ADR-0190): their role, the server still
 * connecting, and what its agent last reported.
 */
export function desktopRefusal(
  server: Pick<ServerDetail, "kind" | "remote_terminal" | "revoked_at" | "command_kinds">,
): DesktopRefusal | null {
  if (!server.remote_terminal?.can_open) return "forbidden";
  if (server.revoked_at) return "removed";
  if (server.kind === "device") return "unsupported";
  switch (desktopAcceptance(server)) {
    case "accepted":
      return null;
    case "unsupported":
      return "unsupported";
    case "unknown":
      return "notYet";
    case "off":
      return "notAllowed";
  }
}

/** The session's WebSocket on this page's host: `wss://` behind HTTPS. */
export function socketUrl(location: Pick<Location, "protocol" | "host">, sessionId: string): string {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  return `${scheme}://${location.host}/api/remote-sessions/${encodeURIComponent(sessionId)}/socket`;
}

/** A text message from the session's WebSocket. */
export type SocketEvent = { type: "waiting" } | { type: "opened" } | { type: "closed"; reason: string };

/** `text` as a session event, or null for anything else. */
export function parseEvent(text: string): SocketEvent | null {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null) return null;
  const { type, reason } = value as { type?: unknown; reason?: unknown };
  if (type === "waiting" || type === "opened") return { type };
  if (type === "closed") return { type, reason: typeof reason === "string" ? reason : "" };
  return null;
}

/** Whether the session is still open. */
export const isOpen = (session: Pick<RemoteSession, "closed_at">) => session.closed_at === null;

/** Why sessions end, as the central server and the agents write it, in English. */
const ENDS = new Map<string, PlainKey>([
  ["closed by the central server", "remote.end.server"],
  ["the shell exited", "remote.end.shell"],
  ["the remote desktop service closed the connection", "remote.end.desktopClosed"],
  ["the agent closed the session", "remote.end.agentClosed"],
  ["the agent did not answer; is it connected?", "remote.end.noAnswer"],
  ["the agent did not answer in time", "remote.end.noAnswerInTime"],
  ["the agent is not connected to the central server", "remote.end.notConnected"],
  ["the agent disconnected from the central server", "remote.end.disconnected"],
  ["the central server is stopping", "remote.end.serverStopping"],
  ["the central server instance running it stopped", "remote.end.instanceStopped"],
  ["the browser never connected", "remote.end.neverConnected"],
  ["the agent is shutting down", "remote.end.agentStopping"],
  ["the connection to the central server was lost", "remote.end.connectionLost"],
  ["the agent could not open the session", "remote.end.couldNotOpen"],
  ["the session stopped", "remote.end.stopped"],
]);

/**
 * Why a session ended, in the reader's language: the API keeps it in English (ADR-0136). A sentence
 * this version does not know, like an error of the agent, stays as it came.
 */
export function describeEnd(reason: string): string {
  const known = ENDS.get(reason);
  if (known) return t(known);
  const before = /^closed by (.+) before it opened$/.exec(reason);
  if (before) return t("remote.end.beforeOpen", { user: before[1]! });
  const by = /^closed by (.+)$/.exec(reason);
  if (by) return t("remote.end.by", { user: by[1]! });
  const idle = /^closed after (\d+) minutes without input$/.exec(reason);
  if (idle) return t("remote.end.idle", { count: Number(idle[1]) });
  const longest = /^closed after (\d+) hours, the longest a session lasts$/.exec(reason);
  if (longest) return t("remote.end.longest", { count: Number(longest[1]) });
  return reason;
}

/** The bytes of a recording chunk's base64 `data`. */
export function decodeChunk(data: string): Uint8Array {
  const text = atob(data);
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
  return bytes;
}

/** Whether a picture of a desktop's recording covers the whole screen: a replay can start from it (ADR-0192). */
export const isWhole = (frame: DesktopFrame): boolean =>
  frame.x === 0 && frame.y === 0 && frame.width === frame.screen_width && frame.height === frame.screen_height;

/**
 * The pictures to draw, in order, to show the screen at `ms` when those up to index `drawn` are drawn (-1
 * for none), and the index of the last of them. Going back, or past a whole picture, starts again from
 * the last whole picture before `ms`.
 */
export function framesToDraw(frames: DesktopFrame[], drawn: number, ms: number): { draw: DesktopFrame[]; drawn: number } {
  let target = -1;
  let whole = -1;
  for (const [i, frame] of frames.entries()) {
    if (frame.at_ms > ms) break;
    target = i;
    if (isWhole(frame)) whole = i;
  }
  if (target < 0 || target === drawn) return { draw: [], drawn: target };
  const start = target > drawn && whole <= drawn ? drawn + 1 : Math.max(whole, 0);
  return { draw: frames.slice(start, target + 1), drawn: target };
}

/** "0:05", "12:30", "1:02:03". */
export function clock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const [h, m, s] = [Math.floor(total / 3600), Math.floor(total / 60) % 60, total % 60];
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}
