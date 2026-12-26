"use client";

import Link from "next/link";
import { Fragment, type ReactNode, useEffect, useRef, useState } from "react";

import { t } from "@/i18n";
import { useUrlParams } from "@/lib/urlState";

import { SelectBox } from "./BulkBar";
import { Button } from "./Button";
import { cx } from "./cx";
import styles from "./DataTable.module.css";

export type SortDirection = "asc" | "desc";

export interface SortState {
  key: string;
  direction: SortDirection;
}

export interface Column<T> {
  /** Unique; also the sort key in the URL. */
  key: string;
  header: string;
  cell: (row: T) => ReactNode;
  /** Makes the header a sort button; rows compare by this value. */
  sortValue?: (row: T) => string | number | null;
  className?: string;
}

const collator = new Intl.Collator("en", { numeric: true });

function compareValues(a: string | number | null, b: string | number | null): number {
  if (a === b) return 0;
  // Missing values go last in both directions' natural reading.
  if (a === null) return 1;
  if (b === null) return -1;
  return typeof a === "number" && typeof b === "number" ? a - b : collator.compare(String(a), String(b));
}

/** `rows` in `sort` order, or in `defaultOrder` when unsorted. Does not mutate. */
export function sortRows<T>(
  rows: readonly T[],
  columns: Column<T>[],
  sort: SortState | null,
  defaultOrder?: (a: T, b: T) => number,
): T[] {
  const column = sort && columns.find((c) => c.key === sort.key && c.sortValue);
  if (!column || !sort) {
    return defaultOrder ? [...rows].sort(defaultOrder) : [...rows];
  }
  const sign = sort.direction === "asc" ? 1 : -1;
  return [...rows].sort((a, b) => sign * compareValues(column.sortValue!(a), column.sortValue!(b)));
}

/**
 * The sort after clicking `key`'s header: ascending, then descending, then
 * back to the table's own order (`defaultOrder`, e.g. problems first).
 */
export function nextSort(current: SortState | null, key: string): SortState | null {
  if (current?.key !== key) return { key, direction: "asc" };
  return current.direction === "asc" ? { key, direction: "desc" } : null;
}

/** `?sort=host` is ascending, `?sort=-host` descending. */
export function parseSort(value: string | null): SortState | null {
  if (!value) return null;
  return value.startsWith("-") ? { key: value.slice(1), direction: "desc" } : { key: value, direction: "asc" };
}

export function formatSort(sort: SortState | null): string | null {
  return sort && (sort.direction === "desc" ? `-${sort.key}` : sort.key);
}

/**
 * The sort order kept in the URL query `param`; null is the page's default
 * order ("Problems first"). Needs a `<Suspense>` boundary like any URL state.
 */
export function useUrlSort(param = "sort"): [SortState | null, (sort: SortState | null) => void] {
  const [params, setParams] = useUrlParams();
  return [parseSort(params.get(param)), (sort) => setParams({ [param]: formatSort(sort) })];
}

/** What a table needs to show checkboxes; see `useSelection`. */
export interface TableSelection<T> {
  selected: ReadonlySet<string>;
  onChange: (keys: readonly string[], on: boolean) => void;
  /** The row's name in "Select jellyfin". */
  rowLabel: (row: T) => string;
}

/**
 * The main cell of a row: a bold 15 px link and the 12 px grey sub-line for
 * secondary facts (OS, agent version, relay).
 */
export function PrimaryCell({ title, href, sub }: { title: ReactNode; href?: string; sub?: ReactNode }) {
  const bold = <b className={styles.title}>{title}</b>;
  return (
    <>
      {href ? <Link href={href}>{bold}</Link> : bold}
      {sub && <span className={styles.sub}>{sub}</span>}
    </>
  );
}

/**
 * A list table: 52 px rows (48 px `dense`), 40 px header, five columns or
 * fewer. Sortable columns get a `<th aria-sort>` with a button; `sort` and
 * `onSortChange` make it controlled (see `useUrlSort`), otherwise it keeps
 * its own. Without a sort, rows follow `defaultOrder` (e.g. `problemsFirst`).
 *
 * `bare` drops the border, for a table under a heading inside a box.
 *
 * `selection` adds a checkbox at the start of each row and one in the
 * header that checks the rows shown, those of the filters and pages on
 * screen, never the rest (see `useSelection` and `BulkBar`).
 *
 * Paging: rows past `pageSize` hide behind "Load more", which shows the next
 * page and moves focus to the first link of the first new row. Give
 * `onLoadMore` and `hasMore` to fetch pages from the API instead. Change the
 * table's `key` when the filters change to start again from one page.
 */
export function DataTable<T>({
  label,
  columns,
  rows,
  rowKey,
  sort: controlledSort,
  onSortChange,
  defaultOrder,
  rowActions,
  rowMuted,
  rowDetail,
  rowGroup,
  detailInset,
  pageSize = 50,
  hasMore,
  onLoadMore,
  summary,
  loading,
  dense,
  bare,
  selection,
}: {
  /** Accessible name of the table. */
  label: string;
  columns: Column<T>[];
  rows: readonly T[];
  rowKey: (row: T) => string;
  sort?: SortState | null;
  onSortChange?: (sort: SortState | null) => void;
  defaultOrder?: (a: T, b: T) => number;
  /** Buttons or links at the right end of the row. */
  rowActions?: (row: T) => ReactNode;
  /** Greys out the row (resolved, revoked). */
  rowMuted?: (row: T) => boolean;
  /** Content under the row across all columns, like command output; null for none. */
  rowDetail?: (row: T) => ReactNode;
  /**
   * The group of a row ("Needs a look · 1"): a line in small capitals opens
   * each run of rows with the same group, in the order the rows come.
   */
  rowGroup?: (row: T) => string;
  /** Draws `rowDetail` in the grey inset of command output and run logs. */
  detailInset?: boolean;
  pageSize?: number;
  hasMore?: boolean;
  onLoadMore?: () => void;
  /** The grey sentence beside "Load more": "Showing 50 of 212 incidents". */
  summary?: (shown: number, total: number) => ReactNode;
  /** First load: three skeleton rows of the real height. */
  loading?: boolean;
  dense?: boolean;
  /** No border of its own, inside a section box that has one. */
  bare?: boolean;
  /** Checkboxes to pick rows for the actions of a `BulkBar`. */
  selection?: TableSelection<T>;
}) {
  const [ownSort, setOwnSort] = useState<SortState | null>(null);
  const sort = controlledSort === undefined ? ownSort : controlledSort;
  const setSort = onSortChange ?? setOwnSort;
  // Counted past `pageSize`, which may grow with the rows: a new file in a folder shows at once.
  const [extra, setExtra] = useState(0);
  const limit = pageSize + extra;
  const focusFrom = useRef<number | null>(null);
  const body = useRef<HTMLTableSectionElement>(null);

  const ordered = sortRows(rows, columns, sort, defaultOrder);
  const shown = onLoadMore ? ordered : ordered.slice(0, limit);
  const more = onLoadMore ? Boolean(hasMore) : ordered.length > limit;
  const span = columns.length + (rowActions ? 1 : 0) + (selection ? 1 : 0);

  useEffect(() => {
    const from = focusFrom.current;
    if (from === null || shown.length <= from) return;
    focusFrom.current = null;
    body.current?.querySelectorAll<HTMLElement>(":scope > tr[data-row]")[from]?.querySelector<HTMLElement>("a, button")?.focus();
  });

  function loadMore() {
    focusFrom.current = shown.length;
    if (onLoadMore) {
      onLoadMore();
    } else {
      setExtra((n) => n + pageSize);
    }
  }

  return (
    <div>
      <div className={cx(styles.box, bare && styles.bare)}>
        <table className={cx(styles.table, dense && styles.dense)} aria-label={label} aria-busy={loading || undefined}>
          <thead>
            <tr>
              {selection && (
                <th className={styles.select}>
                  <SelectBox
                    label={t("ui.bulk.selectAll")}
                    keys={loading ? [] : shown.map(rowKey)}
                    selected={selection.selected}
                    onChange={selection.onChange}
                  />
                </th>
              )}
              {columns.map((column) => {
                if (!column.sortValue) {
                  return <th key={column.key}>{column.header}</th>;
                }
                const direction = sort?.key === column.key ? sort.direction : null;
                return (
                  <th
                    key={column.key}
                    aria-sort={direction === "asc" ? "ascending" : direction === "desc" ? "descending" : "none"}
                  >
                    <button type="button" className={styles.sort} onClick={() => setSort(nextSort(sort, column.key))}>
                      {column.header}
                      {direction && <span aria-hidden="true">{direction === "asc" ? "↑" : "↓"}</span>}
                    </button>
                  </th>
                );
              })}
              {rowActions && (
                <th className={styles.actionsHead}>
                  <span className="visually-hidden">{t("ui.table.actions")}</span>
                </th>
              )}
            </tr>
          </thead>
          <tbody ref={body}>
            {loading
              ? [70, 60, 76].map((width) => (
                  <tr key={width}>
                    {Array.from({ length: span }, (_, i) => (
                      <td key={i}>
                        <div className={styles.skel} style={{ width: i === 0 ? width : 50 + ((width * i) % 80) }} />
                      </td>
                    ))}
                  </tr>
                ))
              : shown.map((row, index) => {
                  const detail = rowDetail?.(row);
                  const group = rowGroup?.(row);
                  const opensGroup = group !== undefined && (index === 0 || rowGroup!(shown[index - 1]!) !== group);
                  return (
                    <Fragment key={rowKey(row)}>
                      {opensGroup && (
                        <tr className={styles.group}>
                          <th scope="rowgroup" colSpan={span}>
                            {group}
                          </th>
                        </tr>
                      )}
                      <tr data-row="" className={cx(rowMuted?.(row) && styles.muted, selection?.selected.has(rowKey(row)) && styles.picked)}>
                        {selection && (
                          <td className={styles.select}>
                            <SelectBox
                              label={t("ui.bulk.selectRow", { name: selection.rowLabel(row) })}
                              keys={[rowKey(row)]}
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
                        {rowActions && (
                          <td className={styles.actions}>
                            <span>{rowActions(row)}</span>
                          </td>
                        )}
                      </tr>
                      {detail != null && detail !== false && (
                        <tr className={cx(styles.detail, detailInset && styles.inset)}>
                          <td colSpan={span}>{detail}</td>
                        </tr>
                      )}
                    </Fragment>
                  );
                })}
          </tbody>
        </table>
      </div>
      {!loading && (more || summary) && (
        <div className={styles.more}>
          {more && <Button onClick={loadMore}>{t("ui.table.loadMore")}</Button>}
          {summary && <p className={styles.summary}>{summary(shown.length, ordered.length)}</p>}
        </div>
      )}
    </div>
  );
}
