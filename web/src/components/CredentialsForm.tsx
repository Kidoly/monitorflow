"use client";

import { type FormEvent, type ReactNode, useState } from "react";

import { describeError } from "@/lib/api";
import { Button } from "@/components/ui/Button";

import styles from "./AdminPages.module.css";

/**
 * A device's credentials changed in place (SNMP, vCenter, cloud): `problem`
 * says what is missing before anything is sent, `save` sends them, and
 * `failed` words a refusal.
 */
export function CredentialsForm({
  label,
  title,
  problem,
  save,
  failed,
  saveLabel,
  savingLabel,
  cancelLabel,
  onClose,
  onSaved,
  children,
}: {
  label: string;
  /** A heading above the fields, when the form has one. */
  title?: string;
  problem: () => string | null;
  save: () => Promise<unknown>;
  failed: (error: string) => string;
  saveLabel: string;
  savingLabel: string;
  cancelLabel: string;
  onClose: () => void;
  onSaved: () => void;
  children: ReactNode;
}) {
  const [shown, setShown] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const found = problem();
    if (found) return setShown(found);
    setBusy(true);
    setShown(null);
    try {
      await save();
      onSaved();
    } catch (e) {
      setShown(failed(describeError(e)));
      setBusy(false);
    }
  }

  return (
    <form className={styles.panel} onSubmit={(e) => void submit(e)} aria-label={label} noValidate>
      {title && <h2 className={styles.sectionTitle}>{title}</h2>}
      {children}
      {shown && (
        <p className={styles.formError} role="alert">
          {shown}
        </p>
      )}
      <div className={styles.formFoot}>
        <Button variant="k" type="submit" disabled={busy}>
          {busy ? savingLabel : saveLabel}
        </Button>
        <Button onClick={onClose} disabled={busy}>
          {cancelLabel}
        </Button>
      </div>
    </form>
  );
}
