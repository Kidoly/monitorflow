import { describe, expect, it } from "vitest";

import type { Server, ServerDetail } from "@/lib/api";
import { stubFetch } from "@/test/fetch";

import { serverSiblings } from "./breadcrumbSiblings";

const SITE = "0b8d2f6e-1c4a-4f7e-9d2b-3a5c6e7f8a90";
const server = (hostname: string, state: Server["state"]) => ({ id: hostname, hostname, state, status: "online", open_incidents: 0 }) as Server;

describe("serverSiblings", () => {
  it("puts the servers that need a look first, worst first, then the fine ones, by name", async () => {
    const list = [server("app-2", "ok"), server("db-1", "warning"), server("web-1", "acknowledged"), server("app-10", "ok"), server("mail-1", "offline"), server("cache-1", "warning")];
    stubFetch({ [`GET /api/servers?site_id=${SITE}&limit=500`]: { status: 200, body: { servers: list, next_cursor: null } } });
    const siblings = serverSiblings({ id: "web-1", site_id: SITE, site_name: "paris" } as ServerDetail, { customerId: null, siteId: null });
    expect(siblings.search).toBe("Search servers");
    const loaded = await siblings.load(new AbortController().signal);
    expect(loaded.map((s) => [s.label, s.group, s.state?.word ?? null, Boolean(s.current)])).toEqual([
      ["mail-1", "look", "Offline", false],
      ["cache-1", "look", "Warning", false],
      ["db-1", "look", "Warning", false],
      ["web-1", "look", "Acknowledged", true],
      ["app-2", "ok", null, false],
      ["app-10", "ok", null, false],
    ]);
  });
});
