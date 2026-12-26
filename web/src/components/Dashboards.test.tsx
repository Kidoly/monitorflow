import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { Dashboard, DashboardData, Panel, PanelData, Server } from "@/lib/api";
import { readyMades } from "@/lib/dashboards";
import { NO_SCOPE } from "@/lib/scope";
import { As, customerAdmin, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { router, setUrl } from "@/test/navigation";

import { sentBodies } from "./sentBodies";
import { DashboardPanel, emptyReason, fittedNameSize, seriesLabel, stateTone, thresholdHint } from "./DashboardPanel";
import { DashboardNew, DashboardView, DashboardsPage } from "./Dashboards";
import { PanelForm } from "./PanelForm";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ID = "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a02";
const viewer = me({ role: "viewer", customer_id: "c1", site_id: null });

const chart: Panel = {
  id: "c",
  title: "CPU of the web servers",
  kind: "chart",
  width: 2,
  servers: { kind: "all" },
  metric: "monitorflow_cpu_usage_ratio",
  instance: "total",
  combine: "each",
};

const WINDOW = { start: 1_800_000_000, end: 1_800_003_600, step: 30, at: 1_800_003_600 };

function data(panels: PanelData[]): DashboardData {
  return { ...WINDOW, now: WINDOW.at, panels };
}

function dashboard(overrides: Partial<Dashboard> = {}): Dashboard {
  return {
    id: ID,
    name: "Web",
    shared_with: { kind: "customer", id: "c1", name: "acme" },
    panels: 1,
    updated_at: "2026-11-01T10:00:00Z",
    updated_by_username: "alice",
    can_edit: true,
    can_link: false,
    spec: { version: 1, range: "6h", panels: [chart] },
    revision: 3,
    ...overrides,
  };
}

function server(id: string, hostname: string, siteId = "site-1"): Server {
  return {
    id,
    peer_id: hostname,
    hostname,
    site_id: siteId,
    site_name: siteId === "site-1" ? "paris" : "lyon",
    customer_id: "c1",
    customer_name: "acme",
    relay_id: null,
    os_family: "debian",
    os_version: "12",
    agent_version: "0.2.0",
    created_at: "2026-10-01T00:00:00Z",
    revoked_at: null,
    status: "online",
    connected_at: null,
    last_heartbeat: null,
    via_relay: null,
    open_incidents: 0,
    cert_not_after: null,
  };
}

const bodyOf = (fetchMock: ReturnType<typeof stubFetch>, key: string) => sentBodies(fetchMock, key).at(-1);

beforeEach(() => router.push.mockClear());
afterEach(() => vi.unstubAllGlobals());

describe("DashboardPanel", () => {
  const render1 = (panel: Panel, panelData: PanelData) =>
    render(<DashboardPanel panel={panel} data={panelData} window={WINDOW} scope={NO_SCOPE} />);

  it("draws a chart of each server with values in the metric's unit", () => {
    render1(chart, {
      id: "c",
      servers: 2,
      unavailable: 0,
      kind: "chart",
      series: [
        { label: "web-1", server_id: "s1", points: [[1_800_000_000, 0.5]] },
        { label: "web-2", server_id: "s2", points: [[1_800_000_000, 0.25]] },
      ],
    });
    expect(screen.getByRole("figure", { name: "CPU of the web servers" })).toBeInTheDocument();
    expect(screen.getByText("2 servers")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "web-1" })).toBeInTheDocument();
  });

  it("shows a figure, a top list and alerts with links", () => {
    const { unmount } = render1(
      { ...chart, kind: "figure", combine: "count", title: "Servers" },
      { id: "c", servers: 12, unavailable: 0, kind: "figure", value: 11 },
    );
    expect(screen.getByText("11")).toBeInTheDocument();
    // A count says of how many, shortly: not "Now, of 12 servers".
    expect(screen.getByText("of 12")).toBeInTheDocument();
    expect(screen.queryByText(/12 servers/)).toBeNull();
    unmount();

    // An average says nothing under it: it would repeat on every card of a row.
    const average = render1(
      { ...chart, kind: "figure", combine: "avg", title: "CPU" },
      { id: "c", servers: 12, unavailable: 0, kind: "figure", value: 0.5 },
    );
    expect(screen.queryByText(/12/)).toBeNull();
    average.unmount();

    const top = render1(
      { ...chart, kind: "top", metric: "monitorflow_disk_used_ratio", instance: undefined, order: "highest", count: 5, title: "Fullest disks" },
      { id: "c", servers: 3, unavailable: 0, kind: "top", rows: [{ server_id: "s1", hostname: "db-1", instance: "/var", value: 0.931 }] },
    );
    expect(screen.getByRole("link", { name: "db-1" })).toHaveAttribute(
      "href",
      "/servers/sensor?id=s1&sensor=disk_used_ratio&instance=%2Fvar",
    );
    expect(screen.getByText("93.1%")).toBeInTheDocument();
    expect(screen.getByText("/var")).toBeInTheDocument();
    top.unmount();

    // A panel watching one instance does not repeat it on every row.
    const total = render1(
      { ...chart, kind: "top", order: "highest", count: 5, title: "Busiest servers now" },
      { id: "c", servers: 3, unavailable: 0, kind: "top", rows: [{ server_id: "s1", hostname: "db-1", instance: "total", value: 0.5 }] },
    );
    expect(screen.getByRole("listitem")).toHaveTextContent(/^db-150/);
    total.unmount();

    render1(
      { id: "a", title: "Open alerts", kind: "alerts", width: 3, servers: { kind: "all" }, count: 10 },
      {
        id: "a",
        servers: 3,
        unavailable: 0,
        kind: "alerts",
        alerts: [
          {
            id: "i1",
            server_id: "s1",
            hostname: "db-1",
            metric: "monitorflow_disk_used_ratio",
            instance: "/var",
            severity: "critical",
            opened_at: new Date(WINDOW.at * 1000 - 600_000).toISOString(),
          },
        ],
        unreachable: [
          {
            server_id: "s2",
            hostname: "web-1",
            because: { kind: "device", server_id: "d1", relay_id: null, name: "sw-core", site_id: "x", check: null },
            incident_id: "i9",
            since: new Date(WINDOW.at * 1000 - 300_000).toISOString(),
          },
        ],
      },
    );
    // Behind a parent that is down, with no incident of its own (ADR-0152).
    expect(screen.getByText("Unreachable")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "web-1" })).toHaveAttribute("href", "/servers/view?id=s2");
    expect(screen.getByText("sw-core is down")).toBeInTheDocument();
    expect(screen.getByText("Critical")).toBeInTheDocument();
    // A sensor's alert is on the sensor's page (ADR-0227).
    expect(screen.getByRole("link", { name: "Disk used /var" })).toHaveAttribute("href", "/servers/sensor?id=s1&sensor=disk_used_ratio&instance=%2Fvar&incident=i1");
    expect(screen.getByRole("link", { name: "db-1" })).toHaveAttribute("href", "/servers/view?id=s1");
    expect(screen.getByRole("link", { name: "View the alert on db-1" })).toHaveAttribute("href", "/servers/sensor?id=s1&sensor=disk_used_ratio&instance=%2Fvar&incident=i1");
    expect(screen.getByRole("link", { name: "All alerts" })).toHaveAttribute("href", expect.stringMatching(/^\/incidents/));
    expect(screen.getByRole("columnheader", { name: "Severity" })).toBeInTheDocument();
    // Open for ten minutes, in its largest unit.
    expect(screen.getByText("10 min")).toBeInTheDocument();
    // In a narrow card, the server reads under the alert.
    expect(screen.getByText("on db-1")).toBeInTheDocument();
  });

  it("draws a gauge and bars coloured by their thresholds", () => {
    const thresholds = { warning: 0.8, critical: 0.9 };
    const { unmount } = render1(
      { ...chart, kind: "gauge", combine: "max", title: "Busiest CPU", thresholds },
      { id: "c", servers: 4, unavailable: 0, kind: "figure", value: 0.85 },
    );
    expect(screen.getByRole("img", { name: "Busiest CPU: 85%" })).toBeInTheDocument();
    expect(screen.getByTestId("gauge-value")).toHaveAttribute("stroke", "var(--threshold-warn)");
    unmount();

    render1(
      { ...chart, kind: "bars", metric: "monitorflow_disk_used_ratio", instance: undefined, order: "highest", count: 5, title: "Fullest disks", thresholds },
      {
        id: "c",
        servers: 3,
        unavailable: 0,
        kind: "top",
        rows: [
          { server_id: "s1", hostname: "db-1", instance: "/var", value: 0.95 },
          { server_id: "s2", hostname: "db-2", instance: "/", value: 0.5 },
        ],
      },
    );
    const bars = screen.getByRole("list", { name: "Fullest disks" });
    expect(within(bars).getByRole("link", { name: "db-1" })).toHaveAttribute("href", "/servers/sensor?id=s1&sensor=disk_used_ratio&instance=%2Fvar");
    const fills = bars.querySelectorAll<HTMLElement>("li > div:last-child > div");
    expect(fills[0]!.style.width).toBe("95%");
    expect(fills[0]!.style.backgroundColor).toBe("var(--threshold-crit)");
    // Within its thresholds: green, as Grafana colours from thresholds.
    expect(fills[1]!.style.backgroundColor).toBe("var(--threshold-ok)");
    // What the colour means, at the right of the title.
    expect(screen.getByText("Orange beyond 80%")).toBeInTheDocument();
  });

  it("says what the bars' colour means, and tints a server's tile by its state", () => {
    const bars: Panel = { ...chart, kind: "bars", metric: "monitorflow_memory_available_ratio", thresholds: { warning: 0.2, critical: 0.1 } };
    expect(thresholdHint(bars)).toBe("Orange below 20%");
    expect(thresholdHint({ ...bars, metric: "monitorflow_disk_used_ratio" })).toBe("Orange beyond 20%");
    expect(thresholdHint({ ...bars, thresholds: undefined })).toBeNull();
    expect(["critical", "warning", "acknowledged", "ok", "offline", "silenced"].map((s) => stateTone(s as never))).toEqual([
      "bad",
      "warn",
      "info",
      "ok",
      "off",
      "neutral",
    ]);
  });

  it("stacks the areas of values that add up, and overlaps percentages", () => {
    const overlap = render1(
      { ...chart, kind: "area" },
      {
        id: "c",
        servers: 2,
        unavailable: 0,
        kind: "chart",
        series: [
          { label: "web-1", server_id: "s1", points: [[1_800_000_000, 0.75]] },
          { label: "web-2", server_id: "s2", points: [[1_800_000_000, 0.75]] },
        ],
      },
    );
    expect(screen.getByText("100%")).toBeInTheDocument();
    expect(screen.queryByText("150%")).toBeNull();
    overlap.unmount();
    const { container } = render1(
      { ...chart, kind: "area", color: 3, metric: "monitorflow_memory_used_bytes", instance: undefined },
      {
        id: "c",
        servers: 2,
        unavailable: 0,
        kind: "chart",
        series: [
          { label: "web-1", server_id: "s1", points: [[1_800_000_000, 768]] },
          { label: "web-2", server_id: "s2", points: [[1_800_000_000, 768]] },
        ],
      },
    );
    expect(container.querySelector("polyline")).toHaveAttribute("stroke", "var(--series-3)");
    // 1.5 KiB stacked: the axis reaches 2 KiB.
    expect(screen.getByText("2 KiB")).toBeInTheDocument();
  });

  it("draws a table with a column per metric, and text without waiting for data", () => {
    const { unmount } = render1(
      {
        id: "t",
        title: "Servers",
        kind: "table",
        width: 3,
        servers: { kind: "all" },
        order: "highest",
        count: 20,
        columns: [{ metric: "monitorflow_cpu_usage_ratio", instance: "total" }, { metric: "monitorflow_disk_used_ratio", instance: "/var" }],
      },
      { id: "t", servers: 2, unavailable: 0, kind: "table", rows: [{ server_id: "s1", hostname: "db-1", values: [0.5, null] }] },
    );
    expect(screen.getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Server", "CPU usage", "Disk used /var"]);
    expect(screen.getByRole("link", { name: "db-1" })).toHaveAttribute("href", "/servers/view?id=s1");
    expect(screen.getAllByRole("cell").map((c) => c.textContent)).toEqual(["50%", "–"]);
    unmount();

    render(
      <DashboardPanel
        panel={{ id: "x", title: "On call", kind: "text", width: 1, servers: { kind: "all" }, text: "Call **Bob**." }}
        data={undefined}
        window={undefined}
        scope={NO_SCOPE}
      />,
    );
    expect(screen.getByText("Bob").tagName).toBe("STRONG");
  });

  it("puts the worst servers of a heatmap first, linked to their page", () => {
    render1(
      { ...chart, kind: "heatmap", count: 5, combine: undefined },
      {
        id: "c",
        servers: 2,
        unavailable: 0,
        kind: "chart",
        series: [
          { label: "web-1", server_id: "s1", points: [[1_800_000_000, 0.2]] },
          { label: "web-2", server_id: "s2", points: [[1_800_000_000, 0.9]] },
        ],
      },
    );
    expect(screen.getAllByRole("rowheader").map((h) => h.textContent)).toEqual(["web-2", "web-1"]);
    expect(screen.getByRole("link", { name: "web-2" })).toHaveAttribute("href", "/servers/view?id=s2");
  });

  it("draws the servers' states as squares and a pie, and their alerts over time", () => {
    const states: Panel = { id: "s", title: "Server states", kind: "states", width: 1, servers: { kind: "all" } };
    const first = render1(states, {
      id: "s",
      servers: 3,
      unavailable: 0,
      kind: "states",
      cells: [
        { server_id: "s2", hostname: "web-1", state: "ok" },
        { server_id: "s1", hostname: "db-1", state: "critical" },
        { server_id: "s3", hostname: "web-2", state: "ok" },
      ],
    });
    // A tile per server, problems first with its name and state, as on the mockup's Servers card.
    expect(screen.getByRole("link", { name: "db-1: Critical" })).toHaveAttribute("href", "/servers/view?id=s1");
    expect(screen.getByRole("link", { name: "db-1: Critical" })).toHaveAttribute("data-tone", "bad");
    expect(screen.getAllByRole("link").map((l) => l.textContent)).toEqual(["db-1Critical", "web-1OK", "web-2OK"]);
    expect(screen.getByText("Problems first · click to open")).toBeInTheDocument();
    first.unmount();

    const pie = render1(
      { ...states, kind: "pie", title: "Servers by state" },
      {
        id: "s",
        servers: 3,
        unavailable: 0,
        kind: "pie",
        slices: [
          { label: "critical", state: "critical", value: 1 },
          { label: "ok", state: "ok", value: 2 },
        ],
      },
    );
    expect(screen.getByRole("img", { name: "Servers by state" })).toHaveTextContent("3");
    expect(screen.getAllByRole("listitem").map((l) => l.textContent)).toEqual(["Critical133%", "OK267%"]);
    pie.unmount();

    render1(
      { ...states, kind: "timeline", title: "Alerts over time", count: 10 },
      {
        id: "s",
        servers: 3,
        unavailable: 0,
        kind: "timeline",
        rows: [{ server_id: "s1", hostname: "db-1", spans: [{ start: WINDOW.start, end: WINDOW.start + 360, severity: "critical" }] }],
      },
    );
    expect(screen.getByRole("link", { name: "db-1" })).toHaveAttribute("href", "/servers/view?id=s1");
    expect(screen.getByText("90% without alerts")).toBeInTheDocument();
  });

  it("names a metric pie's servers and the rest", () => {
    render1(
      { id: "p", title: "Traffic", kind: "pie", width: 1, servers: { kind: "all" }, metric: "monitorflow_network_receive_bytes_per_second" },
      {
        id: "p",
        servers: 3,
        unavailable: 0,
        kind: "pie",
        slices: [
          { label: "web-1", server_id: "s1", value: 3072 },
          { label: "Other", value: 1024 },
        ],
      },
    );
    expect(screen.getAllByRole("listitem").map((l) => l.textContent)).toEqual(["web-13 KiB/s75%", "Other servers1 KiB/s25%"]);
  });

  it("says how many servers of the panel its lines show", () => {
    const lines = Array.from({ length: 8 }, (_, i) => ({ label: `web-${i}`, server_id: `s${i}`, points: [[1_800_000_000, 0.5]] as [number, number][] }));
    render1(chart, { id: "c", servers: 16, unavailable: 0, kind: "chart", series: lines });
    expect(screen.getByText("8 of 16 servers")).toBeInTheDocument();
  });

  it("names a combined line in the active language, with no legend for it alone", () => {
    setActiveLocale("fr");
    render1(
      { ...chart, combine: "avg", title: "Mémoire disponible, moyenne" },
      { id: "c", servers: 3, unavailable: 0, kind: "chart", series: [{ label: "Average", points: [[1_800_000_000, 0.5]] }] },
    );
    expect(screen.getByText("3 serveurs")).toBeInTheDocument();
    expect(screen.queryByText("Average")).toBeNull();
    expect(seriesLabel({ ...chart, combine: "avg" }, { label: "Average", points: [] })).toBe("Moyenne");
  });

  it("says why it is empty or failed", () => {
    const named: Panel = { ...chart, servers: { kind: "list", ids: ["gone"] } };
    const none = { id: "c", servers: 0, unavailable: 1, kind: "chart", series: [] } as PanelData;
    expect(emptyReason(named, none)).toMatch(/removed, or you cannot see them/);
    expect(emptyReason(chart, { ...none, unavailable: 0 })).toBe("No servers here yet.");
    render1(chart, { id: "c", servers: 0, unavailable: 0, kind: "error", error: "The metrics backend timed out. Try a shorter range." });
    expect(screen.getByRole("alert")).toHaveTextContent("timed out");
  });

  it("notes chosen servers it cannot show", () => {
    render1(
      { ...chart, kind: "figure", combine: "avg" },
      { id: "c", servers: 1, unavailable: 2, kind: "figure", value: 0.5 },
    );
    expect(screen.getByText("2 of the chosen servers are removed or not visible to you.")).toBeInTheDocument();
  });
});

describe("fittedNameSize", () => {
  const tiles: HTMLElement[] = [];
  afterEach(() => tiles.splice(0).forEach((tile) => tile.remove()));

  /** A name in a 120 px tile with 10 px of padding each side, `wide` px wide at `size` px, as a browser lays it out. */
  function name(wide: number, size = 13, tileWidth = 120): HTMLElement {
    const tile = document.createElement("a");
    tile.style.padding = "8px 10px";
    Object.defineProperty(tile, "clientWidth", { value: tileWidth });
    const text = document.createElement("span");
    text.style.fontSize = `${size}px`;
    Object.defineProperty(text, "scrollWidth", { value: wide });
    tile.append(text);
    document.body.append(tile);
    tiles.push(tile);
    return text;
  }

  it("gives every name the size at which the longest fits on one line, as Grafana's stat panel", () => {
    // 100 px of room: a 126 px name at 13 px fits at 10 px, and so does every other.
    expect(fittedNameSize([name(50), name(126), name(90)])).toBe(10);
    // Measured again once shown at 10 px, it stays there.
    expect(fittedNameSize([name(38), name(97, 10), name(69, 10)])).toBe(10);
  });

  it("keeps 13 px when the names fit, and stops at 9 px", () => {
    expect(fittedNameSize([name(50), name(90)])).toBe(13);
    expect(fittedNameSize([name(400)])).toBe(9);
    expect(fittedNameSize([name(126, 13, 200)])).toBe(13);
  });

  it("waits for a layout", () => {
    expect(fittedNameSize([])).toBeNull();
    expect(fittedNameSize([name(0)])).toBeNull();
    expect(fittedNameSize([name(126, 13, 0)])).toBeNull();
  });
});

describe("PanelForm", () => {
  const catalog = {
    "GET /api/dashboard-metrics": { status: 200, body: { metrics: ["monitorflow_cpu_usage_ratio", "monitorflow_disk_used_ratio"], instances: [] } },
    "GET /api/dashboard-metrics?metric=monitorflow_cpu_usage_ratio": { status: 200, body: { metrics: [], instances: ["cpu0", "total"] } },
    "GET /api/dashboard-metrics?metric=monitorflow_disk_used_ratio": { status: 200, body: { metrics: [], instances: ["/", "/var"] } },
  };
  const start: Panel = { id: "n", title: "", kind: "chart", width: 2, servers: { kind: "all" }, metric: "monitorflow_cpu_usage_ratio", combine: "each" };
  /** Picks what the panel shows in the Show combobox. */
  async function show(option: string) {
    await userEvent.click(screen.getByRole("combobox", { name: "Show" }));
    await userEvent.click(screen.getAllByRole("option", { name: option })[0]!);
  }
  const form = (onDone = vi.fn(), initial = start) =>
    render(
      <PanelForm
        initial={initial}
        isNew
        servers={[server("s1", "web-1"), server("s2", "db-1", "site-2")]}
        within={{ kind: "all" }}
        onDone={onDone}
        onCancel={() => {}}
      />,
    );

  it("starts from what to show, draws it as a tile and keeps the rest under Advanced", async () => {
    stubFetch({
      ...catalog,
      "POST /api/dashboard-data": {
        status: 200,
        body: data([{ id: "n", servers: 2, unavailable: 0, kind: "top", rows: [{ server_id: "s2", hostname: "db-1", instance: "/var", value: 0.9 }] }]),
      },
    });
    const onDone = vi.fn();
    form(onDone);
    // The total is watched by default once the instances are known.
    expect(await screen.findByRole("option", { name: "Total" })).toBeInTheDocument();
    expect(screen.getByLabelText("CPU core")).toHaveValue("total");
    // Advanced is closed until asked for.
    const advanced = screen.getByText("Advanced").closest("details")!;
    expect(advanced).not.toHaveAttribute("open");

    await show("Disk used in %");
    await userEvent.click(screen.getByRole("radio", { name: "Bars" }));
    await userEvent.click(screen.getByText("Advanced"));
    await userEvent.selectOptions(await screen.findByLabelText("Mount point"), "/var");
    expect(screen.getByLabelText("Title")).toHaveValue("Highest: Disk used /var");
    await userEvent.type(screen.getByLabelText("Critical from"), "95");

    // The preview shows the panel with live data.
    const preview = screen.getByRole("region", { name: "Preview" });
    expect(await within(preview).findByRole("list", { name: "Highest: Disk used /var" })).toHaveTextContent("db-1");

    await userEvent.click(screen.getByRole("radio", { name: "Chosen servers" }));
    await userEvent.click(screen.getByRole("button", { name: "Add panel" }));
    expect(screen.getByRole("alert")).toHaveTextContent("Choose at least one server.");
    await userEvent.click(screen.getByLabelText(/db-1/));
    await userEvent.click(screen.getByRole("button", { name: "Add panel" }));
    expect(onDone).toHaveBeenCalledWith({
      id: "n",
      title: "Highest: Disk used /var",
      kind: "bars",
      width: 2,
      servers: { kind: "list", ids: ["s2"] },
      metric: "monitorflow_disk_used_ratio",
      instance: "/var",
      order: "highest",
      count: 5,
      thresholds: { critical: 0.95 },
    });
  });

  it("offers the ways to draw states, alerts and notes", async () => {
    stubFetch({ ...catalog, "POST /api/dashboard-data": { status: 200, body: data([]) } });
    const onDone = vi.fn();
    form(onDone);
    await screen.findByRole("option", { name: "Total" });
    await show("Server states");
    expect(within(screen.getByRole("radiogroup", { name: "Draw as" })).getAllByRole("radio").map((r) => r.closest("label")!.textContent)).toEqual(["State grid", "Pie", expect.stringContaining("One figure")]);
    await show("Alerts");
    expect(within(screen.getByRole("radiogroup", { name: "Draw as" })).getAllByRole("radio").map((r) => r.closest("label")!.textContent)).toEqual(["Open alerts", "Alert timeline"]);
    await userEvent.click(screen.getByRole("radio", { name: "Alert timeline" }));
    await show("Notes (text)");
    const text = screen.getByLabelText(/^Text/);
    await userEvent.clear(text);
    await userEvent.type(text, "Call **Bob**");
    expect(within(screen.getByRole("region", { name: "Preview" })).getByText("Bob").tagName).toBe("STRONG");
    await userEvent.click(screen.getByRole("button", { name: "Add panel" }));
    expect(onDone).toHaveBeenCalledWith({ id: "n", title: "Notes", kind: "text", width: 2, servers: { kind: "all" }, text: "Call **Bob**" });
  });
});

describe("Dashboards", () => {
  it("lists the ready-made dashboards and the user's own", async () => {
    setUrl("/dashboards/");
    stubFetch({ "GET /api/dashboards": { status: 200, body: { dashboards: [dashboard()] } } });
    render(
      <As user={viewer}>
        <DashboardsPage />
      </As>,
    );
    expect(await screen.findByRole("link", { name: "Web" })).toHaveAttribute("href", `/dashboards/view?id=${ID}`);
    expect(screen.getByText("Customer acme")).toBeInTheDocument();
    for (const d of readyMades()) expect(screen.getByRole("link", { name: new RegExp(d.name) })).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "New dashboard" })).toHaveLength(1);
  });

  it("offers New dashboard once, in the empty state, while the user has none", async () => {
    setUrl("/dashboards/");
    stubFetch({ "GET /api/dashboards": { status: 200, body: { dashboards: [] } } });
    render(
      <As user={viewer}>
        <DashboardsPage />
      </As>,
    );
    expect(await screen.findByText("No dashboard of your own yet")).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "New dashboard" })).toHaveLength(1);
  });

  it("speaks French when that is the language", async () => {
    setActiveLocale("fr");
    setUrl("/dashboards/");
    stubFetch({ "GET /api/dashboards": { status: 200, body: { dashboards: [dashboard()] } } });
    render(
      <As user={viewer}>
        <DashboardsPage />
      </As>,
    );
    expect(await screen.findByRole("link", { name: "Web" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Tableaux de bord" })).toBeInTheDocument();
    expect(screen.getByText("Client acme")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: /Vue du parc/ })).toBeInTheDocument();
  });

  it("shows a ready-made dashboard within the chosen customer, and copies it", async () => {
    const customer = "22222222-2222-4222-8222-222222222222";
    setUrl(`/dashboards/view/?ready=overview&customer=${customer}`);
    const overview = readyMades()[0]!;
    const fetchMock = stubFetch({
      "POST /api/dashboard-data": {
        status: 200,
        body: data(overview.spec.panels.map((p) => ({ id: p.id, servers: 2, unavailable: 0, kind: "figure", value: null }) as PanelData)),
      },
      "POST /api/dashboards": { status: 201, body: dashboard({ id: "11111111-1111-4111-8111-111111111111" }) },
    });
    render(
      <As user={viewer}>
        <DashboardView />
      </As>,
    );
    expect(await screen.findByRole("heading", { name: "Servers online" })).toBeInTheDocument();
    expect(screen.getByText("Ready-made")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
    // Back to the list above the title, the ranges with the actions.
    expect(screen.getByRole("link", { name: "← Dashboards" })).toHaveAttribute("href", expect.stringMatching(/^\/dashboards\/?\?customer=/));
    expect(within(screen.getByRole("group", { name: "Time range" })).getByRole("button", { name: "6 h" })).toHaveAttribute("aria-pressed", "true");
    expect(bodyOf(fetchMock, "POST /api/dashboard-data")).toMatchObject({ range: "6h", within: { kind: "customer", id: customer } });
    expect(screen.getByRole("link", { name: "Show on a screen" })).toHaveAttribute(
      "href",
      // Next adds the trailing slash in the export, not in tests.
      expect.stringMatching(new RegExp(`^/display/?\\?ready=overview&customer=${customer}$`)),
    );

    await userEvent.click(screen.getByRole("button", { name: "Make a copy" }));
    const created = bodyOf(fetchMock, "POST /api/dashboards");
    expect(created).toMatchObject({ name: "Copy of Fleet overview", shared_with: { kind: "personal" } });
    // "Every server" of the copy stays the customer the original showed.
    const panels = (created.spec as { panels: Panel[] }).panels;
    expect(panels.every((p) => p.servers.kind === "customer")).toBe(true);
    expect(router.push).toHaveBeenCalledWith(`/dashboards/view/?id=11111111-1111-4111-8111-111111111111&customer=${customer}`);
  });

  it("changes the range in the address only", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    const fetchMock = stubFetch({
      [`GET /api/dashboards/${ID}`]: { status: 200, body: dashboard() },
      "POST /api/dashboard-data": { status: 200, body: data([{ id: "c", servers: 1, unavailable: 0, kind: "chart", series: [] }]) },
    });
    render(
      <As user={viewer}>
        <DashboardView />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "7 d" }));
    expect(window.location.search).toContain("range=7d");
    await vi.waitFor(() => expect(bodyOf(fetchMock, "POST /api/dashboard-data").range).toBe("7d"));
    // The sharing's name stays out of the request, which the API would refuse.
    expect(bodyOf(fetchMock, "POST /api/dashboard-data").within).toEqual({ kind: "customer", id: "c1" });
  });

  it("edits, arranges and saves with the revision, and says when someone saved first", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    const second: Panel = { id: "a", title: "Alerts", kind: "alerts", width: 1, servers: { kind: "list", ids: ["s1", "gone"] }, count: 5 };
    const fetchMock = stubFetch({
      [`GET /api/dashboards/${ID}`]: { status: 200, body: dashboard({ spec: { version: 1, range: "6h", panels: [chart, second] } }) },
      "POST /api/dashboard-data": { status: 200, body: data([]) },
      "GET /api/servers": { status: 200, body: { servers: [server("s1", "web-1")], next_cursor: null } },
      [`PUT /api/dashboards/${ID}`]: [
        { status: 409, body: { error: "Someone changed this dashboard since you opened it. Reload it to see their changes." } },
        { status: 200, body: dashboard({ revision: 4, name: "Web and alerts" }) },
      ],
    });
    render(
      <As user={customerAdmin}>
        <DashboardView />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Edit" }));
    // The removed server leaves the alerts panel.
    expect(await screen.findByText(/1 removed server was taken out/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Move Alerts earlier" }));
    await userEvent.selectOptions(screen.getByLabelText("Width of Alerts"), "3");
    const name = screen.getByLabelText("Name");
    await userEvent.clear(name);
    await userEvent.type(name, "Web and alerts");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText(/Someone changed this dashboard/)).toBeInTheDocument();
    const body = bodyOf(fetchMock, `PUT /api/dashboards/${ID}`);
    expect(body).toMatchObject({ name: "Web and alerts", revision: 3, shared_with: { kind: "customer", id: "c1" } });
    const panels = (body.spec as { panels: Panel[] }).panels;
    expect(panels.map((p) => [p.id, p.width])).toEqual([
      ["a", 3],
      ["c", 2],
    ]);
    expect(panels[0]!.servers).toEqual({ kind: "list", ids: ["s1"] });

    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("heading", { name: "Web and alerts" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Save" })).not.toBeInTheDocument();
  });

  it("adds a panel to a new dashboard and creates it", async () => {
    setUrl("/dashboards/new/");
    const fetchMock = stubFetch({
      "GET /api/servers": { status: 200, body: { servers: [server("s1", "web-1")], next_cursor: null } },
      "GET /api/dashboard-metrics": { status: 200, body: { metrics: ["monitorflow_cpu_usage_ratio"], instances: [] } },
      "GET /api/dashboard-metrics?metric=monitorflow_cpu_usage_ratio": { status: 200, body: { metrics: [], instances: ["total"] } },
      "POST /api/dashboard-data": { status: 200, body: data([]) },
      "POST /api/dashboards": { status: 201, body: dashboard({ name: "Mine", shared_with: { kind: "personal" } }) },
    });
    render(
      <As user={viewer}>
        <DashboardNew />
      </As>,
    );
    const add = await screen.findByRole("button", { name: "Add a panel" });
    // "Only me" once, in the Shared with field: no badge, no note; no moving help without panels.
    expect(screen.getAllByText("Only me")).toHaveLength(1);
    expect(screen.queryByText(/Only you see it/)).toBeNull();
    expect(screen.queryByText(/Drag a panel/)).toBeNull();
    await userEvent.click(add);
    const form = await screen.findByRole("form", { name: "New panel" });
    await within(form).findByLabelText("CPU core");
    await userEvent.click(within(form).getByRole("button", { name: "Add panel" }));
    await userEvent.type(screen.getByLabelText("Name"), "Mine");
    // A viewer keeps it for itself: the only sharing offered.
    expect(within(screen.getByLabelText(/^Shared with/)).getAllByRole("option").map((o) => o.textContent)).toEqual(["Only me"]);
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await vi.waitFor(() => expect(router.replace).toHaveBeenCalledWith(`/dashboards/view/?id=${ID}`));
    expect(bodyOf(fetchMock, "POST /api/dashboards")).toEqual({
      name: "Mine",
      shared_with: { kind: "personal" },
      spec: {
        version: 1,
        range: "6h",
        panels: [expect.objectContaining({ kind: "chart", metric: "monitorflow_cpu_usage_ratio", instance: "total", title: "CPU usage" })],
      },
    });
  });

  it("starts a new dashboard from a layout", async () => {
    setUrl("/dashboards/new/");
    const fetchMock = stubFetch({
      "GET /api/servers": { status: 200, body: { servers: [server("s1", "web-1")], next_cursor: null } },
      "POST /api/dashboard-data": { status: 200, body: data([]) },
      "POST /api/dashboards": { status: 201, body: dashboard({ name: "Health at a glance", shared_with: { kind: "personal" } }) },
    });
    render(
      <As user={viewer}>
        <DashboardNew />
      </As>,
    );
    const layouts = await screen.findByRole("region", { name: "Start from a layout" });
    await userEvent.click(within(layouts).getByRole("button", { name: /Health at a glance/ }));
    // The layout's panels are there to change before saving; the choice of layouts goes.
    expect(screen.queryByRole("region", { name: "Start from a layout" })).toBeNull();
    expect(screen.getByLabelText("Name")).toHaveValue("Health at a glance");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await vi.waitFor(() => expect(router.replace).toHaveBeenCalled());
    const body = bodyOf(fetchMock, "POST /api/dashboards") as { spec: { range: string; panels: Panel[] } };
    expect(body.spec.range).toBe("24h");
    expect(body.spec.panels.map((p) => p.kind)).toEqual(["alerts", "states", "bars", "bars", "bars", "timeline"]);
  });

  it("deletes after a confirmation naming it", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    const fetchMock = stubFetch({
      [`GET /api/dashboards/${ID}`]: { status: 200, body: dashboard() },
      "POST /api/dashboard-data": { status: 200, body: data([]) },
      [`DELETE /api/dashboards/${ID}`]: { status: 204 },
    });
    render(
      <As user={customerAdmin}>
        <DashboardView />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "More actions" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Delete" }));
    await userEvent.click(screen.getByRole("button", { name: "Delete Web" }));
    await vi.waitFor(() => expect(router.push).toHaveBeenCalledWith("/dashboards/"));
    expect(fetchMock.mock.calls.some((c) => c[1]?.method === "DELETE")).toBe(true);
  });
});
