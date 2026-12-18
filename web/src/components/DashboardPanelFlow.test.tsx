import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Dashboard, Panel, Server } from "@/lib/api";
import { defaultWidth, newPanel } from "@/lib/dashboards";
import { As, customerAdmin } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { PLACED_MS } from "./DashboardPanelFlow";
import { DashboardView } from "./Dashboards";
import { sentBodies } from "./sentBodies";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ID = "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a02";
const WINDOW = { start: 1_800_000_000, end: 1_800_003_600, step: 30, at: 1_800_003_600 };

const cpu: Panel = {
  id: "c",
  title: "CPU of the web servers",
  kind: "chart",
  width: 2,
  servers: { kind: "all" },
  metric: "monitorflow_cpu_usage_ratio",
  instance: "total",
  combine: "each",
};
const alerts: Panel = { id: "a", title: "Alerts", kind: "alerts", width: 1, servers: { kind: "all" }, count: 5 };

const server: Server = {
  id: "s1",
  peer_id: "web-01",
  hostname: "web-01",
  site_id: "site-1",
  site_name: "paris",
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

function dashboard(panels: Panel[]): Dashboard {
  return {
    id: ID,
    name: "Web",
    shared_with: { kind: "customer", id: "c1", name: "acme" },
    panels: panels.length,
    updated_at: "2026-11-01T10:00:00Z",
    updated_by_username: "alice",
    can_edit: true,
    can_link: false,
    spec: { version: 1, range: "6h", panels },
    revision: 3,
  };
}

/** The elements `scrollIntoView` was called on, with its options; jsdom has none. */
let scrolled: { element: Element; options: ScrollIntoViewOptions | undefined }[] = [];

beforeEach(() => {
  scrolled = [];
  Element.prototype.scrollIntoView = function (this: Element, options?: boolean | ScrollIntoViewOptions) {
    scrolled.push({ element: this, options: typeof options === "object" ? options : undefined });
  };
});

afterEach(() => {
  delete (Element.prototype as Partial<Element>).scrollIntoView;
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** A saved dashboard of `panels`, open in the editor. */
async function editing(panels: Panel[] = [cpu, alerts]) {
  setUrl(`/dashboards/view/?id=${ID}`);
  const fetchMock = stubFetch({
    [`GET /api/dashboards/${ID}`]: { status: 200, body: dashboard(panels) },
    "POST /api/dashboard-data": { status: 200, body: { ...WINDOW, now: WINDOW.at, panels: [] } },
    "GET /api/servers": { status: 200, body: { servers: [server], next_cursor: null } },
    "GET /api/dashboard-metrics": { status: 200, body: { metrics: ["monitorflow_cpu_usage_ratio"], instances: [] } },
    "GET /api/dashboard-metrics?metric=monitorflow_cpu_usage_ratio": { status: 200, body: { metrics: [], instances: ["total"] } },
    [`PUT /api/dashboards/${ID}`]: { status: 200, body: dashboard(panels) },
  });
  render(
    <As user={customerAdmin}>
      <DashboardView />
    </As>,
  );
  await userEvent.click(await screen.findByRole("button", { name: "Edit" }));
  // Enabled once the servers the form lists are in.
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "Add a panel" })).toBeEnabled());
  return fetchMock;
}

const cellOf = (id: string) => document.querySelector(`[data-panel="${id}"]`);

describe("the panel form", () => {
  it("opens where Add a panel is, scrolled into view, with the focus on its first control", async () => {
    await editing();
    const add = screen.getByRole("button", { name: "Add a panel" });
    const before = add.parentElement!.previousElementSibling;
    await userEvent.click(add);
    const form = await screen.findByRole("form", { name: "New panel" });
    // Under the panels, where the button was, not above them.
    expect(before!.compareDocumentPosition(form) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Add a panel" })).toBeNull();
    expect(scrolled.some((s) => s.element.contains(form) && s.options?.block === "start" && s.options.behavior === "smooth")).toBe(true);
    expect(form.contains(document.activeElement)).toBe(true);
    expect(document.activeElement?.tagName).toMatch(/^(INPUT|SELECT|TEXTAREA|BUTTON)$/);
  });

  it("opens in place of the panel it edits, and Cancel goes back to its Edit button", async () => {
    await editing();
    await userEvent.click(screen.getByRole("button", { name: "Edit Alerts" }));
    const form = await screen.findByRole("form", { name: "Edit Alerts" });
    // The panel's cell holds the form now; the other panel stays.
    expect(cellOf("a")).toBeNull();
    expect(cellOf("c")!.compareDocumentPosition(form) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(form.contains(document.activeElement)).toBe(true);
    // The other panels wait for the form to close.
    expect(screen.getByRole("button", { name: "Move CPU of the web servers later" })).toBeDisabled();

    await userEvent.click(within(form).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("form", { name: "Edit Alerts" })).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Edit Alerts" }));
  });

  it("gives the focus back to Add a panel on Cancel", async () => {
    await editing();
    await userEvent.click(screen.getByRole("button", { name: "Add a panel" }));
    const form = await screen.findByRole("form", { name: "New panel" });
    await userEvent.click(within(form).getByRole("button", { name: "Cancel" }));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add a panel" }));
  });

  it("scrolls without smoothness under reduced motion", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: query.includes("reduce"),
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
    await editing();
    await userEvent.click(screen.getByRole("button", { name: "Add a panel" }));
    const form = await screen.findByRole("form", { name: "New panel" });
    expect(scrolled.some((s) => s.element.contains(form) && s.options?.behavior === "auto")).toBe(true);
  });
});

describe("after the form", () => {
  it("goes to the panel added, outlines it, says so and focuses it", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ["setTimeout", "clearTimeout"] });
    await editing();
    await userEvent.click(screen.getByRole("button", { name: "Add a panel" }));
    const form = await screen.findByRole("form", { name: "New panel" });
    await within(within(form).getByRole("combobox", { name: "CPU core" })).findByRole("option", { name: "Total" });
    scrolled = [];
    await userEvent.click(within(form).getByRole("button", { name: "Add panel" }));

    const edit = await screen.findByRole("button", { name: "Edit CPU usage" });
    const cell = edit.closest("[data-panel]")!;
    expect(scrolled.map((s) => s.element)).toContain(cell);
    expect(cell).toHaveAttribute("data-placed");
    expect(screen.getByText("Panel “CPU usage” added. Remember to save.")).toHaveAttribute("role", "status");
    expect(within(cell as HTMLElement).getByText("Added, remember to save")).toBeInTheDocument();
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement).toBe(edit);

    // The outline goes after a while; the note stays until the next change.
    act(() => vi.advanceTimersByTime(PLACED_MS));
    expect(cell).not.toHaveAttribute("data-placed");
    expect(within(cell as HTMLElement).getByText("Added, remember to save")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Move CPU usage earlier" }));
    expect(screen.queryByText("Added, remember to save")).toBeNull();
  });

  it("says a panel changed and focuses it again", async () => {
    await editing();
    await userEvent.click(screen.getByRole("button", { name: "Edit CPU of the web servers" }));
    const form = await screen.findByRole("form", { name: "Edit CPU of the web servers" });
    await userEvent.click(within(form).getByRole("button", { name: "Done" }));
    const edit = await screen.findByRole("button", { name: "Edit CPU of the web servers" });
    expect(screen.getByText("Panel “CPU of the web servers” changed. Remember to save.")).toHaveAttribute("role", "status");
    expect(cellOf("c")).toHaveAttribute("data-placed");
    expect(document.activeElement).toBe(edit);
  });
});

describe("the panel toolbar", () => {
  it("removes a panel from its menu, after a confirmation", async () => {
    const fetchMock = await editing();
    const tools = screen.getByRole("group", { name: "Arrange CPU of the web servers" });
    // No red button left alone at the end of the row.
    expect(within(tools).queryByRole("button", { name: /Remove/ })).toBeNull();

    const more = within(tools).getByRole("button", { name: "More for CPU of the web servers" });
    await userEvent.click(more);
    await userEvent.click(screen.getByRole("menuitem", { name: "Remove…" }));
    const confirm = screen.getByRole("form", { name: "Remove “CPU of the web servers”?" });
    expect(confirm).toHaveTextContent("It leaves the dashboard when you save.");
    // Cancel keeps it, and the focus goes back to the menu.
    await userEvent.click(within(confirm).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("form", { name: /^Remove/ })).toBeNull();
    expect(document.activeElement).toBe(more);
    expect(cellOf("c")).not.toBeNull();

    await userEvent.click(more);
    await userEvent.click(screen.getByRole("menuitem", { name: "Remove…" }));
    await userEvent.click(screen.getByRole("button", { name: "Remove the panel" }));
    expect(cellOf("c")).toBeNull();
    expect(screen.getByText("Panel “CPU of the web servers” removed. Remember to save.")).toHaveAttribute("role", "status");
    // The focus goes to the next panel, not to the page.
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Edit Alerts" }));

    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await vi.waitFor(() => expect(sentBodies(fetchMock, `PUT /api/dashboards/${ID}`)).toHaveLength(1));
    const body = sentBodies(fetchMock, `PUT /api/dashboards/${ID}`)[0] as { spec: { panels: Panel[] } };
    expect(body.spec.panels.map((p) => p.id)).toEqual(["a"]);
  });

  it("focuses Add a panel once the last panel is removed", async () => {
    await editing([alerts]);
    await userEvent.click(screen.getByRole("button", { name: "More for Alerts" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Remove…" }));
    await userEvent.click(screen.getByRole("button", { name: "Remove the panel" }));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add a panel" }));
  });
});

describe("defaultWidth", () => {
  it("fills what the last row of three columns leaves free", () => {
    const of = (...widths: Panel["width"][]) => defaultWidth(widths.map((width) => ({ width })));
    expect(of()).toBe(2);
    // After a large panel, the narrow one that completes the row.
    expect(of(2)).toBe(1);
    expect(of(1)).toBe(2);
    expect(of(1, 1)).toBe(1);
    // A full row: large again.
    expect(of(2, 1)).toBe(2);
    expect(of(1, 2)).toBe(2);
    expect(of(3)).toBe(2);
    expect(of(1, 1, 1)).toBe(2);
    // A large panel that does not fit after two starts the next row, as the grid places it.
    expect(of(2, 2)).toBe(1);
    expect(of(1, 1, 2)).toBe(1);
    expect(of(2, 3, 1)).toBe(2);
  });

  it("is the width of a new panel", () => {
    expect(newPanel().width).toBe(2);
    expect(newPanel([{ id: "x", width: 2 }]).width).toBe(1);
    expect(newPanel([{ id: "x", width: 2 }]).id).not.toBe("x");
    expect(newPanel([{ id: "x", width: 2 }, { id: "y", width: 1 }]).width).toBe(2);
  });
});
