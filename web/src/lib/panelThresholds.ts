import { t } from "@/i18n";
import { activeLocale } from "@/i18n/locale";

import type { Panel } from "./api";
import { lowIsBad, panelUnit } from "./dashboards";
import { formatValue } from "./format";

/**
 * A panel's thresholds and scale as typed in its form (ADR-0214): in the
 * panel's display unit, percent for ratios, while the spec keeps the
 * metric's unit (0 to 1 for ratios).
 */

/** The number fields of a panel's values. */
export type LimitField = "warning" | "critical" | "min" | "max";

/** What each field holds, as typed: kept as is while it is not a valid value. */
export type LimitTexts = Record<LimitField, string>;

/** Why a value cannot be kept: not a number, or not a percentage. */
export type FieldProblem = "number" | "percent";

/** What is wrong with the warning and critical pair. */
export type OrderProblem = { kind: "inverted" | "equal"; message: string };

export type LimitCheck = {
  /** The valid values, in the metric's unit. */
  values: Partial<Record<LimitField, number>>;
  /** The message under each field whose value cannot be kept. */
  errors: Partial<Record<LimitField, string>>;
  /** The warning and critical are each valid but in the wrong order. */
  order?: OrderProblem;
  /** Min and max are each valid but the scale does not go up. */
  scale?: string;
  /** Whether the thresholds can be saved. */
  thresholdsOk: boolean;
  /** Whether the scale can be saved. */
  scaleOk: boolean;
};

/** Whether the panel's values are a percentage: typed from 0 to 100, stored from 0 to 1. */
export function inPercent(panel: Panel): boolean {
  return panelUnit(panel) === "ratio";
}

/** `value` cleared of float noise: 0.07 × 100 gives 7, not 7.000000000000001. */
const clean = (value: number): number => Number(value.toPrecision(12));

/** A stored value as its field shows it: 0.07 gives "7" for a percentage, 0.005 "0,5" in French. */
export function fieldText(value: number | undefined, percent: boolean): string {
  if (value === undefined || !Number.isFinite(value)) return "";
  return clean(percent ? value * 100 : value).toLocaleString(activeLocale(), { maximumFractionDigits: 20, useGrouping: false });
}

/** A plain decimal number, with a dot or a comma; the spaces of "8 000" are removed first. */
const NUMBER = /^[-+]?(\d+[.,]?\d*|[.,]\d+)(e[-+]?\d+)?$/i;

/**
 * The value typed in a field, in the metric's unit: "80" gives 0.8 for a
 * percentage, "0,5" gives 0.005. Undefined when empty, null when it is not
 * a number.
 */
export function parseField(text: string, percent: boolean): number | null | undefined {
  let bare = text.replace(/[\s\u00a0\u202f]/g, "");
  if (percent) bare = bare.replace(/%$/, "");
  if (bare === "") return undefined;
  if (!NUMBER.test(bare)) return null;
  const value = Number(bare.replace(",", "."));
  if (!Number.isFinite(value)) return null;
  return percent ? clean(value / 100) : value;
}

/** What the fields show for `panel`: its stored values in its display unit. */
export function limitTexts(panel: Panel): LimitTexts {
  const percent = inPercent(panel);
  return {
    warning: fieldText(panel.thresholds?.warning, percent),
    critical: fieldText(panel.thresholds?.critical, percent),
    min: fieldText(panel.min, percent),
    max: fieldText(panel.max, percent),
  };
}

/** A value with its unit, for a message: "80 %", "8 000 %", "2 GiB". */
export function shownValue(value: number, panel: Panel): string {
  if (!inPercent(panel)) return formatValue(value, panelUnit(panel));
  return clean(value).toLocaleString(activeLocale(), { style: "percent", maximumFractionDigits: 10 });
}

/** Whether the panel has values with thresholds and a scale: a metric drawn other than as a table. */
export function hasLimits(panel: Panel): boolean {
  return panel.metric !== undefined && panel.kind !== "table";
}

/**
 * Checks each field and the order of the pairs (ADR-0214). A percentage
 * goes from 0 to 100; other units take any finite number. Where high is
 * bad (CPU), the warning comes below the critical value; where low is bad
 * (available memory, free space), above it. Equal values are refused,
 * and so is a scale that does not go up. The scale of a ratio may pass
 * 100 %, as stacked areas do.
 */
export function checkLimits(panel: Panel, texts: LimitTexts): LimitCheck {
  const percent = inPercent(panel);
  const values: LimitCheck["values"] = {};
  const errors: LimitCheck["errors"] = {};
  for (const field of ["warning", "critical", "min", "max"] as const) {
    const value = parseField(texts[field], percent);
    if (value === undefined) continue;
    if (value === null) errors[field] = t("dashboards.thresholds.notNumber");
    else if (percent && (field === "warning" || field === "critical") && (value < 0 || value > 1)) {
      errors[field] = t("dashboards.thresholds.percent", { value: shownValue(value, panel) });
    } else values[field] = value;
  }

  const { warning, critical, min, max } = values;
  let order: OrderProblem | undefined;
  if (warning !== undefined && critical !== undefined) {
    const low = lowIsBad(panel.metric ?? "");
    const words = { warning: shownValue(warning, panel), critical: shownValue(critical, panel) };
    if (warning === critical) {
      order = { kind: "equal", message: t(low ? "dashboards.thresholds.equalLow" : "dashboards.thresholds.equalHigh", { value: words.warning }) };
    } else if (low ? critical > warning : critical < warning) {
      order = { kind: "inverted", message: t(low ? "dashboards.thresholds.lower" : "dashboards.thresholds.higher", words) };
    }
  }
  const scale =
    min !== undefined && max !== undefined && max <= min
      ? t("dashboards.thresholds.scale", { min: shownValue(min, panel), max: shownValue(max, panel) })
      : undefined;

  return {
    values,
    errors,
    order,
    scale,
    thresholdsOk: !errors.warning && !errors.critical && !order,
    scaleOk: !errors.min && !errors.max && !scale,
  };
}

/** The panel without `key`, so an absent field stays absent. */
function without<K extends keyof Panel>(panel: Panel, key: K): Panel {
  const next = { ...panel };
  delete next[key];
  return next;
}

/**
 * The panel with the thresholds and scale its fields hold, in the metric's
 * unit. A field that cannot be kept, or a pair in the wrong order, leaves
 * its values out: the preview draws the thresholds once they are valid,
 * and the form is not sent until then.
 */
export function withLimits(panel: Panel, texts: LimitTexts): Panel {
  if (!hasLimits(panel)) return panel;
  const check = checkLimits(panel, texts);
  const { warning, critical, min, max } = check.values;
  let next = without(without(without(panel, "thresholds"), "min"), "max");
  if (check.thresholdsOk && (warning !== undefined || critical !== undefined)) {
    next = { ...next, thresholds: { ...(warning !== undefined && { warning }), ...(critical !== undefined && { critical }) } };
  }
  if (check.scaleOk) next = { ...next, ...(min !== undefined && { min }), ...(max !== undefined && { max }) };
  return next;
}

/** The texts with warning and critical swapped, for "Swap them". */
export function swapped(texts: LimitTexts): LimitTexts {
  return { ...texts, warning: texts.critical, critical: texts.warning };
}
