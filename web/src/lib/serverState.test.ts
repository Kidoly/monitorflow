import { describe, expect, it } from "vitest";

import type { ServerState } from "./api";
import { isPresence, isServerState, presence, presenceHref, serverState, stateHref } from "./serverState";

describe("serverState", () => {
  const base = { status: "online" as const, open_incidents: 0, silenced_until: null };

  it("takes the central server's word", () => {
    expect(serverState({ ...base, state: "acknowledged", open_incidents: 2 })).toBe("acknowledged");
  });

  it("guesses for an older central server, a silence first", () => {
    expect(serverState({ ...base, status: "offline", silenced_until: "2026-11-14T18:00:00Z" })).toBe("silenced");
    expect(serverState({ ...base, status: "offline", open_incidents: 1 })).toBe("offline");
    expect(serverState({ ...base, open_incidents: 1 })).toBe("warning");
    expect(serverState(base)).toBe("ok");
  });

  it("guesses for a state this interface has no word for", () => {
    // A newer central server may add states: never show one as a raw key.
    const state = "draining" as ServerState;
    expect(serverState({ ...base, state })).toBe("ok");
    expect(serverState({ ...base, state, status: "offline" })).toBe("offline");
    expect(serverState({ ...base, state, open_incidents: 2 })).toBe("warning");
  });

  it("reads states from the URL", () => {
    expect(isServerState("silenced")).toBe(true);
    expect(isServerState("online")).toBe(false);
    expect(isServerState(null)).toBe(false);
    expect(stateHref("critical")).toBe("/?state=critical");
  });
});

describe("presence", () => {
  const agent = { status: "online" as const, state: "critical" as const };
  const device = { kind: "device" as const, status: "device" as const, state: "ok" as const };

  it("says whether an agent is connected, whatever its incidents", () => {
    expect(presence(agent)).toBe("online");
    expect(presence({ ...agent, status: "offline", state: "acknowledged" })).toBe("offline");
    expect(presence({ ...agent, status: "offline", state: "silenced" })).toBe("offline");
  });

  it("says a device is offline while its ping fails", () => {
    expect(presence({ ...device, ping_failing: true, state: "critical" })).toBe("offline");
    expect(presence({ ...device, ping_failing: false })).toBe("online");
    // A central server older than ADR-0197 does not say: online, as it counts it.
    expect(presence(device)).toBe("online");
  });

  it("names what is behind something down and what waits for its agent", () => {
    expect(presence({ ...agent, status: "offline", state: "unreachable" })).toBe("unreachable");
    expect(presence({ ...device, ping_failing: true, state: "unreachable" })).toBe("unreachable");
    expect(presence({ ...agent, status: "offline", state: "waiting", awaiting_agent: true })).toBe("waiting");
  });

  it("reads presences from the URL", () => {
    expect(isPresence("offline")).toBe(true);
    expect(isPresence("critical")).toBe(false);
    expect(isPresence(null)).toBe(false);
    expect(presenceHref("offline")).toBe("/?status=offline");
  });
});
