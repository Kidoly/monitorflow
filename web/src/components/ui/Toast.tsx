"use client";

import { useEffect, useRef, useState } from "react";

import { t } from "@/i18n";

import styles from "./Toast.module.css";

/** How long a toast stays: long enough to read a few words. */
export const TOAST_MS = 4000;

interface ToastProps {
  /** The words; null shows nothing. */
  message: string | null;
  /** Called on the × button and once the time is up: the page sets `message` back to null. */
  onClose: () => void;
  duration?: number;
}

/**
 * A short confirmation at the bottom of the window ("Dashboard saved"),
 * for an action whose result is not otherwise visible where the person
 * looks. The `role="status"` region is always in the page, so assistive
 * technology announces the message when it appears. It closes with its ×
 * button or after `duration`; the time does not run while the pointer is
 * over it or focus is inside. It slides in, or simply appears when the
 * person asked for reduced motion.
 */
export function Toast({ message, onClose, duration = TOAST_MS }: ToastProps) {
  return (
    <div className={styles.region} role="status">
      {message !== null && <Shown key={message} message={message} onClose={onClose} duration={duration} />}
    </div>
  );
}

function Shown({ message, onClose, duration }: { message: string; onClose: () => void; duration: number }) {
  const [hover, setHover] = useState(false);
  const [focus, setFocus] = useState(false);
  const close = useRef(onClose);
  useEffect(() => {
    close.current = onClose;
  });

  const paused = hover || focus;
  useEffect(() => {
    if (paused) return;
    const timer = window.setTimeout(() => close.current(), duration);
    return () => window.clearTimeout(timer);
  }, [paused, duration]);

  return (
    <div
      className={styles.toast}
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
      onFocus={() => setFocus(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) setFocus(false);
      }}
    >
      <span className={styles.check} aria-hidden="true">
        ✓
      </span>
      <span className={styles.message}>{message}</span>
      <button type="button" className={styles.close} aria-label={t("ui.toast.close")} onClick={() => close.current()}>
        <span aria-hidden="true">×</span>
      </button>
    </div>
  );
}
