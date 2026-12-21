import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { EffectiveSensor, EffectiveThreshold, Tag } from "@/lib/api";
import { me, single } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { sentBodies } from "./sentBodies";
import { TagPage, describeTagRule } from "./TagPage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ok = (body: unknown) => ({ status: 200, body });
const ID = "5c0f2a1e-8b7d-4c3a-9e6f-1a2b3c4d5e6f";
const admin = single(me({ role: "administrator", customer_id: null, site_id: null }));

const tag = (overrides: Partial<Tag> = {}): Tag => ({
  id: ID,
  customer_id: null,
  customer_name: null,
  name: "databases",
  color: "teal",
  description: "PostgreSQL and MariaDB",
  priority: 70,
  rules: [{ system: "debian", hostname: "db-*" }, { site_id: "site-1", software: "postgresql*" }],
  server_count: 3,
  can_change: true,
  created_at: "2026-12-01T09:00:00Z",
  updated_at: "2026-12-01T09:00:00Z",
  ...overrides,
});

const builtin = (metric: string, warning: number): EffectiveThreshold => ({
  origin: "default",
  threshold_id: null,
  metric,
  instance: null,
  enabled: true,
  kind: "value",
  comparison: ">",
  warning,
  critical: 0.95,
  duration_s: 300,
  hysteresis: 0.02,
});

const check = (name: string, overrides: Partial<EffectiveSensor> = {}): EffectiveSensor => ({
  origin: "default",
  entry_id: null,
  kind: name,
  name,
  instance: "",
  interval_ms: 60_000,
  timeout_ms: null,
  params: {},
  ...overrides,
});

function routes(view: Tag = tag()) {
  const fromTag = { ...builtin("monitorflow_disk_used_ratio", 0.75), origin: "tag" as const, threshold_id: "th1", tag: { id: ID, name: "databases" } };
  return {
    [`GET /api/tags/${ID}`]: ok(view),
    "GET /api/sites": ok({ sites: [{ id: "site-1", name: "paris", customer_id: "c1", customer_name: "acme", server_count: 2, relay_count: 0 }] }),
    [`GET /api/tags/${ID}/thresholds/effective`]: ok({ tag_id: ID, thresholds: [builtin("monitorflow_cpu_usage_ratio", 0.85), fromTag] }),
    [`GET /api/tags/${ID}/sensors`]: ok({ tag_id: ID, check_interval_ms: 60_000, sensors: [check("cpu"), check("disk")] }),
    [`GET /api/tags/${ID}/sensor_configs`]: ok({ entries: [] }),
  };
}

afterEach(() => {
  vi.unstubAllGlobals();
  setActiveLocale("en");
});

describe("a tag's page", () => {
  it("says what its rules match, in words", () => {
    const sites = [{ id: "site-1", name: "paris" }] as Parameters<typeof describeTagRule>[1];
    expect(describeTagRule({ system: "debian", hostname: "db-*" }, sites)).toBe("System: Debian and Ubuntu · Host name: db-*");
    expect(describeTagRule({ site_id: "site-1", software: "postgresql*" }, sites)).toBe("Site: paris · Software: postgresql*");
    expect(describeTagRule({ site_id: "gone" }, sites)).toBe("Site: a removed site");
    setActiveLocale("fr");
    expect(describeTagRule({ service: "nginx" }, sites)).toBe("Service\u00a0: nginx");
  });

  it("shows its rules, its servers and the checks and alerts it brings", async () => {
    stubFetch(routes());
    render(<TagPage id={ID} me={admin} />);
    expect(await screen.findByRole("heading", { level: 1, name: "databases" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Show its 3 servers" })).toHaveAttribute("href", `/?tag=${ID}`);
    expect(screen.getByText(/PostgreSQL and MariaDB · Priority 70/)).toBeInTheDocument();
    const rules = screen.getByRole("region", { name: "Put by rules" });
    expect((await within(rules).findAllByRole("listitem")).map((li) => li.textContent)).toEqual([
      "System: Debian and Ubuntu · Host name: db-*",
      "Site: paris · Software: postgresql*",
    ]);
    // The tag's own value is marked; the built-in ones are not, and a tag changes no site interval.
    const disk = (await screen.findByText("Set for this tag")).closest("li")!;
    expect(disk).toHaveTextContent("75%");
    expect(screen.getAllByText("Set for this tag")).toHaveLength(1);
    expect(screen.queryByText(/Built-in checks run/)).not.toBeInTheDocument();
    expect(screen.getByText(/Every server with the tag databases gets what is set here/)).toBeInTheDocument();
  });

  it("goes back to the built-in value, and turns a built-in check off for the tag", async () => {
    const fetchMock = stubFetch({
      ...routes(),
      "DELETE /api/thresholds/th1": { status: 204 },
      [`POST /api/tags/${ID}/sensor_configs`]: { status: 201, body: {} },
    });
    render(<TagPage id={ID} me={admin} />);
    const disk = (await screen.findByText("Set for this tag")).closest("li")!;
    await userEvent.click(within(disk).getByRole("button", { name: "Remove from this tag" }));
    await waitFor(() => expect(fetchMock.mock.calls.some(([url, init]) => String(url) === "/api/thresholds/th1" && init?.method === "DELETE")).toBe(true));
    await userEvent.click(screen.getByRole("button", { name: /Turn off CPU/ }));
    await userEvent.click(screen.getByRole("button", { name: "Turn off" }));
    await waitFor(() => expect(sentBodies(fetchMock, `POST /api/tags/${ID}/sensor_configs`)).toEqual([expect.objectContaining({ kind: "cpu", enabled: false })]));
  });

  it("reads only, without rules, for those who do not manage it", async () => {
    stubFetch(routes(tag({ can_change: false, rules: null })));
    render(<TagPage id={ID} me={admin} />);
    expect(await screen.findByText(/Changing them needs the right to manage this tag/)).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Put by rules" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Remove from this tag" })).not.toBeInTheDocument();
  });

  it("says when there is no such tag", async () => {
    stubFetch({ [`GET /api/tags/${ID}`]: { status: 404, body: { error: "not_found" } } });
    render(<TagPage id={ID} me={admin} />);
    expect(await screen.findByText("No such tag")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Back to tags" })).toHaveAttribute("href", "/settings/tags");
  });
});
