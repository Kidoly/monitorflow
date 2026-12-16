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
  JSON.parse(String(fetchMock.mock.calls.find(([, init]) => init?.method === method)?.[1]?.body));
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
});
