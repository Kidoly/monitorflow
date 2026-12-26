"use client";

import {
  memo,
  useCallback,
  useDeferredValue,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from "react";

import { t } from "@/i18n";
import type { ImportItem, ImportList } from "@/lib/api";
import {
  LISTS,
  grouped,
  itemSearch,
  itemTitles,
  kindHeading,
  noteText,
  originKind,
  tickable,
} from "@/lib/imports";
import { formatNumber } from "@/lib/format";

import { Button } from "../ui/Button";
import { cx } from "../ui/cx";
import { SearchField } from "../ui/SearchField";
import { Label } from "../ui/StatusLabel";
import type { Tone } from "../ui/tone";
import styles from "./Imports.module.css";

export const LIST_TONES: Record<ImportList, Tone> = {
  exact: "ok",
  approximated: "warn",
  not_movable: "neutral",
};

/**
 * Lines a group shows at first, and adds each time: a large installation
 * has tens of thousands of items, too many for one page. Ticks and counts
 * are of every item, shown or not.
 */
export const LINES = 50;

type TitleOf = (item: ImportItem) => string;
type OnTick = (ids: readonly string[], on: boolean) => void;

const NONE: ReadonlySet<string> = new Set();

/** The items of an import in their three lists, with a search when they are many. Ticked only with `onTick`. */
export function ItemLists({
  items,
  out = NONE,
  unticked = NONE,
  onTick,
}: {
  items: ImportItem[];
  /** IDs left out: unticked, or needing one that is. */
  out?: ReadonlySet<string>;
  unticked?: ReadonlySet<string>;
  /** Kept between renders, so that a tick draws only the lines it changes. */
  onTick?: OnTick;
}) {
  const [text, setText] = useState("");
  const query = useDeferredValue(text.trim());
  const titleOf = useMemo(() => itemTitles(items), [items]);
  const search = useMemo(() => itemSearch(items, titleOf), [items, titleOf]);
  const found = useMemo(() => search(query), [search, query]);
  const lists = useMemo(
    () => LISTS.map((list) => ({ list, groups: grouped(found, list) })),
    [found],
  );
  return (
    <>
      {items.length > LINES && (
        <div className={styles.search} role="search">
          <SearchField
            label={t("imports.search")}
            placeholder={t("imports.searchHint")}
            width={340}
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
          <span className={styles.note} role="status">
            {query !== "" &&
              (found.length > 0
                ? t("imports.found", { count: found.length })
                : t("imports.foundNone"))}
          </span>
        </div>
      )}
      {lists.map(({ list, groups }) => (
        <ListSection
          key={list}
          list={list}
          groups={groups}
          query={query}
          titleOf={titleOf}
          out={out}
          unticked={unticked}
          onTick={onTick}
        />
      ))}
    </>
  );
}

function ListSection({
  list,
  groups,
  query,
  ...ticks
}: {
  list: ImportList;
  groups: { kind: string; items: ImportItem[] }[];
  query: string;
  titleOf: TitleOf;
  out: ReadonlySet<string>;
  unticked: ReadonlySet<string>;
  onTick?: OnTick;
}) {
  const titleId = useId();
  if (groups.length === 0) return null;
  // Another search starts again from the first lines.
  const shown = groups.map((group) => (
    <Group
      key={`${group.kind} ${query}`}
      kind={group.kind}
      items={group.items}
      searching={query !== ""}
      {...ticks}
    />
  ));
  return (
    <section className={styles.box} aria-labelledby={titleId}>
      <h2 id={titleId} className={styles.title}>
        <Label tone={LIST_TONES[list]}>{t(`imports.list.${list}`)}</Label>
      </h2>
      <p className={styles.note}>{t(`imports.listNote.${list}`)}</p>
      {list === "not_movable" ? (
        // What stays behind is often long: one line says how much, the list
        // opens on demand, or when a search finds something in it.
        <details
          key={query === "" ? "all" : "found"}
          className={styles.more}
          open={query !== ""}
        >
          <summary>
            {t("imports.showLines", {
              count: groups.reduce((n, g) => n + g.items.length, 0),
            })}
          </summary>
          {shown}
        </details>
      ) : (
        shown
      )}
    </section>
  );
}

function Group({
  kind,
  items,
  searching,
  titleOf,
  out,
  unticked,
  onTick,
}: {
  kind: string;
  items: ImportItem[];
  searching: boolean;
  titleOf: TitleOf;
  out: ReadonlySet<string>;
  unticked: ReadonlySet<string>;
  onTick?: OnTick;
}) {
  const [limit, setLimit] = useState(LINES);
  const list = useRef<HTMLUListElement>(null);
  // The first line a "show more" added takes the focus: the button may be gone.
  const added = useRef<number | null>(null);
  useEffect(() => {
    if (added.current === null) return;
    const line = list.current?.children[added.current];
    if (line instanceof HTMLElement) line.focus();
    added.current = null;
  }, [limit]);
  const toggle = useCallback(
    (id: string, on: boolean) => onTick?.([id], on),
    [onTick],
  );
  const left = items.length - limit;
  return (
    <div className={styles.group}>
      <div className={styles.groupHead}>
        <h3 className={styles.groupTitle}>
          {kindHeading(kind)}{" "}
          <span className={styles.note}>{formatNumber(items.length)}</span>
        </h3>
        {onTick && (
          <TickAll
            kind={kind}
            items={items}
            searching={searching}
            out={out}
            unticked={unticked}
            onTick={onTick}
          />
        )}
      </div>
      <ul ref={list} className={styles.items}>
        {items.slice(0, limit).map((item) => (
          <ItemRow
            key={item.id}
            item={item}
            title={titleOf(item)}
            left={out.has(item.id)}
            ticked={!unticked.has(item.id)}
            onToggle={onTick && toggle}
          />
        ))}
      </ul>
      {left > 0 && (
        <div className={styles.buttons}>
          <Button
            size="small"
            onClick={() => {
              added.current = limit;
              setLimit(limit + LINES);
            }}
          >
            {t("imports.more", { count: Math.min(left, LINES) })}
          </Button>
          <span className={styles.note}>
            {t("imports.shown", { shown: limit, total: items.length })}
          </span>
        </div>
      )}
    </div>
  );
}

/** One box for every item of a group, those not shown included; with a search, for those it found. */
function TickAll({
  kind,
  items,
  searching,
  out,
  unticked,
  onTick,
}: {
  kind: string;
  items: ImportItem[];
  searching: boolean;
  out: ReadonlySet<string>;
  unticked: ReadonlySet<string>;
  onTick: OnTick;
}) {
  const box = useRef<HTMLInputElement>(null);
  const ids = useMemo(
    () => items.filter(tickable).map((item) => item.id),
    [items],
  );
  const on = ids.filter((id) => !out.has(id)).length;
  const someUnticked = ids.some((id) => unticked.has(id));
  const mixed = on > 0 && on < ids.length;
  useEffect(() => {
    if (box.current) box.current.indeterminate = mixed;
  });
  // One line has its own box.
  if (ids.length < 2) return null;
  const label = t(searching ? "imports.tickFound" : "imports.tickAll", {
    count: ids.length,
  });
  return (
    <label className={styles.tickAll} data-all="">
      <input
        ref={box}
        type="checkbox"
        aria-label={`${label}, ${kindHeading(kind)}`}
        checked={on === ids.length}
        // Nothing to tick when all are left out with what they need.
        disabled={on === 0 && !someUnticked}
        onChange={() => onTick(ids, someUnticked)}
      />
      {label}
    </label>
  );
}

const ItemRow = memo(function ItemRow({
  item,
  title,
  left,
  ticked,
  onToggle,
}: {
  item: ImportItem;
  title: string;
  left: boolean;
  ticked: boolean;
  onToggle?: (id: string, on: boolean) => void;
}) {
  const canTick = onToggle !== undefined && tickable(item);
  // Left out because something it needs is.
  const needsOut = left && ticked;
  return (
    <li className={cx(styles.item, left && styles.itemOut)} tabIndex={-1}>
      {canTick ? (
        <label className={styles.itemHead}>
          <input
            type="checkbox"
            checked={ticked && !needsOut}
            disabled={needsOut}
            onChange={() => onToggle(item.id, !ticked)}
          />
          <span className={styles.itemTitle}>{title}</span>
        </label>
      ) : (
        <span className={styles.itemHead}>
          <span className={styles.itemTitle}>{title}</span>
        </span>
      )}
      <span className={styles.itemMeta}>
        {item.present && (
          <Label tone="neutral" small>
            {t("imports.item.present")}
          </Label>
        )}{" "}
        {originKind(item.origin.kind)}: {item.origin.name}
        {item.kind !== "server" &&
          item.hosts.length > 0 &&
          ` · ${item.hosts.length > 3 ? t("imports.item.hosts", { count: item.hosts.length }) : item.hosts.join(", ")}`}
        {needsOut && ` · ${t("imports.item.needsOut")}`}
      </span>
      {item.origin.detail && (
        <code className={styles.detail}>{item.origin.detail}</code>
      )}
      {item.note && (
        <span className={styles.itemNote}>{noteText(item.note)}</span>
      )}
    </li>
  );
});
