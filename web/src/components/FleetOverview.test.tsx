import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { en } from "@/i18n/messages";
import { statusWord } from "@/components/ui/StatusLabel";
import type { Server, ServerState } from "@/lib/api";
import { presence, SERVER_STATES } from "@/lib/serverState";
import { As, customerAdmin, me, oneSite, single as oneCustomer, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { FleetOverview, REFRESH_MS } from "./FleetOverview";
import { GROUP_PAGE } from "./FleetTable";

vi.mock("next/navigation", () => import("@/test/navigation"));

const NOW = new Date("2026-10-22T14:32:05");

/**
 * What `t` shows for a key the catalog lacks: `area.name`, the area one of
 * the catalog's. Cells run together in `textContent` ("0.1.0common.state"),
 * so no word boundary.
 */
const CATALOG_KEY = new RegExp(`(?<![A-Za-z])(?:${Object.keys(en).join("|")})\\.[A-Za-z_][\\w.]*`);

function server(overrides: Partial<Server>): Server {
  return {
    id: "s1",
    peer_id: "agent-1",
    hostname: "web-1",
    site_id: "site-1",
    site_name: "paris",
    customer_id: "c1",
    customer_name: "acme",
    relay_id: null,
    os_family: "debian",
    os_version: "12",
    agent_version: "0.1.0",
    created_at: "2026-10-18T10:00:00Z",
    revoked_at: null,
    status: "online",
    connected_at: "2026-10-18T11:00:00Z",
    last_heartbeat: new Date(NOW.getTime() - 12_000).toISOString(),
    via_relay: null,
    open_incidents: 0,
    cert_not_after: new Date(NOW.getTime() + 60 * 86_400_000).toISOString(),
    ...overrides,
  };
}

const web1 = server({ open_incidents: 1, state: "critical", via_relay: "relay-paris-1" });
const db1 = server({
  id: "s2",
  hostname: "db-1",
  os_family: "rhel",
  os_version: "9",
  agent_version: null,
  status: "offline",
  state: "offline",
  connected_at: null,
  last_heartbeat: new Date(2026, 9, 22, 13, 51).toISOString(),
});
const mail = server({ id: "s4", hostname: "mail-1", cert_not_after: new Date(NOW.getTime() + 1.4 * 86_400_000).toISOString() });
const device = (overrides: Partial<Server>) =>
  server({
    kind: "device",
    status: "device",
    os_family: "device",
    os_version: null,
    agent_version: null,
    address: "192.0.2.10",
    connected_at: null,
    last_heartbeat: null,
    ...overrides,
  });

/** Offline, so the site it is on opens rather than folds. */
const down = (s: Server): Server => ({ ...s, status: "offline", state: "offline" });

const SERVERS = "GET /api/servers";
const reply = (servers: Server[]) => ({ [SERVERS]: { status: 200, body: { servers, next_cursor: null } } });

const table = () => screen.findByRole("table", { name: "Servers", busy: false });
/** Server rows, without group lines. */
const rows = async () => [...(await table()).querySelectorAll<HTMLElement>("tbody tr[data-row]")];
/** Group lines: "Needs a look · 1". */
const groups = async () => [...(await table()).querySelectorAll<HTMLElement>("tbody th[scope=rowgroup]")];
/** The status of each row shown, after the checkbox and the server. */
const statuses = async () => (await rows()).map((r) => within(r).getAllByRole("cell")[2]!.textContent);

describe("FleetOverview", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(NOW);
    setUrl("/");
  });
  afterEach(() => vi.useRealTimers());

  it("lists the servers that need a look first, then those online, each one online or offline", async () => {
    const fetchMock = stubFetch(reply([web1, mail, db1]));
    render(<FleetOverview />);
    const [first, second, third] = await rows();
    expect(first).toHaveTextContent(/^db-1RHEL 9\s*Offline\s*Unknown\s*parisacme\s*41 min ago/);
    // Its critical incident and its late certificate are on the Incidents page and its own page (ADR-0197).
    expect(second).toHaveTextContent(/^mail-1Debian 12\s*Online\s*0\.1\.0\s*parisacme\s*12 s ago/);
    expect(third).toHaveTextContent(/^web-1Debian 12 · via relay-paris-1\s*Online\s*0\.1\.0/);
    expect(within(third!).getByRole("link", { name: "web-1" })).toHaveAttribute("href", expect.stringMatching(/^\/servers\/view\/?\?id=s1$/));
    expect((await groups()).map((g) => g.textContent)).toEqual(["Needs a look · 1", "Online · 2"]);
    expect(screen.getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["", "Server", "Status", "Agent", "Site", "Last contact"]);
    expect(screen.queryByRole("button", { name: "Has incidents" })).toBeNull();
    // The fleet reads no incidents.
    expect(new Set(fetchMock.mock.calls.map(([url]) => url))).toEqual(new Set(["/api/servers", "/api/agent-releases"]));
  });

  it("speaks French when that is the language", async () => {
    setActiveLocale("fr");
    stubFetch(reply([db1, web1]));
    render(<FleetOverview />);
    const table = await screen.findByRole("table", { name: "Serveurs", busy: false });
    const [db, web] = [...table.querySelectorAll("tbody tr[data-row]")];
    expect(db).toHaveTextContent(/Hors ligne\s*Inconnu/);
    expect(web).toHaveTextContent(/web-1Debian 12 · via relay-paris-1\s*En ligne/);
    expect([...table.querySelectorAll("th[scope=rowgroup]")].map((g) => g.textContent)).toEqual(["À regarder · 1", "En ligne · 1"]);
    expect(screen.getByRole("columnheader", { name: "État" })).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: "Dernier contact" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Tous 2" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.queryByRole("columnheader", { name: "Problème" })).toBeNull();
  });

  it("shows a device offline while its ping fails, and what cannot be reached or waits for its agent", async () => {
    const down = device({ id: "d1", hostname: "switch-2", ping_failing: true, state: "critical", open_incidents: 1 });
    const up = device({ id: "d2", hostname: "switch-1", ping_failing: false });
    const behind = server({ id: "s5", hostname: "app-1", status: "offline", state: "unreachable" });
    const imported = server({ id: "s6", hostname: "app-2", status: "offline", state: "waiting", awaiting_agent: true, last_heartbeat: null });
    stubFetch(reply([up, web1, imported, behind, down, db1]));
    render(<FleetOverview />);
    expect(await statuses()).toEqual(["Offline", "Offline", "Unreachable", "Waiting for agent", "Online", "Online"]);
    const [db, sw] = await rows();
    expect(db).toHaveTextContent("db-1");
    // A device has no agent to hear from: no last contact.
    expect(sw).toHaveTextContent(/^switch-2Device · 192\.0\.2\.10\s*Offline\s*No agent\s*parisacme$/);
    expect((await groups()).map((g) => g.textContent)).toEqual(["Needs a look · 4", "Online · 2"]);
  });

  it("filters by the status strip's state, and with the quick filters", async () => {
    setUrl("/?state=critical");
    stubFetch(reply([web1, db1, mail]));
    render(<FleetOverview />);
    // The strip at the top of every page still counts by state (ADR-0130).
    expect(await statuses()).toEqual(["Online"]);
    expect((await rows())[0]).toHaveTextContent("web-1");

    await userEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(await rows()).toHaveLength(3);
    const quick = screen.getByRole("group", { name: "Quick filters" });
    expect(within(quick).getAllByRole("button").map((b) => b.textContent)).toEqual(["All 3", "Offline 1"]);
    await userEvent.click(within(quick).getByRole("button", { name: "Offline 1" }));
    expect(window.location.search).toBe("?show=offline");
    expect((await rows()).map((r) => r.textContent)).toEqual([expect.stringContaining("db-1")]);
    await userEvent.click(within(quick).getByRole("button", { name: "All 3" }));
    expect(window.location.search).toBe("");
  });

  it("marks agents a newer release waits for, and filters them and by system", async () => {
    const win = server({ id: "s8", hostname: "dc-1", os_family: "windows", os_version: "Windows Server 2022", agent_version: "0.2.0" });
    const old = server({ id: "s9", hostname: "old-1", agent_version: "0.1.0" });
    stubFetch({ ...reply([win, old]), "GET /api/agent-releases": { status: 200, body: { versions: ["0.2.0", "0.1.0"], latest: "0.2.0" } } });
    render(<FleetOverview />);
    const quick = await screen.findByRole("group", { name: "Quick filters" });
    await vi.waitFor(() => expect(within(quick).getByRole("button", { name: "Agent out of date 1" })).toBeInTheDocument());
    expect(within(quick).getAllByRole("button").map((b) => b.textContent)).toEqual(["All 2", "Agent out of date 1", "Linux 1", "Windows 1"]);
    const row = screen.getByRole("link", { name: "old-1" }).closest("tr")!;
    expect(within(row).getByTitle("0.2.0 available")).toHaveTextContent("0.1.0 ↑, 0.2.0 available");
    await userEvent.click(within(quick).getByRole("button", { name: "Agent out of date 1" }));
    expect((await rows()).map((r) => r.textContent)).toEqual([expect.stringContaining("old-1")]);
    await userEvent.click(within(quick).getByRole("button", { name: "Windows 1" }));
    expect(window.location.search).toBe("?show=windows");
    expect((await rows()).map((r) => r.textContent)).toEqual([expect.stringContaining("dc-1")]);
  });

  it("filters from the URL and keeps the scope", async () => {
    setUrl("/?customer=0b8f3c4e-1a2b-4c3d-8e9f-000000000001&show=offline");
    stubFetch(reply([web1, db1, server({ id: "s9", hostname: "other", customer_id: "0b8f3c4e-1a2b-4c3d-8e9f-000000000002" }), { ...db1, id: "s5", hostname: "db-2", customer_id: "0b8f3c4e-1a2b-4c3d-8e9f-000000000001" }]));
    render(<FleetOverview />);
    const shown = await rows();
    expect(shown).toHaveLength(1);
    expect(shown[0]).toHaveTextContent("db-2");

    await userEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(window.location.search).toBe("?customer=0b8f3c4e-1a2b-4c3d-8e9f-000000000001");
    expect(await rows()).toHaveLength(1);
  });

  it("searches names, systems and sites, and filters by site", async () => {
    const berlin = server({ id: "s5", hostname: "web-9", site_id: "site-2", site_name: "berlin" });
    stubFetch(reply([web1, db1, mail, berlin]));
    render(<FleetOverview />);
    await rows();
    await userEvent.type(screen.getByRole("searchbox", { name: "Search" }), "db");
    expect((await rows()).map((r) => r.textContent)).toEqual([expect.stringContaining("db-1")]);
    await userEvent.clear(screen.getByRole("searchbox", { name: "Search" }));
    await userEvent.type(screen.getByRole("searchbox", { name: "Search" }), "rhel");
    expect((await rows()).map((r) => r.textContent)).toEqual([expect.stringContaining("db-1")]);
    await userEvent.clear(screen.getByRole("searchbox", { name: "Search" }));
    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Site" }), "site-2");
    expect(window.location.search).toBe("?site=site-2");
    expect((await rows()).map((r) => r.textContent)).toEqual([expect.stringContaining("web-9")]);
    // The quick filters count what the site leaves.
    expect(screen.getByRole("button", { name: "All 1" })).toBeInTheDocument();
  });

  it("filters by tag, and finds a tag by search", async () => {
    const databases = { id: "t1", name: "databases", color: "teal" as const, by_hand: false, by_rule: true };
    stubFetch(reply([web1, { ...db1, tags: [databases] }, mail]));
    render(<FleetOverview />);
    await rows();
    const tags = screen.getByRole("group", { name: "Tags" });
    await userEvent.click(within(tags).getByRole("button", { name: "databases 1" }));
    expect(window.location.search).toBe("?tag=t1");
    expect((await rows()).map((r) => r.textContent)).toEqual([expect.stringContaining("db-1")]);
    // Pressed again, it lets go.
    await userEvent.click(within(tags).getByRole("button", { name: "databases 1" }));
    expect(window.location.search).toBe("");
    await userEvent.type(screen.getByRole("searchbox", { name: "Search" }), "databases");
    expect((await rows()).map((r) => r.textContent)).toEqual([expect.stringContaining("db-1")]);
  });

  it("shows the six most used tags as quick filters, and the others in a list", async () => {
    const tag = (n: number) => ({ id: `t${n}`, name: `tag-${n}`, color: "blue" as const, by_hand: true, by_rule: false });
    const many = [1, 2, 3, 4, 5, 6, 7].map(tag);
    // tag-7 is on both servers: the most used, first.
    stubFetch(reply([{ ...web1, tags: many }, { ...db1, tags: [tag(7)] }, mail]));
    render(<FleetOverview />);
    await rows();
    const quick = within(screen.getByRole("group", { name: "Tags" })).getAllByRole("button");
    expect(quick.map((b) => b.textContent)).toEqual(["tag-7 2", "tag-1 1", "tag-2 1", "tag-3 1", "tag-4 1", "tag-5 1"]);
    const more = screen.getByRole("combobox", { name: "More tags" });
    expect(within(more).getAllByRole("option").map((o) => o.textContent)).toEqual(["More tags", "tag-6"]);
    await userEvent.selectOptions(more, "t6");
    expect(window.location.search).toBe("?tag=t6");
    expect((await rows()).map((r) => r.textContent)).toEqual([expect.stringContaining("web-1")]);
    // The other tags keep their counts while one is chosen.
    expect(screen.getByRole("button", { name: "tag-7 2" })).toHaveAttribute("aria-pressed", "false");
  });

  it("has no tag filter while no server carries a tag", async () => {
    stubFetch(reply([web1, db1]));
    render(<FleetOverview />);
    await rows();
    expect(screen.queryByRole("group", { name: "Tags" })).not.toBeInTheDocument();
    expect(screen.queryByRole("combobox", { name: "More tags" })).not.toBeInTheDocument();
  });

  it("sorts within each group, then goes back to offline first", async () => {
    const at = (n: number) => server({ id: `m${n}`, hostname: `node-${n}` });
    stubFetch(reply([at(2), down(at(3)), at(1), down(at(4))]));
    render(<FleetOverview />);
    const names = async () => (await rows()).map((r) => within(r).getAllByRole("link")[0]!.textContent);
    expect(await names()).toEqual(["node-3", "node-4", "node-1", "node-2"]);
    await userEvent.click(screen.getByRole("button", { name: "Server" }));
    expect(window.location.search).toBe("?sort=host");
    await userEvent.click(screen.getByRole("button", { name: "Server" }));
    expect(window.location.search).toBe("?sort=-host");
    expect(await names()).toEqual(["node-4", "node-3", "node-2", "node-1"]);
    // A third click goes back to offline first.
    await userEvent.click(screen.getByRole("button", { name: "Server" }));
    expect(window.location.search).toBe("");
  });

  it("names whose site it is only to someone who sees two customers", async () => {
    stubFetch(reply([web1]));
    render(
      <As user={oneCustomer(viewer)}>
        <FleetOverview />
      </As>,
    );
    const [row] = await rows();
    expect(row).toHaveTextContent(/Online\s*0\.1\.0\s*paris\s*12 s ago/);
    expect(row).not.toHaveTextContent("acme");
  });

  it("names no site while there is only one", async () => {
    stubFetch(reply([web1, mail]));
    render(
      <As user={oneSite(viewer)}>
        <FleetOverview />
      </As>,
    );
    await rows();
    expect(screen.queryByRole("columnheader", { name: "Site" })).toBeNull();
    expect(screen.queryByRole("combobox", { name: "Site" })).toBeNull();
    expect(screen.queryByText("paris")).toBeNull();
  });

  it("shows a large group 50 servers at a time", async () => {
    const many = Array.from({ length: GROUP_PAGE + 5 }, (_, i) => server({ id: `m${i}`, hostname: `node-${i}`, status: "offline", state: "offline" }));
    stubFetch(reply([...many, server({ id: "o1", hostname: "up-1" })]));
    render(
      <As user={oneCustomer(viewer)}>
        <FleetOverview />
      </As>,
    );
    expect(await rows()).toHaveLength(GROUP_PAGE + 1);
    await userEvent.click(screen.getByRole("button", { name: "Show 5 more" }));
    expect(await rows()).toHaveLength(GROUP_PAGE + 6);
  });

  // Every state the central server sends, and one a newer server might add,
  // in both languages: a word in each row, never a raw catalog key such as
  // `common.state.waiting`.
  it.each(["en", "fr"] as const)("shows a word for every server, never a catalog key (%s)", async (locale) => {
    setActiveLocale(locale);
    const states = [...SERVER_STATES, "draining" as ServerState];
    const servers = states.map((state, i) =>
      server({ id: `s${i}`, hostname: `host-${state}`, state, status: state === "offline" ? "offline" : "online" }),
    );
    stubFetch(reply(servers));
    const { container } = render(<FleetOverview />);
    await screen.findByRole("table", { busy: false });
    expect(container.textContent).not.toMatch(CATALOG_KEY);
    await userEvent.type(screen.getByRole("searchbox"), "host-");
    for (const s of servers) {
      const row = screen.getByRole("link", { name: s.hostname }).closest("tr")!;
      expect(row, s.hostname).toHaveTextContent(statusWord("server", presence(s))[0]);
    }
    expect(container.textContent).not.toMatch(CATALOG_KEY);
  });

  it("checks the servers shown, without acknowledging: that is on the Incidents page", async () => {
    const berlin = server({ id: "s5", hostname: "web-9", site_id: "site-2", site_name: "berlin" });
    stubFetch(reply([web1, db1, server({ id: "s3", hostname: "web-2" }), berlin]));
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(
      <As user={customerAdmin}>
        <FleetOverview />
      </As>,
    );
    await table();
    // A search leaves berlin out: it is not checked.
    await user.type(screen.getByRole("searchbox", { name: "Search" }), "paris");
    await user.click(screen.getByRole("checkbox", { name: "Select every row shown" }));
    const bar = screen.getByRole("region", { name: "Bulk actions" });
    expect(within(bar).getByText("3 selected")).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Select web-1" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Select db-1" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Select web-2" })).toBeChecked();
    expect(screen.queryByRole("checkbox", { name: "Select web-9" })).not.toBeInTheDocument();
    expect(within(bar).getAllByRole("button").map((b) => b.getAttribute("aria-label") ?? b.textContent)).toEqual([
      "Silence the 3 selected servers",
      "More actions for the 3 selected servers",
      "Deselect",
    ]);
  });

  it("silences the checked servers the user may change", async () => {
    const other = server({ id: "s5", hostname: "db-2", site_id: "site-2", site_name: "berlin", state: "critical", open_incidents: 1 });
    const fetchMock = stubFetch({ ...reply([down(web1), down(other)]), "POST /api/silences": { status: 201, body: {} } });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(
      <As user={me({ role: "operator", customer_id: null, site_id: "site-1" })}>
        <FleetOverview />
      </As>,
    );
    await user.click(await screen.findByRole("checkbox", { name: "Select web-1" }));
    await user.click(screen.getByRole("checkbox", { name: "Select db-2" }));
    await user.click(screen.getByRole("button", { name: "Silence the 2 selected servers" }));
    await user.click(screen.getByRole("menuitem", { name: "Until tomorrow, 8:00" }));
    expect(await screen.findByText(/^1 silenced, 1 refused: insufficient rights \(db-2\)/)).toBeInTheDocument();
    const bodies = fetchMock.mock.calls.filter(([url]) => url === "/api/silences").map(([, init]) => JSON.parse(String(init?.body)));
    expect(bodies).toEqual([
      { scope: "server", target_id: "s1", ends_at: new Date(2026, 9, 23, 8).toISOString(), reason: "Planned maintenance" },
    ]);
    // The refused one stays checked.
    expect(screen.getByRole("checkbox", { name: "Select db-2" })).toBeChecked();
  });

  describe("administration of the checked servers", () => {
    const admin = me({ role: "administrator", customer_id: "c1", site_id: null });
    const other = server({ id: "s5", hostname: "db-2", customer_id: "c2", customer_name: "globex", site_id: "site-2", site_name: "berlin", state: "critical", open_incidents: 1 });
    const sw = device({ id: "s6", hostname: "switch-1", state: "critical", open_incidents: 1 });
    const current = server({ id: "s7", hostname: "web-7", agent_version: "0.2.0", state: "critical", open_incidents: 1, offline_alerts: false });
    const releases = { "GET /api/agent-releases": { status: 200, body: { versions: ["0.2.0", "0.1.0"], latest: "0.2.0" } } };

    async function checkAll(servers: Server[], routes: Record<string, { status: number; body?: unknown }>) {
      const fetchMock = stubFetch({ ...reply(servers.map(down)), ...releases, ...routes });
      const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
      render(
        <As user={admin}>
          <FleetOverview />
        </As>,
      );
      await table();
      await user.click(screen.getByRole("checkbox", { name: "Select every row shown" }));
      const bar = screen.getByRole("region", { name: "Bulk actions" });
      await user.click(within(bar).getByRole("button", { name: `More actions for the ${servers.length} selected servers` }));
      return { fetchMock, user, bar };
    }
    const posted = (fetchMock: ReturnType<typeof stubFetch>, method: string) =>
      fetchMock.mock.calls.filter(([, init]) => init?.method === method).map(([url]) => url);

    it("removes them after a confirmation that gives the count", async () => {
      const { fetchMock, user, bar } = await checkAll([web1, other], {
        "POST /api/servers/s1/revoke": { status: 200, body: {} },
      });
      await user.click(screen.getByRole("menuitem", { name: "Remove…" }));
      expect(within(bar).getByText("Remove the 2 selected servers?")).toBeInTheDocument();
      expect(posted(fetchMock, "POST")).toEqual([]);
      await user.click(within(bar).getByRole("button", { name: "Remove 2 servers" }));
      expect(await within(bar).findByRole("status")).toHaveTextContent(/^1 removed, 1 refused: insufficient rights \(db-2\)/);
      expect(posted(fetchMock, "POST")).toEqual(["/api/servers/s1/revoke"]);
    });

    it("updates the agents that are behind", async () => {
      const { fetchMock, user, bar } = await checkAll([web1, sw, current], {
        "POST /api/servers/s1/commands": { status: 201, body: {} },
      });
      await user.click(screen.getByRole("menuitem", { name: "Update agents to 0.2.0…" }));
      await user.click(within(bar).getByRole("button", { name: "Update 3 servers" }));
      expect(await within(bar).findByRole("status")).toHaveTextContent(/^1 queued for update, 2 already up to date or without an agent/);
      expect(posted(fetchMock, "POST")).toEqual(["/api/servers/s1/commands"]);
    });

    it("turns offline alerts off where they are on", async () => {
      const { fetchMock, user, bar } = await checkAll([web1, current], {
        "PUT /api/servers/s1/offline-alerts": { status: 200, body: { enabled: false } },
      });
      await user.click(screen.getByRole("menuitem", { name: "Turn off offline alerts" }));
      expect(await within(bar).findByRole("status")).toHaveTextContent(/^1 changed, 1 already that way/);
      expect(posted(fetchMock, "PUT")).toEqual(["/api/servers/s1/offline-alerts"]);
    });

    it("keeps a maintenance window to one site", async () => {
      const { user, bar } = await checkAll([web1, other], {});
      await user.click(screen.getByRole("menuitem", { name: "Maintenance window…" }));
      expect(await within(bar).findByRole("status")).toHaveTextContent(/^A maintenance window covers servers of one site\./);
    });
  });

  it("offers enrollment to administrators, with an empty state", async () => {
    stubFetch(reply([]));
    const { unmount } = render(
      <As user={customerAdmin}>
        <FleetOverview />
      </As>,
    );
    expect(await screen.findByText("No servers yet")).toBeInTheDocument();
    // Servers and devices: one "+ Add" menu.
    await userEvent.click(screen.getAllByRole("button", { name: "Add servers or a device" })[0]!);
    expect(screen.getByRole("menuitem", { name: "Add servers" })).toHaveAttribute("href", expect.stringMatching(/^\/settings\/add-servers\/?$/));
    expect(screen.getByRole("menuitem", { name: "Add a device" })).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    unmount();

    render(
      <As user={viewer}>
        <FleetOverview />
      </As>,
    );
    expect(await screen.findByText("No servers yet")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Add servers" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add servers or a device" })).not.toBeInTheDocument();
  });

  it("explains a 403", async () => {
    stubFetch({ [SERVERS]: { status: 403, body: { error: "forbidden" } } });
    render(<FleetOverview />);
    expect(await screen.findByRole("alert")).toHaveTextContent("You do not have access");
  });

  it("refreshes periodically and keeps the last data when a refresh fails", async () => {
    const fetchMock = stubFetch({
      [SERVERS]: [
        { status: 200, body: { servers: [down(web1)], next_cursor: null } },
        { status: 200, body: { servers: [down(web1), db1], next_cursor: null } },
        { status: 502, body: { error: "bad gateway" } },
      ],
    });
    render(<FleetOverview />);
    expect(await screen.findByRole("link", { name: "web-1" })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "db-1" })).not.toBeInTheDocument();

    await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
    expect(await screen.findByRole("link", { name: "db-1" })).toBeInTheDocument();

    await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
    // The bulk bar's live region is a status too, empty until an action runs.
    await vi.waitFor(() =>
      expect(screen.getAllByRole("status").map((s) => s.textContent)).toContainEqual(expect.stringMatching(/Refresh failed.*last data received/)),
    );
    expect(screen.getByRole("table")).toBeInTheDocument();
    expect(fetchMock.mock.calls.filter(([url]) => url === "/api/servers")).toHaveLength(3);
  });
});
