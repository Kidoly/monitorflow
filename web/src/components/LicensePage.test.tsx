import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { LicenseView } from "@/lib/api";
import { As, customerAdmin, me, single } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { LicensePage } from "./LicensePage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });

const valid: LicenseView = {
  available: true,
  state: "valid",
  license: {
    id: "6f1c1d1e-8a43-4c55-9d43-3c2f6c0e9a01",
    customer: "Example Corp",
    edition: "enterprise",
    server_instances: 3,
    issued: "2026-11-01",
    expires: "2027-11-30",
  },
  problem: null,
  installed_at: "2026-11-07T10:00:00Z",
  installed_by: "alice",
};

const none: LicenseView = { available: true, state: "none", license: null, problem: null, installed_at: null, installed_by: null };

function renderPage(user = globalAdmin) {
  return render(
    <As user={user}>
      <LicensePage />
    </As>,
  );
}

describe("LicensePage", () => {
  beforeEach(() => setUrl("/settings/license/"));

  it("is for global administrators only", () => {
    stubFetch({});
    renderPage(customerAdmin);
    expect(screen.getByText("The license needs a global administrator")).toBeInTheDocument();
  });

  it("says a single central server needs no license key", async () => {
    const user = userEvent.setup();
    stubFetch({ "GET /api/license": { status: 200, body: none } });
    renderPage();
    expect(await screen.findByRole("heading", { name: "Community edition" })).toBeInTheDocument();
    expect(screen.getByText("Free · current")).toBeInTheDocument();
    expect(screen.getByText("Unlimited servers and users")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Subscription" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Enterprise" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "See subscriptions" })).toHaveAttribute(
      "href",
      "https://github.com/Kidoly/monitorflow#licence",
    );
    // The form is a page of its own, opened by the header's button and closed by Cancel.
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Install a key" }));
    expect(screen.getByRole("heading", { level: 1, name: "Install a license key" })).toBeInTheDocument();
    expect(screen.getByText("Drop the license file")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Install" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(await screen.findByRole("heading", { name: "Community edition" })).toBeInTheDocument();
  });

  it("reads a chosen license file into the form", async () => {
    const user = userEvent.setup();
    stubFetch({ "GET /api/license": { status: 200, body: none } });
    renderPage();
    await user.click(await screen.findByRole("button", { name: "Install a key" }));
    const file = new File(["-----BEGIN MONITORFLOW LICENSE-----"], "key.lic", { type: "text/plain" });
    await user.upload(screen.getByLabelText("File"), file);
    expect(await screen.findByDisplayValue("-----BEGIN MONITORFLOW LICENSE-----")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Install" })).toBeEnabled();
  });

  it("installs a pasted license key", async () => {
    const user = userEvent.setup();
    const fetch = stubFetch({
      "GET /api/license": [
        { status: 200, body: none },
        { status: 200, body: valid },
      ],
      "PUT /api/license": { status: 200, body: valid },
    });
    renderPage();
    await user.click(await screen.findByRole("button", { name: "Install a key" }));
    await user.type(screen.getByRole("textbox", { name: /License key/ }), "-----BEGIN MONITORFLOW LICENSE-----");
    await user.click(screen.getByRole("button", { name: "Install" }));
    expect(await screen.findByText("Enterprise subscription, valid until 30 November 2027, for 3 central servers.")).toBeInTheDocument();
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Replace the key" })).toBeInTheDocument();
    const put = fetch.mock.calls.find(([, init]) => (init as RequestInit | undefined)?.method === "PUT");
    expect(JSON.parse(String((put?.[1] as RequestInit).body))).toEqual({ text: "-----BEGIN MONITORFLOW LICENSE-----" });
    expect(screen.getByText("Example Corp")).toBeInTheDocument();
    expect(screen.getByText("3 central servers, the first one included")).toBeInTheDocument();
  });

  it("shows the plan, what it includes, the support contact and a calm note above the servers covered", async () => {
    const standard: LicenseView = {
      ...valid,
      license: {
        ...valid.license!,
        format: 2,
        edition: "core",
        tier: "standard",
        managed_servers: 100,
        server_instances: 1,
        support: "support@example.com",
      },
      added: [],
      managed_servers_in_use: 112,
    };
    stubFetch({ "GET /api/license": { status: 200, body: standard } });
    renderPage();
    expect(await screen.findByText("Standard subscription, valid until 30 November 2027.")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Standard" })).toBeInTheDocument();
    expect(screen.getByText("Valid")).toBeInTheDocument();
    expect(screen.getByText("112 of 100 covered")).toBeInTheDocument();
    expect(screen.getByText(/MonitorFlow manages 112 servers and the subscription covers 100\. Everything keeps working/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "support@example.com" })).toHaveAttribute("href", "mailto:support@example.com");
    const includes = screen.getByRole("list", { name: "What it includes" });
    expect(includes).toHaveTextContent("Unlimited support tickets in business hours, with a faster response");
    // No central servers to speak of without Enterprise.
    expect(screen.queryByText(/central servers/i)).not.toBeInTheDocument();
  });

  it("shows why a license key is refused", async () => {
    const user = userEvent.setup();
    stubFetch({
      "GET /api/license": { status: 200, body: none },
      "PUT /api/license": { status: 400, body: { error: "This license expired on 2020-01-01" } },
    });
    renderPage();
    await user.click(await screen.findByRole("button", { name: "Install a key" }));
    await user.type(screen.getByRole("textbox", { name: /License key/ }), "old");
    await user.click(screen.getByRole("button", { name: "Install" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("This license expired on 1 Jan 2020.");
  });

  it("removes the license key after saying what keeps running", async () => {
    const user = userEvent.setup();
    stubFetch({
      "GET /api/license": [
        { status: 200, body: valid },
        { status: 200, body: none },
      ],
      "DELETE /api/license": { status: 204 },
    });
    renderPage();
    await user.click(await screen.findByRole("button", { name: "Remove the license key…" }));
    expect(screen.getByText(/Monitoring goes on and central servers already added keep running/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Remove the license key" }));
    expect(await screen.findByRole("heading", { name: "Community edition" })).toBeInTheDocument();
  });

  it("never says customer, whoever reads it (ADR-0104)", async () => {
    for (const user of [globalAdmin, single(globalAdmin)]) {
      stubFetch({ "GET /api/license": { status: 200, body: valid } });
      const { unmount } = renderPage(user);
      // The license holder's name is a fact labelled "For", not a customer.
      expect(await screen.findByText("Example Corp")).toBeInTheDocument();
      expect(screen.getByText("For")).toBeInTheDocument();
      expect(document.body.textContent).not.toMatch(/customer/i);
      unmount();
    }
  });

  it("lists the central servers added and frees a place", async () => {
    const user = userEvent.setup();
    const added = [
      { name: "host2", admitted_at: "2026-11-07T10:00:00Z", running: true },
      { name: "host3", admitted_at: "2026-11-07T11:00:00Z", running: false },
    ];
    const fetch = stubFetch({
      "GET /api/license": [
        { status: 200, body: { ...valid, added } },
        { status: 200, body: { ...valid, added: [added[0]] } },
      ],
      "DELETE /api/license/servers/host3": { status: 204 },
    });
    renderPage();
    expect(await screen.findByRole("heading", { name: "Central servers added" })).toBeInTheDocument();
    expect(screen.getByText("3 of 3 with the first one")).toBeInTheDocument();
    expect(screen.getByText("Running")).toBeInTheDocument();
    expect(screen.getByText("Not running")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Remove host3" }));
    await user.click(screen.getByRole("button", { name: "Remove host3" }));
    expect(await screen.findByText("2 of 3 with the first one")).toBeInTheDocument();
    expect(fetch).toHaveBeenCalledWith("/api/license/servers/host3", expect.objectContaining({ method: "DELETE" }));
  });

  it("says when the build has no Enterprise edition", async () => {
    stubFetch({ "GET /api/license": { status: 200, body: { available: false } } });
    renderPage();
    expect(await screen.findByText(/does not include the Enterprise edition/)).toBeInTheDocument();
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Install a key" })).not.toBeInTheDocument();
  });
});
