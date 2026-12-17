"use client";

import { type FormEvent, useCallback, useState } from "react";

import { rich, t } from "@/i18n";
import {
  ApiError,
  type FollowUpChoice,
  type FollowUpPolicy,
  type FollowUpPolicyList,
  type FollowUpStep,
  type FollowUpStepView,
  type OnCallPerson,
  api,
  describeError,
} from "@/lib/api";
import { covers, minutesText, stepRequest, stepTargets } from "@/lib/followUp";
import { useMe, useMultiCustomer } from "@/lib/me";
import { channelScopes, scopeValue } from "@/lib/notifications";
import { move, placeName } from "@/lib/onCall";
import { usePolledData } from "@/lib/usePolledData";
import { Button, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Switch } from "@/components/ui/Switch";

import admin from "./AdminPages.module.css";
import { loadPlaces } from "./adminParts";
import { apiMessage } from "./apiMessage";
import styles from "./OnCall.module.css";

const loadPolicies = (signal: AbortSignal) => api.followUpPolicies(signal);

/** Minutes until a follow-up tells the administrators: each step's wait adds up; the first step's when none does. */
export function administratorsWait(steps: Pick<FollowUpStep, "after_minutes" | "administrators">[]): number | null {
  const last = steps.findIndex((s) => s.administrators);
  const counted = steps.slice(0, last < 0 ? 1 : last + 1);
  return counted.length ? counted.reduce((sum, s) => sum + s.after_minutes, 0) : null;
}


const NEW_STEP: FollowUpStep = { after_minutes: 15, on_call: [], users: [], channels: [], administrators: true };

/** "In 15 minutes": a step's checkboxes, one per schedule, person or channel. */
function Checks({
  legend,
  options,
  chosen,
  onChange,
}: {
  legend: string;
  options: { id: string; name: string }[];
  chosen: string[];
  onChange: (ids: string[]) => void;
}) {
  if (options.length === 0) return null;
  return (
    <fieldset className={styles.checks}>
      <legend>{legend}</legend>
      {options.map((o) => (
        <label key={o.id}>
          <input
            type="checkbox"
            checked={chosen.includes(o.id)}
            onChange={(e) => onChange(e.target.checked ? [...chosen, o.id] : chosen.filter((id) => id !== o.id))}
          />{" "}
          {o.name}
        </label>
      ))}
    </fieldset>
  );
}

/** Setting the steps of one place: who is told, after how long without acknowledgement. */
function FollowUpForm({
  policy,
  list,
  start,
  onSaved,
  onCancel,
}: {
  policy?: FollowUpPolicy;
  list: FollowUpPolicyList;
  /** The steps a new follow-up starts with. */
  start?: FollowUpStep[];
  onSaved: () => void;
  onCancel: () => void;
}) {
  const me = useMe();
  const { data: places } = usePolledData(loadPlaces);
  const scopes = channelScopes(me, places?.customers ?? [], places?.sites ?? [], policy);
  const [scope, setScope] = useState(policy ? scopeValue(policy) : "");
  const chosen = scopes.find((s) => s.value === scope) ?? (scopes.length === 1 ? scopes[0] : undefined);
  const [steps, setSteps] = useState<FollowUpStep[]>(policy ? policy.steps.map(stepRequest) : (start ?? [{ ...NEW_STEP }]));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const peopleFetcher = useCallback(
    (signal: AbortSignal): Promise<{ people: OnCallPerson[] }> =>
      chosen ? api.onCallPeople({ customer_id: chosen.customer_id, site_id: chosen.site_id }, signal) : Promise.resolve({ people: [] }),
    // Only a change of place asks again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [chosen?.value],
  );
  const { data: candidates } = usePolledData(peopleFetcher);
  const siteCustomer = new Map((places?.sites ?? []).map((s) => [s.id, s.customer_id]));
  const fits = (c: FollowUpChoice) => (chosen ? covers(c, chosen, siteCustomer) : false);
  // People already named stay choices, though they could not be added now.
  const named = (policy?.steps ?? []).flatMap((s) => s.users).map((u) => ({ id: u.id, name: u.name ?? t("onCall.removedUser") }));
  const people = [
    ...(candidates?.people ?? []).map((p) => ({ id: p.id, name: p.has_contact ? p.username : t("onCall.noContactYet", { name: p.username }) })),
    ...named.filter((n) => !(candidates?.people ?? []).some((p) => p.id === n.id)),
  ].filter((p, i, all) => all.findIndex((q) => q.id === p.id) === i);

  const change = (index: number, patch: Partial<FollowUpStep>) =>
    setSteps(steps.map((s, i) => (i === index ? { ...s, ...patch } : s)));

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!chosen) return setError(t("followUp.missingPlace"));
    setBusy(true);
    setError(null);
    try {
      await api.saveFollowUpPolicy({ customer_id: chosen.customer_id, site_id: chosen.site_id, steps });
      onSaved();
    } catch (e) {
      setError(apiMessage(e, 400));
      setBusy(false);
    }
  }

  return (
    <form className={styles.form} onSubmit={(e) => void submit(e)} aria-label={policy ? t("followUp.edit") : t("followUp.new")}>
      {scopes.length > 1 && (
        <label className={admin.field}>
          {t("followUp.for")}
          <select className={fieldClass} required value={chosen?.value ?? ""} disabled={Boolean(policy)} onChange={(e) => setScope(e.target.value)}>
            <option value="" disabled>
              {t("onCall.choose")}
            </option>
            {scopes.map((s) => (
              <option key={s.value} value={s.value}>
                {s.label}
              </option>
            ))}
          </select>
          <span className={admin.fieldNote}>{t("followUp.forNote")}</span>
        </label>
      )}
      {steps.length === 0 && <p className={admin.dim}>{t("followUp.noSteps")}</p>}
      <ol className={styles.steps}>
        {steps.map((step, i) => (
          <li key={i} aria-label={t("followUp.stepName", { number: i + 1 })}>
            <div className={styles.stepHead}>
              <strong>{t("followUp.stepName", { number: i + 1 })}</strong>
              <label className={styles.inline}>
                {rich(i > 0 ? "followUp.afterPrevious" : "followUp.after", {
                  minutes: (
                    <input
                      className={fieldClass}
                      type="number"
                      min={1}
                      max={1440}
                      required
                      aria-label={t("followUp.minutesBefore", { number: i + 1 })}
                      value={step.after_minutes}
                      onChange={(e) => change(i, { after_minutes: Number(e.target.value) })}
                    />
                  ),
                })}
              </label>
              <Button size="small" disabled={i === 0} aria-label={t("followUp.up", { number: i + 1 })} onClick={() => setSteps(move(steps, i, -1))}>
                ↑
              </Button>
              <Button
                size="small"
                disabled={i === steps.length - 1}
                aria-label={t("followUp.down", { number: i + 1 })}
                onClick={() => setSteps(move(steps, i, 1))}
              >
                ↓
              </Button>
              <Button size="small" aria-label={t("followUp.removeStep", { number: i + 1 })} onClick={() => setSteps(steps.filter((_, j) => j !== i))}>
                {t("followUp.remove")}
              </Button>
            </div>
            <Switch
              checked={step.administrators}
              onChange={(administrators) => change(i, { administrators })}
              label={t("followUp.administratorsLabel")}
            />
            <Checks
              legend={t("followUp.personOnCallOf")}
              options={list.schedules.filter(fits)}
              chosen={step.on_call}
              onChange={(on_call) => change(i, { on_call })}
            />
            <Checks legend={t("followUp.people")} options={chosen ? people : []} chosen={step.users} onChange={(users) => change(i, { users })} />
            <Checks legend={t("followUp.channels")} options={list.channels.filter(fits)} chosen={step.channels} onChange={(channels) => change(i, { channels })} />
          </li>
        ))}
      </ol>
      <div>
        <Button size="small" disabled={steps.length >= 10} onClick={() => setSteps([...steps, { ...NEW_STEP, administrators: false }])}>
          {t("followUp.addStep")}
        </Button>
      </div>
      <div className={admin.formFoot}>
        <Button type="submit" variant="k" disabled={busy}>
          {busy ? t("onCall.saving") : t("onCall.save")}
        </Button>
        <Button onClick={onCancel} disabled={busy}>
          {t("onCall.cancel")}
        </Button>
        {error && (
          <p className={admin.formError} role="alert">
            {error}
          </p>
        )}
      </div>
    </form>
  );
}

/**
 * A follow-up as a chain of tiles: the alert itself, then each step with
 * its wait and who it tells, and "+ Add a step" at the end when given.
 */
function Chain({ label, steps, onAdd }: { label: string; steps: FollowUpStepView[]; onAdd?: () => void }) {
  return (
    <ol className={styles.chain} aria-label={label}>
      <li className={styles.chainItem}>
        <div className={styles.link}>
          <span className={cx(styles.kicker, styles.bad)}>{t("followUp.chain.first")}</span>
          <strong>{t("followUp.chain.now")}</strong>
          <span className={styles.help}>{t("followUp.chain.firstWho")}</span>
        </div>
      </li>
      {steps.length === 0 && (
        <li className={styles.chainItem}>
          <span className={styles.arrow} aria-hidden="true">
            →
          </span>
          <div className={styles.link}>
            <span className={styles.help}>{t("followUp.nobodyAfter")}</span>
          </div>
        </li>
      )}
      {steps.map((step, i) => (
        <li key={i} className={styles.chainItem}>
          <span className={styles.arrow} aria-hidden="true">
            →
          </span>
          <div className={styles.link}>
            <span className={styles.kicker}>{t("followUp.chain.without")}</span>
            <strong>
              {step.after_minutes === 0
                ? t("followUp.chain.now")
                : i === 0
                ? t("followUp.chain.after", { minutes: minutesText(step.after_minutes) })
                : t("followUp.chain.later", { minutes: minutesText(step.after_minutes) })}
            </strong>
            <span className={styles.help}>{stepTargets(step)}</span>
          </div>
        </li>
      ))}
      {onAdd && (
        <li className={styles.chainItem}>
          <span className={styles.arrow} aria-hidden="true">
            →
          </span>
          <button type="button" className={cx(styles.link, styles.linkAdd)} onClick={onAdd}>
            {t("followUp.chain.add")}
          </button>
        </li>
      )}
    </ol>
  );
}

/**
 * "If nobody acknowledges" (ADR-0082): who is told next, per place, for
 * administrators. Others get 403 from the API and see nothing.
 */
export function FollowUpSection({ enabled }: { enabled: boolean }) {
  const multi = useMultiCustomer();
  const { data, error, refresh } = usePolledData(loadPolicies, { enabled });
  const [editing, setEditing] = useState<FollowUpPolicy | null | undefined>(undefined);
  if (!enabled || (error instanceof ApiError && error.status === 403)) return null;
  const several = multi && new Set((data?.policies ?? []).map((p) => p.customer_id).filter(Boolean)).size > 1;
  const wait = administratorsWait(data?.default_steps ?? []) ?? 15;
  const saved = () => {
    setEditing(undefined);
    refresh();
  };
  return (
    <section className={styles.card} aria-labelledby="follow-up-title">
      <div>
        <h2 id="follow-up-title" className={styles.cardTitle}>
          {t("followUp.title")}
        </h2>
        <p className={styles.help}>{t("followUp.intro")}</p>
      </div>
      {!data && error !== null ? (
        <p role="alert">{describeError(error)}</p>
      ) : data ? (
        <>
          {/* A new follow-up's form starts from the default and shows it. */}
          {editing !== null && (
            <div className={styles.place} role="group" aria-label={t("followUp.default")}>
              <strong>{t("followUp.default")}</strong>
              <p className={styles.help}>{t("followUp.defaultText", { minutes: minutesText(wait) })}</p>
              <Chain label={t("followUp.chain.label", { place: t("followUp.default") })} steps={data.default_steps} onAdd={() => setEditing(null)} />
            </div>
          )}
          {editing === null && (
            <FollowUpForm
              list={data}
              start={[...data.default_steps.map(stepRequest), { ...NEW_STEP, administrators: false }]}
              onCancel={() => setEditing(undefined)}
              onSaved={saved}
            />
          )}
          {data.policies.map((p) =>
            editing?.id === p.id ? (
              <FollowUpForm key={p.id} policy={p} list={data} onCancel={() => setEditing(undefined)} onSaved={saved} />
            ) : (
              <div key={p.id} className={styles.place} aria-label={t("followUp.forPlace", { place: placeName(p, several, multi) })} role="group">
                <strong>{placeName(p, several, multi)}</strong>
                <Chain label={t("followUp.chain.label", { place: placeName(p, several, multi) })} steps={p.steps} />
                <div className={styles.buttons}>
                  <Button size="small" onClick={() => setEditing(p)}>
                    {t("onCall.edit")}
                  </Button>
                  <InlineConfirm
                    trigger={t("followUp.backToDefault")}
                    triggerVariant="default"
                    title={t("followUp.useDefault.title", { place: placeName(p, several, multi) })}
                    consequence={t("followUp.useDefault.consequence", { minutes: minutesText(wait) })}
                    confirmLabel={t("followUp.useDefault.confirm")}
                    onConfirm={async () => {
                      await api.deleteFollowUpPolicy(p.id);
                      refresh();
                    }}
                    describeError={describeError}
                  />
                </div>
              </div>
            ),
          )}
        </>
      ) : null}
    </section>
  );
}
