"use client";

import { type KeyboardEvent, useEffect, useId, useMemo, useState } from "react";

import { t } from "@/i18n";

import styles from "./Combobox.module.css";
import { cx } from "./cx";

export interface ComboboxOption {
  value: string;
  label: string;
  /** Words at the right of the option, such as a unit: "en %". */
  detail?: string;
  /** A second line on the active option only, and the option's tooltip: a technical name. */
  hint?: string;
  /** More text the search matches besides the label, the detail and the group. */
  keywords?: string;
  /** What the field shows once the option is chosen, when the label alone needs its group. Default: the label. */
  chosenLabel?: string;
}

export interface ComboboxGroup {
  key: string;
  label: string;
  options: ComboboxOption[];
  /** Shortcuts to options listed in another group too ("Frequent"): hidden while searching, so none shows twice. */
  shortcuts?: boolean;
}

/** Lower case without accents, so "memoire" finds "Mémoire". */
export function foldText(text: string): string {
  return text.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase();
}

/** The groups and options whose text holds every word of `query`, empty groups left out. */
export function filterGroups(groups: ComboboxGroup[], query: string): { group: ComboboxGroup; at: number; options: { option: ComboboxOption; at: number }[] }[] {
  const words = foldText(query).split(/\s+/).filter(Boolean);
  return groups
    .map((group, at) => {
      const options = group.options
        .map((option, i) => ({ option, at: i }))
        .filter(({ option }) => {
          if (words.length === 0) return true;
          const text = foldText([option.label, option.detail, option.keywords, group.label].filter(Boolean).join(" "));
          return words.every((w) => text.includes(w));
        });
      return { group, at, options };
    })
    .filter(({ group, options }) => options.length > 0 && !(words.length > 0 && group.shortcuts));
}

/**
 * A text field that opens a list of choices in groups and narrows it as
 * one types (WAI-ARIA 1.2 combobox with a listbox popup). The focus stays
 * in the field; `aria-activedescendant` names the active option. ↓ and ↑
 * open the list and move, Home and End go to the ends of an open list,
 * Enter chooses, Escape closes and puts the chosen label back, as do Tab
 * and leaving the field. Choosing calls `onChange` with the option's
 * `value`; typing alone changes nothing. Name it with a `<label htmlFor={id}>`
 * and `labelledBy`, or with `label`.
 */
export function Combobox({
  id,
  label,
  labelledBy,
  describedBy,
  groups,
  value,
  onChange,
  placeholder,
  note,
  className,
}: {
  /** The input's id, for a visible `<label htmlFor>`. */
  id?: string;
  /** The accessible name when there is no visible label. */
  label?: string;
  /** The id of the visible label, which also names the list. */
  labelledBy?: string;
  describedBy?: string;
  groups: ComboboxGroup[];
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  /** A line under the list: "Loading the metrics…". */
  note?: string;
  className?: string;
}) {
  const own = useId();
  const inputId = id ?? `${own}-input`;
  const listId = `${own}-list`;
  const detailId = `${own}-detail`;
  const [open, setOpen] = useState(false);
  // What was typed; null while the field shows the chosen option.
  const [query, setQuery] = useState<string | null>(null);
  const [active, setActive] = useState(-1);

  const chosen = useMemo(() => groups.flatMap((g) => g.options).find((o) => o.value === value), [groups, value]);
  const shown = useMemo(() => filterGroups(groups, query ?? ""), [groups, query]);
  const flat = useMemo(
    () => shown.flatMap(({ at: g, options }) => options.map(({ option, at: o }) => ({ option, id: `${own}-${g}-${o}` }))),
    [shown, own],
  );
  const current = open && active >= 0 && active < flat.length ? flat[active] : undefined;
  const currentId = current?.id;

  useEffect(() => {
    if (currentId) document.getElementById(currentId)?.scrollIntoView?.({ block: "nearest" });
  }, [currentId]);

  /** Opens with the chosen option active, or the first (`last`: the last one). */
  function openList(last = false) {
    const at = flat.findIndex((f) => f.option.value === value);
    setActive(at >= 0 ? at : last ? flat.length - 1 : 0);
    setOpen(true);
  }

  function close() {
    setOpen(false);
    setQuery(null);
    setActive(-1);
  }

  function choose(option: ComboboxOption) {
    close();
    if (option.value !== value) onChange(option.value);
  }

  function move(step: number) {
    if (flat.length === 0) return;
    setActive((at) => (at < 0 ? (step > 0 ? 0 : flat.length - 1) : (at + step + flat.length) % flat.length));
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    switch (event.key) {
      case "ArrowDown":
      case "ArrowUp":
        event.preventDefault();
        if (!open) openList(event.key === "ArrowUp");
        else if (!event.altKey) move(event.key === "ArrowDown" ? 1 : -1);
        return;
      case "Home":
      case "End":
        if (!open || flat.length === 0) return;
        event.preventDefault();
        setActive(event.key === "Home" ? 0 : flat.length - 1);
        return;
      case "Enter":
        event.preventDefault();
        if (!open) openList();
        else if (current) choose(current.option);
        return;
      case "Escape":
        if (!open && query === null) return;
        event.preventDefault();
        event.stopPropagation();
        close();
        return;
      case "Tab":
        close();
        return;
    }
  }

  const count = flat.length;
  return (
    <div className={cx(styles.combobox, className)}>
      <div className={styles.box}>
        <input
          id={inputId}
          className={styles.input}
          type="text"
          role="combobox"
          aria-label={label}
          aria-labelledby={label ? undefined : labelledBy}
          aria-describedby={[chosen?.detail && query === null ? detailId : undefined, describedBy].filter(Boolean).join(" ") || undefined}
          aria-expanded={open}
          aria-controls={listId}
          aria-autocomplete="list"
          aria-activedescendant={current?.id}
          autoComplete="off"
          spellCheck={false}
          placeholder={placeholder}
          value={query ?? chosen?.chosenLabel ?? chosen?.label ?? ""}
          title={query === null ? chosen?.hint : undefined}
          onChange={(e) => {
            setQuery(e.target.value);
            setActive(0);
            setOpen(true);
          }}
          onClick={() => (open ? close() : openList())}
          onFocus={(e) => e.target.select()}
          onBlur={close}
          onKeyDown={onKeyDown}
        />
        {chosen?.detail && query === null && (
          <span id={detailId} className={styles.chosenDetail}>
            {chosen.detail}
          </span>
        )}
        <button
          type="button"
          className={styles.toggle}
          tabIndex={-1}
          aria-label={t("ui.combobox.toggle")}
          aria-expanded={open}
          aria-controls={listId}
          // The focus stays in the field.
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => {
            document.getElementById(inputId)?.focus();
            if (open) close();
            else openList();
          }}
        >
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
            <path d="M2.5 4.5 6 8l3.5-3.5" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        </button>
      </div>
      {open && (
        // Pressing in the list keeps the focus in the field, so it neither closes nor loses the active option.
        <div className={styles.popup} onMouseDown={(e) => e.preventDefault()}>
          <div
            id={listId}
            role="listbox"
            aria-label={label}
            aria-labelledby={label ? undefined : labelledBy}
            className={styles.list}
          >
            {shown.map(({ group, at: g, options }) => (
              <ul key={group.key} role="group" aria-labelledby={`${own}-${g}`} className={styles.group}>
                <li role="presentation" id={`${own}-${g}`} className={styles.heading}>
                  {group.label}
                </li>
                {options.map(({ option, at: o }) => {
                  const optionId = `${own}-${g}-${o}`;
                  const isActive = current?.id === optionId;
                  return (
                    <li
                      key={option.value}
                      id={optionId}
                      role="option"
                      aria-selected={isActive}
                      data-chosen={option.value === value || undefined}
                      className={styles.option}
                      title={option.hint}
                      onMouseMove={() => {
                        if (!isActive) setActive(flat.findIndex((f) => f.id === optionId));
                      }}
                      onClick={() => choose(option)}
                    >
                      {/* Spaces between the parts, so the option's name reads "Disk used in %". */}
                      <span className={styles.label}>
                        {option.label}
                        {isActive && option.hint && <span className={styles.hint}> {option.hint}</span>}
                      </span>{" "}
                      {option.detail && <span className={styles.detail}>{option.detail}</span>}
                    </li>
                  );
                })}
              </ul>
            ))}
          </div>
          {count === 0 && <p className={styles.note}>{t("ui.combobox.noMatch")}</p>}
          {note && <p className={styles.note}>{note}</p>}
        </div>
      )}
      <span className="visually-hidden" role="status">
        {open && query ? t("ui.combobox.count", { count }) : ""}
      </span>
    </div>
  );
}
