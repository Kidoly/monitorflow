"use client";

import { useMemo } from "react";

import { t } from "@/i18n";
import { COMMON_METRICS } from "@/lib/dashboards";
import { metricGroups } from "@/lib/metricCatalog";
import { Combobox, type ComboboxGroup } from "@/components/ui/Combobox";

/** The Show list's value of a metric: the other choices are a source ("states", "alerts", "text", "map"). */
export const metricValue = (metric: string) => `metric:${metric}`;

/**
 * What a panel shows (ADR-0217): the health sources, then the metrics the
 * servers report, grouped and named for people, each with its unit at the
 * right and its technical name on the active option. `metrics` is null
 * while they load; `current` is the panel's metric, listed even when the
 * servers no longer report it.
 */
export function MetricPicker({
  id,
  labelledBy,
  metrics,
  current,
  value,
  onChange,
}: {
  id: string;
  labelledBy: string;
  metrics: string[] | null;
  current?: string;
  /** "states", "alerts", "text", "map" or `metric:<name>`. */
  value: string;
  onChange: (value: string) => void;
}) {
  const groups = useMemo<ComboboxGroup[]>(() => {
    const known = [...(metrics ?? []), ...(current ? [current] : [])];
    const health: ComboboxGroup = {
      key: "health",
      label: t("dashboards.form.health"),
      options: [
        { value: "states", label: t("dashboards.form.showStates") },
        { value: "alerts", label: t("dashboards.form.showAlerts") },
        { value: "text", label: t("dashboards.form.showText") },
        { value: "map", label: t("dashboards.form.showMap") },
      ],
    };
    return [
      health,
      ...metricGroups(known, COMMON_METRICS).map((group) => ({
        key: group.key,
        label: group.label,
        shortcuts: group.key === "common",
        options: group.entries.map((e) => ({
          value: metricValue(e.metric),
          label: e.label,
          chosenLabel: e.chosenLabel,
          detail: e.unitLabel,
          hint: e.metric,
          keywords: e.metric,
        })),
      })),
    ];
  }, [metrics, current]);

  return (
    <Combobox
      id={id}
      labelledBy={labelledBy}
      groups={groups}
      value={value}
      onChange={onChange}
      placeholder={t("dashboards.form.showPlaceholder")}
      note={metrics === null ? t("dashboards.form.metricsLoading") : undefined}
    />
  );
}
