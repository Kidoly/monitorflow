import { type ComponentProps, type Ref } from "react";

import { cx } from "./cx";
import styles from "./SearchField.module.css";

type InputProps = Omit<ComponentProps<"input">, "type" | "size">;

interface SearchFieldProps extends InputProps {
  /** Accessible name of the input; there is no visible label. */
  label: string;
  /** Width in pixels on a wide screen; the field takes the whole line on a phone. Default 280. */
  width?: number;
  /** A key shown at the right that reaches the field ("/"); the page listens for it. */
  shortcut?: string;
  ref?: Ref<HTMLInputElement>;
  /** Class of the box around the icon and the input. */
  boxClassName?: string;
}

/**
 * A search input with its magnifier inside the 40 px box, as in the list
 * pages and Settings of the mockup. `role="search"` stays with the page
 * when it has one; this is only the field.
 */
export function SearchField({ label, width = 280, shortcut, boxClassName, className, style, ref, ...props }: SearchFieldProps) {
  return (
    <span className={cx(styles.box, boxClassName)} style={{ ...style, ["--search-w" as string]: `${width}px` }}>
      <svg className={styles.icon} width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
        <circle cx="11" cy="11" r="7" />
        <path d="m20 20-3.5-3.5" />
      </svg>
      <input ref={ref} type="search" aria-label={label} aria-keyshortcuts={shortcut} className={cx(styles.input, className)} {...props} />
      {shortcut && (
        <kbd className={styles.key} aria-hidden="true">
          {shortcut}
        </kbd>
      )}
    </span>
  );
}
