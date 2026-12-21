import { t } from "@/i18n";
import type { TagColor } from "@/lib/api";

import { cx } from "./ui/cx";
import styles from "./TagBadge.module.css";

/**
 * A tag (ADR-0240): its name in a neutral pill, after a dot of its
 * colour. Never a tone: a tag groups servers, it does not say a state.
 */
export function TagBadge({ name, color, className }: { name: string; color: TagColor; className?: string }) {
  return (
    <span className={cx(styles.badge, className)}>
      <TagDot color={color} />
      {name}
    </span>
  );
}

/** The 8 px dot of a tag's colour, in a badge or a colour picker. */
export function TagDot({ color }: { color: TagColor }) {
  return <span className={cx(styles.dot, styles[color])} aria-hidden="true" />;
}

/** "Teal": the colour's name, for a picker. */
export function colorName(color: TagColor): string {
  return t(`tags.color.${color}`);
}
