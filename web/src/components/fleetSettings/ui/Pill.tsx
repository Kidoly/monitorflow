import type { ComponentProps, ReactNode } from "react";

import { cx } from "@/components/ui/cx";
import styles from "./Pill.module.css";
import type { Tone } from "@/components/ui/tone";

type PillProps = Omit<ComponentProps<"button">, "type"> & {
  /** Chosen: the selection tint with the accent's border. */
  pressed?: boolean;
  /** A grey count after the words. */
  count?: ReactNode;
};

/**
 * A round 36 px choice (`.pill` in the mockup): a channel to add, a scope
 * ("A whole site", "Chosen servers"), a kind of update. `pressed` makes it
 * a toggle (`aria-pressed`). The quick filters of a list are `FilterBar`'s
 * `chips`, filled like a primary button when chosen.
 */
export function Pill({ pressed, count, className, children, ...props }: PillProps) {
  return (
    <button type="button" aria-pressed={pressed} className={cx(styles.pill, className)} {...props}>
      {children}
      {count !== undefined && <span className={styles.count}>{count}</span>}
    </button>
  );
}

/** A row of `Pill`s that wraps. */
export function Pills({ label, children }: { label?: string; children: ReactNode }) {
  return (
    <div className={styles.pills} role={label ? "group" : undefined} aria-label={label}>
      {children}
    </div>
  );
}

/**
 * A small round word next to a name (`.tag`): "with approval", "Low
 * impact", "you". Neutral by default; a tone tints it. A status is a
 * `StatusLabel`, not a tag.
 */
export function Tag({ tone = "neutral", children, className }: { tone?: Tone; children: ReactNode; className?: string }) {
  return <span className={cx(styles.tag, styles[tone], className)}>{children}</span>;
}

/** An 8 px dot in a tone's solid colour, before a value whose words say the state. */
export function Dot({ tone }: { tone: Tone }) {
  return <span className={cx(styles.dot, styles[`dot-${tone}`])} aria-hidden="true" />;
}
