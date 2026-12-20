"use client";

import { type KeyboardEvent, useCallback, useId, useState } from "react";

import { t } from "@/i18n";
import { ApiError, MAX_MESSAGE_LENGTH, type RemediationIncidentEvent, type RunsAlone, api, describeError } from "@/lib/api";
import { Button } from "@/components/ui/Button";

import styles from "./RemediationPanel.module.css";

/** Sends people's messages to the AI of a remediation incident: the box's, and the options' a person clicks. */
export interface AiSender {
  /** Whether the message was taken; on a refusal, `error` says why. */
  send: (text: string) => Promise<boolean>;
  busy: boolean;
  error: string | null;
}

export function useAiMessage(incidentId: string, onSent: (event: RemediationIncidentEvent) => void): AiSender {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const send = useCallback(
    async (text: string) => {
      const trimmed = text.trim();
      if (!trimmed) return false;
      setBusy(true);
      setError(null);
      try {
        onSent(await api.sendRemediationMessage(incidentId, trimmed));
        return true;
      } catch (e) {
        // 409 says why in plain words (resolved, AI off); describeError shows it.
        setError(e instanceof ApiError && e.status === 403 ? t("incidents.chat.forbidden") : describeError(e));
        return false;
      } finally {
        setBusy(false);
      }
    },
    [incidentId, onSent],
  );
  return { send, busy, error };
}

/** The hint under the box: what the AI does without a person, so nobody is misled (ADR-0181). */
const HINTS = {
  low_impact: "incidents.chat.hint.lowImpact",
  cleanups: "incidents.chat.hint.cleanups",
  nothing: "incidents.chat.hint.nothing",
} as const satisfies Record<RunsAlone, string>;

/**
 * The box under the chat with the AI: Enter sends, Shift+Enter starts a new line. The AI answers
 * with its next step, under the same rules and approvals. `runsAlone` is what it changes without
 * a person on this server; an older server does not say, and runs the two cleanups. With
 * `diagnosisOnly` no command can run there at all, not even a check (ADR-0175).
 */
export function AiMessageBox({
  sender,
  runsAlone = "cleanups",
  diagnosisOnly = false,
}: {
  sender: AiSender;
  runsAlone?: RunsAlone;
  diagnosisOnly?: boolean;
}) {
  const [text, setText] = useState("");
  const hintId = useId();
  const { busy, error } = sender;

  async function send() {
    if (busy || !text.trim()) return;
    if (await sender.send(text)) setText("");
  }

  function onKeyDown(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void send();
    }
  }

  return (
    <form
      className={styles.foot}
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      <div className={styles.composer}>
        <textarea
          aria-label={t("incidents.chat.box")}
          aria-describedby={hintId}
          placeholder={t("incidents.chat.placeholder")}
          value={text}
          rows={1}
          maxLength={MAX_MESSAGE_LENGTH}
          disabled={busy}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={onKeyDown}
        />
        <Button type="submit" size="small" variant="k" disabled={busy || !text.trim()}>
          {busy ? t("incidents.chat.sending") : t("incidents.chat.send")}
        </Button>
      </div>
      {error && (
        <p role="alert" className={styles.error}>
          {error}
        </p>
      )}
      <p id={hintId} className={styles.hint}>
        {t(diagnosisOnly ? "incidents.chat.hint.diagnosisOnly" : HINTS[runsAlone])}
      </p>
    </form>
  );
}
