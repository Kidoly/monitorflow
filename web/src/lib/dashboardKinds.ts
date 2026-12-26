import type { Panel, PanelKind } from "./api";
import { t } from "@/i18n";
import { activeLocale } from "@/i18n/locale";

import { KINDS_FOR, combineLabel, kindLabel, panelAdditive, sourceOf, withKind } from "./dashboards";
import { unitOf } from "./format";
import { shortMetric } from "./metrics";

/**
 * What a panel's values are, which decides the ways to draw them
 * (ADR-0218): a percentage, an amount that adds up across servers (bytes,
 * rates, counts), a measure that does not (a temperature, a duration), or
 * a yes or no value (up, active).
 */
export type DataClass = "ratio" | "additive" | "measure" | "upDown";

/** Metrics whose value is 1 or 0, the same names `lowIsBad` knows: up, active, loaded, installed. */
export function isUpDown(metric: string): boolean {
  return /_(up|active|loaded|installed)$/.test(shortMetric(metric));
}

/** The metric a panel draws: its own, or a table's first column, which orders it. */
function metricOf(panel: Panel): string | undefined {
  return panel.metric ?? panel.columns?.[0]?.metric;
}

/** What `panel`'s values are; null when it shows no metric (states, alerts, notes, a map). */
export function dataClassOf(panel: Panel): DataClass | null {
  const metric = metricOf(panel);
  if (sourceOf(panel) !== "metric" || !metric) return null;
  if (isUpDown(metric)) return "upDown";
  if ((panel.unit ?? unitOf(metric)) === "ratio") return "ratio";
  return panelAdditive({ ...panel, metric }) ? "additive" : "measure";
}

/** One value per server that does not add up: no columns per period, no pie of shares. */
const ALONE: readonly PanelKind[] = ["chart", "area", "heatmap", "gauge", "figure", "bars", "top", "states", "table"];

/** The ways to draw each class of values, the most useful first (ADR-0218). */
export const KINDS_BY_DATA: Record<DataClass, readonly PanelKind[]> = {
  ratio: ALONE,
  measure: ALONE,
  additive: KINDS_FOR.metric,
  upDown: ["states", "chart", "heatmap", "figure", "table"],
};

/**
 * The tiles of the panel form: the kinds suited to what the panel shows,
 * and its own kind when it is not one of them, last and marked, so
 * editing a panel never hides how it is drawn.
 */
export function kindChoices(panel: Panel): { kinds: PanelKind[]; unsuited: PanelKind[]; data: DataClass | null } {
  const data = dataClassOf(panel);
  if (data === null) return { kinds: [...KINDS_FOR[sourceOf(panel)]], unsuited: [], data };
  const suited = KINDS_BY_DATA[data];
  if (suited.includes(panel.kind)) return { kinds: [...suited], unsuited: [], data };
  return { kinds: [...suited, panel.kind], unsuited: [panel.kind], data };
}

/**
 * The panel as `kind`, as `withKind` gives it, except that a table keeps
 * drawing its first column's metric and instance instead of falling back
 * to CPU usage.
 */
export function switchKind(panel: Panel, kind: PanelKind): Panel {
  const first = panel.metric === undefined ? panel.columns?.[0] : undefined;
  if (!first || kind === "table") return withKind(panel, kind);
  const { columns: _columns, ...rest } = panel;
  void _columns;
  return withKind({ ...rest, metric: first.metric, ...(first.instance !== undefined && { instance: first.instance }) }, kind);
}

/** Display options a kind may drop, in the order the note names them. */
const OPTIONS = [
  ["thresholds", (p: Panel) => p.thresholds !== undefined],
  ["unit", (p: Panel) => p.unit !== undefined],
  ["scale", (p: Panel) => p.min !== undefined || p.max !== undefined],
  ["color", (p: Panel) => p.color !== undefined],
] as const;

/**
 * What changed, beyond the kind, when the panel went from `before` to
 * `after` by choosing another tile, as sentences for the form to show;
 * null when nothing else did. `after` carries the title the form will
 * give it, so a typed title, which stays, is never mentioned.
 */
export function kindChangeNote(before: Panel, after: Panel): string | null {
  const parts: string[] = [];
  // From a list of servers to one line per server is no news; to one value is.
  if (after.metric && after.combine !== undefined && after.combine !== before.combine && !(before.combine === undefined && after.combine === "each")) {
    const combine = combineLabel(after.combine);
    parts.push(
      after.kind === "gauge"
        ? t("dashboards.form.kindNote.gauge", { combine })
        : after.kind === "figure"
          ? t("dashboards.form.kindNote.figure", { combine })
          : t("dashboards.form.kindNote.combine", { combine }),
    );
  }
  if (after.order !== undefined && after.order !== before.order) {
    const order = t(after.order === "lowest" ? "dashboards.form.lowestFirst" : "dashboards.form.highestFirst");
    parts.push(t("dashboards.form.kindNote.order", { order }));
  }
  const dropped = OPTIONS.filter(([, has]) => has(before) && !has(after)).map(([name]) => t(`dashboards.form.kindNote.${name}`));
  if (dropped.length > 0) {
    const what = new Intl.ListFormat(activeLocale(), { type: "conjunction" }).format(dropped);
    parts.push(t("dashboards.form.kindNote.dropped", { kind: kindLabel(after.kind), what }));
  }
  if (after.title !== before.title) parts.push(t("dashboards.form.kindNote.title"));
  return parts.length > 0 ? parts.join(" ") : null;
}
