import { readFileSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, it, vi } from "vitest";

const SCOPE = "https://monitor.example/";
const SOURCE = readFileSync(join(__dirname, "..", "public", "sw.js"), "utf8");

type Handler = (event: Record<string, unknown>) => void;

/** Runs public/sw.js against a fake worker scope and returns its handlers. */
function worker() {
  const handlers = new Map<string, Handler>();
  const openWindow = vi.fn<(url: string) => Promise<null>>(async () => null);
  const self = {
    addEventListener: (name: string, handler: Handler) => handlers.set(name, handler),
    navigator: { language: "en" },
    location: { origin: new URL(SCOPE).origin },
    registration: { scope: SCOPE, showNotification: vi.fn(async () => undefined) },
    clients: { matchAll: async () => [], openWindow, claim: async () => undefined },
    skipWaiting: () => undefined,
  };
  new Function("self", "fetch", SOURCE)(self, vi.fn());
  const click = async (path: string) => {
    const waits: Promise<unknown>[] = [];
    handlers.get("notificationclick")!({
      action: "",
      notification: { data: { path }, tag: "", close: () => undefined },
      waitUntil: (p: Promise<unknown>) => waits.push(p),
    });
    await Promise.all(waits);
    return openWindow.mock.calls.at(-1)?.[0];
  };
  return { click };
}

describe("the service worker", () => {
  it("opens the app's own pages from a notification", async () => {
    const { click } = worker();
    expect(await click("/mobile/incident/?id=7")).toBe(`${SCOPE}mobile/incident/?id=7`);
    expect(await click("//monitor.example/on-call/")).toBe(`${SCOPE}monitor.example/on-call/`);
  });

  it("never opens another site a notification names", async () => {
    const { click } = worker();
    for (const path of ["https://evil.example/", "javascript:alert(1)"]) {
      expect(await click(path)).toBe(`${SCOPE}mobile/`);
    }
    for (const path of ["\\\\evil.example/x", "/\\evil.example/x"]) {
      expect(await click(path)).toBe(`${SCOPE}evil.example/x`);
    }
  });
});
