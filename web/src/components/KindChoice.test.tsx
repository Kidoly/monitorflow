import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { Panel } from "@/lib/api";
import { suggestedTitle } from "@/lib/dashboards";
import { stubFetch } from "@/test/fetch";

import { KindChoice } from "./KindChoice";
import { PanelForm } from "./PanelForm";

vi.mock("next/navigation", () => import("@/test/navigation"));

afterEach(() => setActiveLocale("en"));

const cpu: Panel = {
  id: "p",
  title: "CPU usage",
  kind: "chart",
  width: 2,
  servers: { kind: "all" },
  metric: "monitorflow_cpu_usage_ratio",
  instance: "total",
  combine: "each",
};

/** The kind choice in a form that keeps the title following the choices until it is typed. */
function Harness({ initial, typed = false }: { initial: Panel; typed?: boolean }) {
  const [panel, setPanel] = useState(initial);
  return (
    <KindChoice panel={panel} titleTyped={typed} onChange={(next) => setPanel(typed ? next : { ...next, title: suggestedTitle(next) })} />
  );
}

/** The tiles' names, as a screen reader says them. */
const labels = () => screen.getAllByRole("radio").map((r) => document.getElementById(r.getAttribute("aria-labelledby")!)!.textContent);
/** The note of the kind choice (the preview has a status of its own while loading). */
const note = () => within(screen.getByRole("radiogroup", { name: "Draw as" }).closest("fieldset")!).getByRole("status");

describe("KindChoice", () => {
  it("offers the kinds suited to a percentage and says so in its heading", () => {
    render(<Harness initial={cpu} />);
    expect(screen.getByRole("group", { name: "Draw as: only those suited to a percentage are offered" })).toBeInTheDocument();
    expect(screen.getByRole("radiogroup", { name: "Draw as" })).toBeInTheDocument();
    expect(labels()).toEqual(["Chart over time", "Areas over time", "Heatmap", "Gauge", "One figure", "Bars", "Top list", "State grid", "Table"]);
  });

  it("says why in French without a dash", () => {
    setActiveLocale("fr");
    render(<Harness initial={cpu} />);
    expect(screen.getByRole("radiogroup").closest("fieldset")!.querySelector("legend")!.textContent).toBe(
      "Représentation\u00a0: seules celles adaptées à un pourcentage sont proposées",
    );
  });

  it("notes what else changed when going to a gauge, until the panel changes again", async () => {
    render(<Harness initial={cpu} />);
    const status = screen.getByRole("status");
    expect(status).toBeEmptyDOMElement();
    await userEvent.click(screen.getByRole("radio", { name: "Gauge" }));
    expect(screen.getByRole("radio", { name: "Gauge" })).toBeChecked();
    expect(status).toHaveTextContent("A gauge shows a single value: servers now combine as “Highest”. Title updated.");
    // Areas keep the combining as it is now: nothing to say.
    await userEvent.click(screen.getByRole("radio", { name: "Areas over time" }));
    expect(status).toBeEmptyDOMElement();
  });

  it("does not mention a typed title", async () => {
    render(<Harness initial={{ ...cpu, title: "Busy CPUs" }} typed />);
    await userEvent.click(screen.getByRole("radio", { name: "Gauge" }));
    expect(screen.getByRole("status")).toHaveTextContent(/^A gauge shows a single value: servers now combine as “Highest”\.$/);
  });

  it("shows a panel's own kind when it does not suit, until another is chosen", async () => {
    render(<Harness initial={{ ...cpu, kind: "pie", combine: undefined }} />);
    const pie = screen.getByRole("radio", { name: "Pie" });
    expect(pie).toBeChecked();
    expect(pie).toHaveAccessibleDescription("Not suited");
    expect(labels().at(-1)).toBe("Pie");
    await userEvent.click(screen.getByRole("radio", { name: "Chart over time" }));
    expect(screen.queryByRole("radio", { name: "Pie" })).not.toBeInTheDocument();
  });

  it("offers the kinds of a yes or no value", () => {
    render(<Harness initial={{ ...cpu, kind: "states", metric: "monitorflow_ping_up", instance: undefined, combine: undefined }} />);
    expect(screen.getByRole("group", { name: "Draw as: only those suited to a yes or no value (up, active) are offered" })).toBeInTheDocument();
    expect(labels()).toEqual(["State grid", "Chart over time", "Heatmap", "One figure", "Table"]);
  });
});

describe("PanelForm kinds", () => {
  it("edits a panel drawn in an unsuited way, and saves the gauge the note describes", async () => {
    stubFetch({
      "GET /api/dashboard-metrics": { status: 200, body: { metrics: ["monitorflow_cpu_usage_ratio"], instances: [] } },
      "GET /api/dashboard-metrics?metric=monitorflow_cpu_usage_ratio": { status: 200, body: { metrics: [], instances: ["total"] } },
      "POST /api/dashboard-data": { status: 200, body: { start: 0, end: 3600, step: 30, at: 3600, now: 3600, panels: [] } },
    });
    const onDone = vi.fn();
    const pie: Panel = { ...cpu, title: "CPU by server", kind: "pie", combine: undefined };
    render(<PanelForm initial={pie} isNew={false} servers={[]} within={{ kind: "all" }} onDone={onDone} onCancel={() => {}} />);
    expect(screen.getByRole("radio", { name: "Pie" })).toHaveAccessibleDescription("Not suited");
    await userEvent.click(screen.getByRole("radio", { name: "Gauge" }));
    // The title was typed (it differs from the suggested one), so it stays and goes unmentioned.
    expect(note()).toHaveTextContent(/^A gauge shows a single value: servers now combine as “Highest”\.$/);
    await userEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(onDone).toHaveBeenCalledWith({ ...cpu, title: "CPU by server", kind: "gauge", combine: "max" });
  });
});
