"use client";

import { allInstancesLabel, instanceFieldLabel, instanceKind, instanceLabel, showsInstanceField, sortInstances } from "@/lib/metricCatalog";
import { fieldClass } from "@/components/ui/Button";

import admin from "../AdminPages.module.css";

/**
 * Which instances of the metric a panel watches, named by what they are
 * (ADR-0217): "Cœur CPU" with "Tous les cœurs", "Total", "Cœur 0"; "Point
 * de montage"; "Interface"; "Surveille" for the rest. Shown only when
 * there is a choice: the metric has several instances, or the panel
 * already watches one. No instance means all of them; `total` is the total.
 */
export function WatchesField({
  metric,
  instances,
  value,
  onChange,
}: {
  metric: string;
  /** The metric's instances on the dashboard's servers; null while they load. */
  instances: string[] | null;
  value: string | undefined;
  onChange: (instance: string | undefined) => void;
}) {
  if (!showsInstanceField(instances, value)) return null;
  const kind = instanceKind(metric);
  const choices = sortInstances([...(instances ?? []), ...(value !== undefined ? [value] : [])]);
  return (
    <label className={admin.field}>
      {instanceFieldLabel(kind)}
      <select className={fieldClass} value={value ?? ""} onChange={(e) => onChange(e.target.value || undefined)}>
        <option value="">{allInstancesLabel(kind)}</option>
        {choices.map((i) => (
          <option key={i} value={i}>
            {instanceLabel(kind, i)}
          </option>
        ))}
      </select>
    </label>
  );
}
