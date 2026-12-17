"use client";

import { type ReactNode, useState } from "react";

import { cx } from "@/components/ui/cx";
import styles from "./DropZone.module.css";

interface DropZoneProps {
  /** "Drop your export files here". */
  title: ReactNode;
  /** A grey line: "or click to choose them · .yaml, .xml, .json". */
  hint?: ReactNode;
  /** Accessible name of the file input. */
  label: string;
  /** The `accept` of the file input. */
  accept?: string;
  multiple?: boolean;
  disabled?: boolean;
  /** Called with the dropped or chosen files; never with an empty list. */
  onFiles: (files: File[]) => void;
  /** `compact` is the 22 px box of a form (a license file) rather than the 150 px one of Import. */
  compact?: boolean;
}

/**
 * A dashed box to drop files on (`.drop`), which is also the label of a
 * hidden file input: a click or Enter opens the picker. The box turns to
 * the accent while files are dragged over it.
 */
export function DropZone({ title, hint, label, accept, multiple, disabled, onFiles, compact }: DropZoneProps) {
  const [over, setOver] = useState(false);
  const take = (list: FileList | null) => {
    const files = list ? Array.from(list) : [];
    if (files.length > 0) onFiles(multiple ? files : files.slice(0, 1));
  };
  return (
    <label
      className={cx(styles.drop, compact && styles.compact, over && styles.over, disabled && styles.disabled)}
      onDragOver={(e) => {
        if (disabled) return;
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        if (!disabled) take(e.dataTransfer.files);
      }}
    >
      {!compact && (
        <svg width="28" height="28" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" aria-hidden="true" className={styles.icon}>
          <path d="M12 16V4M7 9l5-5 5 5M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3" />
        </svg>
      )}
      <span className={styles.title}>{title}</span>
      {hint !== undefined && <span className={styles.hint}>{hint}</span>}
      <input
        type="file"
        className={styles.input}
        aria-label={label}
        accept={accept}
        multiple={multiple}
        disabled={disabled}
        onChange={(e) => {
          take(e.target.files);
          e.target.value = "";
        }}
      />
    </label>
  );
}
