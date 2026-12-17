import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { As, me, oneSite } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { router, setUrl } from "@/test/navigation";

import { EditNetworkScanPage, NewNetworkScanPage } from "./NetworkScanForm";

vi.mock("next/navigation", () => import("@/test/navigation"));

const operator = oneSite(me({ role: "operator", customer_id: null, site_id: "site-1" }));
const site = { id: "site-1", name: "paris", customer_id: "c1", customer_name: "acme" };
const probes = {
  probes: [{ probe: "central", relay_id: null, key: "central", name: null, online: true, default: true }],
};
const scan = {
  id: "s1", site_id: "site-1", site_name: "paris", name: "Office", targets: ["192.0.2.0/24"], addresses: 254,
  ports: [22, 80], probe: "central", probe_relay_id: null, probe_key: "central", every: null, notify: false,
  snmp: null, created_at: "2026-11-18T10:00:00Z", updated_at: "2026-11-18T10:00:00Z", last_run: null,
};
const sent = (fetchMock: ReturnType<typeof stubFetch>, method: string) =>
  JSON.parse(
    String(
      fetchMock.mock.calls.find(([url, init]) => init?.method === method && !String(url).endsWith("/preview"))?.[1]
        ?.body,
    ),
  );
const scanNow = () => screen.getByRole("button", { name: "Scan now" }) as HTMLButtonElement;

describe("NetworkScanForm", () => {
  beforeEach(() => {
    vi.unstubAllGlobals();
    router.push.mockClear();
  });

  it("says why it cannot start yet, then creates a scan that starts at once", async () => {
    const fetchMock = stubFetch({
      "GET /api/sites": { status: 200, body: { sites: [site] } },
      "GET /api/sites/site-1/probes": { status: 200, body: probes },
      "POST /api/network-scans": { status: 201, body: { ...scan, id: "s2" } },
    });
    render(
      <As user={operator}>
        <NewNetworkScanPage />
      </As>,
    );
    const user = userEvent.setup();
    expect(await screen.findByText("Enter a name first.")).toBeTruthy();
    expect(scanNow().disabled).toBe(true);
    expect(screen.getByRole("link", { name: "Cancel" }).getAttribute("href")).toBe("/discovery");
    await user.type(screen.getByLabelText(/^Name/), "Lab");
    expect(screen.getByText("Enter the addresses first.")).toBeTruthy();
    await user.type(screen.getByLabelText(/^Addresses/), "printer.lan");
    expect(screen.getByRole("alert").textContent).toBe("printer.lan is not an IP address, block or range.");
    expect(screen.getByText("Fix the addresses first.")).toBeTruthy();
    await user.clear(screen.getByLabelText(/^Addresses/));
    await user.type(screen.getByLabelText(/^Addresses/), "192.0.2.0/28, 198.51.100.5");
    await user.click(screen.getByRole("radio", { name: "Linux" }));
    expect(screen.getByText("PostgreSQL")).toBeTruthy();
    for (const port of [25, 111, 2049, 3306, 5432, 6379, 8080, 8443, 80]) {
      await user.click(screen.getByRole("button", { name: `Remove port ${port}` }));
    }
    expect(screen.getByRole("radio", { name: "Custom" }).getAttribute("aria-checked")).toBe("true");
    expect(screen.getByText("2 TCP ports on each address")).toBeTruthy();
    // Notifications need a scan that runs again.
    const notify = screen.getByRole("switch", { name: /when an address appears/ }) as HTMLButtonElement;
    expect(notify.disabled).toBe(true);
    expect(screen.getByText(/Available when the scan runs again/)).toBeTruthy();
    await user.click(screen.getByRole("radio", { name: "Every day" }));
    expect(notify.disabled).toBe(false);
    await user.click(notify);
    await waitFor(() => expect((screen.getByLabelText("Scanned from") as HTMLSelectElement).value).toBe("central"));
    // A port typed and not yet added goes with the scan.
    await user.type(screen.getByLabelText("Add a port"), "9100");
    expect(screen.getByText("3 TCP ports on each address")).toBeTruthy();
    expect(scanNow().disabled).toBe(false);
    await user.click(scanNow());
    await waitFor(() => expect(router.push).toHaveBeenCalledWith("/discovery/view/?id=s2"));
    expect(sent(fetchMock, "POST")).toEqual({
      site_id: "site-1", name: "Lab", targets: ["192.0.2.0/28", "198.51.100.5"], ports: [22, 443, 9100],
      every: "day", notify: true, probe: "central",
    });
  });

  it("changes a scan on its own page and goes back to it", async () => {
    setUrl("/discovery/edit/?id=s1");
    const fetchMock = stubFetch({
      "GET /api/network-scans/s1": { status: 200, body: scan },
      "GET /api/sites": { status: 200, body: { sites: [site] } },
      "GET /api/sites/site-1/probes": { status: 200, body: probes },
      "PUT /api/network-scans/s1": { status: 200, body: scan },
    });
    render(
      <As user={operator}>
        <EditNetworkScanPage />
      </As>,
    );
    const user = userEvent.setup();
    const name = (await screen.findByLabelText(/^Name/)) as HTMLInputElement;
    expect(name.value).toBe("Office");
    expect(screen.getByRole("radio", { name: "When asked" }).getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("link", { name: "Cancel" }).getAttribute("href")).toBe("/discovery/view?id=s1");
    await user.clear(name);
    await user.type(name, "Office floor 2");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(router.push).toHaveBeenCalledWith("/discovery/view/?id=s1"));
    expect(sent(fetchMock, "PUT")).toEqual({
      name: "Office floor 2", targets: ["192.0.2.0/24"], ports: [22, 80], every: null, notify: false, probe: "central",
    });
  });

  it("adds ports typed one by one, and says which cannot be", async () => {
    stubFetch({
      "GET /api/sites": { status: 200, body: { sites: [site] } },
      "GET /api/sites/site-1/probes": { status: 200, body: probes },
    });
    render(
      <As user={operator}>
        <NewNetworkScanPage />
      </As>,
    );
    const user = userEvent.setup();
    expect((await screen.findByRole("radio", { name: "Common" })).getAttribute("aria-checked")).toBe("true");
    await user.click(screen.getByRole("radio", { name: "Windows" }));
    expect(screen.getByText("RDP")).toBeTruthy();
    const add = screen.getByLabelText("Add a port");
    await user.type(add, "70000{Enter}");
    expect(screen.getByRole("alert").textContent).toBe("Enter ports between 1 and 65535.");
    await user.clear(add);
    await user.type(add, "8443,");
    expect(screen.getAllByText("HTTPS").length).toBe(2);
    expect((add as HTMLInputElement).value).toBe("");
    expect(screen.getByText("12 TCP ports on each address")).toBeTruthy();
    // Backspace in the empty field takes the last port off.
    await user.type(add, "{Backspace}");
    expect(screen.getByText("11 TCP ports on each address")).toBeTruthy();
    expect(screen.getByRole("radio", { name: "Windows" }).getAttribute("aria-checked")).toBe("true");
  });

  it("says how many addresses a block too large holds, and offers a part that fits", async () => {
    stubFetch({
      "GET /api/sites": { status: 200, body: { sites: [site] } },
      "GET /api/sites/site-1/probes": { status: 200, body: probes },
      "GET /api/network-scans": { status: 200, body: { scans: [] } },
    });
    render(
      <As user={operator}>
        <NewNetworkScanPage />
      </As>,
    );
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText(/^Name/), "Everything");
    await user.type(screen.getByLabelText(/^Addresses/), "10.0.0.0/8");
    expect(screen.getByRole("alert").textContent).toContain(
      "10.0.0.0/8 holds 16,777,214 addresses. A scan covers at most 1,024 (a /22).",
    );
    expect(screen.getByText("16,777,214: more than one scan covers (1,024 at most)")).toBeTruthy();
    expect(screen.getByText("Too many addresses for one scan.")).toBeTruthy();
    // 16,384 scans would not fit the site's 50: no split on offer.
    expect(screen.queryByRole("button", { name: /^Split into/ })).toBeNull();
    await user.click(screen.getByRole("button", { name: "10.0.0.0/22" }));
    expect((screen.getByLabelText(/^Addresses/) as HTMLTextAreaElement).value).toBe("10.0.0.0/22");
    expect(screen.getByText("1,022 addresses")).toBeTruthy();
    expect(scanNow().disabled).toBe(false);
  });

  it("splits a range into scans that fit, and creates only those left after a failure", async () => {
    const fetchMock = stubFetch({
      "GET /api/sites": { status: 200, body: { sites: [site] } },
      "GET /api/sites/site-1/probes": { status: 200, body: probes },
      "GET /api/network-scans": { status: 200, body: { scans: [scan] } },
      "POST /api/network-scans": [
        { status: 201, body: { ...scan, id: "p1" } },
        { status: 500, body: { error: "database unavailable" } },
        { status: 201, body: { ...scan, id: "p2" } },
      ],
    });
    render(
      <As user={operator}>
        <NewNetworkScanPage />
      </As>,
    );
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText(/^Name/), "Campus");
    await user.type(screen.getByLabelText(/^Addresses/), "10.1.0.0/21");
    await user.click(await screen.findByRole("button", { name: "Split into 2 scans" }));
    expect(screen.getByText("The addresses go into 2 scans of at most 1,024 addresses, scanned one after the other.")).toBeTruthy();
    expect(screen.getByText("2,046 addresses in 2 scans")).toBeTruthy();
    await waitFor(() => expect((screen.getByLabelText("Scanned from") as HTMLSelectElement).value).toBe("central"));
    await user.click(screen.getByRole("button", { name: "Create the 2 scans" }));
    expect(await screen.findByText(/^1 of 2 scans were created, the others were not\./)).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Create the 2 scans" }));
    await waitFor(() => expect(router.push).toHaveBeenCalledWith("/discovery/"));
    const posts = fetchMock.mock.calls
      .filter(([url, init]) => init?.method === "POST" && !String(url).endsWith("/preview"))
      .map(([, init]) => JSON.parse(String(init?.body)));
    expect(posts.map((p) => [p.name, p.targets])).toEqual([
      ["Campus (1 of 2)", ["10.1.0.0/22"]],
      ["Campus (2 of 2)", ["10.1.4.0/22"]],
      ["Campus (2 of 2)", ["10.1.4.0/22"]],
    ]);
  });

  it("suggests the site's networks, before typing and in place of a block too large", async () => {
    stubFetch({
      "GET /api/sites": { status: 200, body: { sites: [site] } },
      "GET /api/sites/site-1/probes": { status: 200, body: probes },
      "GET /api/network-scans": { status: 200, body: { scans: [] } },
      "GET /api/sites/site-1/networks": {
        status: 200,
        body: { networks: [{ network: "10.1.10.0/24", servers: 6, devices: 2, names: ["db-01", "web-01", "web-02"], assumed: false }] },
      },
    });
    render(
      <As user={operator}>
        <NewNetworkScanPage />
      </As>,
    );
    const user = userEvent.setup();
    const addresses = (await screen.findByLabelText(/^Addresses/)) as HTMLTextAreaElement;
    expect(await screen.findByText("Networks of this site:")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "10.1.10.0/24 network of db-01 and 7 more" }));
    expect(addresses.value).toBe("10.1.10.0/24");
    expect(screen.queryByText("Networks of this site:")).toBeNull();
    await user.clear(addresses);
    await user.type(addresses, "10.0.0.0/8");
    // The /22 offered is the one around the site's network, not the block's first.
    expect(screen.getByRole("button", { name: "10.1.10.0/24 network of db-01 and 7 more" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "10.0.0.0/22" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "10.1.8.0/22" }));
    expect(addresses.value).toBe("10.1.8.0/22");
  });

  it("says about how long the scan takes, as the server works it out", async () => {
    const fetchMock = stubFetch({
      "GET /api/sites": { status: 200, body: { sites: [site] } },
      "GET /api/sites/site-1/probes": { status: 200, body: probes },
      "GET /api/network-scans": { status: 200, body: { scans: [] } },
      "POST /api/network-scans/preview": {
        status: 200,
        body: {
          addresses: 254, max_addresses: 1024, ports: [22, 23, 80, 135, 139, 443, 445, 3389, 5985, 8080, 8443],
          snmp_sets: 1, tries_per_address: 13, tries: 3302, rate: 50, seconds: 83, problem: null,
        },
      },
    });
    render(
      <As user={operator}>
        <NewNetworkScanPage />
      </As>,
    );
    const user = userEvent.setup();
    await user.type(await screen.findByLabelText(/^Addresses/), "192.0.2.0/24");
    expect(await screen.findByText("254 × 13 = 3,302 tries, about 2 min")).toBeTruthy();
    const asked = fetchMock.mock.calls.filter(([url]) => String(url).endsWith("/preview"));
    // Asked once typing paused, not at every key.
    expect(asked.length).toBe(1);
    expect(JSON.parse(String(asked[0]![1]?.body))).toEqual({
      site_id: "site-1", targets: ["192.0.2.0/24"], ports: [22, 23, 80, 135, 139, 443, 445, 3389, 5985, 8080, 8443], snmp: false,
    });
  });
});
