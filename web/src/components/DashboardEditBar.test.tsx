import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import NewDashboardPage from "@/app/(app)/dashboards/new/page";
import type { Dashboard, DashboardData, Panel, Server } from "@/lib/api";
import { As, customerAdmin, me, single } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { router, setUrl } from "@/test/navigation";

import { NAVIGATION, isCurrent } from "./shell/navigation";
import { sentBodies } from "./sentBodies";
import { unsaved } from "./DashboardEditBar";
import { DashboardNew, DashboardView, DashboardsPage } from "./Dashboards";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ID = "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a02";
const CUSTOMER = "22222222-2222-4222-8222-222222222222";
const SITE = "33333333-3333-4333-8333-333333333333";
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

const NO_DATA: DashboardData = { start: 1_800_000_000, end: 1_800_003_600, step: 30, at: 1_800_003_600, now: 1_800_003_600, panels: [] };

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

/** What the editor of a saved dashboard asks for, plus `extra`. */
function stubSaved(extra: Parameters<typeof stubFetch>[0] = {}) {
  return stubFetch({
    [`GET /api/dashboards/${ID}`]: { status: 200, body: dashboard() },
    "POST /api/dashboard-data": { status: 200, body: NO_DATA },
    "GET /api/servers": { status: 200, body: { servers: [server], next_cursor: null } },
    "GET /api/dashboard-metrics": { status: 200, body: { metrics: ["monitorflow_cpu_usage_ratio"], instances: [] } },
    "GET /api/dashboard-metrics?metric=monitorflow_cpu_usage_ratio": { status: 200, body: { metrics: [], instances: ["total"] } },
    ...extra,
  });
}

function renderAs(user: typeof viewer, page: React.ReactNode) {
  return render(<As user={user}>{page}</As>);
}

/** Opens the editor of the saved dashboard. */
async function edit() {
  await userEvent.click(await screen.findByRole("button", { name: "Edit" }));
  return screen.getByRole("form", { name: "Dashboard" });
}

/** Whether leaving the page now would ask first. */
function asksBeforeLeaving(): boolean {
  const event = new Event("beforeunload", { cancelable: true });
  window.dispatchEvent(event);
  return event.defaultPrevented;
}

const lastBody = (fetchMock: ReturnType<typeof stubFetch>, key: string) => sentBodies(fetchMock, key).at(-1);

beforeEach(() => {
  router.push.mockClear();
  router.replace.mockClear();
});

describe("unsaved", () => {
  const saved = { name: "Web", shared_with: { kind: "customer", id: "c1" } as const, spec: dashboard().spec };
  const reversed = <T extends object>(value: T) => Object.fromEntries(Object.entries(value).reverse()) as T;

  it("ignores the order of keys and the sharing's display name", () => {
    const reordered = { ...saved, spec: reversed({ ...saved.spec, panels: [reversed(chart)] }) };
    expect(reordered.spec.panels[0]).toEqual(chart);
    expect(unsaved(reordered, { ...saved, shared_with: { kind: "customer", id: "c1", name: "acme" } as typeof saved.shared_with })).toBe(false);
  });

  it("sees a name, a sharing, a period or a panel changed", () => {
    expect(unsaved({ ...saved, name: "Web " }, saved)).toBe(true);
    expect(unsaved({ ...saved, shared_with: { kind: "personal" } }, saved)).toBe(true);
    expect(unsaved({ ...saved, spec: { ...saved.spec, range: "24h" } }, saved)).toBe(true);
    expect(unsaved({ ...saved, spec: { ...saved.spec, panels: [{ ...chart, width: 3 }] } }, saved)).toBe(true);
  });
});

describe("The dashboard editor's bar", () => {
  it("marks unsaved changes only while there are some", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    stubSaved();
    renderAs(customerAdmin, <DashboardView />);
    await edit();
    expect(screen.queryByText("Unsaved changes")).toBeNull();
    const name = screen.getByLabelText("Name");
    await userEvent.type(name, "!");
    expect(within(screen.getAllByRole("status")[0]!).getByText("Unsaved changes")).toBeInTheDocument();
    await userEvent.type(name, "{Backspace}");
    expect(screen.queryByText("Unsaved changes")).toBeNull();
  });

  it("marks a new dashboard once anything is set, and hints the name without a placeholder", async () => {
    setUrl("/dashboards/new/");
    stubSaved();
    renderAs(viewer, <DashboardNew />);
    const name = await screen.findByLabelText("Name");
    expect(name).not.toHaveAttribute("placeholder");
    expect(name).toHaveAccessibleDescription("For example: Database servers");
    expect(screen.getByRole("heading", { level: 1, name: "New dashboard" })).toBeInTheDocument();
    expect(screen.queryByText("Unsaved changes")).toBeNull();
    await userEvent.click(screen.getByRole("radio", { name: "24 h" }));
    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();
  });

  it("has one period control, which the panels show and Save keeps, the address's period cleared", async () => {
    setUrl(`/dashboards/view/?id=${ID}&range=7d`);
    const fetchMock = stubSaved({ [`PUT /api/dashboards/${ID}`]: { status: 200, body: dashboard({ revision: 4, spec: { version: 1, range: "24h", panels: [chart] } }) } });
    renderAs(customerAdmin, <DashboardView />);
    await vi.waitFor(() => expect(lastBody(fetchMock, "POST /api/dashboard-data").range).toBe("7d"));
    await edit();
    // No second "Default range" select: the period is one group of choices.
    expect(screen.queryByRole("combobox", { name: /Opens on|Default/ })).toBeNull();
    const period = screen.getByRole("radiogroup", { name: "Time range: the one chosen here is saved as the default" });
    // Editing shows the dashboard's own period, the one Save keeps.
    expect(within(period).getByRole("radio", { name: "6 h" })).toHaveAttribute("aria-checked", "true");
    await vi.waitFor(() => expect(lastBody(fetchMock, "POST /api/dashboard-data").range).toBe("6h"));
    await userEvent.click(within(period).getByRole("radio", { name: "24 h" }));
    await vi.waitFor(() => expect(lastBody(fetchMock, "POST /api/dashboard-data").range).toBe("24h"));
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await vi.waitFor(() => expect(lastBody(fetchMock, `PUT /api/dashboards/${ID}`)).toMatchObject({ spec: { range: "24h" } }));
    // Viewing again: the saved period, marked as the default, and no override left in the address.
    const ranges = await screen.findByRole("group", { name: "Time range" });
    expect(within(ranges).getByRole("button", { name: "24 h" })).toHaveAttribute("aria-pressed", "true");
    expect(within(ranges).getByRole("button", { name: "24 h" })).toHaveAccessibleDescription("The dashboard's default time range");
    expect(window.location.search).not.toContain("range=");
  });

  it("keeps the view's buttons an override of the address, the default marked", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    stubSaved();
    renderAs(viewer, <DashboardView />);
    const ranges = await screen.findByRole("group", { name: "Time range" });
    expect(within(ranges).getByRole("button", { name: "6 h" })).toHaveTextContent("6 h ★");
    await userEvent.click(within(ranges).getByRole("button", { name: "7 d" }));
    expect(window.location.search).toContain("range=7d");
    expect(within(ranges).getByRole("button", { name: "7 d" })).toHaveAttribute("aria-pressed", "true");
    expect(within(ranges).getByRole("button", { name: "7 d" })).not.toHaveTextContent("★");
  });

  it("sends the period chosen for a new dashboard, then shows it saved", async () => {
    setUrl("/dashboards/new/");
    const fetchMock = stubSaved({ "POST /api/dashboards": { status: 201, body: dashboard({ name: "Mine", spec: { version: 1, range: "7d", panels: [chart] } }) } });
    const page = renderAs(viewer, <DashboardNew />);
    await userEvent.type(await screen.findByLabelText("Name"), "Mine");
    await userEvent.click(screen.getByRole("radio", { name: "7 d" }));
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await vi.waitFor(() => expect(router.replace).toHaveBeenCalledWith(`/dashboards/view/?id=${ID}`));
    expect(lastBody(fetchMock, "POST /api/dashboards")).toMatchObject({ name: "Mine", spec: { range: "7d" } });
    expect(asksBeforeLeaving()).toBe(false);

    // Its page opens with it at once, and says it was saved.
    page.unmount();
    renderAs(viewer, <DashboardView />);
    expect(screen.getByRole("heading", { level: 1, name: "Mine" })).toBeInTheDocument();
    expect(screen.getByText("Dashboard saved")).toBeInTheDocument();
    expect(within(screen.getByRole("group", { name: "Time range" })).getByRole("button", { name: "7 d" })).toHaveAttribute("aria-pressed", "true");
  });

  it("says why Save waits for an open panel, and offers to add or discard it", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    const fetchMock = stubSaved({ [`PUT /api/dashboards/${ID}`]: { status: 200, body: dashboard({ revision: 4 }) } });
    renderAs(customerAdmin, <DashboardView />);
    await edit();
    const save = screen.getByRole("button", { name: "Save" });

    await userEvent.click(screen.getByRole("button", { name: "Add a panel" }));
    expect(save).toBeDisabled();
    expect(screen.getByText("A panel is being edited.")).toBeVisible();
    expect(save).toHaveAccessibleDescription("A panel is being edited.");
    await userEvent.click(screen.getByRole("button", { name: "Discard the panel" }));
    expect(screen.queryByRole("form", { name: "New panel" })).toBeNull();
    expect(save).toBeEnabled();

    await userEvent.click(screen.getByRole("button", { name: "Add a panel" }));
    const form = await screen.findByRole("form", { name: "New panel" });
    expect(form).toHaveAttribute("id", "dashboard-panel-form");
    await within(within(form).getByRole("combobox", { name: "CPU core" })).findByRole("option", { name: "Total" });
    await userEvent.click(screen.getByRole("button", { name: "Add the open panel" }));
    expect(screen.queryByRole("form", { name: "New panel" })).toBeNull();
    expect(screen.queryByText("A panel is being edited.")).toBeNull();
    await userEvent.click(save);
    await vi.waitFor(() => expect((lastBody(fetchMock, `PUT /api/dashboards/${ID}`).spec as { panels: Panel[] }).panels).toHaveLength(2));
  });

  it("names the ways out for a panel being changed", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    stubSaved();
    renderAs(customerAdmin, <DashboardView />);
    await edit();
    await userEvent.click(screen.getByRole("button", { name: "Edit CPU of the web servers" }));
    expect(screen.getByRole("button", { name: "Apply the open panel" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Discard the panel's changes" }));
    expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
  });

  it("shows a toast once saved, which closes", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    stubSaved({ [`PUT /api/dashboards/${ID}`]: { status: 200, body: dashboard({ revision: 4, name: "Web 2" }) } });
    renderAs(customerAdmin, <DashboardView />);
    await edit();
    await userEvent.type(screen.getByLabelText("Name"), " 2");
    expect(screen.queryByText("Dashboard saved")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    const toast = await screen.findByText("Dashboard saved");
    expect(toast.closest('[role="status"]')).not.toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByText("Dashboard saved")).toBeNull();
  });

  it("asks before the page unloads only while there are unsaved changes", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    stubSaved({ [`PUT /api/dashboards/${ID}`]: { status: 200, body: dashboard({ revision: 4, name: "Web!" }) } });
    renderAs(customerAdmin, <DashboardView />);
    await screen.findByRole("button", { name: "Edit" });
    expect(asksBeforeLeaving()).toBe(false);
    await edit();
    expect(asksBeforeLeaving()).toBe(false);
    await userEvent.type(screen.getByLabelText("Name"), "!");
    expect(asksBeforeLeaving()).toBe(true);
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Dashboard saved");
    expect(asksBeforeLeaving()).toBe(false);
  });

  it("asks before the back link or Cancel drops unsaved changes", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    stubSaved();
    renderAs(customerAdmin, <DashboardView />);
    await edit();
    await userEvent.type(screen.getByLabelText("Name"), "!");

    await userEvent.click(screen.getByRole("link", { name: "← Dashboards" }));
    expect(router.push).not.toHaveBeenCalled();
    let confirm = screen.getByRole("form", { name: "Discard your changes?" });
    await userEvent.click(within(confirm).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("form", { name: "Discard your changes?" })).toBeNull();
    expect(screen.getByRole("link", { name: "← Dashboards" })).toHaveFocus();
    expect(screen.getByLabelText("Name")).toHaveValue("Web!");

    await userEvent.click(within(screen.getByRole("form", { name: "Dashboard" })).getByRole("button", { name: "Cancel" }));
    confirm = screen.getByRole("form", { name: "Discard your changes?" });
    await userEvent.click(within(confirm).getByRole("button", { name: "Discard changes" }));
    expect(await screen.findByRole("heading", { level: 1, name: "Web" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Name")).toBeNull();

    await edit();
    await userEvent.type(screen.getByLabelText("Name"), "!");
    await userEvent.click(screen.getByRole("link", { name: "← Dashboards" }));
    await userEvent.click(screen.getByRole("button", { name: "Leave without saving" }));
    expect(router.push).toHaveBeenCalledWith("/dashboards/");
  });

  it("leaves at once without unsaved changes", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    stubSaved();
    renderAs(customerAdmin, <DashboardView />);
    await edit();
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("form", { name: "Discard your changes?" })).toBeNull();
    expect(screen.getByRole("button", { name: "Edit" })).toBeInTheDocument();
  });

  it("puts Copy and Delete in the ⋯ menu for those who may change it", async () => {
    setUrl(`/dashboards/view/?id=${ID}`);
    stubSaved();
    const { unmount } = renderAs(customerAdmin, <DashboardView />);
    await userEvent.click(await screen.findByRole("button", { name: "More actions" }));
    const menu = screen.getByRole("menu", { name: "More actions" });
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Make a copy", "Delete"]);
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
    await userEvent.click(within(menu).getByRole("menuitem", { name: "Delete" }));
    expect(screen.getByRole("button", { name: "Delete Web" })).toHaveFocus();
    unmount();

    // Someone who cannot change it keeps Copy in sight, and has no menu.
    stubFetch({
      [`GET /api/dashboards/${ID}`]: { status: 200, body: dashboard({ can_edit: false }) },
      "POST /api/dashboard-data": { status: 200, body: NO_DATA },
    });
    renderAs(viewer, <DashboardView />);
    expect(await screen.findByRole("button", { name: "Make a copy" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "More actions" })).toBeNull();
  });
});

describe("The address of a new dashboard", () => {
  it("is /dashboards/new/, which the list's button opens and the sidebar keeps under Dashboards", async () => {
    setUrl(`/dashboards/?customer=${CUSTOMER}`);
    stubFetch({ "GET /api/dashboards": { status: 200, body: { dashboards: [] } } });
    renderAs(viewer, <DashboardsPage />);
    // Next adds the trailing slash in the export, not in tests.
    expect(await screen.findByRole("link", { name: "New dashboard" })).toHaveAttribute(
      "href",
      expect.stringMatching(new RegExp(`^/dashboards/new/?\\?customer=${CUSTOMER}$`)),
    );
    const dashboards = NAVIGATION.flatMap((s) => s.items).find((i) => i.id === "dashboards")!;
    expect(isCurrent(dashboards, "/dashboards/new/")).toBe(true);
  });

  it("opens the editor of a new dashboard", async () => {
    setUrl("/dashboards/new/");
    stubSaved();
    renderAs(viewer, <NewDashboardPage />);
    expect(await screen.findByLabelText("Name")).toHaveValue("");
    expect(screen.getByRole("button", { name: "Save" })).toBeInTheDocument();
  });

  it("is where the old address goes, with its scope", async () => {
    setUrl(`/dashboards/view/?new=1&customer=${CUSTOMER}&site=${SITE}`);
    stubSaved();
    renderAs(viewer, <DashboardView />);
    await vi.waitFor(() => expect(router.replace).toHaveBeenCalledWith(`/dashboards/new/?customer=${CUSTOMER}&site=${SITE}`));
    expect(screen.queryByLabelText("Name")).toBeNull();
  });
});

describe("Words of the dashboards' empty screens", () => {
  it("say sites and customers as the Shared with list does", async () => {
    setUrl("/dashboards/");
    stubFetch({ "GET /api/dashboards": { status: 200, body: { dashboards: [] } } });
    const { unmount } = renderAs(viewer, <DashboardsPage />);
    expect(await screen.findByText(/shared with a site or customer\.$/)).toBeInTheDocument();
    unmount();

    // One company: "All sites", never "customer".
    renderAs(single(viewer), <DashboardsPage />);
    expect(await screen.findByText(/shared with a site or all sites\.$/)).toBeInTheDocument();
    expect(screen.queryByText(/customer/)).toBeNull();
  });
});
