import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { Panel } from "@/lib/api";
import { panelScale, thresholdBands } from "@/lib/dashboards";

import { Gauge, arc, bandArcs } from "./Gauge";

const percent = (v: number) => `${Math.round(v * 100)}%`;

/** The x and y where an arc path starts and ends. */
function ends(d: string): [[number, number], [number, number]] {
  const numbers = d.match(/-?\d+(\.\d+)?/g)!.map(Number);
  return [
    [numbers[0]!, numbers[1]!],
    [numbers.at(-2)!, numbers.at(-1)!],
  ];
}

describe("Gauge bands", () => {
  it("draws a stretch given backwards from its lower end, never through the opening", () => {
    expect(arc(0.9, 0.5, 89)).toBe(arc(0.5, 0.9, 89));
    const [[x1], [x2]] = ends(arc(0.9, 0.05, 89));
    // From the left of the dial round the top to the right, as an upward stretch does.
    expect(x1).toBeLessThan(100);
    expect(x2).toBeGreaterThan(100);
  });

  it("clamps the stretches to the scale and leaves out the empty ones", () => {
    expect(
      bandArcs(
        [
          { from: 80, to: 0.5, color: "amber" },
          { from: -1, to: 0.25, color: "red" },
          { from: 2, to: 3, color: "none" },
          { from: 0.4, to: 0.4, color: "none" },
        ],
        0,
        1,
      ),
    ).toEqual([
      { a: 0.5, b: 1, color: "amber" },
      { a: 0, b: 0.25, color: "red" },
    ]);
  });

  it("draws an inverted pair of thresholds as one red stretch inside its box", () => {
    const panel: Panel = {
      id: "g",
      title: "CPU",
      kind: "gauge",
      width: 1,
      servers: { kind: "all" },
      metric: "monitorflow_cpu_usage_ratio",
      combine: "max",
      thresholds: { warning: 0.9, critical: 0.8 },
    };
    const { min, max } = panelScale(panel, [0.86]);
    render(
      <Gauge value={0.86} min={min} max={max} format={percent} color="var(--threshold-crit)" bands={thresholdBands(panel, min, max)} label="CPU: 86%" />,
    );
    const bands = screen.getAllByTestId("gauge-band");
    expect(bands).toHaveLength(1);
    expect(bands[0]).toHaveAttribute("stroke", "var(--threshold-crit)");
    expect(bands[0]).toHaveAttribute("d", arc(0.8, 1, 89));
    const dial = screen.getByRole("img", { name: "CPU: 86%" });
    expect(dial).toHaveTextContent("86%0%100%");
    expect(dial).toHaveAttribute("viewBox", "0 0 200 168");
  });

  it("keeps the end labels inside the box, clear of the dial's round caps", () => {
    render(<Gauge value={0.001} min={0} max={1} format={percent} color="red" label="CPU" />);
    const [figure, low, high] = [...screen.getByRole("img").querySelectorAll("text")];
    expect(low).toHaveAttribute("text-anchor", "start");
    expect(high).toHaveAttribute("text-anchor", "end");
    expect(Number(low!.getAttribute("x"))).toBeGreaterThanOrEqual(0);
    expect(Number(high!.getAttribute("x"))).toBeLessThanOrEqual(200);
    // The value's round cap reaches y 143 at the start of the dial; the labels' 12-unit text starts below 150.
    const [[, capY]] = ends(screen.getByTestId("gauge-value").getAttribute("d")!);
    expect(capY + 8).toBeLessThan(Number(low!.getAttribute("y")) - 12);
    expect(figure).toHaveStyle({ fontSize: "30px" });
  });

  it("writes a long figure smaller so it stays inside the dial", () => {
    render(<Gauge value={1} min={0} max={2} format={() => "953.7 MiB/s"} color="red" label="Traffic" />);
    const figure = screen.getByRole("img").querySelector("text")!;
    expect(parseFloat(figure.style.fontSize)).toBeLessThan(30);
  });
});
