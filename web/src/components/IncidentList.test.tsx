import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { NO_FILTERS } from "@/lib/incidents";
import { As, me, oneSite, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { SERVER_ID, SITE_ID, incident } from "@/test/incidents";
import { setUrl } from "@/test/navigation";

import { REFRESH_MS } from "./FleetOverview";
import { IncidentList, IncidentsView, PAGE_SIZE } from "./IncidentList";

vi.mock("next/navigation", () => import("@/test/navigation"));

const NOW = new Date(2026, 9, 19, 14, 0);
const ACME = "0b8f3c4e-1a2b-4c3d-8e9f-000000000001";
const OTHER_SITE = "5a1e0c2d-0000-4000-8000-000000000003";

const options = {
  "GET /api/sites": {
    status: 200,
    body: {
      sites: [
        { id: SITE_ID, name: "paris", server_count: 1, relay_count: 0, customer_id: ACME, customer_name: "Acme Hosting" },
        { id: OTHER_SITE, name: "berlin", server_count: 1, relay_count: 0, customer_id: "c2", customer_name: "Northwind" },
      ],
    },
  },
  "GET /api/servers": {
    status: 200,
    body: { servers: [{ id: SERVER_ID, hostname: "web-1", site_id: SITE_ID, customer_id: ACME }], next_cursor: null },
  },
};

const open = incident({ opened_at: new Date(2026, 9, 19, 9, 40).toISOString() });
const resolved = incident({
  id: "2d6a9a3e-5b7c-4d8e-9f01-23456789abcd",
  hostname: "db-1",
  server_id: "7f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a02",
  site_id: OTHER_SITE,
  site_name: "berlin",
  metric: "monitorflow_memory_used_bytes",
  instance: "",
  severity: "warning",
  state: "resolved",
  opened_at: new Date(2026, 9, 18, 23, 10).toISOString(),
  resolved_at: new Date(2026, 9, 19, 1, 42).toISOString(),
  last_value: 1_610_612_736,
  peak_value: 2_147_483_648,
});

/** The incident rows shown, in order, across the sections. */
async function rows(name = /^Select .+ on /): Promise<HTMLElement[]> {
  const boxes = await screen.findAllByRole("checkbox", { name });
  return boxes.map((box) => box.closest("li")!);
}
const section = (name: string) => screen.findByRole("region", { name });

describe("IncidentList", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(NOW);
    setUrl("/incidents/");
  });
  afterEach(() => vi.useRealTimers());

  it("lists incidents with readable metrics, values and durations", async () => {
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [open, resolved], next_cursor: null } },
    });
    render(<IncidentList filters={NO_FILTERS} />);
    const shown = await rows();
    expect(shown).toHaveLength(2);
    // Open ones by severity, then the resolved, each in its box.
    expect(await section("Critical")).toContainElement(shown[0]!);
    expect(await section("Resolved")).toContainElement(shown[1]!);
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("Incidents 2");
    expect(shown[0]).toHaveTextContent(
      /^Disk used \/varweb-1 · paris · Acme Hosting96\.2% \(peak 97\.1%\)4 hOpened 09:40 today, open for 4 h 20 min$/,
    );
    expect(within(shown[0]!).getByRole("img", { name: "Critical" })).toBeInTheDocument();
    expect(shown[1]).toHaveTextContent(
      /^Memory useddb-1 · berlin · Northwind1\.5 GiB \(peak 2 GiB\)01:42Opened Yesterday 23:10, resolved 01:42, after 2 h 32 min$/,
    );
    expect(within(shown[1]!).getByRole("img", { name: "was Warning" })).toBeInTheDocument();
    expect(within(shown[0]!).getByRole("link", { name: "web-1" })).toHaveAttribute(
      "href",
      expect.stringMatching(new RegExp(`^/servers/view/?\\?id=${SERVER_ID}$`)),
    );
    // On its sensor's page (ADR-0227).
    expect(within(shown[0]!).getByRole("link", { name: "Disk used /var" })).toHaveAttribute(
      "href",
      expect.stringMatching(new RegExp(`^/servers/sensor/?\\?id=${SERVER_ID}&sensor=disk_used_ratio&instance=%2Fvar&incident=${open.id}$`)),
    );
    expect(screen.queryByRole("button", { name: "Load more" })).not.toBeInTheDocument();
  });

  it("says an incident is in maintenance, or silenced, until when", async () => {
    const until = new Date(2026, 9, 19, 16, 0).toISOString();
    const quiet = incident({ silenced_until: until, in_maintenance: true });
    const hushed = incident({ id: "3e7b0b4f-0000-4000-8000-000000000009", silenced_until: until, in_maintenance: false });
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [quiet, hushed], next_cursor: null } },
    });
    render(<IncidentList filters={NO_FILTERS} />);
    const shown = await rows();
    expect(shown[0]).toHaveTextContent(/In maintenance\s*until 16:00 today/);
    expect(shown[1]).toHaveTextContent(/Silenced\s*until 16:00 today/);
  });

  it("names no site while there is only one", async () => {
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [open], next_cursor: null } },
    });
    render(
      <As user={oneSite(viewer)}>
        <IncidentList filters={NO_FILTERS} />
      </As>,
    );
    const shown = await rows();
    expect(shown[0]).toHaveTextContent(/^Disk used \/varweb-1\s*96\.2%/);
    expect(screen.queryByRole("combobox", { name: "Site" })).toBeNull();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [open, resolved], next_cursor: null } },
    });
    render(<IncidentList filters={NO_FILTERS} />);
    const shown = await rows(/^Sélectionner .+ sur /);
    expect(await section("Critiques")).toContainElement(shown[0]!);
    expect(await section("Résolus")).toContainElement(shown[1]!);
    expect(shown[0]).toHaveTextContent(/96,2 % \(pic 97,1 %\)4 hOuvert aujourd’hui 09:40, depuis 4 h 20 min$/);
    expect(within(shown[1]!).getByRole("img", { name: "était Avertissement" })).toBeInTheDocument();
    expect(shown[1]).toHaveTextContent(/résolu 01:42, au bout de 2 h 32 min$/);
    expect(screen.getByRole("searchbox", { name: "Rechercher un incident" })).toHaveAttribute("placeholder", "Rechercher un serveur, une alerte…");
  });

  it("loads 50 more and keeps every loaded incident on refresh", async () => {
    const page = (n: number) => Array.from({ length: n }, (_, i) => incident({ id: `00000000-0000-4000-8000-${String(i).padStart(12, "0")}` }));
    const fetchMock = stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: page(PAGE_SIZE), next_cursor: "c1" } },
      [`GET /api/incidents?state=open&limit=${2 * PAGE_SIZE}`]: { status: 200, body: { incidents: page(PAGE_SIZE + 10), next_cursor: null } },
    });
    render(<IncidentList filters={NO_FILTERS} />);
    // Fifty of one kind: one line for them all, closed.
    const group = await screen.findByRole("button", { name: `Disk used ${PAGE_SIZE}` });
    expect(group).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(`Incidents ${PAGE_SIZE}+`);
    await userEvent.click(screen.getByRole("button", { name: "Load more" }));
    expect(await screen.findByRole("button", { name: `Disk used ${PAGE_SIZE + 10}` })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Load more" })).not.toBeInTheDocument();

    await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
    expect(fetchMock.mock.calls.filter(([url]) => url === `/api/incidents?state=open&limit=${2 * PAGE_SIZE}`).length).toBeGreaterThan(1);
    expect(screen.getByRole("button", { name: `Disk used ${PAGE_SIZE + 10}` })).toBeInTheDocument();
  });

  it("passes filters to the API and writes changes to the URL", async () => {
    setUrl(`/incidents/?server=${SERVER_ID}`);
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&server_id=${SERVER_ID}&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [], next_cursor: null } },
    });
    const filters = { ...NO_FILTERS, state: "open", serverId: SERVER_ID } as const;
    render(<IncidentList filters={filters} />);
    expect(await screen.findByText("No incidents match these filters.")).toBeInTheDocument();
    expect(await screen.findByRole("option", { name: "Server: web-1" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Server" })).toHaveValue(SERVER_ID);

    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Severity" }), "critical");
    expect(window.location.search).toBe(`?server=${SERVER_ID}&severity=critical`);
    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Site" }), "Site: berlin");
    expect(window.location.search).toBe(`?severity=critical&site=${OTHER_SITE}`);
    await userEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(window.location.search).toBe("");
  });

  it("lists what one notification sent together, and the way back to all", async () => {
    const GROUP = "9a3e2c1b-7d4f-4e6a-8b5c-1d2e3f4a5b6c";
    setUrl(`/incidents/?group=${GROUP}`);
    stubFetch({
      ...options,
      [`GET /api/incidents?group=${GROUP}&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [open, resolved], next_cursor: null } },
    });
    render(<IncidentList filters={{ ...NO_FILTERS, state: "all", groupId: GROUP }} />);
    expect(await rows()).toHaveLength(2);
    expect(screen.getByText(/Sent together in one notification/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Show all incidents" })).toHaveAttribute("href", expect.stringMatching(/^\/incidents\/?$/));
  });

  it("acknowledges one incident without a note, or all of a notification's at once", async () => {
    const GROUP = "9a3e2c1b-7d4f-4e6a-8b5c-1d2e3f4a5b6c";
    setUrl(`/incidents/?group=${GROUP}`);
    const mine = incident({ can_acknowledge: true });
    const other = incident({ id: "3d6a9a3e-5b7c-4d8e-9f01-23456789abcd", hostname: "web-2", can_acknowledge: true });
    const done = incident({
      id: "4d6a9a3e-5b7c-4d8e-9f01-23456789abcd",
      hostname: "web-3",
      acknowledged_by: "bob",
      acknowledged_at: new Date(2026, 9, 19, 13, 50).toISOString(),
      acknowledged_note: "swapping the disk",
    });
    const fetchMock = stubFetch({
      ...options,
      [`GET /api/incidents?group=${GROUP}&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [mine, other, done], next_cursor: null } },
      "POST /api/incidents/acknowledge": { status: 200, body: { acknowledged: [] } },
    });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(<IncidentList filters={{ ...NO_FILTERS, state: "all", groupId: GROUP }} />);
    expect(await rows()).toHaveLength(3);
    expect(screen.getByText(/Acknowledged by bob 13:50: swapping the disk/)).toBeInTheDocument();
    // No button per row: the checkbox and the bulk bar acknowledge (ADR-0177).
    expect(screen.queryByRole("button", { name: "Acknowledge web-2" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("checkbox", { name: "Select Disk used /var on web-2" }));
    // The note is optional: Enter acknowledges at once.
    await user.click(screen.getByRole("button", { name: "Acknowledge the selected incident" }));
    await user.keyboard("{Enter}");
    await user.click(screen.getByRole("button", { name: "Acknowledge all 2" }));
    // Escape closes the note without acknowledging; the button gets focus back.
    await user.keyboard("{Escape}");
    expect(screen.getByRole("button", { name: "Acknowledge all 2" })).toHaveFocus();
    await user.click(screen.getByRole("button", { name: "Acknowledge all 2" }));
    await user.type(screen.getByRole("textbox", { name: "What are you doing about it? (optional)" }), "restarting{Enter}");
    const bodies = fetchMock.mock.calls
      .filter(([url]) => url === "/api/incidents/acknowledge")
      .map(([, init]) => JSON.parse(String(init?.body)));
    expect(bodies).toEqual([
      { incident_ids: [other.id], note: "" },
      { incident_ids: [mine.id, other.id], note: "restarting" },
    ]);
  });

  it("acts on the checked incidents, each on its own, and says how it went", async () => {
    const a = incident({ id: "1a6a9a3e-5b7c-4d8e-9f01-23456789abcd", hostname: "web-a", can_acknowledge: true });
    const b = incident({ id: "1b6a9a3e-5b7c-4d8e-9f01-23456789abcd", hostname: "web-b", can_acknowledge: true });
    // Read-only for this user: refused without a request.
    const c = incident({ id: "1c6a9a3e-5b7c-4d8e-9f01-23456789abcd", hostname: "web-c", can_acknowledge: false });
    const d = incident({
      id: "1d6a9a3e-5b7c-4d8e-9f01-23456789abcd",
      hostname: "web-d",
      acknowledged_by: "bob",
      acknowledged_at: new Date(2026, 9, 19, 13, 50).toISOString(),
    });
    const fetchMock = stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [a, b, c, d], next_cursor: null } },
      "POST /api/incidents/acknowledge": [
        { status: 200, body: { acknowledged: [a.id] } },
        { status: 500, body: { error: "internal error", code: "internal" } },
      ],
    });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(<IncidentList filters={NO_FILTERS} />);
    expect(await rows()).toHaveLength(4);
    const bar = screen.getByRole("region", { name: "Bulk actions" });
    expect(within(bar).queryByRole("button")).not.toBeInTheDocument();

    await user.click(screen.getByRole("checkbox", { name: "Select Disk used /var on web-a" }));
    expect(within(bar).getByText("1 selected")).toBeInTheDocument();
    await user.click(screen.getByRole("checkbox", { name: "Select the critical incidents" }));
    expect(within(bar).getByText("4 selected")).toBeInTheDocument();

    await user.click(within(bar).getByRole("button", { name: "Acknowledge the 4 selected incidents" }));
    await user.type(within(bar).getByRole("textbox", { name: "What are you doing about it? (optional)" }), "on it{Enter}");
    expect(await within(bar).findByRole("status")).toHaveTextContent(
      /^1 acknowledged, 1 already acknowledged or resolved, 1 refused: insufficient rights \(Disk used \/var on web-c\), 1 failed: The server could not handle the request\. Try again later\. \(Disk used \/var on web-b\)/,
    );
    const bodies = fetchMock.mock.calls
      .filter(([url]) => url === "/api/incidents/acknowledge")
      .map(([, init]) => JSON.parse(String(init?.body)));
    expect(bodies).toEqual([
      { incident_ids: [a.id], note: "on it" },
      { incident_ids: [b.id], note: "on it" },
    ]);
    // What did not go through stays checked, to try again.
    expect(within(bar).getByText("2 selected")).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "Select Disk used /var on web-b" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Select Disk used /var on web-a" })).not.toBeChecked();
    await user.click(within(bar).getByRole("button", { name: "Deselect" }));
    expect(screen.getByRole("checkbox", { name: "Select the critical incidents" })).not.toBeChecked();
    await user.click(within(bar).getByRole("button", { name: "Hide" }));
    expect(within(bar).getByRole("status")).toBeEmptyDOMElement();
  });

  it("silences the servers of the checked incidents, once per server", async () => {
    const RELAY = "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a09";
    const a = incident({ id: "2a6a9a3e-5b7c-4d8e-9f01-23456789abcd" });
    const b = incident({ id: "2b6a9a3e-5b7c-4d8e-9f01-23456789abcd", metric: "monitorflow_memory_used_bytes", instance: "" });
    const relayDown = incident({ id: "2c6a9a3e-5b7c-4d8e-9f01-23456789abcd", server_id: null, relay_id: RELAY, hostname: "relay-1", metric: "offline", instance: "" });
    const over = incident({ id: "2d6a9a3e-5b7c-4d8e-9f01-23456789abcd", state: "resolved", resolved_at: NOW.toISOString() });
    const berlin = incident({ id: "2e6a9a3e-5b7c-4d8e-9f01-23456789abcd", hostname: "db-1", server_id: "7f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a02", site_id: OTHER_SITE, site_name: "berlin" });
    const fetchMock = stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [a, b, relayDown, over, berlin], next_cursor: null } },
      "POST /api/silences": { status: 201, body: {} },
    });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    // An operator of paris only: berlin's server is refused without a request.
    render(
      <As user={me({ role: "operator", customer_id: null, site_id: SITE_ID })}>
        <IncidentList filters={NO_FILTERS} />
      </As>,
    );
    expect(await rows()).toHaveLength(5);
    await user.click(screen.getByRole("checkbox", { name: "Select the critical incidents" }));
    await user.click(screen.getByRole("checkbox", { name: "Select the resolved incidents" }));
    const bar = screen.getByRole("region", { name: "Bulk actions" });
    await user.click(within(bar).getByRole("button", { name: "More actions for the 5 selected incidents" }));
    await user.click(screen.getByRole("menuitem", { name: "Silence their servers: 1 hour" }));
    expect(await within(bar).findByRole("status")).toHaveTextContent(
      /^3 silenced, 1 already resolved, 1 refused: insufficient rights \(Disk used \/var on db-1\)/,
    );
    const bodies = fetchMock.mock.calls
      .filter(([url]) => url === "/api/silences")
      .map(([, init]) => JSON.parse(String(init?.body)));
    expect(bodies).toEqual([
      { scope: "server", target_id: SERVER_ID, ends_at: expect.any(String), reason: "Planned maintenance" },
      { scope: "relay", target_id: RELAY, ends_at: expect.any(String), reason: "Planned maintenance" },
    ]);
    // An hour from now; the fake clock moves on a little while the test clicks.
    expect(Date.parse(bodies[0].ends_at) - NOW.getTime()).toBeGreaterThanOrEqual(3_600_000);
    expect(Date.parse(bodies[0].ends_at) - NOW.getTime()).toBeLessThan(3_660_000);
  });

  it("pauses the sensors of the checked incidents with a reason, once per check", async () => {
    const a = incident({ id: "3a6a9a3e-5b7c-4d8e-9f01-23456789abcd", can_acknowledge: true });
    const b = incident({ id: "3b6a9a3e-5b7c-4d8e-9f01-23456789abcd", instance: "/", can_acknowledge: true });
    const down = incident({ id: "3c6a9a3e-5b7c-4d8e-9f01-23456789abcd", metric: "offline", instance: "", can_acknowledge: true });
    const disk = { origin: "default", entry_id: null, kind: "disk", name: "disk", instance: "", interval_ms: 60_000, timeout_ms: null, params: {} };
    const fetchMock = stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [a, b, down], next_cursor: null } },
      [`GET /api/servers/${SERVER_ID}/sensors`]: { status: 200, body: { server_id: SERVER_ID, sensors: [disk] } },
      "POST /api/silences": { status: 201, body: {} },
    });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(
      <As user={me({ role: "operator", customer_id: null, site_id: SITE_ID })}>
        <IncidentList filters={NO_FILTERS} />
      </As>,
    );
    expect(await rows()).toHaveLength(3);
    await user.click(screen.getByRole("checkbox", { name: "Select the critical incidents" }));
    const bar = screen.getByRole("region", { name: "Bulk actions" });
    // Acknowledge first, then Pause, then the rest.
    expect(within(bar).getAllByRole("button").map((b) => b.textContent)).toEqual(["Acknowledge", "Pause", "⋯", "Deselect"]);
    await user.click(within(bar).getByRole("button", { name: "Pause the sensors of the 3 selected incidents" }));
    await user.type(within(bar).getByRole("textbox", { name: "Why" }), "resizing the volume");
    await user.selectOptions(within(bar).getByRole("combobox", { name: "For" }), "Until tomorrow, 8:00");
    await user.click(within(bar).getByRole("button", { name: "Pause" }));
    expect(await within(bar).findByRole("status")).toHaveTextContent(/^2 paused, 1 without a sensor to pause \(offline or resolved\)/);
    const bodies = fetchMock.mock.calls
      .filter(([url]) => url === "/api/silences")
      .map(([, init]) => JSON.parse(String(init?.body)));
    // Both disks are one check of one server: one silence.
    expect(bodies).toEqual([
      {
        scope: "server",
        target_id: SERVER_ID,
        reason: "resizing the volume",
        ends_at: new Date(2026, 9, 20, 8).toISOString(),
        checks: [{ name: "disk", instance: "" }],
      },
    ]);
    expect(fetchMock.mock.calls.filter(([url]) => url === `/api/servers/${SERVER_ID}/sensors`)).toHaveLength(1);
  });

  it("silences for a custom period", async () => {
    const fetchMock = stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [open], next_cursor: null } },
      "POST /api/silences": { status: 403, body: { error: "forbidden", code: "forbidden" } },
    });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(
      <As user={me({ role: "operator", customer_id: null, site_id: null })}>
        <IncidentList filters={NO_FILTERS} />
      </As>,
    );
    await user.click(await screen.findByRole("checkbox", { name: "Select Disk used /var on web-1" }));
    await user.click(screen.getByRole("button", { name: "More actions for the selected incident" }));
    await user.click(screen.getByRole("menuitem", { name: "Silence their servers: Custom…" }));
    const reason = screen.getByRole("textbox", { name: "Why" });
    await user.clear(reason);
    await user.type(reason, "disk swap");
    await user.type(screen.getByLabelText(/^Until/), "2026-10-19T18:00");
    await user.click(screen.getByRole("button", { name: "Silence their servers" }));
    // The API has the last word on rights.
    expect(await screen.findByRole("status")).toHaveTextContent(/^1 refused: insufficient rights \(Disk used \/var on web-1\)/);
    const [body] = fetchMock.mock.calls.filter(([url]) => url === "/api/silences").map(([, init]) => JSON.parse(String(init?.body)));
    expect(body).toMatchObject({ scope: "server", target_id: SERVER_ID, reason: "disk swap", ends_at: new Date(2026, 9, 19, 18).toISOString() });
  });

  it("keeps the scope's customer only", async () => {
    setUrl(`/incidents/?customer=${ACME}`);
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [open, resolved], next_cursor: null } },
    });
    render(<IncidentList filters={NO_FILTERS} />);
    await vi.waitFor(async () => expect(await rows()).toHaveLength(1));
    expect(screen.getByRole("link", { name: "web-1" })).toHaveAttribute("href", expect.stringContaining(`customer=${ACME}`));
  });

  it("gathers a long section's incidents of one kind under one line", async () => {
    const disk = (n: number) => incident({ id: `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`, severity: "warning", hostname: `web-${n}` });
    const memory = (n: number) =>
      incident({ id: `00000000-0000-4000-9000-${String(n).padStart(12, "0")}`, severity: "warning", hostname: `db-${n}`, metric: "monitorflow_memory_used_bytes", instance: "" });
    const many = [...Array.from({ length: 9 }, (_, i) => disk(i)), memory(1), memory(2), open];
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: many, next_cursor: null } },
    });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(<IncidentList filters={NO_FILTERS} />);
    const warnings = await section("Warnings");
    // Two of a kind stay rows; nine make a group, closed at first.
    const group = within(warnings).getByRole("button", { name: "Disk used 9" });
    expect(within(warnings).getAllByRole("checkbox", { name: /^Select .+ on / })).toHaveLength(2);
    await user.click(group);
    expect(group).toHaveAttribute("aria-expanded", "true");
    expect(within(warnings).getAllByRole("checkbox", { name: /^Select .+ on / })).toHaveLength(7);
    await user.click(within(warnings).getByRole("button", { name: "+ 4 others" }));
    expect(within(warnings).getAllByRole("checkbox", { name: /^Select .+ on / })).toHaveLength(11);
    await user.click(within(warnings).getByRole("checkbox", { name: "Select the 9 incidents Disk used" }));
    expect(within(screen.getByRole("region", { name: "Bulk actions" })).getByText("9 selected")).toBeInTheDocument();
    expect(within(warnings).getByRole("checkbox", { name: "Select the warnings" })).toBePartiallyChecked();
  });

  it("searches the loaded incidents by title, server or place", async () => {
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [open, resolved], next_cursor: null } },
    });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(<IncidentList filters={NO_FILTERS} />);
    expect(await rows()).toHaveLength(2);
    await user.type(screen.getByRole("searchbox", { name: "Search incidents" }), "BERLIN");
    expect(await rows()).toHaveLength(1);
    expect(screen.queryByRole("region", { name: "Critical" })).not.toBeInTheDocument();
    await user.type(screen.getByRole("searchbox", { name: "Search incidents" }), "x");
    expect(screen.getByText("No loaded incident matches “BERLINx”.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear the search" }));
    expect(await rows()).toHaveLength(2);
  });

  it("says when there are no incidents at all", async () => {
    stubFetch({ ...options, [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [], next_cursor: null } } });
    render(<IncidentList filters={NO_FILTERS} />);
    expect(await screen.findByText(/No incidents\. No threshold has fired/)).toBeInTheDocument();
  });

  it("shows errors and keeps the last list when a refresh fails", async () => {
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&limit=${PAGE_SIZE}`]: [
        { status: 500, body: { error: "internal error" } },
        { status: 200, body: { incidents: [open], next_cursor: null } },
        { status: 502, body: { error: "bad gateway" } },
      ],
    });
    render(<IncidentList filters={NO_FILTERS} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("could not handle the request");
    await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
    expect(await rows()).toHaveLength(1);
    await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
    expect((await screen.findByText(/Refresh failed/)).closest("[role=status]")).toHaveTextContent(/Showing the last data received/);
    expect(await rows()).toHaveLength(1);
  });
});

describe("IncidentsView", () => {
  it("reads filters from the query string", async () => {
    setUrl("/incidents/?state=resolved&severity=warning&bogus=1");
    stubFetch({
      ...options,
      [`GET /api/incidents?state=resolved&severity=warning&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [resolved], next_cursor: null } },
    });
    render(<IncidentsView />);
    expect(await section("Resolved")).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "History" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("combobox", { name: "Severity" })).toHaveValue("warning");
  });

  it("shows open incidents by default and past ones under History", async () => {
    setUrl("/incidents/?severity=warning");
    stubFetch({
      ...options,
      [`GET /api/incidents?state=open&severity=warning&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [open], next_cursor: null } },
      [`GET /api/incidents?state=resolved&severity=warning&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [], next_cursor: null } },
      [`GET /api/incidents?state=resolved&limit=${PAGE_SIZE}`]: { status: 200, body: { incidents: [resolved], next_cursor: null } },
    });
    const user = userEvent.setup();
    render(<IncidentsView />);
    expect(await screen.findByRole("tab", { name: "Open" })).toHaveAttribute("aria-selected", "true");
    expect(await section("Critical")).toBeInTheDocument();
    screen.getByRole("tab", { name: "Open" }).focus();
    await user.keyboard("{ArrowRight}");
    expect(window.location.search).toBe("?severity=warning&state=resolved");
    // Clearing the filters keeps the tab.
    expect(await screen.findByText("No incidents match these filters.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(window.location.search).toBe("?state=resolved");
    expect(await screen.findByText("Memory used")).toBeInTheDocument();
  });
});
