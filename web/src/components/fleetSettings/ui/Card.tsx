import Link from "next/link";
import { type ComponentProps, type ReactNode, useId } from "react";

import styles from "./Card.module.css";
import { cx } from "@/components/ui/cx";

type Look = "plain" | "warn" | "bad" | "info" | "ok" | "dashed";

interface CardProps extends Omit<ComponentProps<"section">, "title"> {
  /** The card's heading, 16 px semibold; it names the section. */
  title?: ReactNode;
  /** Grey words after the title: a count, "· optional". */
  meta?: ReactNode;
  /** Buttons at the right of the title line. */
  actions?: ReactNode;
  /** A grey sentence under the title. */
  description?: ReactNode;
  /**
   * `warn` and `bad` tint the card ("Nobody is notified yet"), `dashed` is
   * the quiet box of advanced options (transparent, dashed border).
   */
  look?: Look;
  /** No inner padding: a `RowList` or a bare `DataTable` runs edge to edge. */
  flush?: boolean;
  /** Heading level, 2 by default. */
  level?: 2 | 3;
  /** The title in small grey capitals (`.gh`), for a group of rows like those of Settings. */
  caps?: boolean;
}

/**
 * A section of a page (`.card` in the mockup): the surface, a 1 px border,
 * a 14 px radius, 22 x 24 px inside and 16 px between its blocks. Forms,
 * lists of rows and short explanations all sit in one.
 */
export function Card({ title, meta, actions, description, look = "plain", flush, level = 2, caps, className, children, ...props }: CardProps) {
  const titleId = useId();
  const Heading = level === 3 ? "h3" : "h2";
  const head = (title !== undefined || actions !== undefined) && (
    <div className={styles.head}>
      {title !== undefined && (
        <Heading id={titleId} className={cx(styles.title, caps && styles.caps)}>
          {title}
          {meta !== undefined && <span className={styles.meta}> {meta}</span>}
        </Heading>
      )}
      {actions !== undefined && <div className={styles.actions}>{actions}</div>}
    </div>
  );
  return (
    <section
      aria-labelledby={title !== undefined ? titleId : undefined}
      className={cx(styles.card, look !== "plain" && styles[look], flush && styles.flush, className)}
      {...props}
    >
      {head}
      {description !== undefined && <p className={styles.description}>{description}</p>}
      {children}
    </section>
  );
}

/** Rows inside a `flush` card, each under a 1 px rule (`.r` in the mockup). */
export function RowList({ children, className }: { children: ReactNode; className?: string }) {
  return <ul className={cx(styles.rows, className)}>{children}</ul>;
}

interface ListRowProps {
  /** The row's name, semibold. */
  title: ReactNode;
  /** A grey line under the name. */
  description?: ReactNode;
  /** A few words at the right: where it stands. */
  status?: ReactNode;
  /** Buttons at the right; not with `href`. */
  actions?: ReactNode;
  /** Makes the whole row a link, with a chevron at the right. */
  href?: string;
  /** Tints the row that needs someone. */
  tone?: "warn" | "bad";
  /** Things before the name: a checkbox, a dot. */
  lead?: ReactNode;
}

/**
 * One row of a `RowList`: the name and its grey line at the left, a status
 * and actions or a chevron at the right; with `href` the row is a link
 * (Settings, relays, sites).
 */
export function ListRow({ title, description, status, actions, href, tone, lead }: ListRowProps) {
  const body = (
    <>
      {lead}
      <span className={styles.rowText}>
        <span className={styles.rowTitle}>{title}</span>
        {description !== undefined && <span className={styles.rowDescription}>{description}</span>}
      </span>
      {status !== undefined && <span className={styles.rowStatus}>{status}</span>}
      {href ? (
        <span className={styles.chevron} aria-hidden="true">
          ›
        </span>
      ) : (
        actions !== undefined && <span className={styles.rowActions}>{actions}</span>
      )}
    </>
  );
  return (
    <li>
      {href ? (
        <Link href={href} className={cx(styles.row, styles.link, tone && styles[`row-${tone}`])}>
          {body}
        </Link>
      ) : (
        <div className={cx(styles.row, tone && styles[`row-${tone}`])}>{body}</div>
      )}
    </li>
  );
}
