import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { CSRF_HEADER } from "@/lib/api";
import { RefreshMeContext } from "@/lib/me";
import { customerAdmin, me, relay, single } from "@/test/admin";
import { requestHeaders, stubFetch } from "@/test/fetch";

import { SitesAdmin } from "./SitesAdmin";

const C1 = "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1c01";

const site = (id: string, name: string, customer_id: string, customer_name: string) => ({
  id,
  name,
  server_count: 3,
  relay_count: 1,
  customer_id,
  customer_name,
  agent_auto_update: null,
  agent_auto_update_effective: false,
});

const servers = {
  status: 200,
  body: {
    servers: [
      { id: "a", site_id: "s1", status: "online", revoked_at: null },
      { id: "b", site_id: "s1", status: "offline", revoked_at: null },
    ],
    next_cursor: null,
  },
};
const relays = {
  status: 200,
  body: { relays: [relay({ site_id: "s1", peer_id: "relay-paris-1" })], next_cursor: null },
};

describe("SitesAdmin", () => {
  it("lets administrators of everything create and rename customers", async () => {
    const root = me({ role: "administrator", customer_id: null, site_id: null });
    const fetchMock = stubFetch({
      "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "default", site_count: 0 }] } },
      "GET /api/sites": { status: 200, body: { sites: [] } },
      "GET /api/servers": servers,
      "GET /api/relays": relays,
      "POST /api/customers": { status: 201, body: { id: "c2", name: "Acme Hosting", site_count: 0 } },
      "PUT /api/customers/c1": { status: 409, body: { error: "a customer with this name already exists" } },
    });
    const user = userEvent.setup();
    render(<SitesAdmin me={root} />);
    const quiet = await screen.findByRole("region", { name: "New customer" });
    // The form opens in place of the list, under a way back.
    await user.click(within(quiet).getByRole("button", { name: "Add a customer" }));
    const form = screen.getByRole("form", { name: "New customer" });
    expect(screen.getByRole("button", { name: "Sites" })).toBeInTheDocument();
    await user.type(within(form).getByRole("textbox", { name: /^Customer name/ }), "Acme Hosting");
    await user.click(within(form).getByRole("button", { name: "Create customer" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Created Acme Hosting. Add its first site with New site.");
    expect(screen.queryByRole("form", { name: "New customer" })).not.toBeInTheDocument();
    expect(fetchMock.mock.calls.find(([u, i]) => u === "/api/customers" && i?.method === "POST")?.[1]?.body).toBe(
      JSON.stringify({ name: "Acme Hosting" }),
    );

    const section = screen.getByRole("region", { name: "default" });
    await user.click(within(section).getByRole("button", { name: "Rename default" }));
    const field = within(section).getByLabelText("New name");
    await user.clear(field);
    await user.type(field, "Acme Hosting");
    await user.click(within(section).getByRole("button", { name: "Save" }));
    expect(await within(section).findByRole("alert")).toHaveTextContent('A customer named "Acme Hosting" already exists.');
  });

  describe("for a single company (ADR-0104)", () => {
    const routes = {
      "GET /api/customers": { status: 200, body: { customers: [{ id: C1, name: "default", site_count: 2 }] } },
      "GET /api/sites": {
        status: 200,
        body: { sites: [site("s1", "paris", C1, "default"), site("s2", "lyon", C1, "default")] },
      },
      "GET /api/servers": servers,
      "GET /api/relays": relays,
    };

    it("lists the sites as cards without customers and keeps adding one quiet", async () => {
      const fetchMock = stubFetch({
        ...routes,
        "POST /api/customers": { status: 201, body: { id: "c2", name: "Acme Hosting", site_count: 0 } },
      });
      const refreshMe = vi.fn();
      const user = userEvent.setup();
      render(
        <RefreshMeContext.Provider value={refreshMe}>
          <SitesAdmin me={single(me({ role: "administrator", customer_id: null, site_id: null }))} />
        </RefreshMeContext.Provider>,
      );
      const section = await screen.findByRole("region", { name: "Sites" });
      expect(within(section).getByRole("region", { name: "paris" })).toBeInTheDocument();
      expect(within(section).getByRole("region", { name: "lyon" })).toBeInTheDocument();
      // The page title names the list: no "Your sites" heading under it, no counts that repeat the cards.
      expect(screen.getAllByRole("heading").map((h) => h.textContent)).not.toContain("Your sites");
      expect(screen.queryByText(/2 sites/)).not.toBeInTheDocument();
      expect(screen.queryByText(/customers?,/)).not.toBeInTheDocument();
      expect(screen.queryByText("default")).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /Rename/ })).not.toBeInTheDocument();

      // Quiet at the bottom, then the user is reloaded: customers show everywhere.
      expect(screen.getByRole("region", { name: "Several customers?" })).toHaveTextContent(
        "Each customer has its own sites, and its users see only its servers.",
      );
      await user.click(screen.getByRole("button", { name: "Add a customer" }));
      const form = screen.getByRole("form", { name: "New customer" });
      await user.type(within(form).getByRole("textbox", { name: /^Customer name/ }), "Acme Hosting");
      await user.click(within(form).getByRole("button", { name: "Create customer" }));
      expect(await screen.findByRole("status")).toHaveTextContent(
        "Created Acme Hosting. Your sites so far are under default, which you can rename below.",
      );
      expect(refreshMe).toHaveBeenCalledOnce();
      expect(fetchMock).toHaveBeenCalledWith("/api/customers", expect.objectContaining({ method: "POST" }));
    });

    it("shows a customer's administrator no customer and no way to add one", async () => {
      stubFetch(routes);
      render(<SitesAdmin me={single(customerAdmin)} />);
      await screen.findByRole("region", { name: "Sites" });
      expect(document.body).not.toHaveTextContent(/customer/i);
      expect(screen.queryByRole("button", { name: "Add a customer" })).not.toBeInTheDocument();
    });

    it("cancels a new site back to the list", async () => {
      stubFetch(routes);
      const user = userEvent.setup();
      render(<SitesAdmin me={single(me({ role: "administrator", customer_id: null, site_id: null }))} />);
      await user.click(await screen.findByRole("button", { name: "+ New site" }));
      const form = screen.getByRole("form", { name: "New site" });
      // One customer: no customer to pick.
      expect(within(form).queryByRole("combobox")).not.toBeInTheDocument();
      await user.click(within(form).getByRole("button", { name: "Cancel" }));
      expect(await screen.findByRole("region", { name: "Sites" })).toBeInTheDocument();
    });
  });

  it("hides customer creation from customer administrators", async () => {
    stubFetch({
      "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme", site_count: 0 }] } },
      "GET /api/sites": { status: 200, body: { sites: [] } },
      "GET /api/servers": servers,
      "GET /api/relays": relays,
    });
    render(<SitesAdmin me={customerAdmin} />);
    expect(await screen.findByRole("region", { name: "acme" })).toHaveTextContent("No sites yet.");
    expect(screen.queryByRole("button", { name: "Add a customer" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Rename/ })).not.toBeInTheDocument();
  });

  it("groups sites by customer and creates sites only where allowed", async () => {
    const paris = site("s1", "paris", "c1", "acme");
    const fetchMock = stubFetch({
      "GET /api/customers": {
        status: 200,
        body: {
          customers: [
            { id: "c1", name: "acme", site_count: 1 },
            { id: "c2", name: "globex", site_count: 1 },
          ],
        },
      },
      "GET /api/sites": [
        { status: 200, body: { sites: [paris, site("s2", "lyon", "c2", "globex")] } },
        { status: 200, body: { sites: [paris, site("s3", "nice", "c1", "acme")] } },
      ],
      "GET /api/servers": servers,
      "GET /api/relays": relays,
      "POST /api/customers/c1/sites": { status: 201, body: site("s3", "nice", "c1", "acme") },
    });
    const refreshMe = vi.fn();
    const user = userEvent.setup();
    render(
      <RefreshMeContext.Provider value={refreshMe}>
        <SitesAdmin me={customerAdmin} />
      </RefreshMeContext.Provider>,
    );
    const acme = await screen.findByRole("region", { name: "acme" });
    const card = within(acme).getByRole("region", { name: "paris" });
    expect(card).toHaveTextContent(/1 online of 3 · 1 relay: relay-paris-1/);
    expect(within(card).getByRole("link", { name: "Alerts and checks" })).toHaveAttribute("href", "/sites/view?id=s1");
    expect(screen.getByRole("region", { name: "globex" })).toBeInTheDocument();
    expect(screen.getByText(/name and customer cannot change once created/)).toBeInTheDocument();

    // The customer administrator adds only to acme: nothing to pick.
    await user.click(screen.getByRole("button", { name: "+ New site" }));
    const form = screen.getByRole("form", { name: "New site" });
    expect(within(form).queryByRole("combobox")).not.toBeInTheDocument();
    await user.type(within(form).getByRole("textbox", { name: /^Name/ }), " nice ");
    await user.click(within(form).getByRole("button", { name: "Create site" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Created site nice.");
    // A second site shows site names everywhere.
    expect(refreshMe).toHaveBeenCalledOnce();
    const call = fetchMock.mock.calls.findIndex(([, init]) => init?.method === "POST");
    expect(requestHeaders(fetchMock, call)[CSRF_HEADER]).toBe("1");
    expect(fetchMock.mock.calls[call]?.[1]?.body).toBe(JSON.stringify({ name: "nice" }));
    expect(await within(screen.getByRole("region", { name: "acme" })).findByRole("region", { name: "nice" })).toBeInTheDocument();
  });

  it("asks administrators of everything for the customer of a new site", async () => {
    const root = me({ role: "administrator", customer_id: null, site_id: null });
    const fetchMock = stubFetch({
      "GET /api/customers": {
        status: 200,
        body: {
          customers: [
            { id: "c1", name: "acme", site_count: 0 },
            { id: "c2", name: "globex", site_count: 0 },
          ],
        },
      },
      "GET /api/sites": { status: 200, body: { sites: [] } },
      "GET /api/servers": servers,
      "GET /api/relays": relays,
      "POST /api/customers/c2/sites": { status: 201, body: site("s3", "nice", "c2", "globex") },
    });
    const user = userEvent.setup();
    render(<SitesAdmin me={root} />);
    await user.click(await screen.findByRole("button", { name: "+ New site" }));
    const form = screen.getByRole("form", { name: "New site" });
    await user.selectOptions(within(form).getByRole("combobox", { name: "Customer" }), "c2");
    await user.type(within(form).getByRole("textbox", { name: /^Name/ }), "nice");
    await user.click(within(form).getByRole("button", { name: "Create site" }));
    await screen.findByRole("status");
    expect(fetchMock).toHaveBeenCalledWith("/api/customers/c2/sites", expect.objectContaining({ method: "POST" }));
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    stubFetch({
      "GET /api/customers": { status: 200, body: { customers: [{ id: C1, name: "acme", site_count: 1 }] } },
      "GET /api/sites": { status: 200, body: { sites: [site("s1", "paris", C1, "acme")] } },
      "GET /api/servers": servers,
      "GET /api/relays": relays,
    });
    render(<SitesAdmin me={single(customerAdmin)} />);
    const own = await screen.findByRole("region", { name: "Sites" });
    expect(within(own).getByRole("region", { name: "paris" })).toHaveTextContent(/1 en ligne sur 3 · 1 relais : relay-paris-1/);
    expect(within(own).getByRole("link", { name: "Alertes et contrôles" })).toBeInTheDocument();
    expect(screen.getByText(/Le nom d’un site ne peut plus changer/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Mises à jour des agents" })).toHaveAttribute("href", "/admin/updates");
    // Without the right to change them, what applies now.
    expect(within(own).getByRole("region", { name: "paris" })).toHaveTextContent(/Mises à jour automatiques\s*Manuelles/);
  });

  it("links each site to the fleet scoped on it", async () => {
    stubFetch({
      "GET /api/customers": { status: 200, body: { customers: [{ id: C1, name: "acme", site_count: 1 }] } },
      "GET /api/sites": { status: 200, body: { sites: [site("6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1c02", "paris", C1, "acme")] } },
      "GET /api/servers": servers,
      "GET /api/relays": relays,
    });
    render(<SitesAdmin me={customerAdmin} />);
    expect(await screen.findByRole("link", { name: "paris" })).toHaveAttribute(
      "href",
      `/?customer=${C1}&site=6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1c02`,
    );
  });

  it("refuses names outside the permanent-name rule without asking the API", async () => {
    const fetchMock = stubFetch({
      "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme", site_count: 0 }] } },
      "GET /api/sites": { status: 200, body: { sites: [] } },
      "GET /api/servers": servers,
      "GET /api/relays": relays,
    });
    const user = userEvent.setup();
    render(<SitesAdmin me={customerAdmin} />);
    await user.click(await screen.findByRole("button", { name: "+ New site" }));
    const input = screen.getByRole("textbox", { name: /^Name/ });
    expect(screen.getByText("Lowercase letters, digits and dashes. Cannot change later.")).toBeInTheDocument();
    await user.type(input, "Paris DC");
    await user.click(screen.getByRole("button", { name: "Create site" }));
    expect(screen.getByRole("alert")).toHaveTextContent("lowercase letters, digits and dashes only");
    expect(input).toHaveAttribute("aria-invalid", "true");
    expect(fetchMock.mock.calls.some(([, init]) => init?.method === "POST")).toBe(false);
  });

  it("shows why a creation failed", async () => {
    stubFetch({
      "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme", site_count: 0 }] } },
      "GET /api/sites": { status: 200, body: { sites: [] } },
      "GET /api/servers": servers,
      "GET /api/relays": relays,
      "POST /api/customers/c1/sites": { status: 409, body: { error: "a site with this name already exists" } },
    });
    const user = userEvent.setup();
    render(<SitesAdmin me={customerAdmin} />);
    await user.click(await screen.findByRole("button", { name: "+ New site" }));
    await user.type(screen.getByRole("textbox", { name: /^Name/ }), "paris");
    await user.click(screen.getByRole("button", { name: "Create site" }));
    expect(await screen.findByRole("alert")).toHaveTextContent('A site named "paris" already exists.');
    // The form stays open with what was typed.
    expect(screen.getByRole("form", { name: "New site" })).toBeInTheDocument();
  });

  it("overrides automatic updates for administrators only", async () => {
    const paris = site("s1", "paris", "c1", "acme");
    const fetchMock = stubFetch({
      "GET /api/customers": {
        status: 200,
        body: {
          customers: [
            { id: "c1", name: "acme", site_count: 1 },
            { id: "c2", name: "globex", site_count: 1 },
          ],
        },
      },
      "GET /api/sites": [
        { status: 200, body: { sites: [paris, site("s2", "lyon", "c2", "globex")] } },
        { status: 200, body: { sites: [{ ...paris, agent_auto_update: true, agent_auto_update_effective: true }, site("s2", "lyon", "c2", "globex")] } },
      ],
      "GET /api/servers": servers,
      "GET /api/relays": relays,
      "PUT /api/sites/s1/agent-auto-update": { status: 200, body: { ...paris, agent_auto_update: true, agent_auto_update_effective: true } },
    });
    const user = userEvent.setup();
    render(<SitesAdmin me={customerAdmin} />);
    const acme = await screen.findByRole("region", { name: "acme" });
    const card = within(acme).getByRole("region", { name: "paris" });
    expect(card).not.toHaveTextContent("Manual");
    const group = within(card).getByRole("radiogroup", { name: "Automatic updates for paris" });
    expect(within(group).getByRole("radio", { name: "Like the server" })).toBeChecked();
    expect(within(card).getByText("Off, like the server")).toBeInTheDocument();
    const lyon = within(screen.getByRole("region", { name: "globex" })).getByRole("region", { name: "lyon" });
    expect(within(lyon).queryByRole("radiogroup")).not.toBeInTheDocument();
    expect(lyon).toHaveTextContent("Manual");
    await user.click(within(group).getByRole("radio", { name: "Yes" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "PUT");
    expect(call?.[1]?.body).toBe(JSON.stringify({ enabled: true }));
    expect(await within(acme).findByRole("radio", { name: "Yes", checked: true })).toBeInTheDocument();
    expect(within(acme).queryByText("Off, like the server")).not.toBeInTheDocument();
  });

  it("turns a site's offline alert off with its switch", async () => {
    const paris = site("s1", "paris", "c1", "acme");
    const fetchMock = stubFetch({
      "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme", site_count: 1 }] } },
      "GET /api/sites": [
        { status: 200, body: { sites: [paris] } },
        { status: 200, body: { sites: [{ ...paris, offline_alerts: false }] } },
      ],
      "GET /api/servers": servers,
      "GET /api/relays": relays,
      "PUT /api/sites/s1/offline-alerts": { status: 200, body: { enabled: false } },
    });
    const user = userEvent.setup();
    render(<SitesAdmin me={customerAdmin} />);
    const toggle = await screen.findByRole("switch", { name: "Offline alert for paris" });
    expect(toggle).toBeChecked();
    expect(screen.getByText("Alert if silent 5 min")).toBeInTheDocument();
    await user.click(toggle);
    expect(fetchMock).toHaveBeenCalledWith("/api/sites/s1/offline-alerts", expect.objectContaining({ method: "PUT" }));
    expect(await screen.findByRole("switch", { name: "Offline alert for paris", checked: false })).toBeInTheDocument();
  });
});
