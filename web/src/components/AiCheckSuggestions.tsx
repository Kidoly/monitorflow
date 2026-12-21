"use client";

import { type FormEvent, useCallback, useId, useState } from "react";

import { type AiCheckSuggestion, type AiCheckSuggestionChanges, type EffectiveSensor, api, describeError } from "@/lib/api";
import { rich, t } from "@/i18n";
import { CHECK_TYPES, checkTitle, describeThreshold, shapeOf } from "@/lib/alerts";
import { every } from "@/lib/intervals";
import { usePolledData } from "@/lib/usePolledData";
import { Button, fieldClass } from "@/components/ui/Button";
import { Field, FieldRow, FormActions } from "@/components/ui/Form";
import { RelativeTime } from "@/components/ui/RelativeTime";

import admin from "./AdminPages.module.css";
import { IntervalSelect } from "./IntervalSelect";
import styles from "./AiCheckSuggestions.module.css";

/** The suggestion as the check it adds, to name it and its alert as the Sensors tab does. */
function asSensor(s: AiCheckSuggestion): EffectiveSensor {
  return { origin: "server", entry_id: null, kind: s.kind, name: s.name, instance: "", interval_ms: s.interval_ms, timeout_ms: null, params: s.params };
}

function title(s: AiCheckSuggestion): string {
  return checkTitle(asSensor(s));
}

/** "Critical when nginx.service is not running, for 2 min." */
function alertText(s: AiCheckSuggestion): string {
  const shape = shapeOf([asSensor(s)], s.metric, null);
  return describeThreshold(shape, {
    origin: "server",
    threshold_id: null,
    metric: s.metric,
    instance: null,
    enabled: true,
    comparison: s.comparison,
    warning: s.warning,
    critical: s.critical,
    duration_s: s.duration_s,
    hysteresis: 0,
  });
}

function paramLabel(kind: string, key: string): string {
  return CHECK_TYPES.find((c) => c.kind === kind)?.fields.find((f) => f.key === key)?.label ?? key;
}

/** A level as typed: null when empty, undefined when not a number. */
function level(text: string): number | null | undefined {
  if (text.trim() === "") return null;
  const value = Number(text.trim().replace(",", "."));
  return Number.isFinite(value) ? value : undefined;
}

const ASK = "ask";

/**
 * The checks the AI suggested for a server (ADR-0239), next to the
 * recommended checks: asked for only when a person presses Ask the AI,
 * each added, changed then added, or refused by a person. Hidden while
 * nobody may ask and nothing waits.
 */
export function AiCheckSuggestions({ serverId, canEdit, onAdded }: { serverId: string; canEdit: boolean; onAdded: () => void }) {
  const titleId = useId();
  const fetcher = useCallback((signal: AbortSignal) => api.aiSuggestions(serverId, signal), [serverId]);
  const data = usePolledData(fetcher, { intervalMs: 60_000 });
  const [busy, setBusy] = useState<string | null>(null);
  const [failure, setFailure] = useState<{ key: string; text: string } | null>(null);
  const [nothing, setNothing] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);

  if (!data.data) return null;
  const { available, asking, suggestions } = data.data;
  if (suggestions.length === 0 && !(available && canEdit)) return null;
  const latest = suggestions[0];

  async function act(key: string, what: () => Promise<void>) {
    setBusy(key);
    setFailure(null);
    setNothing(false);
    try {
      await what();
      data.refresh();
    } catch (e) {
      setFailure({ key, text: t("ai.suggest.failed", { error: describeError(e) }) });
    } finally {
      setBusy(null);
    }
  }

  const ask = () =>
    act(ASK, async () => {
      const answer = await api.askAiSuggestions(serverId);
      setEditing(null);
      setNothing(answer.suggestions.length === 0);
    });
  const add = (s: AiCheckSuggestion, changes: AiCheckSuggestionChanges) =>
    act(s.id, async () => {
      await api.acceptAiSuggestion(serverId, s.id, changes);
      setEditing(null);
      onAdded();
    });

  return (
    <section className={styles.box} aria-labelledby={titleId}>
      <div className={styles.head}>
        <div className={styles.text}>
          <h3 id={titleId} className={styles.title}>
            {t("ai.suggest.title")}
          </h3>
          <span className={admin.dim}>{t("ai.suggest.lede")}</span>
        </div>
        {canEdit && available && (
          <Button disabled={busy !== null || asking} onClick={() => void ask()}>
            {busy === ASK || asking ? t("ai.suggest.asking") : t("ai.suggest.ask")}
          </Button>
        )}
      </div>
      {failure?.key === ASK && (
        <p role="alert" className={admin.hintError}>
          {failure.text}
        </p>
      )}
      {nothing && <p role="status">{t("ai.suggest.nothing")}</p>}
      {latest && (
        <span className={admin.dim}>
          {rich("ai.suggest.from", { source: latest.source, when: <RelativeTime value={latest.asked_at} now={data.updatedAt ?? new Date()} /> })}
        </span>
      )}
      {suggestions.length > 0 && (
        <ul className={styles.list}>
          {suggestions.map((s) => {
            const name = title(s);
            return (
              <li key={s.id} className={styles.item}>
                <div className={styles.row}>
                  <div className={styles.text}>
                    <span className={styles.name}>{name}</span>
                    <span className={styles.alert}>
                      {t("ai.suggest.runs", { every: every(s.interval_ms) })} {alertText(s)}
                    </span>
                    {/* The AI's words: untrusted, shown as text, never as markup or a link. */}
                    <span className={admin.dim}>{t("ai.suggest.says", { reason: s.justification })}</span>
                    {failure?.key === s.id && editing !== s.id && (
                      <span role="alert" className={admin.hintError}>
                        {failure.text}
                      </span>
                    )}
                  </div>
                  {canEdit && editing !== s.id && (
                    <span className={styles.actions}>
                      <Button
                        variant="k"
                        size="small"
                        disabled={busy !== null}
                        aria-label={t("ai.suggest.addLabel", { name })}
                        onClick={() => void add(s, {})}
                      >
                        {busy === s.id ? t("ai.suggest.adding") : t("ai.suggest.add")}
                      </Button>
                      <Button
                        size="small"
                        disabled={busy !== null}
                        aria-label={t("ai.suggest.changeLabel", { name })}
                        onClick={() => {
                          setFailure(null);
                          setEditing(s.id);
                        }}
                      >
                        {t("ai.suggest.change")}
                      </Button>
                      <Button
                        size="small"
                        disabled={busy !== null}
                        aria-label={t("ai.suggest.refuseLabel", { name })}
                        onClick={() => void act(s.id, () => api.refuseAiSuggestion(serverId, s.id))}
                      >
                        {t("ai.suggest.refuse")}
                      </Button>
                    </span>
                  )}
                </div>
                {editing === s.id && (
                  <ChangeForm
                    suggestion={s}
                    name={name}
                    busy={busy === s.id}
                    error={failure?.key === s.id ? failure.text : null}
                    onAdd={(changes) => void add(s, changes)}
                    onCancel={() => setEditing(null)}
                  />
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

/** The suggestion's parameters, interval and levels, to change before adding it. */
function ChangeForm({
  suggestion,
  name,
  busy,
  error,
  onAdd,
  onCancel,
}: {
  suggestion: AiCheckSuggestion;
  name: string;
  busy: boolean;
  error: string | null;
  onAdd: (changes: AiCheckSuggestionChanges) => void;
  onCancel: () => void;
}) {
  const [params, setParams] = useState(suggestion.params);
  const [intervalMs, setIntervalMs] = useState(suggestion.interval_ms);
  const [warning, setWarning] = useState(suggestion.warning === null ? "" : String(suggestion.warning));
  const [critical, setCritical] = useState(suggestion.critical === null ? "" : String(suggestion.critical));
  const [errors, setErrors] = useState<{ warning?: string; critical?: string }>({});

  function submit(e: FormEvent) {
    e.preventDefault();
    const levels = { warning: level(warning), critical: level(critical) };
    const found: typeof errors = {};
    if (levels.warning === undefined) found.warning = t("ai.suggest.notANumber");
    if (levels.critical === undefined) found.critical = t("ai.suggest.notANumber");
    if (levels.warning === null && levels.critical === null) found.critical = t("ai.suggest.levelsNeeded");
    setErrors(found);
    if (Object.keys(found).length > 0) return;
    onAdd({ params, interval_ms: intervalMs, levels: { warning: levels.warning ?? null, critical: levels.critical ?? null } });
  }

  return (
    <form className={styles.form} onSubmit={submit} noValidate aria-label={t("ai.suggest.formLabel", { name })}>
      {Object.keys(suggestion.params).length > 0 && (
        <FieldRow>
          {Object.entries(params).map(([key, value]) => (
            <Field key={key} label={paramLabel(suggestion.kind, key)}>
              <input className={fieldClass} value={value} onChange={(e) => setParams((p) => ({ ...p, [key]: e.target.value }))} />
            </Field>
          ))}
        </FieldRow>
      )}
      <div className={admin.field}>
        <span>{t("ai.suggest.howOften")}</span>
        <IntervalSelect label={t("ai.suggest.howOftenLabel", { name })} value={intervalMs} onChange={(ms) => setIntervalMs(ms ?? suggestion.interval_ms)} />
      </div>
      <FieldRow>
        <Field label={t("sensors.edit.warningAt")} error={errors.warning}>
          <input className={fieldClass} inputMode="decimal" placeholder={t("sensors.edit.noWarning")} value={warning} onChange={(e) => setWarning(e.target.value)} />
        </Field>
        <Field label={t("sensors.edit.criticalAt")} error={errors.critical}>
          <input className={fieldClass} inputMode="decimal" placeholder={t("sensors.edit.noCritical")} value={critical} onChange={(e) => setCritical(e.target.value)} />
        </Field>
      </FieldRow>
      {error && (
        <p role="alert" className={admin.hintError}>
          {error}
        </p>
      )}
      <FormActions>
        <Button type="submit" variant="k" disabled={busy}>
          {busy ? t("ai.suggest.adding") : t("ai.suggest.add")}
        </Button>
        <Button variant="ghost" onClick={onCancel}>
          {t("ui.cancel")}
        </Button>
      </FormActions>
    </form>
  );
}
