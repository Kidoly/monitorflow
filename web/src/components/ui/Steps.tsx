import type { ReactNode } from "react";

import { t } from "@/i18n";

import { cx } from "./cx";
import styles from "./Steps.module.css";

/** Done (green), partly done (amber), still to do (red). */
export type StepState = "done" | "partial" | "todo";

const STATE_TEXT = {
  done: "ui.steps.done",
  partial: "ui.steps.partial",
  todo: "ui.steps.todo",
} as const;

/** What a step's state reads to a screen reader; the mark itself is hidden. */
function StateText({ state }: { state: StepState }) {
  return <span className="visually-hidden">{t(STATE_TEXT[state])}: </span>;
}

export interface ChecklistItem {
  key: string;
  state: StepState;
  /** "AI is on", one line. */
  label: ReactNode;
  /** A small button at the right: the way to finish it. */
  action?: ReactNode;
}

/**
 * What has to be true for a feature to work, one line each under a rule
 * (`.step` of Approvals): a round mark (✓ or !), the words, and a small
 * button when something is left. Put it in a `Card`.
 */
export function Checklist({ items }: { items: readonly ChecklistItem[] }) {
  return (
    <ul className={styles.checklist}>
      {items.map((item) => (
        <li key={item.key} className={styles.check}>
          <span className={cx(styles.mark, styles[item.state])} aria-hidden="true">
            {item.state === "done" ? "✓" : "!"}
          </span>
          <span className={styles.checkLabel}>
            <StateText state={item.state} />
            {item.label}
          </span>
          {item.action}
        </li>
      ))}
    </ul>
  );
}

export interface Step {
  key: string;
  state: StepState;
  /** "A schedule", semibold. */
  title: ReactNode;
  /** One grey line: what is missing, or what is set. */
  description?: ReactNode;
  /** A small tag under it ("To do", "Done"); the state's words by default. */
  tag?: ReactNode;
  /** A link or button to do it. */
  action?: ReactNode;
}

/**
 * Numbered steps to set something up (`.step` of On-call): a tile each, the
 * number in a circle of the state's tone, a title, a grey line and a tag.
 * Three abreast on a wide screen, one under the other on a phone.
 */
export function Steps({ steps, label }: { steps: readonly Step[]; label: string }) {
  return (
    <ol className={styles.steps} aria-label={label}>
      {steps.map((step, i) => (
        <li key={step.key} className={styles.step}>
          <span className={cx(styles.number, styles[step.state])} aria-hidden="true">
            {i + 1}
          </span>
          <div className={styles.stepText}>
            <strong className={styles.stepTitle}>
              <StateText state={step.state} />
              {step.title}
            </strong>
            {step.description !== undefined && <span className={styles.stepDescription}>{step.description}</span>}
            <span className={cx(styles.tag, styles[step.state])} aria-hidden={step.tag === undefined ? true : undefined}>
              {step.tag ?? t(STATE_TEXT[step.state])}
            </span>
            {step.action}
          </div>
        </li>
      ))}
    </ol>
  );
}
