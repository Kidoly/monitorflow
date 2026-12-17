import { type ComponentProps, type ReactNode, useId } from "react";

import { t } from "@/i18n";
import { cx } from "@/components/ui/cx";
import type { Tone } from "@/components/ui/tone";

import styles from "./RemediationUi.module.css";

/*
 * Stand-ins for the design foundation's `Card`, `Tag`, `Dot` and `Checklist`
 * (web/design-foundation, not merged yet), with the same names and props so
 * that switching is a change of import. Delete this file and its stylesheet
 * once `@/components/ui/Card`, `ui/Pill` and `ui/Steps` exist on main.
 */

interface CardProps extends Omit<ComponentProps<"section">, "title"> {
  /** The card's heading, 16 px semibold; it names the section. */
  title?: ReactNode;
  /** Grey words after the title: a count. */
  meta?: ReactNode;
  /** Buttons at the right of the title line. */
  actions?: ReactNode;
  /** A grey sentence under the title. */
  description?: ReactNode;
  /** Heading level, 2 by default. */
  level?: 2 | 3;
}

/** A section of a page: the surface, a 1 px border, a 14 px radius. */
export function Card({ title, meta, actions, description, level = 2, className, children, ...props }: CardProps) {
  const titleId = useId();
  const Heading = level === 3 ? "h3" : "h2";
  return (
    <section aria-labelledby={title !== undefined ? titleId : undefined} className={cx(styles.card, className)} {...props}>
      {(title !== undefined || actions !== undefined) && (
        <div className={styles.head}>
          {title !== undefined && (
            <Heading id={titleId} className={styles.title}>
              {title}
              {meta !== undefined && <span className={styles.meta}> {meta}</span>}
            </Heading>
          )}
          {actions !== undefined && <div className={styles.actions}>{actions}</div>}
        </div>
      )}
      {description !== undefined && <p className={styles.description}>{description}</p>}
      {children}
    </section>
  );
}

/** A small round word next to a name: "Low impact". */
export function Tag({ tone = "neutral", children, className }: { tone?: Tone; children: ReactNode; className?: string }) {
  return <span className={cx(styles.tag, styles[tone], className)}>{children}</span>;
}

/** An 8 px dot in a tone's solid colour, before words that say the state. */
export function Dot({ tone }: { tone: Tone }) {
  return <span className={cx(styles.dot, styles[`dot-${tone}`])} aria-hidden="true" />;
}

/** Done (green), partly done (amber), still to do (red). */
export type StepState = "done" | "partial" | "todo";

export interface ChecklistItem {
  key: string;
  state: StepState;
  label: ReactNode;
  /** A small button at the right: the way to finish it. */
  action?: ReactNode;
}

/** What has to be true for a feature to work, one line each under a rule. */
export function Checklist({ items }: { items: readonly ChecklistItem[] }) {
  return (
    <ul className={styles.checklist}>
      {items.map((item) => (
        <li key={item.key} className={styles.check}>
          <span className={cx(styles.mark, styles[item.state])} aria-hidden="true">
            {item.state === "done" ? "✓" : "!"}
          </span>
          <span className={styles.checkLabel}>
            <span className="visually-hidden">{t(`remediation.steps.${item.state}`)}: </span>
            {item.label}
          </span>
          {item.action}
        </li>
      ))}
    </ul>
  );
}

/** Wraps a `DataTable` so that, on a phone, its rows stack rather than scroll sideways. */
export function PhoneRows({ children }: { children: ReactNode }) {
  return <div className={styles.stack}>{children}</div>;
}
