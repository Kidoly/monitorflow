import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import { buckets, niceTicks, segments, stackSeries, timeTicks } from "./chartScale";
import { chartHeight, placeLabels, tickStride, TimeChart, type TimeSeries } from "./TimeChart";

// 08:30 local time, then one sample every 10 minutes for 6 hours.
const START = new Date(2026, 9, 22, 8, 30).getTime() / 1000;
const END = START + 6 * 3600;
const samples = (f: (i: number) => number | null): [number, number | null][] =>
  Array.from({ length: 37 }, (_, i) => [START + i * 600, f(i)]);

const SERIES: TimeSeries[] = [
  { label: "/var", points: samples((i) => 70 + i * 0.7) },
  { label: "/home", points: samples((i) => (i === 3 ? null : 34)) },
];

const percent = (v: number) => `${v.toLocaleString("en", { maximumFractionDigits: 1 })} %`;

function renderChart() {
  return render(
    <TimeChart
      title="Disk used"
      subtitle="Last 6 h"
      series={SERIES}
      start={START}
      end={END}
      format={percent}
      min={0}
      max={100}
      thresholds={[
        { severity: "warning", value: 80, label: "Warning" },
        { severity: "critical", value: 90, label: "Critical" },
      ]}
      markers={[
        { t: START + 3 * 3600 + 600, label: "Opened 11:40", kind: "opened" },
        { t: END, label: "Now · open", kind: "now" },
      ]}
      band={{ start: START + 3 * 3600 + 600, severity: "critical" }}
    />,
  );
}

const live = () => document.querySelector("[aria-live=polite]")!;

/** jsdom lays nothing out: the chart's SVG is `width` pixels wide, and `resized` tells its ResizeObserver. */
function shownAt(initial: number) {
  const box = { width: initial, resized: null as (() => void) | null };
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const width = this instanceof SVGSVGElement ? box.width : 0;
    return { x: 0, y: 0, top: 0, left: 0, width, height: 0, right: width, bottom: 0, toJSON: () => ({}) } as DOMRect;
  });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: ResizeObserverCallback) {
        box.resized = () => callback([], this as unknown as ResizeObserver);
      }
      observe() {}
      disconnect() {}
    },
  );
  return box;
}

const timeLabels = () => [...screen.getByTestId("chart-time-ticks").querySelectorAll("text")];

describe("TimeChart", () => {
  it("is a figure captioned with its series and thresholds", () => {
    renderChart();
    const figure = screen.getByRole("figure", { name: "Disk used" });
    expect(within(figure).getByRole("heading", { name: "Disk used" })).toBeInTheDocument();
    expect(figure.querySelector("figcaption")).toHaveTextContent(
      "Disk used: /var, /home. Warning 80 %. Critical 90 %. Opened 11:40. Now · open.",
    );
  });

  it("draws nice y ticks, x ticks every sixth, dashed thresholds named in the legend, markers and the band", () => {
    renderChart();
    const svg = screen.getByRole("group", { name: /Disk used/ });
    const texts = [...svg.querySelectorAll("text")].map((t) => t.textContent);
    expect(texts).toEqual(expect.arrayContaining(["100 %", "75 %", "50 %", "25 %", "0"]));
    expect(texts).toEqual(expect.arrayContaining(["08:30", "09:30", "10:30", "11:30", "12:30", "13:30", "14:30"]));
    const thresholds = screen.getAllByTestId("chart-threshold");
    // Named once, in the legend: labels on close lines overlapped.
    expect(thresholds.map((t) => t.textContent)).toEqual(["", ""]);
    expect(screen.getByText("Warning 80 %")).toBeInTheDocument();
    expect(screen.getByText("Critical 90 %")).toBeInTheDocument();
    expect(thresholds[0]!.querySelector("line")).toHaveAttribute("stroke-dasharray", "4 3");
    expect(screen.getAllByTestId("chart-marker").map((m) => m.textContent)).toEqual(["Opened 11:40", "Now · open"]);
    expect(screen.getByTestId("chart-band")).toHaveAttribute("opacity", "0.06");
    // The null sample of /home breaks its line in two.
    expect(screen.getAllByTestId("chart-series")[1]!.querySelectorAll("polyline")).toHaveLength(2);
  });

  it("lays itself out in pixels at the width it is shown, with fewer time ticks when narrow", () => {
    const box = shownAt(300);
    renderChart();
    const svg = screen.getByRole("group", { name: /Disk used/ });
    // One unit is one pixel, so the 12 px text is 12 px on screen.
    expect(svg).toHaveAttribute("viewBox", "0 0 300 160");
    expect(timeLabels().map((t) => t.textContent)).toEqual(["08:30", "10:30", "12:30", "14:30"]);
    const xs = timeLabels().map((t) => Number(t.getAttribute("x")));
    // "08:30" is about 36 px wide: neighbours stay well apart.
    xs.slice(1).forEach((x, i) => expect(x - xs[i]!).toBeGreaterThan(52));
    expect(Math.max(...xs) + 18).toBeLessThanOrEqual(300);

    box.width = 1000;
    act(() => box.resized!());
    expect(svg).toHaveAttribute("viewBox", "0 0 1000 260");
    expect(timeLabels()).toHaveLength(7);
  });

  it("with fill, takes the height its card gives it, never less than its usual one", () => {
    // jsdom lays nothing out: the SVG is 600 px wide and the area holding it `area.height` high.
    const area = { height: 400 };
    const observers: (() => void)[] = [];
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      const width = this instanceof SVGSVGElement ? 600 : 0;
      const height = this.firstElementChild instanceof SVGSVGElement ? area.height : 0;
      return { x: 0, y: 0, top: 0, left: 0, width, height, right: width, bottom: height, toJSON: () => ({}) } as DOMRect;
    });
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: ResizeObserverCallback) {
          observers.push(() => callback([], this as unknown as ResizeObserver));
        }
        observe() {}
        disconnect() {}
      },
    );
    render(<TimeChart title="Disk used" series={SERIES} start={START} end={END} format={percent} fill />);
    const svg = screen.getByRole("group", { name: /Disk used/ });
    expect(svg).toHaveAttribute("viewBox", "0 0 600 400");

    area.height = 100;
    act(() => observers.forEach((resized) => resized()));
    expect(svg).toHaveAttribute("viewBox", `0 0 600 ${chartHeight(600)}`);
  });

  it("follows the window's size where there is no ResizeObserver", () => {
    const box = shownAt(1000);
    vi.stubGlobal("ResizeObserver", undefined);
    renderChart();
    expect(timeLabels()).toHaveLength(7);
    box.width = 180;
    act(() => {
      fireEvent(window, new Event("resize"));
    });
    expect(screen.getByRole("group", { name: /Disk used/ })).toHaveAttribute("viewBox", "0 0 180 160");
    expect(timeLabels().map((t) => t.textContent)).toEqual(["08:30", "11:30", "14:30"]);
  });

  it("puts a marker's label on a second row rather than over another", () => {
    shownAt(1000);
    const { unmount } = renderChart();
    const rows = () => screen.getAllByTestId("chart-marker").map((m) => m.querySelector("text")!.getAttribute("y"));
    expect(rows()).toEqual(["14", "14"]);
    unmount();
    shownAt(320);
    renderChart();
    // "Opened 11:40" and "Now · open" no longer fit side by side.
    expect(rows()).toEqual(["14", "30"]);
    const now = screen.getAllByTestId("chart-marker")[1]!.querySelector("text")!;
    expect(now).toHaveAttribute("text-anchor", "end");
  });

  it("keeps the readout inside a narrow chart", async () => {
    const user = userEvent.setup();
    shownAt(240);
    renderChart();
    screen.getByRole("slider").focus();
    for (const key of ["{Home}", "{End}"]) {
      await user.keyboard(key);
      const box = document.querySelector("rect[rx='6']")!;
      const left = Number(box.getAttribute("x"));
      expect(left).toBeGreaterThanOrEqual(0);
      expect(left + Number(box.getAttribute("width"))).toBeLessThanOrEqual(240);
      expect(Number(box.getAttribute("y")) + Number(box.getAttribute("height"))).toBeLessThanOrEqual(160);
    }
  });

  it("moves a cursor with the keyboard and announces the readout", async () => {
    const user = userEvent.setup();
    renderChart();
    const plot = screen.getByRole("slider", { name: /arrow keys move the cursor/ });
    expect(plot).toHaveAttribute("tabindex", "0");
    await user.tab();
    expect(plot).toHaveFocus();

    await user.keyboard("{ArrowLeft}");
    // The first key puts the cursor on the latest sample.
    expect(live()).toHaveTextContent("14:30:00, /var 95.2 %, /home 34 %");
    await user.keyboard("{ArrowLeft}");
    expect(live()).toHaveTextContent("14:20:00, /var 94.5 %, /home 34 %");
    await user.keyboard("{Home}");
    expect(live()).toHaveTextContent("08:30:00, /var 70 %, /home 34 %");
    await user.keyboard("{ArrowRight}{ArrowRight}{ArrowRight}");
    expect(live()).toHaveTextContent("09:00:00, /var 72.1 %, /home no value");
    expect(plot).toHaveAttribute("aria-valuetext", "09:00:00");
    await user.keyboard("{Escape}");
    expect(live()).toHaveTextContent("");
  });

  it("toggles a series from its legend button without removing it", async () => {
    const user = userEvent.setup();
    renderChart();
    const home = screen.getByRole("button", { name: "/home" });
    expect(home).toHaveAttribute("aria-pressed", "true");
    await user.click(home);
    expect(home).toHaveAttribute("aria-pressed", "false");
    expect(screen.getAllByTestId("chart-series")).toHaveLength(2);
    expect(screen.getAllByTestId("chart-series")[1]!.getAttribute("class")).toMatch(/off/);

    // A hidden series leaves the readout.
    screen.getByRole("slider").focus();
    await user.keyboard("{End}");
    expect(live()).toHaveTextContent("14:30:00, /var 95.2 %");
    expect(live()).not.toHaveTextContent("/home");
  });

  it("draws at most eight series", () => {
    const many = Array.from({ length: 10 }, (_, i) => ({ label: `cpu${i}`, points: samples(() => i) }));
    render(<TimeChart title="CPU" series={many} />);
    expect(screen.getAllByTestId("chart-series")).toHaveLength(8);
    expect(screen.getByText("2 more series not shown.")).toBeInTheDocument();
  });

  it("has no legend button for a lone series, which the title names", () => {
    render(<TimeChart title="Memory available" series={[{ label: "Average", points: samples(() => 1) }]} />);
    expect(screen.queryByRole("button", { name: "Average" })).toBeNull();
    expect(screen.queryByText("Average")).toBeNull();
  });

  it("follows the thresholds of its legend with a grey note, and a grey line under it", () => {
    render(
      <TimeChart
        title="Disk used"
        series={[{ label: "/var", points: samples(() => 80) }]}
        thresholds={[{ severity: "warning", value: 85, label: "Warning" }]}
        format={percent}
        note="Resolves at 83 % or less"
        below="Thresholds changed since it opened (90 % then)"
      />,
    );
    const figure = screen.getByRole("figure", { name: "Disk used" });
    expect(figure).toHaveTextContent("Warning 85 %Resolves at 83 % or lessThresholds changed since it opened (90 % then)");
    // A line of its own, after the legend.
    expect(screen.getByText("Thresholds changed since it opened (90 % then)").tagName).toBe("P");
  });

  it("says in French how many series it left out", () => {
    setActiveLocale("fr");
    try {
      const many = Array.from({ length: 10 }, (_, i) => ({ label: `cpu${i}`, points: samples(() => i) }));
      render(<TimeChart title="CPU" series={many} />);
      expect(screen.getByText("2 autres séries non affichées.")).toBeInTheDocument();
    } finally {
      setActiveLocale("en");
    }
  });

  it("says when there is nothing to draw", () => {
    render(<TimeChart title="CPU" series={[{ label: "cpu", points: [[START, null]] }]} emptyText="No data yet." />);
    expect(screen.getByText("No data yet.")).toBeInTheDocument();
    expect(screen.queryByRole("slider")).not.toBeInTheDocument();
  });
});

describe("chart scales", () => {
  it("picks five round y ticks", () => {
    expect(niceTicks(0, 100)).toEqual([0, 25, 50, 75, 100]);
    expect(niceTicks(0, 6.8)).toEqual([0, 2, 4, 6, 8]);
    expect(niceTicks(0, 0.9)).toEqual([0, 0.25, 0.5, 0.75, 1]);
    expect(niceTicks(-3, 7)).toEqual([-5, 0, 5, 10, 15]);
    expect(niceTicks(5, 5)).toHaveLength(5);
  });

  it("labels x ticks HH:MM up to a day and DD MMM beyond", () => {
    expect(timeTicks(START, END).map((t) => t.label)).toEqual(["08:30", "09:30", "10:30", "11:30", "12:30", "13:30", "14:30"]);
    const week = timeTicks(START, START + 6 * 86_400).map((t) => t.label);
    expect(week[0]).toBe("22 Oct");
    expect(week[6]).toBe("28 Oct");
    setActiveLocale("fr");
    try {
      expect(timeTicks(START, START + 6 * 86_400)[0]!.label).toBe("22 oct.");
    } finally {
      setActiveLocale("en");
    }
  });

  it("stacks series time by time, a missing value adding nothing", () => {
    const stacked = stackSeries(
      [
        { label: "a", points: [[0, 1], [10, 2]] },
        { label: "b", points: [[0, 3], [10, null]] },
        { label: "c", points: [[0, 1], [10, 1]] },
      ],
      true,
    );
    expect(stacked.map((s) => s.points)).toEqual([
      [[0, 1], [10, 2]],
      [[0, 4], [10, null]],
      [[0, 5], [10, 3]],
    ]);
    expect(stacked[2]!.base).toEqual([4, 2]);
    expect(stackSeries([{ label: "a", points: [[0, 5]] }], false)[0]!.base).toEqual([0]);
  });

  it("gathers points into wider columns, averaging each", () => {
    const points: [number, number | null][] = Array.from({ length: 12 }, (_, i) => [i * 10, i < 6 ? 1 : i === 11 ? null : 3]);
    expect(buckets(points, 0, 120, 10, 3)).toEqual({ points: [[0, 1], [40, 2], [80, 3]], width: 40 });
    expect(buckets(points, 0, 120, 10, 60).width).toBe(10);
  });

  it("draws areas and columns as well as lines", () => {
    const series = [
      { label: "web-1", points: [[START, 1], [START + 60, 2]] as [number, number][] },
      { label: "web-2", points: [[START, 2], [START + 60, 1]] as [number, number][] },
    ];
    const { container, unmount } = render(<TimeChart title="Memory" series={series} step={60} variant="area" />);
    expect(container.querySelectorAll("polygon")).toHaveLength(2);
    unmount();
    const columns = render(<TimeChart title="Memory" series={series} step={60} variant="columns" legend={false} />);
    expect(columns.container.querySelectorAll("[data-testid=chart-series] rect")).toHaveLength(4);
    // No legend: the lines are not named under the chart.
    expect(screen.queryByRole("button", { name: "web-1" })).toBeNull();
    columns.unmount();
    // Percentages overlap rather than add up: the scale stops at the highest value.
    render(<TimeChart title="CPU" series={series} step={60} variant="area" additive={false} />);
    expect(screen.getByText("2")).toBeInTheDocument();
    expect(screen.queryByText("3")).toBeNull();
  });

  it("keeps every time tick that fits, and a readable height", () => {
    // A 6 h range on a wide page, a panel, the panel form's preview, a phone.
    expect(tickStride(900, 36)).toBe(1);
    expect(tickStride(300, 36)).toBe(2);
    expect(tickStride(150, 36)).toBe(3);
    expect(tickStride(80, 36)).toBe(6);
    expect(chartHeight(1000)).toBe(260);
    expect(chartHeight(300)).toBe(160);
    expect(chartHeight(2000)).toBe(300);
  });

  it("places markers' labels beside their line, inside the drawing, apart", () => {
    // Room for both on the first row; the last flips left of its line at the end.
    expect(placeLabels([{ x: 100, width: 80 }, { x: 600, width: 80 }], 600)).toEqual([
      { anchor: "start", row: 0 },
      { anchor: "end", row: 0 },
    ]);
    // Given in any order, answered in that order.
    expect(placeLabels([{ x: 260, width: 80 }, { x: 100, width: 80 }], 400)).toEqual([
      { anchor: "start", row: 0 },
      { anchor: "start", row: 0 },
    ]);
    // Too close: the second goes on the second row.
    expect(placeLabels([{ x: 100, width: 80 }, { x: 150, width: 80 }], 400)).toEqual([
      { anchor: "start", row: 0 },
      { anchor: "start", row: 1 },
    ]);
    // Just opened, both at the right end: neither line passes through the other's text.
    expect(placeLabels([{ x: 575, width: 86 }, { x: 580, width: 94 }], 600)).toEqual([
      { anchor: "end", row: 1 },
      { anchor: "end", row: 0 },
    ]);
    // Wider than the drawing: it stays on the first row.
    expect(placeLabels([{ x: 50, width: 500 }], 300)).toEqual([{ anchor: "start", row: 0 }]);
  });

  it("breaks lines at nulls and long gaps", () => {
    expect(segments([[0, 1], [10, null], [20, 2], [30, 3], [100, 4]], 10)).toEqual([[[0, 1]], [[20, 2], [30, 3]], [[100, 4]]]);
  });
});
