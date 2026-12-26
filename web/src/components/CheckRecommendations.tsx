"use client";

import { type FormEvent, useCallback, useEffect, useId, useRef, useState } from "react";

import { type CheckRecommendation, type ProposedCheck, type RecommendedCheckChange, api, describeError } from "@/lib/api";
import { activeLocale, rich, t } from "@/i18n";
import { CHECK_TYPES, type CheckType, checkErrors, checkTitle } from "@/lib/alerts";
import { evidenceText, recommendationTitle } from "@/lib/serverWords";
import { usePolledData } from "@/lib/usePolledData";
import { Button } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { RelativeTime } from "@/components/ui/RelativeTime";
import { Switch } from "@/components/ui/Switch";

import { IntervalSelect } from "./IntervalSelect";
import { FormField, SlowNote } from "./MonitoringSettings";
import { ScanNow, looksEvery, useDiscovery } from "./ScanNow";

import admin from "./AdminPages.module.css";
import styles from "./CheckRecommendations.module.css";
import form from "./MonitoringSettings.module.css";

/** "Service postgresql@16-main.service", "Port 5432": what Add creates. */
function proposedTitle(check: ProposedCheck): string {
  return checkTitle({ origin: "server", entry_id: null, kind: check.kind, name: check.kind, instance: "", interval_ms: 0, timeout_ms: null, params: check.params });
}

/** A rule's note, its `commands` in code: "run `sudo usermod …`". */
function Note({ text }: { text: string }) {
  return (
    <span className={styles.note}>
      {text.split("`").map((part, i) => (i % 2 === 1 ? <code key={i}>{part}</code> : part))}
    </span>
  );
}

/**
 * Whether a check of `recommendation` needs something only a person has,
 * like a password or a Proxmox VE token (ADR-0233): Add then opens the form.
 */
const asks = (recommendation: CheckRecommendation) => recommendation.checks.some((c) => c.asks.length > 0);

/**
 * What the agent saw running that nothing checks yet (ADR-0134), with
 * Add, Edit and Dismiss. Add asks the server to add the checks it
 * proposes with their alerts, in one call (ADR-0230); Edit first shows
 * them in the fields of Add a check. Nothing is added without a click.
 */
export function CheckRecommendations({
  serverId,
  osFamily,
  intervalMs,
  canEdit,
  onAdded,
}: {
  serverId: string;
  osFamily: string;
  /** The site's interval, for the proposed checks that have none of their own. */
  intervalMs: number;
  canEdit: boolean;
  onAdded: () => void;
}) {
  const titleId = useId();
  const fetcher = useCallback((signal: AbortSignal) => api.recommendations(serverId, signal), [serverId]);
  const data = usePolledData(fetcher, { intervalMs: 60_000 });
  const discovery = useDiscovery(serverId, data.refresh);
  const [showDismissed, setShowDismissed] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [failure, setFailure] = useState<{ key: string; text: string } | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  // Cancel gives the focus back to the Edit button it came from.
  const editButtons = useRef(new Map<string, HTMLButtonElement>());
  const refocus = useRef<string | null>(null);
  useEffect(() => {
    if (refocus.current === null) return;
    editButtons.current.get(refocus.current)?.focus();
    refocus.current = null;
  });

  if (!data.data) return null;
  const { reported_at, recommendations } = data.data;
  const open = recommendations.filter((r) => r.dismissed_at === null);
  const dismissed = recommendations.filter((r) => r.dismissed_at !== null);

  async function act(key: string, what: () => Promise<void>, after: () => void) {
    setBusy(key);
    setFailure(null);
    try {
      await what();
      after();
      data.refresh();
    } catch (e) {
      setFailure({ key, text: t("checks.rec.failed", { error: describeError(e) }) });
    } finally {
      setBusy(null);
    }
  }

  const source =
    reported_at === null ? (
      osFamily === "windows" ? (
        t("checks.rec.windows")
      ) : (
        t("checks.rec.notYet")
      )
    ) : (
      rich("checks.rec.source", {
        when: <RelativeTime value={reported_at} now={data.updatedAt ?? new Date()} />,
        every: looksEvery(discovery.data),
      })
    );

  return (
    <section className={styles.box} aria-labelledby={titleId}>
      <div className={styles.head}>
        <h3 id={titleId} className={styles.title}>
          {t("checks.rec.title")}
        </h3>
        <span className={admin.dim}>{source}</span>
        {canEdit && <ScanNow serverId={serverId} osFamily={osFamily} discovery={discovery} />}
      </div>
      {reported_at !== null && open.length === 0 && (
        <p className={styles.none}>{t("checks.rec.none")}</p>
      )}
      <ul className={styles.list}>
        {(showDismissed ? recommendations : open).map((r) => {
          const isDismissed = r.dismissed_at !== null;
          const count = r.checks.length;
          // A password or token to give first: Add opens the form, and its label says so (DESIGN.md).
          const opensForm = asks(r);
          const keepEditButton = (el: HTMLButtonElement | null) => {
            if (el) editButtons.current.set(r.key, el);
            else editButtons.current.delete(r.key);
          };
          return (
            <li key={r.key} className={styles.item}>
              <div className={styles.text}>
                <span className={styles.name}>{recommendationTitle(r)}</span>
                <span className={admin.dim}>{r.evidence.map(evidenceText).join(", ")}.</span>
                <span className={styles.adds}>
                  {isDismissed
                    ? r.dismissed_by
                      ? t("checks.rec.dismissedBy", { name: r.dismissed_by })
                      : t("checks.rec.dismissed")
                    : t("checks.rec.adds", { count, checks: r.checks.map(proposedTitle).join(", ") })}
                </span>
                {r.note && !isDismissed && <Note text={activeLocale() === "fr" ? r.note.fr : r.note.en} />}
                {failure?.key === r.key && (
                  <span role="alert" className={admin.hintError}>
                    {failure.text}
                  </span>
                )}
              </div>
              {canEdit && editing !== r.key && (
                <span className={styles.actions}>
                  {isDismissed ? (
                    <Button
                      size="small"
                      disabled={busy !== null}
                      onClick={() => void act(r.key, () => api.restoreRecommendation(serverId, r.key), () => undefined)}
                    >
                      {t("checks.rec.bringBack")}
                    </Button>
                  ) : (
                    <>
                      {opensForm ? (
                        <Button
                          variant="k"
                          size="small"
                          disabled={busy !== null}
                          ref={keepEditButton}
                          aria-label={t("checks.rec.addLabelForm", { count, title: recommendationTitle(r) })}
                          onClick={() => setEditing(r.key)}
                        >
                          {t("checks.rec.addForm", { count })}
                        </Button>
                      ) : (
                        <>
                          <Button
                            variant="k"
                            size="small"
                            disabled={busy !== null}
                            aria-label={t("checks.rec.addLabel", { count, title: recommendationTitle(r) })}
                            onClick={() => void act(r.key, () => api.acceptRecommendations(serverId, [{ key: r.key }]).then(() => undefined), onAdded)}
                          >
                            {busy === r.key ? t("checks.rec.adding") : t("checks.rec.add", { count })}
                          </Button>
                          <Button
                            size="small"
                            disabled={busy !== null}
                            ref={keepEditButton}
                            aria-label={t("checks.rec.editLabel", { title: recommendationTitle(r) })}
                            onClick={() => setEditing(r.key)}
                          >
                            {t("checks.rec.edit")}
                          </Button>
                        </>
                      )}
                      <Button
                        size="small"
                        disabled={busy !== null}
                        aria-label={t("checks.rec.dismissLabel", { title: recommendationTitle(r) })}
                        onClick={() => void act(r.key, () => api.dismissRecommendation(serverId, r.key), () => undefined)}
                      >
                        {t("checks.rec.dismiss")}
                      </Button>
                    </>
                  )}
                </span>
              )}
              {canEdit && editing === r.key && !isDismissed && (
                <EditRecommendation
                  recommendation={r}
                  intervalMs={intervalMs}
                  onAccept={(changes) => api.acceptRecommendations(serverId, [{ key: r.key, changes }])}
                  onDone={() => {
                    setEditing(null);
                    onAdded();
                    data.refresh();
                  }}
                  onCancel={() => {
                    refocus.current = r.key;
                    setEditing(null);
                  }}
                />
              )}
            </li>
          );
        })}
      </ul>
      {dismissed.length > 0 && (
        <Button size="small" className={styles.toggle} onClick={() => setShowDismissed((v) => !v)}>
          {showDismissed ? t("checks.rec.hide") : t("checks.rec.show", { count: dismissed.length })}
        </Button>
      )}
    </section>
  );
}

/** One proposed check in the Edit form: its fields, how often, and whether its alerts are added. */
interface Draft {
  check: ProposedCheck;
  type: CheckType | undefined;
  values: Record<string, string>;
  intervalMs: number;
  alert: boolean;
}

/** The site's interval of built-in checks, unless the check proposes its own. */
const draftOf = (check: ProposedCheck, siteIntervalMs: number): Draft => {
  const type = CHECK_TYPES.find((k) => k.kind === check.kind);
  const values = Object.fromEntries((type?.fields ?? []).map((f) => [f.key, check.params[f.key] ?? f.initial ?? ""]));
  return { check, type, values, intervalMs: check.interval_ms ?? siteIntervalMs, alert: true };
};

/** The fields a check asks for that are still empty, even those Add a check leaves optional. */
function askedErrors({ check, type, values }: Draft): Record<string, string> {
  const fields = (type?.fields ?? []).filter((f) => check.asks.includes(f.key) && (values[f.key] ?? "").trim() === "");
  return Object.fromEntries(fields.map((f) => [f.key, t("checks.error.field", { field: f.label.toLowerCase() })]));
}

/**
 * What the server is sent for `draft`: the check as proposed, and the
 * person's values. With its alert switched on, its alerts go as proposed;
 * switched off, each is sent without levels, so none is added.
 */
function changeOf({ check, type, values, intervalMs, alert }: Draft): RecommendedCheckChange {
  const params = type
    ? {
        ...Object.fromEntries(type.fields.map((f) => [f.key, (values[f.key] ?? "").trim()]).filter(([, value]) => value !== "")),
        ...type.fixed,
      }
    : undefined;
  const alerts = alert ? undefined : check.alerts.map(({ metric }) => ({ metric, warning: null, critical: null }));
  return { check: { kind: check.kind, params: check.params }, params, interval_ms: intervalMs, alerts };
}

/**
 * The checks of a recommendation in the fields of Add a check, filled in
 * with what it proposes; Add sends what the person changed with the
 * recommendation's key, and the server adds them (ADR-0230).
 */
function EditRecommendation({
  recommendation,
  intervalMs,
  onAccept,
  onDone,
  onCancel,
}: {
  recommendation: CheckRecommendation;
  intervalMs: number;
  onAccept: (changes: RecommendedCheckChange[]) => Promise<unknown>;
  onDone: () => void;
  onCancel: () => void;
}) {
  const [drafts, setDrafts] = useState(() => recommendation.checks.map((check) => draftOf(check, intervalMs)));
  const [errors, setErrors] = useState<Record<string, string>[]>([]);
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const count = drafts.length;
  const titleId = useId();
  const formRef = useRef<HTMLFormElement>(null);
  // Opened from the keyboard, the person carries on in its first field.
  useEffect(() => formRef.current?.querySelector<HTMLElement>("input, select")?.focus(), []);

  const change = (index: number, next: Partial<Draft>) => setDrafts((all) => all.map((d, i) => (i === index ? { ...d, ...next } : d)));

  async function submit(event: FormEvent) {
    event.preventDefault();
    const found = drafts.map((d) => (d.type ? { ...checkErrors(d.type, d.values), ...askedErrors(d) } : {}));
    setErrors(found);
    if (found.some((e) => Object.keys(e).length > 0)) return;
    setBusy(true);
    setFailure(null);
    try {
      await onAccept(drafts.map(changeOf));
      onDone();
    } catch (e) {
      setFailure(t("checks.rec.failed", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form ref={formRef} className={cx(form.form, styles.edit)} onSubmit={(e) => void submit(e)} noValidate aria-labelledby={titleId}>
      <h4 id={titleId} className={form.formTitle}>
        {t("checks.rec.editForm", { title: recommendationTitle(recommendation) })}
      </h4>
      {drafts.map((draft, index) => (
        <fieldset key={index} className={styles.check}>
          <legend className={styles.legend}>{proposedTitle(draft.check)}</legend>
          {draft.type && (
            <div className={form.fields}>
              {draft.type.fields
                .filter((field) => !field.advanced || draft.check.asks.includes(field.key))
                .map((field) => (
                  <FormField
                    key={field.key}
                    field={field}
                    value={draft.values[field.key] ?? ""}
                    error={errors[index]?.[field.key]}
                    onChange={(value) => change(index, { values: { ...draft.values, [field.key]: value } })}
                  />
                ))}
            </div>
          )}
          <div className={admin.field}>
            <span>{t("monitoring.howOften")}</span>
            <IntervalSelect
              label={t("monitoring.howOftenToCheck")}
              value={draft.intervalMs}
              onChange={(ms) => change(index, { intervalMs: ms ?? draft.check.interval_ms ?? intervalMs })}
            />
          </div>
          {draft.check.alerts.length > 0 && (
            <>
              <Switch
                checked={draft.alert}
                onChange={(alert) => change(index, { alert })}
                label={draft.check.alerts.some((a) => a.critical !== null) ? t("monitoring.raiseCritical") : t("monitoring.raiseWarning")}
              />
              {draft.alert && (
                <SlowNote durationS={Math.max(...draft.check.alerts.map((a) => a.duration_s))} intervalS={draft.intervalMs / 1000} />
              )}
            </>
          )}
        </fieldset>
      ))}
      <div className={form.buttons}>
        <Button variant="k" type="submit" disabled={busy}>
          {busy ? t("checks.rec.adding") : t("checks.rec.add", { count })}
        </Button>
        <Button variant="ghost" onClick={onCancel} disabled={busy}>
          {t("monitoring.cancel")}
        </Button>
        {failure && (
          <span role="alert" className={admin.hintError}>
            {failure}
          </span>
        )}
      </div>
    </form>
  );
}
