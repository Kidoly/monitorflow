"use client";

import { type KeyboardEvent, type PointerEvent, type ReactNode, useId, useLayoutEffect, useState } from "react";

import { t } from "@/i18n";
import { formatNumber } from "@/lib/format";

import { niceTicks, nearestIndex, timeTicks } from "./chartScale";
import { ChartMarks, type ChartVariant, shapeSeries, stacks } from "./ChartMarks";
import { cx } from "./cx";
import { missingText } from "./Missing";
import { dateLocale } from "@/i18n/locale";

import { formatClock } from "./time";
import styles from "./TimeChart.module.css";

/** One line: `[unix seconds, value]` pairs sorted by time; null is a gap. */
export interface TimeSeries {
  label: string;
  points: [number, number | null][];
}

/** A dashed horizontal line, named in the legend: "Warning 80 %". */
export interface Threshold {
  severity: "warning" | "critical";
  value: number;
  /** "Warning"; the formatted value is appended. */
  label: string;
}

/**
 * A vertical line labelled at the top. `opened` and `resolved` are solid,
 * `now` dashed (an incident still open).
 */
export interface Marker {
  t: number;
  label: string;
  kind?: "opened" | "resolved" | "now";
}

/** A translucent band, such as the window an incident was open. */
export interface Band {
  start: number;
  /** Defaults to the end of the range: still open. */
  end?: number;
  severity: "warning" | "critical";
}

/** More series are not drawn; the palette has eight colours. */
export const MAX_SERIES = 8;

/** The drawing's width until it is measured (tests, before layout): as wide as a page. */
const UNMEASURED = 1000;
/** Rough width in pixels of a character of the chart's 12 px text, to keep labels apart. */
const CHAR = 7.2;
/** Above the plot: room for the top y label, or a row of markers' labels, two when they would touch. */
const TOP = 20;
/** Most labels to look for a place for, all of them together: a chart has two markers. */
const MAX_PLACED = 4;
/** The height of a row of markers' labels. */
const ROW = 16;
/** Under the plot: the time labels. */
const UNDER = 30;
/** Least room between two time labels, in pixels. */
const LABEL_GAP = 16;

const textWidth = (text: string) => text.length * CHAR;

/** The height of a chart `width` pixels wide: about a quarter of it, within reason. */
export const chartHeight = (width: number) => Math.round(Math.min(300, Math.max(160, width * 0.26)));

/**
 * How many of the seven time ticks to keep, as a step through them: every
 * one, every second, third or the two ends, whichever is the first whose
 * labels do not touch on a plot `plotWidth` pixels wide.
 */
export function tickStride(plotWidth: number, labelWidth: number): number {
  return [1, 2, 3, 6].find((stride) => (plotWidth * stride) / 6 >= labelWidth + LABEL_GAP) ?? 6;
}

/** Where a marker's label goes: right of its line (`start`) or left of it, on the first row or the second. */
export interface LabelPlace {
  anchor: "start" | "end";
  row: 0 | 1;
}

/**
 * Places labels (their line's x and their width, in pixels, any order) on
 * a drawing `width` wide: right of the line, else left of it, inside the
 * drawing, apart from the labels placed before them and off the lines of
 * every other one. A line starts at its label's row, so one on the second
 * row passes under the first. The first row is preferred, then the right.
 */
export function placeLabels(labels: { x: number; width: number }[], width: number): LabelPlace[] {
  const order = labels.map((_, i) => i).sort((a, b) => labels[a]!.x - labels[b]!.x);
  const span = (i: number, { anchor }: LabelPlace): [number, number] => {
    const { x, width: w } = labels[i]!;
    return anchor === "start" ? [x + 4, x + 4 + w] : [x - 4 - w, x - 4];
  };
  const crosses = (i: number, a: LabelPlace, j: number, b: LabelPlace) => {
    const [from, to] = span(i, a);
    return b.row <= a.row && labels[j]!.x > from && labels[j]!.x < to;
  };
  const apart = (i: number, a: LabelPlace, j: number, b: LabelPlace) => {
    const [from, to] = span(i, a);
    const [from2, to2] = span(j, b);
    const clear = a.row !== b.row || from >= to2 + LABEL_GAP / 2 || from2 >= to + LABEL_GAP / 2;
    return clear && !crosses(i, a, j, b) && !crosses(j, b, i, a);
  };
  const places: LabelPlace[] = [];
  const place = (at: number): boolean => {
    const i = order[at];
    if (i === undefined) return true;
    for (const row of [0, 1] as const) {
      for (const anchor of ["start", "end"] as const) {
        const next: LabelPlace = { anchor, row };
        const [from, to] = span(i, next);
        if (from < 0 || to > width || !order.slice(0, at).every((j) => apart(i, next, j, places[j]!))) continue;
        places[i] = next;
        if (place(at + 1)) return true;
      }
    }
    return false;
  };
  if (labels.length <= MAX_PLACED && place(0)) return places;
  // With no room, they overlap on the first row, towards the middle.
  return labels.map(({ x }) => ({ anchor: x > width / 2 ? "end" : "start", row: 0 }));
}

/**
 * The rendered width of `node` in CSS pixels, followed as it changes; 0
 * until it is measured. ResizeObserver where there is one, the window's
 * resize where not (old TVs, tests).
 */
function useWidth(node: Element | null): number {
  return useSide(node, "width");
}

/**
 * The rendered `side` of `node` in CSS pixels, as [`useWidth`]; measured
 * again when `again` changes, for a size that follows another one.
 */
function useSide(node: Element | null, side: "width" | "height", again?: unknown): number {
  const [size, setSize] = useState(0);
  useLayoutEffect(() => {
    if (!node) return;
    const measure = () => {
      const next = node.getBoundingClientRect()[side];
      setSize((current) => (Math.abs(current - next) < 0.5 ? current : next));
    };
    measure();
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", measure);
      return () => window.removeEventListener("resize", measure);
    }
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [node, side, again]);
  return size;
}

/**
 * A line chart drawn as SVG in a `<figure>`: five y ticks on a nice scale,
 * x ticks every sixth of the range (fewer when narrow), dashed thresholds,
 * markers and a band. The SVG is laid out in pixels at the width it is
 * shown, so its text stays 12 px in a narrow preview as on a wide page.
 * The plot is focusable: hover or ← → (Home, End, Escape) move a cursor
 * whose readout is also announced politely. Legend buttons
 * (`aria-pressed`) dim a series without removing it. Up to 8 series.
 * With `fill`, the card grows with its container: the plot takes the
 * height left, never less than its usual one, and the legend stays at
 * the bottom.
 */
export function TimeChart({
  title,
  subtitle,
  actions,
  series: allSeries,
  start: startProp,
  end: endProp,
  step,
  format = (v) => formatNumber(v),
  min,
  max,
  states: twoStates = false,
  thresholds: givenThresholds = [],
  markers = [],
  band,
  emptyText = t("ui.chart.empty"),
  note,
  below,
  footer,
  variant = "line",
  additive = true,
  legend = true,
  color = (i) => `var(--series-${i + 1})`,
  fill = false,
}: {
  title: string;
  /** Grey text beside the title: "Last 6 h · now 94.2 %". */
  subtitle?: ReactNode;
  /** Controls at the right of the title, such as the window buttons. */
  actions?: ReactNode;
  series: TimeSeries[];
  /** The x range in unix seconds; defaults to the data's. */
  start?: number;
  end?: number;
  /** Expected seconds between points; a longer gap breaks the line. */
  step?: number;
  /** Value to text, for ticks, thresholds and the readout. */
  format?: (value: number) => string;
  /** Fixed y bounds, like 0 and 100 for a percentage. */
  min?: number;
  max?: number;
  /** The values are a state, 0 or 1: the axis has these two levels only, and no line where one is the limit. */
  states?: boolean;
  thresholds?: Threshold[];
  markers?: Marker[];
  band?: Band;
  emptyText?: string;
  /** Grey words right after the thresholds in the legend: "Resolves at 83% or less". */
  note?: ReactNode;
  /** A grey line under the legend: "Thresholds changed since it opened (85% and 95% then)". */
  below?: ReactNode;
  /** At the right end of the legend row, like a "Download CSV" link. */
  footer?: ReactNode;
  /** Lines, areas or columns; areas and columns stack several series (ADR-0178). */
  variant?: ChartVariant;
  /** False draws several areas or columns over each other instead of stacking them. */
  additive?: boolean;
  /** False hides the series' names under the chart. */
  legend?: boolean;
  /** The colour of the `i`th series, a CSS value. */
  color?: (index: number) => string;
  /** Grow with the container, as a dashboard card stretched to its row. */
  fill?: boolean;
}) {
  const titleId = useId();
  const series = allSeries.slice(0, MAX_SERIES);
  const [hidden, setHidden] = useState<ReadonlySet<string>>(new Set());
  const [cursor, setCursor] = useState<number | null>(null);
  const [svg, setSvg] = useState<SVGSVGElement | null>(null);
  const measured = useWidth(svg);
  const [area, setArea] = useState<HTMLDivElement | null>(null);

  const times = [...new Set(series.flatMap((s) => s.points.map((p) => p[0])))].sort((a, b) => a - b);
  const start = startProp ?? times[0] ?? 0;
  const end = endProp ?? times[times.length - 1] ?? start + 1;
  const shaped = shapeSeries(series, variant, start, end, step, additive);
  const values = shaped.series.flatMap((s) => s.points.map((p) => p[1])).filter((v): v is number => v !== null);
  // Stacked states add up to more than one.
  const states = twoStates && !stacks(variant, series.length, additive);
  const thresholds = states ? [] : givenThresholds;
  const yTicks = states ? [0, 1] : niceTicks(
    min ?? Math.min(0, ...values, ...thresholds.map((t) => t.value)),
    max ?? Math.max(...values, ...thresholds.map((t) => t.value), (min ?? 0) + 1),
  );
  const low = yTicks[0]!;
  const high = yTicks[yTicks.length - 1]!;
  // Laid out in pixels: one unit of the viewBox is one pixel on screen.
  const width = measured > 0 ? measured : UNMEASURED;
  const usual = chartHeight(width);
  // The area's least height is the usual one, which follows the width: measured again with it.
  const areaHeight = useSide(fill ? area : null, "height", usual);
  // Filling, the plot is as tall as its area, which is at least the usual height.
  const height = fill ? Math.max(usual, areaHeight) : usual;
  const yLabels = yTicks.map((v) => (v === 0 && !states ? "0" : format(v)));
  const allTimeTicks = timeTicks(start, end);
  const timeLabelWidth = Math.max(...allTimeTicks.map((tick) => textWidth(tick.label)));
  const left = Math.max(40, Math.ceil(Math.max(...yLabels.map(textWidth)) + 14));
  // The last time label is centred on the end of the plot.
  const right = width - Math.max(8, Math.ceil(timeLabelWidth / 2) + 2);
  const bottom = height - UNDER;
  const stride = tickStride(right - left, timeLabelWidth);
  const shownTimeTicks = allTimeTicks.filter((_, i) => i % stride === 0);
  const x = (t: number) => left + ((t - start) / Math.max(end - start, 1)) * (right - left);
  const shownMarkers = markers.filter((m) => m.t >= start && m.t <= end);
  const markerPlaces = placeLabels(
    shownMarkers.map((m) => ({ x: x(m.t), width: textWidth(m.label) })),
    width,
  );
  const top = shownMarkers.length === 0 ? TOP / 2 : markerPlaces.some((p) => p.row === 1) ? TOP + ROW : TOP;
  const y = (v: number) => bottom - ((v - low) / (high - low)) * (bottom - top);
  const daily = end - start > 86_400;
  const timeText = (t: number) => {
    const d = new Date(t * 1000);
    return daily ? `${d.toLocaleDateString(dateLocale(), { day: "2-digit", month: "short" })} ${formatClock(d).slice(0, 5)}` : formatClock(d);
  };

  const summary = [
    `${title}${series.length > 1 || series[0]?.label !== title ? `: ${series.map((s) => s.label).join(", ")}` : ""}`,
    ...thresholds.map((t) => `${t.label} ${format(t.value)}`),
    ...markers.map((m) => m.label),
  ].join(". ");

  const at = cursor === null ? null : times[cursor];
  const readout =
    at === undefined || at === null
      ? []
      : series
          .filter((s) => !hidden.has(s.label))
          .map((s) => ({ s, value: s.points.find((p) => p[0] === at)?.[1] ?? null }));
  const readoutText =
    at === undefined || at === null
      ? ""
      : `${timeText(at)}, ${readout.map((r) => `${r.s.label} ${r.value === null ? t("ui.chart.noValue") : format(r.value)}`).join(", ")}`;

  function onPointerMove(event: PointerEvent<SVGRectElement>) {
    const svg = event.currentTarget.ownerSVGElement;
    const rect = svg?.getBoundingClientRect();
    if (!rect || rect.width === 0 || times.length === 0) return;
    const svgX = ((event.clientX - rect.left) / rect.width) * width;
    setCursor(nearestIndex(times, start + ((svgX - left) / (right - left)) * (end - start)));
  }

  function onKeyDown(event: KeyboardEvent<SVGRectElement>) {
    if (times.length === 0) return;
    const last = times.length - 1;
    const current = cursor ?? last;
    const next =
      event.key === "ArrowLeft" ? Math.max(0, cursor === null ? last : current - 1)
      : event.key === "ArrowRight" ? Math.min(last, cursor === null ? last : current + 1)
      : event.key === "Home" ? 0
      : event.key === "End" ? last
      : undefined;
    if (event.key === "Escape") {
      setCursor(null);
      return;
    }
    if (next === undefined) return;
    event.preventDefault();
    setCursor(next);
  }

  function toggle(label: string) {
    setHidden((current) => {
      const next = new Set(current);
      if (!next.delete(label)) next.add(label);
      return next;
    });
  }

  const header = (
    <div className={styles.head}>
      <h2 id={titleId} className={styles.title}>
        {title}
      </h2>
      {subtitle && <span className={styles.subtitle}>{subtitle}</span>}
      {actions && <div className={styles.actions}>{actions}</div>}
    </div>
  );

  if (values.length === 0) {
    return (
      <figure className={styles.figure} aria-labelledby={titleId}>
        <figcaption>{header}</figcaption>
        <p className={styles.empty}>{emptyText}</p>
      </figure>
    );
  }

  const boxWidth = 40 + 6.5 * Math.max(timeText(at ?? start).length, ...readout.map((r) => r.s.label.length + 2 + (r.value === null ? 1 : format(r.value).length)));
  const boxHeight = 24 + 16 * readout.length;
  // Beside the cursor, flipped to its left near the end, and always inside the drawing.
  const boxX =
    at === null || at === undefined
      ? 0
      : Math.max(0, Math.min(width - boxWidth, x(at) + 8 + boxWidth > right ? x(at) - 8 - boxWidth : x(at) + 8));
  const boxY = Math.max(0, Math.min(top + 40, height - boxHeight));

  // One drawing, in an area that grows when filling. A group, not an img:
  // an img's children are hidden, the focusable cursor included.
  const plot = (
    <svg ref={setSvg} className={fill ? `${styles.svg} ${styles.filled}` : styles.svg} viewBox={`0 0 ${width} ${height}`} role="group" aria-label={summary}>
      <g aria-hidden="true">
        <g className={styles.grid} strokeWidth={1}>
          {yTicks.map((v) => (
            <line key={v} x1={left} y1={y(v)} x2={right} y2={y(v)} />
          ))}
        </g>
        <g textAnchor="end">
          {yTicks.map((v, i) => (
            <text key={v} x={left - 8} y={y(v) + 4}>
              {yLabels[i]}
            </text>
          ))}
        </g>
        <g textAnchor="middle" data-testid="chart-time-ticks">
          {shownTimeTicks.map((tick) => (
            <text key={tick.t} x={x(tick.t)} y={bottom + 20}>
              {tick.label}
            </text>
          ))}
        </g>
        {band && (
          <rect
            data-testid="chart-band"
            x={x(Math.max(band.start, start))}
            y={top}
            width={Math.max(0, x(Math.min(band.end ?? end, end)) - x(Math.max(band.start, start)))}
            height={bottom - top}
            fill={band.severity === "critical" ? "var(--threshold-crit)" : "var(--threshold-warn)"}
            opacity={0.06}
          />
        )}
        {thresholds.map((t) => (
          <g key={`${t.severity}-${t.value}`} className={styles[t.severity]} data-testid="chart-threshold">
            {/* No label on the line: the legend names it, and close lines' labels overlapped. */}
            <line x1={left} y1={y(t.value)} x2={right} y2={y(t.value)} strokeDasharray="4 3" strokeWidth={1.5} />
          </g>
        ))}
        <ChartMarks
          series={shaped.series}
          variant={variant}
          step={shaped.step}
          x={x}
          y={y}
          low={low}
          right={right}
          color={color}
          className={(i) => cx(hidden.has(series[i]!.label) && styles.off)}
          lineClassName={styles.line}
        />
        {shownMarkers.map((m, i) => {
          const { anchor, row } = markerPlaces[i]!;
          return (
            <g key={`${m.label}-${m.t}`} className={styles.marker} data-testid="chart-marker">
              <line
                x1={x(m.t)}
                y1={TOP - 8 + ROW * row}
                x2={x(m.t)}
                y2={bottom}
                strokeWidth={1.5}
                strokeDasharray={m.kind === "now" ? "3 3" : undefined}
              />
              <text x={anchor === "end" ? x(m.t) - 4 : x(m.t) + 4} y={TOP - 6 + ROW * row} textAnchor={anchor}>
                {m.label}
              </text>
            </g>
          );
        })}
        {at !== null && at !== undefined && (
          <>
            <line className={styles.guide} x1={x(at)} y1={top} x2={x(at)} y2={bottom} strokeDasharray="2 2" opacity={0.5} />
            <g className={styles.readout}>
              <rect className={styles.box} x={boxX} y={boxY} width={boxWidth} height={boxHeight} rx={6} />
              <text className={styles.time} x={boxX + 8} y={boxY + 16}>
                {timeText(at)}
              </text>
              {readout.map((r, i) => (
                <g key={r.s.label}>
                  <rect
                    x={boxX + 8}
                    y={boxY + 25 + 16 * i}
                    width={10}
                    height={3}
                    fill={color(series.indexOf(r.s))}
                  />
                  <text x={boxX + 24} y={boxY + 31 + 16 * i}>
                    {r.s.label}
                    {"  "}
                    {r.value === null ? missingText("noData") : format(r.value)}
                  </text>
                </g>
              ))}
            </g>
          </>
        )}
      </g>
      <rect
        className={styles.plot}
        x={left}
        y={top}
        width={right - left}
        height={bottom - top}
        tabIndex={0}
        role="slider"
        aria-label={t("ui.chart.cursor", { title })}
        aria-valuemin={0}
        aria-valuemax={Math.max(0, times.length - 1)}
        aria-valuenow={cursor ?? times.length - 1}
        aria-valuetext={at === null || at === undefined ? t("ui.chart.noCursor") : timeText(at)}
        onPointerMove={onPointerMove}
        onPointerLeave={() => setCursor(null)}
        onKeyDown={onKeyDown}
      />
    </svg>
  );

  return (
    <figure className={fill ? `${styles.figure} ${styles.fill}` : styles.figure} aria-labelledby={titleId}>
      <figcaption>
        {header}
        <span className="visually-hidden">{summary}.</span>
      </figcaption>
      {fill ? (
        <div ref={setArea} className={styles.area} style={{ minHeight: usual }}>
          {plot}
        </div>
      ) : (
        plot
      )}
      <p className="visually-hidden" aria-live="polite">
        {readoutText}
      </p>
      <div className={styles.legend}>
        {/* A lone series is the chart's title: no legend button to repeat it. */}
        {legend && series.length > 1 && series.map((s, i) => (
          <button
            key={s.label}
            type="button"
            className={styles.toggle}
            aria-pressed={!hidden.has(s.label)}
            onClick={() => toggle(s.label)}
          >
            <i className={styles.swatch} style={{ background: color(i) }} aria-hidden="true" />
            {s.label}
          </button>
        ))}
        {thresholds.map((t) => (
          <span key={`${t.severity}-${t.value}`} className={styles.key}>
            <i
              className={styles.swatch}
              style={{ background: t.severity === "critical" ? "var(--threshold-crit)" : "var(--threshold-warn)" }}
              aria-hidden="true"
            />
            {t.label} {format(t.value)}
          </span>
        ))}
        {note && <span className={styles.subtitle}>{note}</span>}
        {allSeries.length > MAX_SERIES && (
          <span className={styles.subtitle}>{t("ui.chart.notShown", { count: allSeries.length - MAX_SERIES })}</span>
        )}
        {footer && <span className={styles.footer}>{footer}</span>}
      </div>
      {below && <p className={styles.below}>{below}</p>}
    </figure>
  );
}
