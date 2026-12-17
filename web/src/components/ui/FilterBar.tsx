"use client";

import { type ReactNode, useState } from "react";

import { t } from "@/i18n";
import { type ParamChanges, useUrlParams } from "@/lib/urlState";

import { Button } from "./Button";
import { cx } from "./cx";
import styles from "./FilterBar.module.css";
import { EmptyState } from "./PageState";
import { SearchField } from "./SearchField";
import type { Tone } from "./tone";

/** A 36 px pill backed by a native `<select>`; the empty choice is "any". */
export interface SelectFilter {
  kind?: "select";
  /** Query parameter, e.g. `status`. */
  name: string;
  /** Shown when unset, and before the choice: "Status: Online". */
  label: string;
  options: { value: string; label: string }[];
}

/** A pill that sets `name=value` when pressed ("Has incidents ×"). */
export interface ToggleFilter {
  kind: "toggle";
  name: string;
  label: string;
  /** The value written when on; defaults to "1". */
  value?: string;
}

/**
 * Round pills with a count, one of them chosen ("All 16", "Offline 1",
 * "Linux 15"): the quick filters of the fleet and incident lists. The
 * first pill, `all`, removes `name`; the others set it to their value.
 */
export interface ChipFilter {
  kind: "chips";
  name: string;
  /** Accessible name of the group ("Quick filters"). */
  label: string;
  all: { label: string; count?: number };
  options: { value: string; label: string; count?: number; tone?: Tone }[];
}

export type Filter = SelectFilter | ToggleFilter | ChipFilter;

export interface SearchFilter {
  name: string;
  /** Accessible name of the input. */
  label: string;
  placeholder?: string;
  /** Width in pixels, 280 by default. */
  width?: number;
}

/**
 * The filter row of a list page: pills at the left, the search at the
 * right (`chip` and the search box of the mockup's fleet). Every change goes into the URL with
 * `history.replaceState` (shareable, no history entry), then `onChange` gets
 * the new query so the page can refetch. "Clear" removes only the keys this
 * bar owns, so the scope (`?customer=`) and page keys (`?id=`) stay.
 */
export function FilterBar({
  filters,
  search,
  onChange,
  trailing,
  clears = [],
  label = t("ui.filters.label"),
}: {
  filters: Filter[];
  /** Keys set elsewhere on the page (the status bar's `state`) that "Clear" removes too. */
  clears?: string[];
  search?: SearchFilter;
  onChange?: (params: URLSearchParams) => void;
  /** Controls at the right end, like a sort toggle. */
  trailing?: ReactNode;
  label?: string;
}) {
  const [params, setParams] = useUrlParams();
  const keys = [...(search ? [search.name] : []), ...filters.map((f) => f.name), ...clears];
  // The input keeps its own state: Next applies replaceState to
  // useSearchParams in a transition, which would lag behind typing.
  const urlText = (search && params.get(search.name)) ?? "";
  const [text, setText] = useState(urlText);
  // Emptied from outside, by `NoMatches`.
  const [lastUrlText, setLastUrlText] = useState(urlText);
  if (urlText !== lastUrlText) {
    setLastUrlText(urlText);
    if (urlText === "") setText("");
  }
  const anySet = text !== "" || filters.some((f) => params.get(f.name)) || clears.some((k) => params.get(k));

  function update(changes: ParamChanges) {
    setParams(changes);
    onChange?.(new URLSearchParams(window.location.search));
  }

  return (
    <form className={styles.bar} aria-label={label} onSubmit={(e) => e.preventDefault()}>
      {filters.map((filter) => {
        const current = params.get(filter.name);
        if (filter.kind === "chips") {
          const chosen = filter.options.some((o) => o.value === current) ? current : null;
          return (
            <div key={filter.name} className={styles.chips} role="group" aria-label={filter.label}>
              {[{ value: null, label: filter.all.label, count: filter.all.count, tone: undefined }, ...filter.options].map((option) => (
                <button
                  key={option.value ?? ""}
                  type="button"
                  className={styles.chip}
                  aria-pressed={option.value === chosen}
                  onClick={() => option.value !== chosen && update({ [filter.name]: option.value })}
                >
                  {option.label}
                  {option.count !== undefined && (
                    <span className={cx(styles.count, option.tone && styles[option.tone])}>{option.count}</span>
                  )}
                </button>
              ))}
            </div>
          );
        }
        if (filter.kind === "toggle") {
          const on = current === (filter.value ?? "1");
          return (
            <button
              key={filter.name}
              type="button"
              className={styles.chip}
              aria-pressed={on}
              onClick={() => update({ [filter.name]: on ? null : (filter.value ?? "1") })}
            >
              {filter.label}
              {on && <span aria-hidden="true">×</span>}
            </button>
          );
        }
        const known = filter.options.some((o) => o.value === current);
        return (
          <select
            key={filter.name}
            className={cx(styles.chip, styles.select, known && styles.set)}
            aria-label={filter.label}
            value={known ? current! : ""}
            onChange={(e) => update({ [filter.name]: e.target.value })}
          >
            <option value="">{filter.label}</option>
            {filter.options.map((option) => (
              <option key={option.value} value={option.value}>
                {filter.label}: {option.label}
              </option>
            ))}
          </select>
        );
      })}
      {anySet && (
        <button type="button" className={styles.clear} onClick={() => {
            setText("");
            update(Object.fromEntries(keys.map((k) => [k, null])));
          }}>
          {t("ui.filters.clearShort")}
        </button>
      )}
      {(search || trailing) && (
        <span className={styles.trailing}>
          {search && (
            <SearchField
              label={search.label}
              placeholder={search.placeholder}
              width={search.width}
              value={text}
              onChange={(e) => {
                setText(e.target.value);
                update({ [search.name]: e.target.value });
              }}
            />
          )}
          {trailing}
        </span>
      )}
    </form>
  );
}

/**
 * The empty state of a list whose filters hide everything. `names` are the
 * query parameters to clear; leave out those of the scope.
 */
export function NoMatches({ names, title, children }: { names: string[]; title?: string; children: ReactNode }) {
  const [, setParams] = useUrlParams();
  const clear = () => setParams(Object.fromEntries(names.map((name) => [name, null])));
  return (
    <EmptyState title={title} actions={<Button onClick={clear}>{t("ui.filters.clear")}</Button>}>
      {children}
    </EmptyState>
  );
}
