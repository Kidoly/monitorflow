"use client";

import { useState } from "react";

import { t } from "@/i18n";
import type { TagColor } from "@/lib/api";
import { type ParamChanges, useUrlParams } from "@/lib/urlState";
import { cx } from "@/components/ui/cx";
import type { Tone } from "@/components/ui/tone";

import styles from "./FleetFilters.module.css";
import { TagDot } from "./TagBadge";

/** One round quick filter: "Offline 1". */
export interface FleetChip {
  value: string;
  label: string;
  count: number;
  tone?: Tone;
  /** A tag's colour, as a dot before its name (ADR-0240). */
  color?: TagColor;
}

/** Round filters of their own key, after the quick filters: the tags (ADR-0240). Pressed again, one lets go. */
export interface FleetToggles {
  name: string;
  label: string;
  options: FleetChip[];
}

/** A select of the filter row: a site, a tag (ADR-0240). */
export interface FleetSelect {
  name: string;
  label: string;
  /** The empty choice: "All sites". */
  all: string;
  options: { value: string; label: string }[];
}

/**
 * The fleet's filter row (ADR-0204): round quick filters with their count
 * at the left, one chosen ("All 16", "Offline 1", "Linux 15"), then
 * toggles such as the most used tags, selects such as a site when there
 * are several, and the search at the right. Every change goes into
 * the URL with `history.replaceState`; "Clear" removes the keys this row
 * owns and `clears`, never the scope.
 *
 * The props follow the shared `FilterBar`'s `chips` filter and `search`:
 * this file goes once the shared components have them.
 */
export function FleetFilters({
  chips,
  toggles,
  selects = [],
  search,
  clears = [],
}: {
  chips: { name: string; label: string; all: { label: string; count: number }; options: FleetChip[] };
  toggles?: FleetToggles;
  selects?: FleetSelect[];
  search: { name: string; label: string; placeholder: string };
  clears?: string[];
}) {
  const [params, setParams] = useUrlParams();
  // The input keeps its own state: the URL lags behind typing.
  const urlText = params.get(search.name) ?? "";
  const [text, setText] = useState(urlText);
  const [lastUrlText, setLastUrlText] = useState(urlText);
  if (urlText !== lastUrlText) {
    setLastUrlText(urlText);
    if (urlText === "") setText("");
  }
  const update = (changes: ParamChanges) => setParams(changes);

  const current = params.get(chips.name);
  const chosen = chips.options.some((o) => o.value === current) ? current : null;
  const valueOf = (select: FleetSelect) => {
    const value = params.get(select.name);
    return value !== null && select.options.some((o) => o.value === value) ? value : "";
  };
  const keys = [...new Set([chips.name, search.name, ...(toggles ? [toggles.name] : []), ...selects.map((s) => s.name), ...clears])];
  const toggled = toggles ? params.get(toggles.name) : null;
  const anySet = text !== "" || keys.some((k) => params.get(k));

  return (
    <form className={styles.bar} aria-label={t("ui.filters.label")} onSubmit={(e) => e.preventDefault()}>
      <div className={styles.chips} role="group" aria-label={chips.label}>
        {[{ value: null, label: chips.all.label, count: chips.all.count, tone: undefined }, ...chips.options].map((option) => (
          <button
            key={option.value ?? ""}
            type="button"
            className={styles.chip}
            aria-pressed={option.value === chosen}
            onClick={() => option.value !== chosen && update({ [chips.name]: option.value })}
          >
            {option.label}{" "}
            <span className={cx(styles.count, option.tone && styles[option.tone])}>{option.count}</span>
          </button>
        ))}
      </div>
      {toggles && toggles.options.length > 0 && (
        <div className={styles.chips} role="group" aria-label={toggles.label}>
          {toggles.options.map((option) => (
            <button
              key={option.value}
              type="button"
              className={styles.chip}
              aria-pressed={option.value === toggled}
              onClick={() => update({ [toggles.name]: option.value === toggled ? null : option.value })}
            >
              {option.color && <TagDot color={option.color} />}
              {option.label} <span className={styles.count}>{option.count}</span>
            </button>
          ))}
        </div>
      )}
      {selects.map((select) => (
        <select
          key={select.name}
          className={cx(styles.chip, styles.select, valueOf(select) && styles.set)}
          aria-label={select.label}
          value={valueOf(select)}
          onChange={(e) => update({ [select.name]: e.target.value || null })}
        >
          <option value="">{select.all}</option>
          {select.options.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
      ))}
      {anySet && (
        <button
          type="button"
          className={styles.clear}
          onClick={() => {
            setText("");
            update(Object.fromEntries(keys.map((k) => [k, null])));
          }}
        >
          {t("ui.filters.clearShort")}
        </button>
      )}
      <label className={styles.search}>
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
          <circle cx="11" cy="11" r="7" />
          <path d="m20 20-3.5-3.5" />
        </svg>
        <input
          type="search"
          aria-label={search.label}
          placeholder={search.placeholder}
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            update({ [search.name]: e.target.value || null });
          }}
        />
      </label>
    </form>
  );
}
