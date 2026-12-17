import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { As, me, oneSite } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { NetworkScansPage } from "./NetworkScans";

vi.mock("next/navigation", () => import("@/test/navigation"));

const operator = oneSite(me({ role: "operator", customer_id: null, site_id: "site-1" }));
const viewer = oneSite(me({ role: "viewer", customer_id: null, site_id: "site-1" }));
const site = { id: "site-1", name: "paris", customer_id: "c1", customer_name: "acme" };
const scan = {
  id: "s1", site_id: "site-1", site_name: "paris", name: "Office", targets: ["192.0.2.0/24"], addresses: 254,
  ports: [22, 80], probe: "central", probe_relay_id: null, probe_key: "central", every: "day", notify: false,
  snmp: null, created_at: "2026-11-18T10:00:00Z", updated_at: "2026-11-18T10:00:00Z",
  last_run: { id: "r1", state: "done", trigger: "person", queued_at: "2026-11-18T10:00:00Z", started_at: null,
              finished_at: "2026-11-18T10:02:00Z", addresses: 254, scanned: 254, answered: 7, compared: false,
              new: 0, gone: [], dropped: 0, ping_error: null, error: null },
};
describe("NetworkScansPage", () => {
  beforeEach(() => vi.unstubAllGlobals());

  it("lists scans and links to the form of a new one", async () => {
    stubFetch({
      "GET /api/network-scans": {
        status: 200,
        body: { scans: [scan, { ...scan, id: "s3", name: "Lab", last_run: { ...scan.last_run, state: "running" } }] },
      },
      "GET /api/sites": { status: 200, body: { sites: [site] } },
    });
    render(
      <As user={operator}>
        <NetworkScansPage />
      </As>,
    );
    expect(await screen.findByRole("link", { name: "Office" })).toBeTruthy();
    expect(screen.getAllByText("Every day").length).toBe(2);
    expect(screen.getByText("Scanning now")).toBeTruthy();
    expect((await screen.findByRole("link", { name: "New scan" })).getAttribute("href")).toBe("/discovery/new");
  });

  it("offers nothing to change to a viewer", async () => {
    stubFetch({
      "GET /api/network-scans": { status: 200, body: { scans: [] } },
      "GET /api/sites": { status: 200, body: { sites: [site] } },
    });
    render(
      <As user={viewer}>
        <NetworkScansPage />
      </As>,
    );
    expect(await screen.findByText("No scan yet")).toBeTruthy();
    expect(screen.queryByRole("link", { name: "New scan" })).toBeNull();
  });
});
