import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { DashboardData, Panel, PanelServers, Server } from "@/lib/api";
import { stubFetch } from "@/test/fetch";

import { PanelForm } from "../PanelForm";
import { ServerPicker } from "./ServerPicker";

vi.mock("next/navigation", () => import("@/test/navigation"));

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

const FLEET = [server("s1", "web-01"), server("s2", "web-02"), server("s3", "db-01", "site-2")];

/** The picker with its value kept, as the panel form keeps it. */
function Picker({ servers = FLEET, initial = { kind: "list", ids: [] }, tries = 0, onChange = () => {} }: {
  servers?: Server[];
  initial?: PanelServers;
  tries?: number;
  onChange?: (servers: PanelServers) => void;
}) {
  const [value, setValue] = useState(initial);
  return (
    <ServerPicker
      value={value}
      onChange={(next) => {
        setValue(next);
        onChange(next);
      }}
      servers={servers}
      within={{ kind: "all" }}
      multiCustomer={false}
      tries={tries}
    />
  );
}

const chips = () => within(screen.getByRole("list", { name: "Chosen servers" })).getAllByRole("listitem").map((li) => li.textContent);

describe("ServerPicker", () => {
  it("offers every server, one site and chosen servers, and a site's list", async () => {
    const onChange = vi.fn();
    render(<Picker initial={{ kind: "all" }} onChange={onChange} />);
    const kinds = screen.getByRole("radiogroup", { name: "Servers" });
    expect(within(kinds).getAllByRole("radio").map((r) => r.textContent)).toEqual(["Every server", "One site", "Chosen servers"]);
    await userEvent.click(within(kinds).getByRole("radio", { name: "One site" }));
    expect(onChange).toHaveBeenLastCalledWith({ kind: "site", id: "site-2" });
    await userEvent.selectOptions(screen.getByLabelText("Site"), "site-1");
    expect(onChange).toHaveBeenLastCalledWith({ kind: "site", id: "site-1" });
  });

  it("offers a tag its servers carry, and follows the tag rather than the servers", async () => {
    const onChange = vi.fn();
    const tag = { id: "g1", name: "production", color: "green" as const, by_hand: true, by_rule: false };
    const tagged = [{ ...server("s1", "web-01"), tags: [tag] }, server("s2", "web-02")];
    render(<Picker servers={tagged} initial={{ kind: "all" }} onChange={onChange} />);
    const kinds = screen.getByRole("radiogroup", { name: "Servers" });
    expect(within(kinds).getAllByRole("radio").map((r) => r.textContent)).toEqual(["Every server", "With a tag", "Chosen servers"]);
    await userEvent.click(within(kinds).getByRole("radio", { name: "With a tag" }));
    expect(onChange).toHaveBeenLastCalledWith({ kind: "tag", id: "g1" });
    expect(screen.getByLabelText(/^Tag/)).toHaveDisplayValue("production");
    expect(screen.getByText("The servers with the tag at each view, those tagged later included.")).toBeInTheDocument();
  });

  it("chooses every result of the search at once", async () => {
    const onChange = vi.fn();
    render(<Picker onChange={onChange} />);
    await userEvent.type(screen.getByRole("searchbox", { name: "Find a server" }), "web");
    await userEvent.click(screen.getByRole("button", { name: "Choose the 2 results" }));
    expect(onChange).toHaveBeenLastCalledWith({ kind: "list", ids: ["s1", "s2"] });
    expect(chips()).toEqual(["web-01×", "web-02×"]);
    expect(screen.getByText("2 of at most 50")).toBeInTheDocument();
    // Every result is chosen: nothing left to add.
    expect(screen.getByRole("button", { name: "Choose the 2 results" })).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: /web-01/ })).toBeChecked();
  });

  it("stops at 50 servers and says so", async () => {
    const many = Array.from({ length: 55 }, (_, i) => server(`s${i}`, `web-${String(i).padStart(2, "0")}`, i % 2 ? "site-1" : "site-2"));
    const onChange = vi.fn();
    render(<Picker servers={many} onChange={onChange} />);
    await userEvent.click(screen.getByRole("button", { name: "Choose the 55 results" }));
    expect(onChange.mock.lastCall?.[0].ids).toHaveLength(50);
    expect(screen.getByRole("status")).toHaveTextContent("Limit of 50 servers reached: 5 results were not chosen. For more, choose a site.");
    expect(screen.getByText(/50 of at most 50/)).toBeInTheDocument();
    // The rest cannot be checked one by one either.
    expect(screen.getByRole("checkbox", { name: /web-54/ })).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: /web-00/ })).toBeChecked();
    expect(screen.getByRole("button", { name: "Choose the 55 results" })).toBeDisabled();
    // The search and the list are described by the count and the limit.
    const note = screen.getByText(/50 of at most 50/);
    expect(screen.getByRole("searchbox").getAttribute("aria-describedby")).toContain(note.id);
    expect(screen.getByRole("group", { name: "Servers to choose" }).getAttribute("aria-describedby")).toContain(note.id);
  });

  it("removes a chosen server with the button of its chip", async () => {
    const onChange = vi.fn();
    render(<Picker initial={{ kind: "list", ids: ["s1", "s2"] }} onChange={onChange} />);
    await userEvent.click(screen.getByRole("button", { name: "Remove web-01" }));
    expect(onChange).toHaveBeenLastCalledWith({ kind: "list", ids: ["s2"] });
    expect(chips()).toEqual(["web-02×"]);
    expect(screen.getByRole("checkbox", { name: /web-01/ })).not.toBeChecked();
    // Focus goes to the next chip, then to the search once none is left.
    expect(screen.getByRole("button", { name: "Remove web-02" })).toHaveFocus();
    await userEvent.click(screen.getByRole("button", { name: "Remove web-02" }));
    expect(screen.queryByRole("list", { name: "Chosen servers" })).toBeNull();
    expect(screen.getByRole("searchbox", { name: "Find a server" })).toHaveFocus();
  });

  it("names the site after each server only when they span several sites", () => {
    const { unmount } = render(<Picker servers={[server("s1", "web-01"), server("s2", "web-02")]} />);
    expect(screen.getByRole("checkbox", { name: "web-01" })).toBeInTheDocument();
    expect(screen.queryByText("paris")).toBeNull();
    unmount();
    render(<Picker />);
    expect(screen.getByRole("checkbox", { name: "web-01 paris" })).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "db-01 lyon" })).toBeInTheDocument();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    render(<Picker initial={{ kind: "list", ids: ["s1"] }} />);
    expect(screen.getByRole("radio", { name: "Serveurs choisis" })).toBeChecked();
    await userEvent.type(screen.getByRole("searchbox", { name: "Trouver un serveur" }), "0");
    expect(screen.getByRole("button", { name: "Cocher les 3 résultats" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Retirer web-01" })).toBeInTheDocument();
    expect(screen.getByText("1 sur 50 au plus")).toBeInTheDocument();
  });
});

describe("PanelForm servers", () => {
  const panel: Panel = { id: "n", title: "Server states", kind: "states", width: 2, servers: { kind: "list", ids: [] } };
  const data: DashboardData = { start: 1, end: 2, step: 1, at: 2, now: 2, panels: [{ id: "n", servers: 1, unavailable: 0, kind: "states", cells: [] }] };

  function form(onDone = vi.fn()) {
    render(<PanelForm initial={panel} isNew servers={FLEET} within={{ kind: "all" }} onDone={onDone} onCancel={() => {}} />);
    return onDone;
  }

  it("says to choose a server in the preview instead of loading", async () => {
    const fetchMock = stubFetch({
      "GET /api/dashboard-metrics": { status: 200, body: { metrics: [], instances: [] } },
      "POST /api/dashboard-data": { status: 200, body: data },
    });
    form();
    const preview = screen.getByRole("region", { name: "Preview" });
    expect(within(preview).getByText("Choose at least one server to see the preview.")).toBeInTheDocument();
    await new Promise((resolve) => setTimeout(resolve, 500));
    expect(fetchMock.mock.calls.some(([, init]) => init?.method === "POST")).toBe(false);
    // One server chosen: the panel itself comes back.
    await userEvent.click(screen.getByRole("checkbox", { name: /web-01/ }));
    expect(within(preview).queryByText("Choose at least one server to see the preview.")).toBeNull();
  });

  it("shows the error by the list, not at the bottom, and goes there", async () => {
    stubFetch({ "GET /api/dashboard-metrics": { status: 200, body: { metrics: [], instances: [] } } });
    const onDone = form();
    // No error before the form is sent.
    expect(screen.queryByRole("alert")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Add panel" }));
    expect(onDone).not.toHaveBeenCalled();
    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("Choose at least one server.");
    expect(within(screen.getByRole("group", { name: "Servers" })).getByRole("alert")).toBe(alert);
    const search = screen.getByRole("searchbox", { name: "Find a server" });
    expect(search).toHaveFocus();
    expect(search.getAttribute("aria-describedby")).toContain(alert.id);
    expect(screen.getByRole("group", { name: "Servers to choose" }).getAttribute("aria-describedby")).toContain(alert.id);
    // Choosing a server clears it, and the panel is added.
    await userEvent.click(screen.getByRole("checkbox", { name: /db-01/ }));
    expect(screen.queryByRole("alert")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Add panel" }));
    expect(onDone).toHaveBeenCalledWith(expect.objectContaining({ servers: { kind: "list", ids: ["s3"] } }));
  });
});
