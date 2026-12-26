"use client";

import Link from "next/link";
import { type CSSProperties, type ReactNode, useLayoutEffect, useState } from "react";

import { t } from "@/i18n";
import type { ChartLine, DashboardData, Panel, PanelAlert, PanelData, ServerState } from "@/lib/api";
import { endWords } from "@/lib/dependencies";
import {
  barGradient,
  heatColor,
  levelColor,
  lowIsBad,
  panelAdditive,
  panelColor,
  panelFormat,
  panelScale,
  panelThresholds,
  panelUnit,
  stateColor,
  thresholdBands,
  worstFirst,
} from "@/lib/dashboards";
import { formatValue } from "@/lib/format";
import { metricTitle } from "@/lib/metrics";
import { formatSensorValue, isState } from "@/lib/sensors";
import { incidentTitle } from "@/lib/incidents";
import { incidentPageHref, incidentsHref, sensorHref, serverHref } from "@/lib/routes";
import { type Scope, scopedHref } from "@/lib/scope";
import { BarList } from "@/components/ui/BarList";
import { ButtonLink } from "@/components/ui/Button";
import { stacks } from "@/components/ui/ChartMarks";
import { Gauge } from "@/components/ui/Gauge";
import { Donut } from "@/components/ui/Donut";
import { Heatmap } from "@/components/ui/Heatmap";
import { StateGrid } from "@/components/ui/StateGrid";
import { Timeline } from "@/components/ui/Timeline";
import { Markdown } from "@/components/ui/Markdown";
import { Label } from "@/components/ui/StatusLabel";
import { type Threshold, TimeChart } from "@/components/ui/TimeChart";
import { formatClock, formatDay, formatDuration } from "@/components/ui/time";

import styles from "./Dashboards.module.css";
import { LiveMap } from "./MapCanvas";
import mapStyles from "./Maps.module.css";

/**
 * A chart line's name: the server (the API's label), or for servers
 * combined into one line, how they combine in the active language; the
 * API's label for it is English.
 */
export function seriesLabel(panel: Panel, line: ChartLine): string {
  if (line.server_id) return line.label;
  return panel.combine && panel.combine !== "each" ? t(`dashboards.combine.${panel.combine}`) : line.label;
}

/** How a chart over time draws its series. */
export const variantOf = (panel: Panel) => (panel.kind === "area" ? "area" : panel.kind === "columns" ? "columns" : "line");

/** The panel's thresholds as dashed lines of a chart, those its unit allows (ADR-0214). */
export function chartThresholds(panel: Panel): Threshold[] {
  const { warning, critical } = panelThresholds(panel);
  return [
    ...(warning !== undefined ? [{ severity: "warning" as const, value: warning, label: t("display.panel.warning") }] : []),
    ...(critical !== undefined ? [{ severity: "critical" as const, value: critical, label: t("display.panel.critical") }] : []),
  ];
}

/**
 * The y bounds of a chart: the panel's, else 0 to 100 % for ratios unless
 * stacked series add up beyond it.
 */
export function chartBounds(panel: Panel, lines: number): { min?: number; max?: number } {
  const ratio = panelUnit(panel) === "ratio" && !stacks(variantOf(panel), lines, panelAdditive(panel));
  return { min: panel.min ?? (ratio ? 0 : undefined), max: panel.max ?? (ratio ? 1 : undefined) };
}

/** Why a panel shows nothing, in plain words; null when it shows something. */
/** "in maintenance until 04:00 today", "silenced until …": why nobody is told of an alert (ADR-0151). */
export function quiet(alert: PanelAlert, now: Date): string {
  const when = formatDay(new Date(alert.silenced_until ?? 0), now);
  return alert.in_maintenance ? t("display.panel.inMaintenance", { when }) : t("display.panel.silenced", { when });
}

type Data<K extends PanelData["kind"]> = Extract<PanelData, { kind: K }>;

/** What a states panel's squares and key show, on a page or a screen. */
export function stateSquares(panel: Panel, data: Data<"states">, href?: (serverId: string) => string) {
  const format = panelFormat(panel);
  if (panel.metric) {
    const { min, max } = panelScale(panel, data.cells.map((c) => c.value ?? null));
    const colour = heatColor(panel, min, max);
    return {
      squares: data.cells.map((c) => {
        const value = c.value ?? null;
        const shade = value === null ? { background: "var(--border)", opacity: 1 } : colour(value);
        return {
          key: c.server_id,
          name: `${c.hostname}: ${value === null ? t("display.panel.noValue") : format(value)}`,
          color: shade.background,
          opacity: shade.opacity,
          href: href?.(c.server_id),
        };
      }),
      legend: [],
    };
  }
  const counts = new Map<string, number>();
  for (const c of data.cells) if (c.state) counts.set(c.state, (counts.get(c.state) ?? 0) + 1);
  return {
    squares: data.cells.map((c) => ({
      key: c.server_id,
      name: `${c.hostname}: ${c.state ? t(`common.state.${c.state}`) : ""}`,
      color: c.state ? stateColor(c.state) : "var(--border)",
      href: href?.(c.server_id),
    })),
    legend: [...counts].map(([state, count]) => ({
      key: state,
      label: `${count} ${t(`common.state.${state as NonNullable<(typeof data.cells)[number]["state"]>}`)}`,
      color: stateColor(state as NonNullable<(typeof data.cells)[number]["state"]>),
    })),
  };
}

/** A pie's slices, coloured by state or along the panel's palette, and the text in its middle. */
export function pieSlices(panel: Panel, data: Data<"pie">) {
  const format = panel.metric ? panelFormat(panel) : (v: number) => String(v);
  const slices = data.slices.map((s, i) => ({
    key: s.state ?? s.server_id ?? "other",
    label: s.state ? t(`common.state.${s.state}`) : s.server_id ? s.label : t("dashboards.pie.other"),
    value: s.value,
    color: s.state ? stateColor(s.state) : s.server_id ? panelColor(panel, i) : "var(--border-strong)",
  }));
  const sum = data.slices.reduce((a, s) => a + s.value, 0);
  return { slices, format, total: panel.metric ? format(sum) : String(sum) };
}

/** The ticks under a timeline: its start, middle and end. */
export function timelineTicks(start: number, end: number): [string, string, string] {
  const label = (t: number) => {
    const d = new Date(t * 1000);
    return end - start > 86_400 ? formatDay(d, new Date(end * 1000)) : formatClock(d).slice(0, 5);
  };
  return [label(start), label((start + end) / 2), label(end)];
}

/** "99.2 % without alerts". */
export const clearShare = (share: number) =>
  t("dashboards.timeline.clear", { share: formatValue(share, "ratio") });

/** A table column's heading: the metric's title, and the instance it watches. */
export function columnTitle(column: { metric: string; instance?: string }): string {
  const title = metricTitle(column.metric);
  return column.instance && column.instance !== "total" ? `${title} ${column.instance}` : title;
}

export function emptyReason(panel: Panel, data: PanelData): string | null {
  if (data.servers > 0 || data.kind === "text" || data.kind === "map") return null;
  if (data.unavailable > 0 || panel.servers.kind !== "all") {
    return t("display.panel.unavailable");
  }
  return t("display.panel.noServers");
}

/**
 * A panel's card: its title, a grey count after it, and a hint or a button
 * at the right (the mockup's card head; the foundation's Card later).
 */
function Frame({
  panel,
  children,
  note,
  meta,
  aside,
}: {
  panel: Panel;
  children: ReactNode;
  note?: ReactNode;
  meta?: ReactNode;
  aside?: ReactNode;
}) {
  return (
    <section className={styles.box} aria-label={panel.title}>
      <div className={styles.boxHead}>
        <h2 className={styles.boxTitle}>
          {panel.title}
          {meta !== undefined && <span className={styles.meta}> · {meta}</span>}
        </h2>
        {aside}
      </div>
      {children}
      {note && <p className={styles.note}>{note}</p>}
    </section>
  );
}

/** How long an alert has been open, in its largest unit as in the mockup: "10 d", "3 h", "45 min". */
export function openFor(opened: Date, now: Date): string {
  return formatDuration((now.getTime() - opened.getTime()) / 1000).split(" ").slice(0, 2).join(" ");
}

/** Problems first for the tiles, whatever order the data came in. */
const TILE_ORDER: (ServerState | undefined)[] = ["critical", "offline", "unreachable", "warning", "acknowledged", "silenced", "waiting", "ok"];
const tileRank = (state: ServerState | undefined) => {
  const rank = TILE_ORDER.indexOf(state);
  return rank === -1 ? TILE_ORDER.length : rank;
};

/** A name in the tiles: 13 px, down to 9 px for the longest to fit; below that it ends in "…". */
const NAME_SIZE = 13;
const NAME_MIN = 9;

/**
 * The font size at which every name fits on one line, as Grafana's stat
 * panel sizes its titles: one size for all, set by the longest. A name is
 * as wide as its text up to its tile's width, so its `scrollWidth` is the
 * text's width at the size shown. Null before layout (and in tests, where
 * nothing is laid out).
 */
export function fittedNameSize(names: Iterable<HTMLElement>): number | null {
  let fit = Infinity;
  for (const name of names) {
    const tile = name.parentElement;
    if (!tile) continue;
    const box = getComputedStyle(tile);
    const room = tile.clientWidth - parseFloat(box.paddingLeft) - parseFloat(box.paddingRight);
    const shown = parseFloat(getComputedStyle(name).fontSize);
    if (!(room > 0 && name.scrollWidth > 0 && shown > 0)) continue;
    // Its width at 13 px, and 2 px to spare as Grafana's calculateFontSize.
    const wide = (name.scrollWidth * NAME_SIZE) / shown + 2;
    fit = Math.min(fit, (NAME_SIZE * room) / wide);
  }
  if (fit === Infinity) return null;
  return Math.max(NAME_MIN, Math.min(NAME_SIZE, Math.floor(fit * 2) / 2));
}

/**
 * A tile per server, the problems first, all the same size whatever their
 * names (Grafana's stat panel with a value per server). The names share
 * the size at which the longest fits, measured again when the panel's
 * width, the names or the fonts change; the tooltip spells a cut name out.
 */
function ServerTiles({ label, cells, scope }: { label: string; cells: Data<"states">["cells"]; scope: Scope }) {
  const [list, setList] = useState<HTMLUListElement | null>(null);
  const [size, setSize] = useState<number | null>(null);
  const names = cells.map((cell) => cell.hostname).join("\n");
  useLayoutEffect(() => {
    if (!list) return;
    let live = true;
    const measure = () => {
      const next = live ? fittedNameSize(list.querySelectorAll<HTMLElement>(`.${styles.tileName}`)) : null;
      if (next !== null) setSize(next);
    };
    measure();
    void document.fonts?.ready.then(measure);
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", measure);
      return () => {
        live = false;
        window.removeEventListener("resize", measure);
      };
    }
    const observer = new ResizeObserver(measure);
    observer.observe(list);
    return () => {
      live = false;
      observer.disconnect();
    };
  }, [list, names]);

  return (
    <ul
      ref={setList}
      className={styles.tiles}
      aria-label={label}
      style={size === null ? undefined : ({ "--tile-name": `${size}px` } as CSSProperties)}
    >
      {[...cells]
        .sort((a, b) => tileRank(a.state) - tileRank(b.state))
        .map((cell) => {
          const state = cell.state ? t(`common.state.${cell.state}`) : "";
          return (
            <li key={cell.server_id}>
              <Link
                href={scopedHref(serverHref(cell.server_id), scope)}
                className={styles.tile}
                data-tone={stateTone(cell.state)}
                aria-label={state ? `${cell.hostname}: ${state}` : cell.hostname}
              >
                <span className={styles.tileName} title={cell.hostname}>
                  {cell.hostname}
                </span>
                <span className={styles.tileState}>{state}</span>
              </Link>
            </li>
          );
        })}
    </ul>
  );
}

/** How a server's tile is tinted: problems loud, offline a strong grey, the rest quiet. */
export function stateTone(state: ServerState | undefined): "bad" | "warn" | "info" | "ok" | "off" | "neutral" {
  switch (state) {
    case "critical":
      return "bad";
    case "warning":
      return "warn";
    case "acknowledged":
      return "info";
    case "ok":
      return "ok";
    case "offline":
      return "off";
    default:
      return "neutral";
  }
}

/**
 * "Orange beyond 80 %": what the bars' colour means, from the warning
 * threshold; below it for metrics where low is bad. Null without one.
 */
export function thresholdHint(panel: Panel): string | null {
  const { warning } = panelThresholds(panel);
  if (warning === undefined) return null;
  const value = panelFormat(panel)(warning);
  return lowIsBad(panel.metric ?? "") ? t("dashboards.panel.below", { value }) : t("dashboards.panel.beyond", { value });
}

/**
 * One panel of a dashboard with its data: a chart, a figure, a top list or
 * open alerts. `data` undefined is still loading.
 */
export function DashboardPanel({
  panel,
  data,
  window,
  scope,
}: {
  panel: Panel;
  data: PanelData | undefined;
  window: Pick<DashboardData, "start" | "end" | "step" | "at"> | undefined;
  scope: Scope;
}) {
  const metric = panel.metric ?? "";
  const format = panelFormat(panel);
  const missing =
    data && data.unavailable > 0 && data.servers > 0
      ? t("display.panel.missing", { count: data.unavailable })
      : undefined;

  // Text reads nothing: it shows without waiting for the data.
  if (panel.kind === "text") {
    return (
      <Frame panel={panel}>
        <Markdown text={panel.text ?? ""} />
      </Frame>
    );
  }
  if (!data || !window) {
    return (
      <Frame panel={panel}>
        <div className={styles.loading} aria-busy="true" role="status" aria-label={t("display.panel.loading", { title: panel.title })} />
      </Frame>
    );
  }
  if (data.kind === "error") {
    return (
      <Frame panel={panel}>
        <p className={styles.error} role="alert">
          {data.error}
        </p>
      </Frame>
    );
  }
  const empty = emptyReason(panel, data);
  if (empty) {
    return (
      <Frame panel={panel}>
        <p className={styles.muted}>{empty}</p>
      </Frame>
    );
  }

  switch (data.kind) {
    case "chart": {
      if (panel.kind === "heatmap") {
        const { min, max } = panelScale(panel, data.series.flatMap((s) => s.points.map((p) => p[1])));
        return (
          <Frame panel={panel} note={missing}>
            {data.series.length === 0 ? (
              <p className={styles.muted}>{t("display.panel.noData")}</p>
            ) : (
              <Heatmap
                label={panel.title}
                rows={worstFirst(data.series, metric).map((s) => ({
                  key: s.label,
                  name: s.label,
                  points: s.points,
                  label: s.server_id ? <Link href={scopedHref(serverHref(s.server_id), scope)}>{s.label}</Link> : s.label,
                }))}
                start={window.start}
                end={window.end}
                step={window.step}
                format={format}
                color={heatColor(panel, min, max)}
              />
            )}
          </Frame>
        );
      }
      // "One line per server" draws the worst few: say how many of them.
      const drawn = new Set(data.series.flatMap((s) => (s.server_id ? [s.server_id] : []))).size;
      const subtitle =
        panel.combine === "each" && drawn < data.servers
          ? t("display.panel.someServers", { shown: drawn, count: data.servers })
          : t("display.panel.servers", { count: data.servers });
      return (
        <div className={styles.chart}>
          <TimeChart
            title={panel.title}
            subtitle={subtitle}
            series={data.series.map((s) => ({ label: seriesLabel(panel, s), points: s.points }))}
            start={window.start}
            end={window.end}
            step={window.step}
            format={format}
            {...chartBounds(panel, data.series.length)}
            states={panel.combine === "each" && isState(panel.metric ?? "")}
            thresholds={chartThresholds(panel)}
            variant={variantOf(panel)}
            additive={panelAdditive(panel)}
            legend={panel.legend ?? true}
            color={(i) => panelColor(panel, i)}
            emptyText={t("display.panel.noData")}
            fill
          />
          {missing && <p className={styles.note}>{missing}</p>}
        </div>
      );
    }
    case "figure": {
      if (panel.kind === "gauge") {
        const { min, max } = panelScale(panel, [data.value]);
        return (
          <Frame panel={panel} note={missing}>
            <div className={styles.gauge}>
              <Gauge
                value={data.value}
                min={min}
                max={max}
                format={format}
                color={levelColor(panel, data.value)}
                bands={thresholdBands(panel, min, max)}
                label={`${panel.title}: ${data.value === null ? t("display.panel.noValue") : format(data.value)}`}
              />
            </div>
            {data.value === null && <p className={styles.muted}>{t("display.panel.noValue")}</p>}
          </Frame>
        );
      }
      return (
        <Frame panel={panel} note={missing}>
          <div className={styles.figureBlock}>
            {/* Coloured only past a threshold: a plain figure stays in the text colour. */}
            <p className={styles.figure} style={panel.thresholds && data.value !== null ? { color: levelColor(panel, data.value) } : undefined}>
              {data.value === null ? "–" : format(data.value)}
            </p>
            {/* A count says of how many servers; other figures say nothing that would repeat on every card. */}
            {data.value === null ? (
              <p className={styles.muted}>{t("display.panel.noValue")}</p>
            ) : (
              panel.combine === "count" && <p className={styles.muted}>{t("display.panel.outOf", { count: data.servers })}</p>
            )}
          </div>
        </Frame>
      );
    }
    case "top": {
      const hint = panel.kind === "bars" ? thresholdHint(panel) : null;
      const scale = panelScale(panel, data.rows.map((r) => r.value));
      return (
        <Frame panel={panel} note={missing} aside={hint && data.rows.length > 0 && <span className={styles.hint}>{hint}</span>}>
          {data.rows.length === 0 ? (
            <p className={styles.muted}>{t("display.panel.noValues")}</p>
          ) : panel.kind === "bars" ? (
            <BarList
              label={panel.title}
              {...scale}
              format={format}
              bars={data.rows.map((row) => ({
                key: `${row.server_id}/${row.instance ?? ""}`,
                value: row.value,
                color: levelColor(panel, row.value),
                gradient: barGradient(panel, row.value, scale.min, scale.max),
                label: (
                  <>
                    <Link href={scopedHref(sensorHref(row.server_id, metric, row.instance ?? ""), scope)}>{row.hostname}</Link>
                    {row.instance && !panel.instance && <span className={styles.muted}> {row.instance}</span>}
                  </>
                ),
              }))}
            />
          ) : (
            <ol className={styles.rows}>
              {data.rows.map((row) => (
                <li key={`${row.server_id}/${row.instance ?? ""}`} className={styles.row}>
                  <Link href={scopedHref(sensorHref(row.server_id, metric, row.instance ?? ""), scope)}>
                    {row.hostname}
                  </Link>
                  {/* The instance the panel watches ("total") is the same on every row. */}
                  {row.instance && !panel.instance && <span className={styles.muted}> {row.instance}</span>}
                  <span className={styles.value}>{format(row.value ?? Number.NaN)}</span>
                </li>
              ))}
            </ol>
          )}
        </Frame>
      );
    }
    case "table": {
      const columns = panel.columns ?? [];
      return (
        <Frame panel={panel} note={missing}>
          {data.rows.length === 0 ? (
            <p className={styles.muted}>{t("display.panel.noValues")}</p>
          ) : (
            <div>
              <table className={styles.table}>
                <thead>
                  <tr>
                    <th scope="col">{t("dashboards.table.server")}</th>
                    {columns.map((c, i) => (
                      <th key={i} scope="col">
                        {columnTitle(c)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {data.rows.map((row) => (
                    <tr key={row.server_id}>
                      <th scope="row">
                        <Link href={scopedHref(serverHref(row.server_id), scope)}>{row.hostname}</Link>
                      </th>
                      {columns.map((c, i) => (
                        <td key={i}>{formatSensorValue(c.metric, row.values[i] ?? null)}</td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Frame>
      );
    }
    case "text":
      return null;
    case "map":
      return (
        <Frame panel={panel}>
          <div className={mapStyles.panel}>
            <LiveMap live={data.map} mode="panel" />
          </div>
        </Frame>
      );
    case "states": {
      if (!panel.metric) {
        // By state: a tile per server with its name, as the mockup's Servers card.
        return (
          <Frame
            panel={panel}
            note={missing}
            meta={data.cells.length}
            aside={data.cells.length > 0 && <span className={styles.hint}>{t("dashboards.panel.problemsFirst")}</span>}
          >
            {data.cells.length === 0 ? (
              <p className={styles.muted}>{t("display.panel.noValues")}</p>
            ) : (
              <ServerTiles label={panel.title} cells={data.cells} scope={scope} />
            )}
          </Frame>
        );
      }
      const { squares, legend } = stateSquares(panel, data, (id) => scopedHref(serverHref(id), scope));
      return (
        <Frame panel={panel} note={missing} meta={squares.length}>
          {squares.length === 0 ? (
            <p className={styles.muted}>{t("display.panel.noValues")}</p>
          ) : (
            <StateGrid label={panel.title} squares={squares} legend={legend} />
          )}
        </Frame>
      );
    }
    case "pie": {
      const { slices, format: write, total } = pieSlices(panel, data);
      return (
        <Frame panel={panel} note={missing}>
          {slices.length === 0 ? (
            <p className={styles.muted}>{t("display.panel.noValues")}</p>
          ) : (
            <Donut label={panel.title} slices={slices} total={total} format={write} />
          )}
        </Frame>
      );
    }
    case "timeline": {
      const end = Math.max(window.end, window.at);
      return (
        <Frame panel={panel} note={missing}>
          <Timeline
            label={panel.title}
            start={window.start}
            end={end}
            share={clearShare}
            ticks={timelineTicks(window.start, end)}
            rows={data.rows.map((row) => ({
              key: row.server_id,
              label: <Link href={scopedHref(serverHref(row.server_id), scope)}>{row.hostname}</Link>,
              spans: row.spans,
            }))}
          />
        </Frame>
      );
    }
    case "alerts": {
      const now = new Date(window.at * 1000);
      const unreachable = data.unreachable ?? [];
      const count = data.alerts.length + unreachable.length;
      return (
        <Frame
          panel={panel}
          note={missing}
          meta={count}
          aside={
            <ButtonLink size="small" href={scopedHref(incidentsHref(), scope)}>
              {t("dashboards.panel.allAlerts")}
            </ButtonLink>
          }
        >
          {count === 0 ? (
            <p className={styles.muted}>{t("display.panel.noAlerts")}</p>
          ) : (
            <table className={styles.alerts}>
              <thead>
                <tr>
                  <th scope="col">{t("dashboards.panel.severity")}</th>
                  <th scope="col">{t("dashboards.panel.alert")}</th>
                  <th scope="col" className={styles.wide}>
                    {t("dashboards.table.server")}
                  </th>
                  <th scope="col">{t("dashboards.panel.since")}</th>
                  <th scope="col" className={styles.wide}>
                    <span className="visually-hidden">{t("dashboards.panel.actions")}</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {data.alerts.map((alert) => {
                  const opened = new Date(alert.opened_at);
                  const href = scopedHref(incidentPageHref(alert), scope);
                  return (
                    <tr key={alert.id}>
                      <td>
                        <Label tone={alert.severity === "critical" ? "bad" : "warn"}>
                          {alert.severity === "critical" ? t("display.panel.critical") : t("display.panel.warning")}
                        </Label>
                      </td>
                      <td>
                        <Link href={href} className={styles.alertTitle}>
                          {incidentTitle({ metric: alert.metric, instance: alert.instance })}
                        </Link>
                        <div className={`${styles.sub} ${styles.narrow}`}>{t("display.panel.on", { hostname: alert.hostname })}</div>
                        {alert.silenced_until && <div className={styles.sub}>{quiet(alert, now)}</div>}
                      </td>
                      <td className={styles.wide}>
                        <Link href={scopedHref(serverHref(alert.server_id), scope)}>{alert.hostname}</Link>
                      </td>
                      <td>
                        {openFor(opened, now)}
                        <div className={`${styles.sub} ${styles.wide}`}>{formatDay(opened, now)}</div>
                      </td>
                      <td className={styles.wide}>
                        <ButtonLink size="small" href={href} aria-label={t("dashboards.panel.viewAlert", { hostname: alert.hostname })}>
                          {t("dashboards.panel.view")}
                        </ButtonLink>
                      </td>
                    </tr>
                  );
                })}
                {unreachable.map((server) => (
                  <tr key={server.server_id}>
                    <td>
                      <Label tone="neutral">{t("common.state.unreachable")}</Label>
                    </td>
                    <td>
                      <span className={styles.alertTitle}>{t("dependencies.fleet.because", { parent: endWords(server.because) })}</span>
                      <div className={`${styles.sub} ${styles.narrow}`}>{t("display.panel.on", { hostname: server.hostname })}</div>
                    </td>
                    <td className={styles.wide}>
                      <Link href={scopedHref(serverHref(server.server_id), scope)}>{server.hostname}</Link>
                    </td>
                    <td>
                      {openFor(new Date(server.since), now)}
                      <div className={`${styles.sub} ${styles.wide}`}>{formatDay(new Date(server.since), now)}</div>
                    </td>
                    <td className={styles.wide} />
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </Frame>
      );
    }
  }
}
