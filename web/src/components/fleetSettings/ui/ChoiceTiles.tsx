"use client";

import Link from "next/link";
import { type KeyboardEvent, type ReactNode, useRef } from "react";

import styles from "./ChoiceTiles.module.css";
import { cx } from "@/components/ui/cx";

export interface Choice<T extends string> {
  value: T;
  label: ReactNode;
  /** A grey line under the label: "SMTP", "Webhook". */
  note?: ReactNode;
  disabled?: boolean;
}

/**
 * Big tiles to pick where something comes from or goes to: the tool to
 * import from, the kind of a notification channel (`.tool` and `.tile` in
 * the mockup). A radio group like `SegmentedControl`: the arrow keys move
 * and choose. For two to five short words in a form, use `SegmentedControl`.
 */
export function ChoiceTiles<T extends string>({
  options,
  value,
  onChange,
  label,
  columns,
}: {
  options: readonly Choice<T>[];
  /** The chosen tile; `null` when none is yet. */
  value: T | null;
  onChange: (value: T) => void;
  /** Accessible name of the group. */
  label: string;
  /** Tiles per line on a wide screen; they wrap to fit otherwise. */
  columns?: number;
}) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  const enabled = options.map((o, i) => (o.disabled ? -1 : i)).filter((i) => i >= 0);
  const current = options.findIndex((o) => o.value === value);
  const tabStop = enabled.includes(current) ? current : (enabled[0] ?? -1);

  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>, i: number) => {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    if (step === undefined || enabled.length === 0) return;
    e.preventDefault();
    const at = Math.max(0, enabled.indexOf(i));
    const next = enabled[(at + step + enabled.length) % enabled.length]!;
    refs.current[next]?.focus();
    onChange(options[next]!.value);
  };

  return (
    <div role="radiogroup" aria-label={label} className={styles.tiles} style={columns ? { ["--columns" as string]: columns } : undefined}>
      {options.map((o, i) => (
        <button
          key={o.value}
          ref={(el) => {
            refs.current[i] = el;
          }}
          type="button"
          role="radio"
          aria-checked={o.value === value}
          tabIndex={i === tabStop ? 0 : -1}
          disabled={o.disabled}
          className={styles.tile}
          onClick={() => o.value !== value && onChange(o.value)}
          onKeyDown={(e) => onKeyDown(e, i)}
        >
          <span className={styles.label}>{o.label}</span>
          {o.note !== undefined && <span className={styles.note}>{o.note}</span>}
        </button>
      ))}
    </div>
  );
}

/** The same tiles as links, each opening its own form ("Add a channel": E-mail, Slack, Teams). */
export function LinkTiles({
  items,
  label,
  columns,
}: {
  items: readonly { href: string; label: ReactNode; note?: ReactNode }[];
  label: string;
  columns?: number;
}) {
  return (
    <ul aria-label={label} className={cx(styles.tiles, styles.list)} style={columns ? { ["--columns" as string]: columns } : undefined}>
      {items.map((item) => (
        <li key={item.href}>
          <Link href={item.href} className={styles.tile}>
            <span className={styles.label}>{item.label}</span>
            {item.note !== undefined && <span className={styles.note}>{item.note}</span>}
          </Link>
        </li>
      ))}
    </ul>
  );
}
