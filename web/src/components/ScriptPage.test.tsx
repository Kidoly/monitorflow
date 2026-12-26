import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ScriptDetail } from "@/lib/api";
import { As, me, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { ScriptPage, mayRun } from "./ScriptPage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ID = "8a1c2a52-3b5e-4c43-9a51-0e7f6d1f1a30";

const detail: ScriptDetail = {
  script: {
    id: ID, customer_id: "c1", name: "clear-cache", description: "", interpreter: "sh", run_role: "operator",
    ai_allowed: false, timeout_s: 600, version: 1, parameters: [], created_at: "2026-12-01T09:00:00Z",
    updated_at: "2026-12-01T09:00:00Z", deleted_at: null, can_manage: false,
  },
  body: "rm -rf /var/cache/app/*",
  versions: [],
};

afterEach(() => vi.unstubAllGlobals());

function page(user: Parameters<typeof As>[0]["user"]) {
  stubFetch({
    [`GET /api/remediation/scripts/${ID}`]: { status: 200, body: detail },
    [`GET /api/remediation/script-runs?script_id=${ID}&limit=50`]: { status: 200, body: { runs: [] } },
  });
  render(
    <As user={user}>
      <ScriptPage id={ID} />
    </As>,
  );
}

describe("ScriptPage", () => {
  it("offers Run to those who hold the script's role", async () => {
    page(me({ role: "operator", customer_id: "c1", site_id: null }));
    expect(await screen.findByRole("button", { name: "Run…" })).toBeInTheDocument();
  });

  it("runs on the servers with a tag, a global one on the script's customer (ADR-0240)", async () => {
    const tag = {
      id: "t1", customer_id: null, customer_name: null, name: "databases", color: "teal", description: "", priority: 50,
      rules: null, server_count: 2, can_change: false, created_at: "2026-12-01T09:00:00Z", updated_at: "2026-12-01T09:00:00Z",
    };
    const fetchMock = stubFetch({
      [`GET /api/remediation/scripts/${ID}`]: { status: 200, body: detail },
      [`GET /api/remediation/script-runs?script_id=${ID}&limit=50`]: { status: 200, body: { runs: [] } },
      "GET /api/servers": { status: 200, body: { servers: [], next_cursor: null } },
      "GET /api/sites": { status: 200, body: { sites: [] } },
      "GET /api/business-services": { status: 200, body: { services: [] } },
      "GET /api/tags": { status: 200, body: { tags: [tag] } },
      [`POST /api/remediation/scripts/${ID}/runs`]: { status: 400, body: { error: "stop here" } },
    });
    render(
      <As user={me({ role: "operator", customer_id: "c1", site_id: null })}>
        <ScriptPage id={ID} />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Run…" }));
    await userEvent.click(await screen.findByRole("radio", { name: "Servers with a tag" }));
    expect(screen.getByText(/a server tagged later is not added/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Run now" }));
    expect(await screen.findByText("Choose a tag.")).toBeInTheDocument();
    await userEvent.selectOptions(screen.getByLabelText(/^Tag/), "t1");
    await userEvent.click(screen.getByRole("button", { name: "Run now" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(String(call?.[1]?.body))).toMatchObject({ target: { kind: "tag", tag_id: "t1", customer_id: "c1" } });
  });

  it("offers only servers with an agent", async () => {
    const host = (id: string, hostname: string, over: object = {}) => ({
      id, hostname, site_id: "site-1", site_name: "paris", customer_id: "c1", customer_name: "acme", os_family: "debian",
      revoked_at: null, ...over,
    });
    stubFetch({
      [`GET /api/remediation/scripts/${ID}`]: { status: 200, body: detail },
      [`GET /api/remediation/script-runs?script_id=${ID}&limit=50`]: { status: 200, body: { runs: [] } },
      "GET /api/servers": {
        status: 200,
        body: {
          servers: [
            host("a", "web-1"),
            host("b", "sw-01", { os_family: "device", kind: "device" }),
            host("c", "db-1", { awaiting_agent: true }),
          ],
          next_cursor: null,
        },
      },
      "GET /api/sites": { status: 200, body: { sites: [] } },
      "GET /api/business-services": { status: 200, body: { services: [] } },
      "GET /api/tags": { status: 200, body: { tags: [] } },
    });
    render(
      <As user={me({ role: "operator", customer_id: "c1", site_id: null })}>
        <ScriptPage id={ID} />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Run…" }));
    expect(await screen.findByRole("checkbox", { name: /^web-1/ })).toBeInTheDocument();
    expect(screen.getAllByRole("checkbox")).toHaveLength(1);
    await userEvent.click(screen.getByRole("radio", { name: "A whole site" }));
    expect(screen.getByText("Network devices and servers without an agent are left out.")).toBeInTheDocument();
  });

  it("finds a server by name and says which refuse scripts before the run", async () => {
    const host = (id: string, hostname: string, run_script: string) => ({
      id, hostname, site_id: "site-1", site_name: "paris", customer_id: "c1", customer_name: "acme", os_family: "debian",
      revoked_at: null, command_kinds: { run_script },
    });
    stubFetch({
      [`GET /api/remediation/scripts/${ID}`]: { status: 200, body: detail },
      [`GET /api/remediation/script-runs?script_id=${ID}&limit=50`]: { status: 200, body: { runs: [] } },
      "GET /api/servers": {
        status: 200,
        body: { servers: [host("a", "web-1", "accepted"), host("b", "db-1", "off"), host("c", "db-2", "unsupported")], next_cursor: null },
      },
      "GET /api/sites": { status: 200, body: { sites: [{ id: "site-1", name: "paris", customer_id: "c1", customer_name: "acme" }] } },
      "GET /api/business-services": { status: 200, body: { services: [] } },
      "GET /api/tags": { status: 200, body: { tags: [] } },
    });
    render(
      <As user={me({ role: "operator", customer_id: "c1", site_id: null })}>
        <ScriptPage id={ID} />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Run…" }));
    expect(await screen.findByRole("checkbox", { name: /^web-1/ })).toBeEnabled();
    expect(screen.getByRole("checkbox", { name: /^db-1.*refuses library scripts/ })).toBeDisabled();
    await userEvent.type(screen.getByRole("searchbox", { name: "Search servers" }), "web");
    expect(screen.getAllByRole("checkbox")).toHaveLength(1);
    await userEvent.click(screen.getByRole("radio", { name: "A whole site" }));
    expect(screen.queryByText(/will be skipped/)).not.toBeInTheDocument();
    await userEvent.selectOptions(screen.getByLabelText(/^Site/), "site-1");
    expect(screen.getByText("2 servers refuse library scripts and will be skipped: db-1 and db-2.")).toBeInTheDocument();
  });

  it("does not offer Run to a viewer, or on another customer", async () => {
    page(viewer);
    expect(await screen.findByText("rm -rf /var/cache/app/*")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Run…" })).not.toBeInTheDocument();
    expect(mayRun(me({ role: "administrator", customer_id: "c2", site_id: null }), "operator", "c1")).toBe(false);
    expect(mayRun(me({ role: "approver", customer_id: null, site_id: "site-1" }), "approver", "c1")).toBe(true);
    expect(mayRun(me({ role: "operator", customer_id: null, site_id: null }), "administrator", null)).toBe(false);
  });
});
