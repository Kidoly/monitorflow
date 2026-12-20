"use client";

import { type KeyboardEvent, useState } from "react";

import { t } from "@/i18n";
import { ApiError, MAX_MESSAGE_LENGTH, type RemediationIncidentEvent, api, describeError } from "@/lib/api";
import { Button } from "@/components/ui/Button";
import { Field } from "@/components/ui/Form";

import own from "./IncidentPage.module.css";
import styles from "./Remediation.module.css";

/**
 * "Message the AI" under a remediation incident's conversation: Enter sends, Shift+Enter starts
 * a new line. The AI answers with its next proposal, under the same rules and approvals.
 */
export function AiMessageBox({ incidentId, onSent }: { incidentId: string; onSent: (event: RemediationIncidentEvent) => void }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function send() {
    const trimmed = text.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setError(null);
    try {
      const event = await api.sendRemediationMessage(incidentId, trimmed);
      setText("");
      onSent(event);
    } catch (e) {
      // 409 says why in plain words (resolved, AI off); describeError shows it.
      setError(e instanceof ApiError && e.status === 403 ? t("incidents.chat.forbidden") : describeError(e));
    } finally {
      setBusy(false);
    }
  }

  function onKeyDown(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void send();
    }
  }

  return (
    <form
      className={own.messageBox}
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      <Field label={t("incidents.chat.box")} hint={t("incidents.chat.hint")}>
        <textarea
          className={styles.textarea}
          value={text}
          rows={2}
          maxLength={MAX_MESSAGE_LENGTH}
          disabled={busy}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={onKeyDown}
        />
      </Field>
      <div className={own.remediationLine}>
        <Button type="submit" size="small" variant="k" disabled={busy || !text.trim()}>
          {busy ? t("incidents.chat.sending") : t("incidents.chat.send")}
        </Button>
        {error && (
          <span role="alert" className={own.remediationError}>
            {error}
          </span>
        )}
      </div>
    </form>
  );
}
