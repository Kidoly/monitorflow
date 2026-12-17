import Link from "next/link";
import { type ReactNode, useId } from "react";

import styles from "./AttentionBanner.module.css";
import { cx } from "./cx";

interface AttentionBannerProps {
  /** `warn` (amber) by default; `bad` (red) when it is critical. */
  tone?: "warn" | "bad";
  /** What goes wrong, in one sentence; it names the region. */
  title: ReactNode;
  /** What it means or what to do, one or two grey lines. */
  children?: ReactNode;
  /** The one way to fix it: a link drawn as a solid button in the tone. */
  action?: { href: string; label: ReactNode };
  /** Other buttons, when the fix is not a link. */
  actions?: ReactNode;
}

/**
 * The "to do" banner at the top of a page (Settings, On-call, Notifications):
 * the most pressing thing that needs someone, a warning sign, and the button
 * that fixes it. One per page; the rest of the page marks the others.
 */
export function AttentionBanner({ tone = "warn", title, children, action, actions }: AttentionBannerProps) {
  const titleId = useId();
  return (
    <section className={cx(styles.banner, styles[tone])} aria-labelledby={titleId}>
      <svg
        className={styles.icon}
        width="20"
        height="20"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        aria-hidden="true"
      >
        <path d="M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" />
      </svg>
      <div className={styles.text}>
        <strong id={titleId} className={styles.title}>
          {title}
        </strong>
        {children}
      </div>
      {(action || actions) && (
        <div className={styles.actions}>
          {action && (
            <Link href={action.href} className={styles.fix}>
              {action.label}
            </Link>
          )}
          {actions}
        </div>
      )}
    </section>
  );
}

/** A grey line of an `AttentionBanner`, in the tone's muted colour. */
export function AttentionNote({ children }: { children: ReactNode }) {
  return <p className={styles.note}>{children}</p>;
}
