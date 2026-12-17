"use client";

import { Fragment, useState } from "react";

import { t } from "@/i18n";
import { Button } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { SelectBox } from "@/components/ui/BulkBar";
import { type Column, type SortState, type TableSelection, nextSort, sortRows } from "@/components/ui/DataTable";
import tableStyles from "@/components/ui/DataTable.module.css";

import styles from "./FleetTable.module.css";

/** Servers a group shows before "Show N more". */
export const GROUP_PAGE = 50;

/** The two groups of the fleet, in their order on screen. */
export type FleetGroup = "look" | "online";
const GROUPS: readonly FleetGroup[] = ["look", "online"];

/**
 * The fleet's table (ADR-0204): the servers that need a look first, then
 * the online ones, each run opened by a line in small capitals with its
 * count ("Needs a look · 1"). A sort orders the servers within each group;
 * without one they follow `defaultOrder`. Each group shows
 * {@link GROUP_PAGE} servers, then a button for the next ones.
 *
 * `selection` adds a checkbox per server, and one in the header for the
 * servers shown, never those behind "Show more".
 *
 * To replace with `DataTable`'s `rowGroup` once the shared components have
 * it: the rows then come sorted by group first.
 */
export function FleetTable<T>({
  label,
  rows,
  rowKey,
  group,
  columns,
  sort,
  onSortChange,
  defaultOrder,
  selection,
}: {
  label: string;
  rows: T[];
  rowKey: (row: T) => string;
  group: (row: T) => FleetGroup;
  columns: Column<T>[];
  sort: SortState | null;
  onSortChange: (sort: SortState | null) => void;
  defaultOrder: (a: T, b: T) => number;
  selection?: TableSelection<T>;
}) {
  const [limits, setLimits] = useState<Map<FleetGroup, number>>(new Map());
  const span = columns.length + (selection ? 1 : 0);
  const sorted = sortRows(rows, columns, sort, defaultOrder);
  const groups = GROUPS.map((key) => {
    const all = sorted.filter((row) => group(row) === key);
    const limit = limits.get(key) ?? GROUP_PAGE;
    return { key, count: all.length, shown: all.slice(0, limit), limit, more: all.length - limit };
  }).filter((g) => g.count > 0);
  const visibleKeys = groups.flatMap((g) => g.shown.map(rowKey));

  return (
    <div className={tableStyles.box}>
      <table className={cx(tableStyles.table, styles.table)} aria-label={label}>
        <thead>
          <tr>
            {selection && (
              <th className={tableStyles.select}>
                <SelectBox label={t("ui.bulk.selectAll")} keys={visibleKeys} selected={selection.selected} onChange={selection.onChange} />
              </th>
            )}
            {columns.map((column) => {
              if (!column.sortValue) return <th key={column.key} className={column.className}>{column.header}</th>;
              const direction = sort?.key === column.key ? sort.direction : null;
              return (
                <th key={column.key} className={column.className} aria-sort={direction === "asc" ? "ascending" : direction === "desc" ? "descending" : "none"}>
                  <button type="button" className={tableStyles.sort} onClick={() => onSortChange(nextSort(sort, column.key))}>
                    {column.header}
                    {direction && <span aria-hidden="true">{direction === "asc" ? "↑" : "↓"}</span>}
                  </button>
                </th>
              );
            })}
          </tr>
        </thead>
        <tbody>
          {groups.map((g) => (
            <Fragment key={g.key}>
              <tr className={styles.group}>
                <th colSpan={span} scope="rowgroup">
                  {t(`fleet.group.${g.key}`, { count: g.count })}
                </th>
              </tr>
              {g.shown.map((row) => {
                const key = rowKey(row);
                return (
                  <tr key={key} data-row="" className={cx(selection?.selected.has(key) && tableStyles.picked)}>
                    {selection && (
                      <td className={tableStyles.select}>
                        <SelectBox
                          label={t("ui.bulk.selectRow", { name: selection.rowLabel(row) })}
                          keys={[key]}
                          selected={selection.selected}
                          onChange={selection.onChange}
                        />
                      </td>
                    )}
                    {columns.map((column) => (
                      <td key={column.key} className={column.className}>
                        {column.cell(row)}
                      </td>
                    ))}
                  </tr>
                );
              })}
              {g.more > 0 && (
                <tr>
                  <td colSpan={span}>
                    <Button size="small" onClick={() => setLimits((m) => new Map(m).set(g.key, g.limit + GROUP_PAGE))}>
                      {t("fleet.group.more", { count: Math.min(g.more, GROUP_PAGE) })}
                    </Button>
                  </td>
                </tr>
              )}
            </Fragment>
          ))}
        </tbody>
      </table>
    </div>
  );
}
