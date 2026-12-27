import Link from "next/link";
import { type ComponentProps, type CSSProperties, type ReactNode, cloneElement, isValidElement, useId } from "react";

import { cx } from "./cx";
import styles from "./Form.module.css";

/** "← Sites": the way back above a form or a detail page, grey and 13 px. */
export function BackLink({ href, children }: { href: string; children: ReactNode }) {
  return (
    <Link href={href} className={styles.back}>
      <span aria-hidden="true">← </span>
      {children}
    </Link>
  );
}

interface FormCardProps extends Omit<ComponentProps<"form">, "title"> {
  /** The form's title, 17 px semibold ("New site"). */
  title: ReactNode;
  /** A grey sentence under the title. */
  description?: ReactNode;
}

/**
 * A form in its card, as on every `Form*` screen of the mockup: the
 * title, fields 16 px apart, maybe an `Advanced` fold, then `FormActions`.
 * It takes the whole page, its `Field`s up to three a line and the rest a
 * line each; put a `BackLink` above it.
 */
export function FormCard({ title, description, className, children, ...props }: FormCardProps) {
  const titleId = useId();
  return (
    <form aria-labelledby={titleId} className={cx(styles.card, className)} {...props}>
      <h2 id={titleId} className={styles.title}>
        {title}
      </h2>
      {description !== undefined && <p className={styles.hint}>{description}</p>}
      {children}
    </form>
  );
}

interface FieldProps {
  label: ReactNode;
  /** A grey line under the control: what to type, what it does. */
  hint?: ReactNode;
  /** A red line under the control; replaces the hint. */
  error?: ReactNode;
  /** "(optional)" after the label, lighter. */
  optional?: ReactNode;
  /** The control: an input or a select with `fieldClass`, a `SegmentedControl`. */
  children: ReactNode;
  className?: string;
}

/**
 * A label above its control (`.f`): 13 px medium in the secondary text,
 * 6 px above the 40 px field, a grey hint or a red error under it. The
 * label wraps the words and the control, so a click on the words reaches
 * it; the hint or error sits outside it and describes the control
 * (`aria-describedby`) when `children` is one element. Give a group (a
 * `SegmentedControl`, radios) a `FieldGroup` instead.
 */
export function Field({ label, hint, error, optional, children, className }: FieldProps) {
  const noteId = useId();
  const hasNote = error !== undefined || hint !== undefined;
  const control =
    hasNote && isValidElement<{ "aria-describedby"?: string }>(children)
      ? cloneElement(children, { "aria-describedby": cx(children.props["aria-describedby"], noteId) })
      : children;
  return (
    <div className={cx(styles.field, className)}>
      <label className={styles.labelled}>
        <span className={styles.label}>
          {label}
          {optional !== undefined && <span className={styles.optional}> {optional}</span>}
        </span>
        {control}
      </label>
      {error !== undefined ? (
        <span id={noteId} className={styles.error} role="alert">
          {error}
        </span>
      ) : (
        hint !== undefined && (
          <span id={noteId} className={styles.hint}>
            {hint}
          </span>
        )
      )}
    </div>
  );
}

/** `Field` for a group of controls: a `<fieldset>` with the label as its legend. */
export function FieldGroup({ label, hint, children, className }: Omit<FieldProps, "error" | "optional">) {
  return (
    <fieldset className={cx(styles.field, styles.group, className)}>
      <legend className={styles.label}>{label}</legend>
      {children}
      {hint !== undefined && <span className={styles.hint}>{hint}</span>}
    </fieldset>
  );
}

/** What takes one place on a line of a `FormCard` as a `Field` does, when it is more than a control. */
export function FormCell({ children }: { children: ReactNode }) {
  return <div className={styles.cell}>{children}</div>;
}

/**
 * Fields side by side, their controls level whatever their labels: SMTP
 * server and port (`columns="minmax(0, 1fr) 90px"`). One under the other on
 * a phone.
 */
export function FieldRow({ columns, children }: { columns?: string; children: ReactNode }) {
  const style = columns ? ({ "--columns": columns } as CSSProperties) : undefined;
  return (
    <div className={styles.row} style={style}>
      {children}
    </div>
  );
}

/**
 * The fold of a form's rarer settings (`.adv`): a dashed line reading
 * "▸ Advanced · optional" that opens on its fields.
 */
export function Advanced({ summary, note, open, children }: { summary: ReactNode; note?: ReactNode; open?: boolean; children: ReactNode }) {
  return (
    <details className={styles.advanced} open={open}>
      <summary className={styles.summary}>
        <span>
          <span className={styles.arrow} aria-hidden="true">
            ▸
          </span>{" "}
          {summary}
          {note !== undefined && <span className={styles.optional}> · {note}</span>}
        </span>
      </summary>
      <div className={styles.advancedBody}>{children}</div>
    </details>
  );
}

/**
 * The buttons closing a form (`.ft`): the primary first, then Cancel as a
 * `ghost` button, 8 px apart, at the bottom of the card.
 */
export function FormActions({ children }: { children: ReactNode }) {
  return <div className={styles.actions}>{children}</div>;
}
