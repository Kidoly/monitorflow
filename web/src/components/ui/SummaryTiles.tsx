import Link from "next/link";
import type { ReactNode } from "react";

import { cx } from "./cx";
import styles from "./SummaryTiles.module.css";
import type { Tone } from "./tone";

export interface SummaryTile {
  /** Stable key; the label is often enough. */
  key: string;
  /** "Server version", grey and small. */
  label: ReactNode;
  /** "0.15.0 · up to date", a few words on one line. */
  value: ReactNode;
  /** The dot before the value; `neutral` when the state is not known. */
  tone?: Tone;
  /** The page the tile leads to. */
  href?: string;
}

/**
 * Where things stand, in a row of small tiles (`.tile` of Settings): a grey
 * label, then a dot and a few words. Counters to filter a list are
 * `StatTiles`; these are facts, each a link to its page. Two by two on a
 * phone.
 */
export function SummaryTiles({ tiles, label, loading }: { tiles: readonly SummaryTile[]; label: string; loading?: boolean }) {
  return (
    <section className={styles.tiles} aria-label={label}>
      {tiles.map((tile) => {
        const body = (
          <>
            <span className={styles.label}>{tile.label}</span>
            {loading ? (
              <span className={styles.skeleton} aria-hidden="true" />
            ) : (
              <span className={styles.value}>
                <span className={cx(styles.dot, styles[tile.tone ?? "neutral"])} aria-hidden="true" />
                <span className={styles.ellipsis}>{tile.value}</span>
              </span>
            )}
          </>
        );
        return tile.href ? (
          <Link key={tile.key} href={tile.href} className={cx(styles.tile, styles.link)}>
            {body}
          </Link>
        ) : (
          <div key={tile.key} className={styles.tile}>
            {body}
          </div>
        );
      })}
    </section>
  );
}
