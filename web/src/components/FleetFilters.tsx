"use client";

import { useState } from "react";

import { t } from "@/i18n";
import { type ParamChanges, useUrlParams } from "@/lib/urlState";
import { cx } from "@/components/ui/cx";
import type { Tone } from "@/components/ui/tone";

import styles from "./FleetFilters.module.css";

/** One round quick filter: "Offline 1". */
export interface FleetChip {
  value: string;
  label: string;
  count: number;
  tone?: Tone;
}

/**
 * The fleet's filter row (ADR-0204): round quick filters with their count
 * at the left, one chosen ("All 16", "Offline 1", "Linux 15"), a site when
 * there are several, and the search at the right. Every change goes into
 * the URL with `history.replaceState`; "Clear" removes the keys this row
 * owns and `clears`, never the scope.
 *
 * The props follow the shared `FilterBar`'s `chips` filter and `search`:
 * this file goes once the shared components have them.
 */
export function FleetFilters({
  chips,
  site,
  search,
  clears = [],
}: {
  chips: { name: string; label: string; all: { label: string; count: number }; options: FleetChip[] };
  site?: { name: string; label: string; options: { value: string; label: string }[] };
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
  const siteValue = site && site.options.some((o) => o.value === params.get(site.name)) ? params.get(site.name)! : "";
  const keys = [chips.name, search.name, ...(site ? [site.name] : []), ...clears];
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
      {site && (
        <select
          className={cx(styles.chip, styles.select, siteValue && styles.set)}
          aria-label={site.label}
          value={siteValue}
          onChange={(e) => update({ [site.name]: e.target.value || null })}
        >
          <option value="">{t("fleet.filter.allSites")}</option>
          {site.options.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
      )}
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
