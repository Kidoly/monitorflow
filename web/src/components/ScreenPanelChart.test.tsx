import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { Panel } from "@/lib/api";

import { ScreenPanel } from "./ScreenPanel";

const WINDOW = { start: 1_800_000_000 - 3600, end: 1_800_000_000, step: 60, at: 1_800_000_000 };

const chart: Panel = {
  id: "c",
  title: "Disk used",
  kind: "chart",
  width: 2,
  servers: { kind: "all" },
  metric: "monitorflow_disk_used_ratio",
  combine: "each",
};

describe("a chart on a screen", () => {
  it("draws eight series at most, as the dashboard page does, and says how many it left out", () => {
    const series = Array.from({ length: 11 }, (_, i) => ({
      label: `web-${String(i + 1).padStart(2, "0")}`,
      server_id: `s${i}`,
      points: [[WINDOW.start, 0.5], [WINDOW.end, 0.6]] as [number, number][],
    }));
    const { container } = render(
      <ScreenPanel panel={chart} data={{ id: "c", servers: 11, unavailable: 0, kind: "chart", series }} window={WINDOW} />,
    );
    expect(screen.getAllByRole("listitem")).toHaveLength(8);
    expect(container.querySelectorAll("[data-testid=chart-series]")).toHaveLength(8);
    expect(screen.getByText("3 more series not shown.")).toBeInTheDocument();
  });

  it("keeps the last time label inside the drawing", () => {
    const { container } = render(
      <ScreenPanel
        panel={chart}
        data={{ id: "c", servers: 1, unavailable: 0, kind: "chart", series: [{ label: "web-01", points: [[WINDOW.start, 0.5], [WINDOW.end, 0.6]] }] }}
        window={WINDOW}
      />,
    );
    const svg = container.querySelector("svg")!;
    const width = Number(svg.getAttribute("viewBox")!.split(" ")[2]);
    const labels = [...svg.querySelectorAll("text[text-anchor=middle]")];
    const lastLabel = labels[labels.length - 1]!;
    // Centred on its tick: half of "HH:MM" (about 5 characters of 0.6 em) must fit on the right.
    expect(Number(lastLabel.getAttribute("x")) + (5 * 16 * 0.6) / 2).toBeLessThanOrEqual(width);
  });
});
