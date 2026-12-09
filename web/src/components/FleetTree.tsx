"use client";

import Link from "next/link";
import { Fragment, type ReactNode, useState } from "react";

import { t } from "@/i18n";
import { type Presence, PRESENCES } from "@/lib/serverState";
import { Button } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { SelectBox } from "@/components/ui/BulkBar";
import { type Column, type SortState, type TableSelection, nextSort, sortRows } from "@/components/ui/DataTable";
import tableStyles from "@/components/ui/DataTable.module.css";
import { Icon } from "@/components/shell/icons";
import { STATUS_TONES, toneClass } from "@/components/ui/StatusLabel";

import styles from "./FleetTree.module.css";

/** Servers an open site shows before "Show N more". */
export const GROUP_PAGE = 50;

/** What a lone server is named for in its group's pills: "web-1 offline". */
const NAMED: readonly Presence[] = ["offline", "unreachable"];

/** What the tree needs of a row. */
export interface TreeRow {
  key: string;
  customer: { id: string; name: string };
  site: { id: string; name: string };
  /** Online ones may fold to one line; a group sorts by its first in {@link PRESENCES}. */
  presence: Presence;
  /** The server's name, in the pill of a group's one offline server. */
  name: string;
  href: string;
}

const rank = (row: TreeRow) => PRESENCES.indexOf(row.presence);
const online = (row: TreeRow) => row.presence === "online";

interface Group<T> {
  key: string;
  name: string;
  rows: T[];
  rank: number;
  healthy: boolean;
}

const byName = new Intl.Collator("en", { numeric: true });

function groupBy<T extends TreeRow>(rows: T[], of: (row: T) => { id: string; name: string }): Group<T>[] {
  const groups = new Map<string, Group<T>>();
  for (const row of rows) {
    const { id, name } = of(row);
    const group = groups.get(id) ?? { key: id, name, rows: [], rank: Infinity, healthy: true };
    group.rows.push(row);
    group.rank = Math.min(group.rank, rank(row));
    group.healthy &&= online(row);
    groups.set(id, group);
  }
  return [...groups.values()].sort((a, b) => a.rank - b.rank || byName.compare(a.name, b.name));
}

/**
 * The fleet as a tree: customers (only for someone who sees two), sites,
 * then servers (ADR-0130). A group where every server is online folds to
 * one line; any other opens, as does every group while `filtered`. An open
 * site lists all its servers, offline first (ADR-0197); past
 * {@link GROUP_PAGE} servers it folds the online ones behind a button,
 * unless filtered or sorted. Columns `groupedOut` disappear while grouped
 * by site. Each group line has a pill per presence, naming the server when
 * just one is offline or unreachable. One table, so the columns line up
 * and sort across groups.
 *
 * `selection` adds a checkbox per server, and one in the header for the
 * servers shown: in open groups, not folded away or behind "Show more".
 */
export function FleetTree<T extends TreeRow>({
  rows,
  columns,
  sort,
  onSortChange,
  defaultOrder,
  multiCustomer,
  filtered,
  groupedOut = [],
  presenceHref,
  selection,
}: {
  rows: T[];
  columns: Column<T>[];
  sort: SortState | null;
  onSortChange: (sort: SortState | null) => void;
  defaultOrder: (a: T, b: T) => number;
  multiCustomer: boolean;
  filtered: boolean;
  /** Keys of the columns that repeat the group, like the site. */
  groupedOut?: string[];
  /** The fleet filtered to `presence` within a site or a customer. */
  presenceHref: (presence: Presence, place: { siteId: string } | { customerId: string }) => string;
  selection?: TableSelection<T>;
}) {
  // Groups the user opened or closed, by key; the rest follow `healthy`.
  const [toggled, setToggled] = useState<Map<string, boolean>>(new Map());
  const [limits, setLimits] = useState<Map<string, number>>(new Map());
  const [unfolded, setUnfolded] = useState<Set<string>>(new Set());
  const isOpen = (group: Group<T>) => toggled.get(group.key) ?? (filtered || !group.healthy);
  const toggle = (group: Group<T>) => setToggled((m) => new Map(m).set(group.key, !isOpen(group)));

  const sites = groupBy(rows, (r) => r.site);
  const customers = multiCustomer ? groupBy(rows, (r) => r.customer) : null;
  const flat = !customers && sites.length === 1;
  const shownColumns = flat ? columns : columns.filter((c) => !groupedOut.includes(c.key));
  const span = shownColumns.length + (selection ? 1 : 0);

  function header(group: Group<T>, level: "customer" | "site", place: { siteId: string } | { customerId: string }) {
    const open = isOpen(group);
    return (
      <tr className={cx(styles.group, level === "customer" ? styles.customer : customers && styles.nested)}>
        <th colSpan={span} scope="rowgroup">
          <div className={styles.line}>
            <button type="button" className={styles.toggle} aria-expanded={open} onClick={() => toggle(group)}>
              <Icon name="chevron" className={cx(styles.chevron, !open && styles.folded)} />
              {group.name}
              <span className={styles.size}>
                {t("fleet.tree.servers", { count: group.rows.length })}
              </span>
            </button>
            <Pills rows={group.rows} href={(presence) => presenceHref(presence, place)} />
          </div>
        </th>
      </tr>
    );
  }

  /** The servers a site shows, and how many more and how many online ones it hides. */
  function shown(group: Group<T>) {
    const sorted = sortRows(group.rows, columns, sort, defaultOrder);
    // An online site someone opened shows its servers; a small site shows them all.
    const fold =
      !filtered && !sort && !group.healthy && group.rows.length > GROUP_PAGE && !unfolded.has(group.key);
    const ordered = fold ? sorted.filter((r) => !online(r)) : sorted;
    const limit = limits.get(group.key) ?? GROUP_PAGE;
    return { rows: ordered.slice(0, limit), limit, more: ordered.length - limit, online: sorted.length - ordered.length };
  }

  function servers(group: Group<T>) {
    if (!flat && !isOpen(group)) return null;
    const { rows: visible, limit, more, online: hidden } = shown(group);
    return (
      <>
        {visible.map((row) => (
          <tr key={row.key} data-row="" className={cx(selection?.selected.has(row.key) && tableStyles.picked)}>
            {selection && (
              <td className={cx(tableStyles.select, !flat && styles.indent)}>
                <SelectBox
                  label={t("ui.bulk.selectRow", { name: selection.rowLabel(row) })}
                  keys={[row.key]}
                  selected={selection.selected}
                  onChange={selection.onChange}
                />
              </td>
            )}
            {shownColumns.map((column) => (
              <td
                key={column.key}
                className={cx(column.className, !flat && !selection && column === shownColumns[0] && styles.indent)}
              >
                {column.cell(row)}
              </td>
            ))}
          </tr>
        ))}
        {more > 0 && (
          <tr>
            <td colSpan={span} className={cx(!flat && styles.indent)}>
              <Button size="small" onClick={() => setLimits((m) => new Map(m).set(group.key, limit + GROUP_PAGE))}>
                {t("fleet.tree.more", { count: Math.min(more, GROUP_PAGE), group: group.name })}
              </Button>
            </td>
          </tr>
        )}
        {more <= 0 && hidden > 0 && (
          <tr>
            <td colSpan={span} className={cx(!flat && styles.indent)}>
              <Button size="small" onClick={() => setUnfolded((u) => new Set(u).add(group.key))}>
                {flat
                  ? t("fleet.tree.online", { count: hidden })
                  : t("fleet.tree.onlineOf", { count: hidden, group: group.name })}
              </Button>
            </td>
          </tr>
        )}
      </>
    );
  }

  const site = (group: Group<T>) => (
    <tbody key={group.key}>
      {!flat && header(group, "site", { siteId: group.key })}
      {servers(group)}
    </tbody>
  );

  const openSites = customers ? sites.filter((s) => isOpen(customers.find((c) => c.key === s.rows[0]!.customer.id)!)) : sites;
  const visibleKeys = openSites.filter((s) => flat || isOpen(s)).flatMap((s) => shown(s).rows.map((r) => r.key));

  return (
    <div className={tableStyles.box}>
      <table className={cx(tableStyles.table, styles.tree)} aria-label={t("fleet.table")}>
        <thead>
          <tr>
            {selection && (
              <th className={tableStyles.select}>
                <SelectBox label={t("ui.bulk.selectAll")} keys={visibleKeys} selected={selection.selected} onChange={selection.onChange} />
              </th>
            )}
            {shownColumns.map((column) => {
              if (!column.sortValue) return <th key={column.key}>{column.header}</th>;
              const direction = sort?.key === column.key ? sort.direction : null;
              return (
                <th key={column.key} aria-sort={direction === "asc" ? "ascending" : direction === "desc" ? "descending" : "none"}>
                  <button type="button" className={tableStyles.sort} onClick={() => onSortChange(nextSort(sort, column.key))}>
                    {column.header}
                    {direction && <span aria-hidden="true">{direction === "asc" ? "↑" : "↓"}</span>}
                  </button>
                </th>
              );
            })}
          </tr>
        </thead>
        {customers
          ? customers.map((customer) => (
              <Fragment key={customer.key}>
                <tbody>{header(customer, "customer", { customerId: customer.key })}</tbody>
                {isOpen(customer) &&
                  sites.filter((s) => s.rows[0]!.customer.id === customer.key).map(site)}
              </Fragment>
            ))
          : sites.map(site)}
      </table>
    </div>
  );
}

/**
 * A pill per presence: "3 offline", or "web-1 offline" when one server is
 * offline or unreachable. Online stays plain.
 */
function Pills<T extends TreeRow>({ rows, href }: { rows: T[]; href: (presence: Presence) => string }) {
  const pills: ReactNode[] = [];
  for (const presence of PRESENCES) {
    const of = rows.filter((r) => r.presence === presence);
    if (of.length === 0) continue;
    const tinted = presence !== "online";
    const lone = of.length === 1 && NAMED.includes(presence) ? of[0]! : null;
    pills.push(
      <li key={presence}>
        <Link
          href={lone ? lone.href : href(presence)}
          className={cx(styles.pill, tinted && toneClass(STATUS_TONES.server[presence]), tinted && styles.tinted)}
        >
          <b>{lone ? lone.name : of.length}</b> {t(`fleet.tree.pill.${presence}`)}
        </Link>
      </li>,
    );
  }
  return <ul className={styles.pills}>{pills}</ul>;
}
