import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { Panel, Server } from "@/lib/api";
import { stubFetch } from "@/test/fetch";

import { PanelForm } from "../PanelForm";

vi.mock("next/navigation", () => import("@/test/navigation"));

const CPU = "monitorflow_cpu_usage_ratio";
const MEMORY = "monitorflow_memory_available_ratio";
const DISK_FREE = "monitorflow_disk_free_bytes";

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

const gauge: Panel = { id: "g", title: "Busiest CPU", kind: "gauge", width: 1, servers: { kind: "all" }, metric: CPU, instance: "total", combine: "max" };

function stub() {
  stubFetch({
    "GET /api/dashboard-metrics": { status: 200, body: { metrics: [CPU, MEMORY, DISK_FREE], instances: [] } },
    [`GET /api/dashboard-metrics?metric=${CPU}`]: { status: 200, body: { metrics: [], instances: ["total"] } },
    [`GET /api/dashboard-metrics?metric=${MEMORY}`]: { status: 200, body: { metrics: [], instances: [] } },
    [`GET /api/dashboard-metrics?metric=${DISK_FREE}`]: { status: 200, body: { metrics: [], instances: ["/"] } },
    "POST /api/dashboard-data": {
      status: 200,
      body: { start: 1_800_000_000, end: 1_800_003_600, step: 30, at: 1_800_003_600, now: 1_800_003_600, panels: [{ id: "g", servers: 1, unavailable: 0, kind: "figure", value: 0.86 }] },
    },
  });
}

function form(initial: Panel, { isNew = true, onDone = vi.fn() } = {}) {
  stub();
  render(<PanelForm initial={initial} isNew={isNew} servers={[server]} within={{ kind: "all" }} onDone={onDone} onCancel={() => {}} />);
  return onDone;
}

const add = () => screen.getByRole("button", { name: "Add panel" });

describe("Thresholds in the panel form", () => {
  it("are in the main column, in percent, labelled by the bad side", async () => {
    form(gauge);
    const section = screen.getByRole("group", { name: "Thresholds · Above is bad" });
    expect(section.closest("details")).toBeNull();
    expect(within(section).getByLabelText("Warning from")).toHaveValue("");
    expect(within(section).getByLabelText("Critical from")).toHaveAccessibleDescription("%");
    expect(screen.getByLabelText("Scale from").closest("details")).not.toBeNull();
  });

  it("speak of the low side for available memory", async () => {
    form({ ...gauge, metric: MEMORY, instance: undefined, combine: "min" });
    expect(screen.getByRole("group", { name: "Thresholds · Below is bad (memory available)" })).toBeInTheDocument();
    expect(screen.getByLabelText("Warning below")).toBeInTheDocument();
    expect(screen.getByLabelText("Critical below")).toBeInTheDocument();
  });

  it("keep the metric's unit for free space, without a percent sign", async () => {
    form({ ...gauge, metric: DISK_FREE, instance: "/", combine: "min" });
    expect(screen.getByLabelText("Warning below")).not.toHaveAccessibleDescription();
  });

  it("disable Add with its reason while the pair is the wrong way round, and swap it", async () => {
    const onDone = form(gauge);
    const warning = screen.getByLabelText("Warning from");
    const critical = screen.getByLabelText("Critical from");
    await userEvent.type(warning, "90");
    await userEvent.type(critical, "80");

    const message = "Critical (80%) must be higher than warning (90%), since above is bad here.";
    expect(screen.getByRole("alert")).toHaveTextContent(message);
    for (const field of [warning, critical]) {
      expect(field).toHaveAttribute("aria-invalid", "true");
      expect(field).toHaveAccessibleDescription(`% ${message}`);
    }
    // What was typed stays as typed.
    expect(critical).toHaveValue("80");
    expect(add()).toBeDisabled();
    expect(add()).toHaveAccessibleDescription("Fix the thresholds to add the panel.");
    expect(screen.getByText("Fix the thresholds to add the panel.")).toBeVisible();

    await userEvent.click(screen.getByRole("button", { name: "Swap them" }));
    expect(warning).toHaveValue("80");
    expect(critical).toHaveValue("90");
    expect(warning).not.toHaveAttribute("aria-invalid");
    expect(screen.queryByText("Fix the thresholds to add the panel.")).toBeNull();
    expect(add()).toBeEnabled();
    expect(add()).not.toHaveAccessibleDescription();
    await userEvent.click(add());
    expect(onDone).toHaveBeenCalledWith(expect.objectContaining({ thresholds: { warning: 0.8, critical: 0.9 } }));
  });

  it("say under the field when a value is not a number or not a percentage", async () => {
    form(gauge);
    const warning = screen.getByLabelText("Warning from");
    await userEvent.type(warning, "8000");
    expect(warning).toHaveAttribute("aria-invalid", "true");
    expect(warning).toHaveAccessibleDescription("% 8,000% is not possible: a percentage goes from 0 to 100%.");
    expect(add()).toBeDisabled();
    await userEvent.clear(warning);
    await userEvent.type(warning, "abc");
    expect(warning).toHaveAccessibleDescription("% Enter a number.");
    await userEvent.clear(warning);
    expect(warning).not.toHaveAttribute("aria-invalid");
    expect(add()).toBeEnabled();
  });

  it("show a saved threshold impossible for its unit converted, and refuse it until fixed", async () => {
    const onDone = form({ ...gauge, thresholds: { warning: 80, critical: 0.9 } }, { isNew: false });
    const warning = screen.getByLabelText("Warning from");
    expect(warning).toHaveValue("8000");
    expect(screen.getByLabelText("Critical from")).toHaveValue("90");
    expect(warning).toHaveAccessibleDescription("% 8,000% is not possible: a percentage goes from 0 to 100%.");
    const done = screen.getByRole("button", { name: "Done" });
    expect(done).toBeDisabled();
    expect(done).toHaveAccessibleDescription("Fix the thresholds to apply the changes.");
    await userEvent.clear(warning);
    await userEvent.type(warning, "80");
    await userEvent.click(done);
    expect(onDone).toHaveBeenCalledWith(expect.objectContaining({ thresholds: { warning: 0.8, critical: 0.9 } }));
  });

  it("take the scale in percent too, its end above its start", async () => {
    const onDone = form(gauge);
    await userEvent.click(screen.getByText("Advanced"));
    const from = screen.getByLabelText("Scale from");
    const to = screen.getByLabelText("Scale to");
    await userEvent.type(from, "50");
    await userEvent.type(to, "10");
    expect(to).toHaveAttribute("aria-invalid", "true");
    expect(to).toHaveAccessibleDescription("% The scale must go up: 10% is not above 50%.");
    expect(add()).toHaveAccessibleDescription("Fix the scale to add the panel.");
    await userEvent.clear(to);
    await userEvent.type(to, "90");
    await userEvent.click(add());
    expect(onDone).toHaveBeenCalledWith(expect.objectContaining({ min: 0.5, max: 0.9 }));
  });

  it("read a French decimal comma", async () => {
    setActiveLocale("fr");
    const onDone = form({ ...gauge, metric: MEMORY, instance: undefined, combine: "min", thresholds: { warning: 0.07 } });
    expect(screen.getByRole("group", { name: "Seuils · En dessous, c’est mauvais (mémoire disponible)" })).toBeInTheDocument();
    expect(screen.getByLabelText("Avertissement sous")).toHaveValue("7");
    const critical = screen.getByLabelText("Critique sous");
    await userEvent.type(critical, "0,5");
    await userEvent.click(screen.getByRole("button", { name: "Ajouter le panneau" }));
    expect(onDone).toHaveBeenCalledWith(expect.objectContaining({ thresholds: { warning: 0.07, critical: 0.005 } }));
  });
});
