"use client";

import Link from "next/link";
import { type FormEvent, useCallback, useId, useMemo, useState } from "react";

import {
  ApiError,
  type CheckIntervalOf,
  type ConfigOwner,
  type EffectiveSensor,
  type EffectiveThreshold,
  type JmxTested,
  type RecommendedThreshold,
  type SensorConfigEntry,
  type TagRef,
  api,
  describeError,
} from "@/lib/api";
import { rich, t } from "@/i18n";
import {
  type CheckField,
  type CheckType,
  DEVICE_CHECK_TYPES,
  type Shape,
  SEVERITIES,
  checkErrors,
  checkRequests,
  checkTitle,
  formOf,
  saveCheckInterval,
  saveThreshold,
  shapeFor,
} from "@/lib/alerts";
import { type CatalogueEntry, CATALOGUE, entriesFor, mostUsed, pluginEntries } from "@/lib/catalogue";
import { type RuleErrors, type RuleForm, describeRule, formOfRule, kindOf, requestOf, ruleRequest } from "@/lib/rules";
import { every, slowAlertNote } from "@/lib/intervals";
import { useMe } from "@/lib/me";
import { METRIC_PREFIX, sensorInterval } from "@/lib/metrics";
import { names } from "@/lib/onCall";
import { siteHref } from "@/lib/routes";
import { type Severity } from "@/lib/thresholds";
import { usePolledData } from "@/lib/usePolledData";
import { Button, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { InfoTip } from "@/components/ui/Hint";
import { Banner, StaleBanner } from "@/components/ui/PageState";
import { Label } from "@/components/ui/StatusLabel";
import { Switch } from "@/components/ui/Switch";
import { SegmentedControl } from "@/components/ui/SegmentedControl";

import { ProbeSelect, probeLabel, probeValue, useProbes } from "./AddDevice";
import { ConditionFields, KindFields, KindSelect, Recommendations, RulePreview } from "./RuleEditor";
import { CheckCatalogue } from "./CheckCatalogue";
import { JolokiaCertificate, NewJolokiaCertificate, jmxTestRequest, needsJolokiaTrust } from "./JolokiaCertificate";
import { type Inherit, IntervalControl, IntervalSelect } from "./IntervalSelect";

import admin from "./AdminPages.module.css";
import styles from "./MonitoringSettings.module.css";
import { LoadState } from "./LoadState";

/**
 * Whose settings the panel shows: one server of a site, a whole site, or
 * a tag, which every server carrying it gets over its site (ADR-0240).
 */
export type Target =
  | { kind: "server"; id: string; siteId: string; siteName: string; osFamily: string }
  | { kind: "site"; id: string; siteName: string }
  | { kind: "tag"; id: string; name: string };

interface Data {
  thresholds: EffectiveThreshold[];
  /** Rules MonitorFlow suggests for the site (ADR-0153). */
  recommended: RecommendedThreshold[];
  sensors: EffectiveSensor[];
  /** The target's own rows, for the checks it turned off. */
  rows: SensorConfigEntry[];
  /** How often the site's built-in checks run (ADR-0097). */
  interval: CheckIntervalOf;
  /** For a server, what its site runs: the checks it inherits. */
  siteSensors: EffectiveSensor[] | null;
}

const ownerOf = (target: Target): ConfigOwner => ({ kind: `${target.kind}s`, id: target.id });
/** The site a server's or a site's value may go to; a tag's stays the tag's. */
const siteOwner = (target: Target): ConfigOwner =>
  target.kind === "server" ? { kind: "sites", id: target.siteId } : ownerOf(target);
/** The layer of the target's own rows, as `origin` names it. */
const layerOf = (target: Target) => target.kind;

async function loadTag(id: string, signal: AbortSignal): Promise<Data> {
  const [{ thresholds }, effective, rows] = await Promise.all([
    api.tagThresholds(id, signal),
    api.tagSensors(id, signal),
    api.sensorRows({ kind: "tags", id }, signal).then((r) => r.entries),
  ]);
  return {
    thresholds,
    recommended: [],
    sensors: effective.sensors,
    rows,
    interval: { check_interval_ms: effective.check_interval_ms, check_interval_origin: "default" },
    siteSensors: null,
  };
}

async function load(target: Target, signal: AbortSignal): Promise<Data> {
  if (target.kind === "tag") return loadTag(target.id, signal);
  const server = target.kind === "server";
  const [{ thresholds, recommended }, effective, rows, site] = await Promise.all([
    server ? api.serverThresholds(target.id, signal) : api.siteThresholds(target.id, signal),
    server ? api.serverSensors(target.id, signal) : api.siteSensors(target.id, signal),
    api.sensorRows(ownerOf(target), signal).then((r) => r.entries),
    server ? api.siteSensors(target.siteId, signal).then((s) => s.sensors) : null,
  ]);
  const { check_interval_ms, check_interval_origin } = effective;
  return {
    thresholds,
    recommended: recommended ?? [],
    sensors: effective.sensors,
    rows,
    interval: { check_interval_ms, check_interval_origin },
    siteSensors: site,
  };
}

/**
 * The alerts and checks of a server or a site, in plain words, with what
 * each value comes from (ADR-0057). Site values are defaults that a
 * server's own values replace; `canEdit` shows the controls, the API
 * decides.
 */
export function MonitoringSettings({ target, canEdit }: { target: Target; canEdit: boolean }) {
  const fetcher = useCallback((signal: AbortSignal) => load(target, signal), [target]);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher);
  if (!data || !updatedAt) {
    return <LoadState what={t("monitoring.what")} error={error} onRetry={refresh} label={t("monitoring.loading")} />;
  }
  return (
    <div className={styles.panel}>
      {stale && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {!canEdit && <Banner tone="info">{target.kind === "tag" ? t("monitoring.readOnlyTag") : t("monitoring.readOnly")}</Banner>}
      <Alerts target={target} data={data} canEdit={canEdit} onChanged={refresh} />
      <Checks target={target} data={data} canEdit={canEdit} onChanged={refresh} />
    </div>
  );
}

/**
 * "Site default", "Tag databases", "This server only": where a value comes
 * from. Built-in values say nothing: only what differs from the defaults
 * is marked. A tag's value names the tags it won over (ADR-0240), so a
 * priority is never a guess.
 */
function Origin({ target, source }: { target: Target; source: Pick<EffectiveThreshold, "origin" | "tag" | "also_set_by"> }) {
  const { origin } = source;
  if (origin === "default") return null;
  if (target.kind === "site") return <Label tone="info">{t("monitoring.origin.site")}</Label>;
  if (target.kind === "tag") return <Label tone="info">{t("monitoring.origin.thisTag")}</Label>;
  if (origin === "tag") return <TagOrigin tag={source.tag} alsoSetBy={source.also_set_by ?? []} />;
  return origin === "site" ? (
    <Label tone="neutral">{t("monitoring.origin.siteDefault")}</Label>
  ) : (
    <Label tone="info">{t("monitoring.origin.server")}</Label>
  );
}

function TagOrigin({ tag, alsoSetBy }: { tag: TagRef | undefined; alsoSetBy: TagRef[] }) {
  return (
    <span className={styles.origin}>
      <Label tone="neutral">{tag ? t("monitoring.origin.tag", { name: tag.name }) : t("monitoring.origin.someTag")}</Label>
      {alsoSetBy.length > 0 && (
        <>
          <span className={admin.dim}>
            {t("monitoring.origin.alsoSetBy", { count: alsoSetBy.length, names: names(alsoSetBy.map((g) => g.name)) })}
          </span>
          <InfoTip label={t("monitoring.origin.whyLabel")}>{t("monitoring.origin.why")}</InfoTip>
        </>
      )}
    </span>
  );
}

function Alerts({ target, data, canEdit, onChanged }: { target: Target; data: Data; canEdit: boolean; onChanged: () => void }) {
  const titleId = useId();
  const [editing, setEditing] = useState<string | null>(null);
  const keyOf = (t: EffectiveThreshold) => `${t.metric}/${t.instance ?? "*"}/${kindOf(t)}`;
  // Built-in alerts about Wazuh say nothing until one is connected (ADR-0247).
  const wazuh = useMe()?.wazuh ?? false;
  const thresholds = data.thresholds.filter((t) => wazuh || t.threshold_id !== null || !t.metric.startsWith(`${METRIC_PREFIX}wazuh_`));
  const metrics = [...new Set(thresholds.map((t) => t.metric))].sort();
  return (
    <section className={admin.section} aria-labelledby={titleId}>
      <div className={admin.sectionHead}>
        <h2 id={titleId} className={admin.sectionTitle}>
          {t("monitoring.whenToAlert")}
        </h2>
        <span className={admin.dim}>
          {target.kind === "server"
            ? t("monitoring.serverReplaces", { site: target.siteName })
            : target.kind === "site"
              ? t("monitoring.siteDefaults", { site: target.siteName })
              : t("monitoring.tagDefaults", { tag: target.name })}
        </span>
      </div>
      {target.kind !== "tag" && (
        <Recommendations
          recommended={data.recommended}
          site={siteOwner(target)}
          siteName={target.siteName}
          canEdit={canEdit}
          onChanged={onChanged}
        />
      )}
      {thresholds.length === 0 ? (
        <p className={admin.sectionNote}>{t("monitoring.noAlerts")}</p>
      ) : (
        <ul className={styles.list}>
          {thresholds.map((rule) => {
            const key = keyOf(rule);
            const shape = shapeFor(data.sensors, rule);
            return (
              <li key={key} className={styles.item}>
                <div className={styles.row}>
                  <span className={cx(styles.text, !rule.enabled && admin.dim)}>
                    {describeRule(shape, rule)}
                    {rule.enabled && <SlowNote durationS={rule.duration_s} intervalS={sensorInterval(data.sensors, rule.metric)} />}
                  </span>
                  <Origin target={target} source={rule} />
                  {canEdit && editing !== key && (
                    <AlertActions
                      target={target}
                      rule={rule}
                      onEdit={() => setEditing(key)}
                      onChanged={onChanged}
                    />
                  )}
                </div>
                {editing === key && (
                  <ThresholdEditor
                    target={target}
                    rule={rule}
                    shape={shape}
                    intervalS={sensorInterval(data.sensors, rule.metric)}
                    metrics={metrics}
                    onDone={() => {
                      setEditing(null);
                      onChanged();
                    }}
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

/** When checks are slower than the alert reads: "Checked every 1 h, so…". */
/**
 * "Turn this alert off…", kept apart from Save at the far right of a rule
 * form, and confirmed in place before anything is sent.
 */
export function TurnAlertOff({ disabled, onConfirm }: { disabled: boolean; onConfirm: () => Promise<void> }) {
  return (
    <span className={styles.turnOff}>
      {disabled ? (
        <Button variant="ghost" disabled>
          {t("monitoring.turnAlertOff")}
        </Button>
      ) : (
        <InlineConfirm
          layout="row"
          trigger={t("monitoring.turnAlertOff")}
          triggerVariant="ghost"
          title={t("monitoring.turnAlertOffTitle")}
          consequence={t("monitoring.turnAlertOffConsequence")}
          confirmLabel={t("monitoring.turnAlertOffConfirm")}
          onConfirm={onConfirm}
        />
      )}
    </span>
  );
}

export function SlowNote({ durationS, intervalS }: { durationS: number; intervalS: number | undefined }) {
  const note = slowAlertNote(durationS, intervalS);
  return note && <span className={cx(admin.dim, styles.note)}>{note}</span>;
}

/** Edit, and going back to the inherited value when the target has its own. */
function AlertActions({
  target,
  rule,
  onEdit,
  onChanged,
}: {
  target: Target;
  rule: EffectiveThreshold;
  onEdit: () => void;
  onChanged: () => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const own = rule.threshold_id !== null && rule.origin === layerOf(target);
  async function reset() {
    setError(null);
    try {
      await api.deleteThreshold(rule.threshold_id!);
      onChanged();
    } catch (e) {
      setError(t("monitoring.notChanged", { error: describeError(e) }));
    }
  }
  const inherited =
    target.kind === "server" ? t("monitoring.useSiteDefault") : target.kind === "tag" ? t("monitoring.removeFromTag") : t("monitoring.useBuiltin");
  return (
    <span className={styles.actions}>
      {rule.enabled ? (
        <Button size="small" onClick={onEdit}>
          {t("monitoring.edit")}
        </Button>
      ) : own ? (
        <Button size="small" onClick={() => void reset()}>
          {t("monitoring.turnBackOn")}
        </Button>
      ) : (
        target.kind === "server" &&
        (rule.origin === "tag" ? (
          <span className={admin.dim}>{t("monitoring.offForTag", { name: rule.tag?.name ?? "" })}</span>
        ) : (
          <span className={admin.dim}>
            {rich("monitoring.offForSite", {
              site: <Link href={siteHref(target.siteId)}>{t("monitoring.wholeSite")}</Link>,
            })}
          </span>
        ))
      )}
      {own && rule.enabled && (
        <Button size="small" onClick={() => void reset()}>
          {inherited}
        </Button>
      )}
      {error && (
        <span role="alert" className={admin.hintError}>
          {error}
        </span>
      )}
    </span>
  );
}

/**
 * The inline form under an alert: what it judges (ADR-0153), its levels or
 * severity, its duration, conditions joined with "and", where it applies,
 * and a live preview of what it would have done.
 */
function ThresholdEditor({
  target,
  rule,
  shape,
  intervalS,
  metrics,
  onDone,
  onCancel,
}: {
  target: Target;
  rule: EffectiveThreshold;
  shape: Shape;
  /** How often the check behind it runs, if known. */
  intervalS: number | undefined;
  /** Metrics of the target, for conditions. */
  metrics: string[];
  onDone: () => void;
  onCancel: () => void;
}) {
  const [form, setForm] = useState<RuleForm>(() => formOfRule(shape, rule, formOf(shape, rule)));
  const [scope, setScope] = useState<"own" | "site">("own");
  const [errors, setErrors] = useState<RuleErrors>({});
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const owner = scope === "site" ? siteOwner(target) : ownerOf(target);
  const result = useMemo(() => ruleRequest(shape, rule, form), [shape, rule, form]);
  const another = form.kind !== kindOf(rule);

  async function write(request: Parameters<typeof saveThreshold>[1]) {
    setBusy(true);
    setFailure(null);
    try {
      await saveThreshold(owner, request);
      onDone();
    } catch (e) {
      setFailure(t("monitoring.notSaved", { error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    if ("errors" in result) {
      setErrors(result.errors);
      return;
    }
    setErrors({});
    void write(result.request);
  }

  const set = <K extends keyof RuleForm>(key: K, value: RuleForm[K]) => setForm((f) => ({ ...f, [key]: value }));
  const field = (key: "warning" | "critical" | "minutes") => (value: string) => set(key, value);
  const unit = shape.type === "percent" ? "%" : shape.type === "number" ? shape.unit : undefined;
  const simple = form.kind === "value" || form.kind === "window";
  // A tag has no measures of its own to replay a rule on.
  const preview =
    target.kind === "server"
      ? ({ kind: "server", id: target.id } as const)
      : target.kind === "site"
        ? ({ kind: "site", id: target.id } as const)
        : null;
  return (
    <form className={styles.editor} onSubmit={submit} noValidate aria-label={t("monitoring.editAlert")}>
      <div className={styles.fields}>
        <KindSelect
          shape={shape}
          value={form.kind}
          onChange={(kind) => {
            setErrors({});
            setForm(formOfRule(shape, rule, formOf(shape, rule), kind));
          }}
        />
        <KindFields shape={shape} form={form} set={set} errors={errors} />
      </div>
      {another && <p className={admin.dim}>{t("rules.editor.addsAnother")}</p>}
      {simple && (
        <div className={styles.fields}>
          {shape.type === "event" && form.kind === "value" ? (
            <label className={admin.field}>
              {t("monitoring.raise")}
              <select
                className={fieldClass}
                value={form.severity}
                onChange={(e) => set("severity", e.target.value as Severity)}
              >
                {SEVERITIES.map((s) => (
                  <option key={s.value} value={s.value}>
                    {s.label}
                  </option>
                ))}
              </select>
            </label>
          ) : (
            <>
              <Field
                label={t("monitoring.warningAt")}
                unit={unit}
                value={form.warning}
                onChange={field("warning")}
                error={errors.warning}
                placeholder={t("monitoring.noWarning")}
              />
              <Field
                label={t("monitoring.criticalAt")}
                unit={unit}
                value={form.critical}
                onChange={field("critical")}
                error={errors.critical}
                placeholder={t("monitoring.noCritical")}
              />
            </>
          )}
        </div>
      )}
      {form.kind !== "nodata" && (
        <>
          <div className={styles.fields}>
            <Field
              label={t("monitoring.forAtLeast")}
              unit={t("format.unit.minute")}
              value={form.minutes}
              onChange={field("minutes")}
              error={errors.minutes}
              placeholder={t("monitoring.firstBadValue")}
            />
          </div>
          <SlowNote durationS={Math.max(0, Number(form.minutes) || 0) * 60} intervalS={intervalS} />
          <ConditionFields
            metrics={metrics}
            conditions={form.conditions}
            onChange={(conditions) => set("conditions", conditions)}
            error={errors.conditions}
          />
        </>
      )}
      {target.kind === "server" && (
        <fieldset className={styles.scope}>
          <legend>{t("monitoring.applyTo")}</legend>
          <SegmentedControl
            label={t("monitoring.applyTo")}
            options={[
              { value: "own", label: t("monitoring.origin.server") },
              { value: "site", label: t("monitoring.everyServerOf", { site: target.siteName }) },
            ]}
            value={scope}
            onChange={setScope}
          />
          {scope === "site" && rule.origin === "server" && <span className={admin.dim}>{t("monitoring.keepsOwn")}</span>}
          {scope === "site" && rule.origin === "tag" && (
            <span className={admin.dim}>{t("monitoring.keepsTag", { name: rule.tag?.name ?? "" })}</span>
          )}
        </fieldset>
      )}
      {preview && <RulePreview target={preview} request={"request" in result ? result.request : null} metric={rule.metric} />}
      <div className={styles.buttons}>
        <Button variant="k" type="submit" disabled={busy}>
          {busy ? t("monitoring.saving") : t("monitoring.save")}
        </Button>
        <Button onClick={onCancel} disabled={busy}>
          {t("monitoring.cancel")}
        </Button>
        {failure && (
          <span role="alert" className={admin.hintError}>
            {failure}
          </span>
        )}
        {!another && <TurnAlertOff disabled={busy} onConfirm={() => write(requestOf(rule, false))} />}
      </div>
    </form>
  );
}

export function Field({
  label,
  unit,
  value,
  onChange,
  error,
  hint,
  placeholder,
}: {
  label: string;
  unit?: string;
  value: string;
  onChange: (value: string) => void;
  error?: string;
  hint?: string;
  /** What an empty field means ("No warning"), shown in the field instead of a line under it. */
  placeholder?: string;
}) {
  const id = useId();
  const hintId = `${id}-hint`;
  return (
    <div className={admin.field}>
      <label htmlFor={id}>{label}</label>
      <span className={styles.unit}>
        <input
          id={id}
          className={cx(fieldClass, styles.number, error && admin.fieldError)}
          inputMode="decimal"
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder={placeholder}
          aria-invalid={error ? true : undefined}
          aria-describedby={error || hint ? hintId : undefined}
        />
        {unit && <span>{unit}</span>}
      </span>
      {(error || hint) && (
        <span id={hintId} className={error ? styles.error : admin.fieldNote} role={error ? "alert" : undefined}>
          {error ?? hint}
        </span>
      )}
    </div>
  );
}

/**
 * Stops checking `sensor` on the target: a check added there (`own`) goes,
 * with the alerts set there on its metrics; an inherited one gets a
 * turned-off row, which "Turn back on" removes.
 */
export async function stopChecking(target: Target, sensor: EffectiveSensor, own: boolean): Promise<void> {
  const owner = ownerOf(target);
  if (own && sensor.entry_id) {
    const prefix = `${METRIC_PREFIX}${sensor.name}_`;
    const { entries } = await api.thresholdRows(owner);
    await Promise.all(entries.filter((e) => e.metric.startsWith(prefix)).map((e) => api.deleteThreshold(e.id)));
    await api.deleteSensor(sensor.entry_id);
    return;
  }
  await api.createSensor(owner, {
    kind: sensor.kind,
    name: sensor.name,
    instance: sensor.instance,
    interval_ms: sensor.interval_ms,
    params: sensor.params,
    enabled: false,
  });
}

function Checks({ target, data, canEdit, onChanged }: { target: Target; data: Data; canEdit: boolean; onChanged: () => void }) {
  const titleId = useId();
  const [adding, setAdding] = useState(false);
  // The Java check whose certificate is looked at again (ADR-0183).
  const [looking, setLooking] = useState<string | null>(null);
  const layer = layerOf(target);
  const off = data.rows.filter((r) => !r.enabled);
  const here =
    target.kind === "server" ? t("monitoring.thisServer") : target.kind === "site" ? t("monitoring.thisSite") : t("monitoring.thisTag", { tag: target.name });

  async function remove(sensor: EffectiveSensor) {
    await stopChecking(target, sensor, sensor.origin === layer && sensor.entry_id !== null);
    onChanged();
  }

  return (
    <section className={admin.section} aria-labelledby={titleId}>
      <div className={admin.sectionHead}>
        <h2 id={titleId} className={admin.sectionTitle}>
          {t("monitoring.whatIsChecked")}
        </h2>
        {/* A tag does not change how often its servers' built-in checks run: their sites do. */}
        {target.kind !== "tag" && <BuiltinInterval target={target} interval={data.interval} canEdit={canEdit} onChanged={onChanged} />}
        {canEdit && !adding && (
          <Button variant="k" size="small" className={styles.push} onClick={() => setAdding(true)}>
            {t("monitoring.addCheck")}
          </Button>
        )}
      </div>
      {adding && (
        <AddCheck
          target={target}
          intervalMs={data.interval.check_interval_ms}
          onDone={() => {
            setAdding(false);
            onChanged();
          }}
          onCancel={() => setAdding(false)}
        />
      )}
      {data.sensors.length === 0 && off.length === 0 ? (
        <p className={admin.sectionNote}>{t("monitoring.nothingChecked")}</p>
      ) : (
        <ul className={styles.list}>
          {data.sensors.map((sensor) => {
            const own = sensor.origin === layer;
            const title = checkTitle(sensor);
            const row = own ? data.rows.find((r) => r.id === sensor.entry_id) : undefined;
            const pinnable = target.kind === "server" && sensor.kind === "jmx" && sensor.params.tls === "verify" && Boolean(sensor.probe) && row;
            return (
              <li key={`${sensor.name}/${sensor.instance}`} className={cx(styles.item, styles.row)}>
                <span className={styles.text}>
                  {title}{" "}
                  {canEdit ? (
                    <CheckInterval target={target} data={data} sensor={sensor} title={title} onChanged={onChanged} />
                  ) : (
                    inheritedInterval(target, data, sensor) !== sensor.interval_ms && (
                      <span className={admin.dim}>· {every(sensor.interval_ms)}</span>
                    )
                  )}
                </span>
                <Origin target={target} source={sensor} />
                {canEdit && (
                  <span className={styles.actions}>
                    {pinnable && (
                      <Button
                        size="small"
                        aria-label={t("checks.jolokia.actionName", { title })}
                        onClick={() => setLooking(looking === row.id ? null : row.id)}
                      >
                        {t("checks.jolokia.action")}
                      </Button>
                    )}
                    <InlineConfirm
                      layout="row"
                      trigger={own ? t("monitoring.remove") : t("monitoring.turnOff")}
                      triggerName={
                        own ? t("monitoring.removeName", { title }) : t("monitoring.turnOffName", { title })
                      }
                      title={
                        own ? t("monitoring.removeTitle", { title }) : t("monitoring.stopTitle", { title, here })
                      }
                      consequence={own ? "" : t("monitoring.turnBackOnHere")}
                      confirmLabel={own ? t("monitoring.remove") : t("monitoring.turnOff")}
                      pendingLabel={t("monitoring.saving")}
                      onConfirm={() => remove(sensor)}
                      describeError={(e) => t("monitoring.notChanged", { error: describeError(e) })}
                    />
                  </span>
                )}
                {pinnable && looking === row.id && (
                  <NewJolokiaCertificate serverId={target.id} row={row} onClose={() => setLooking(null)} onSaved={onChanged} />
                )}
              </li>
            );
          })}
          {off.map((row) => (
            <li key={row.id} className={cx(styles.item, styles.row)}>
              <span className={cx(styles.text, admin.dim)}>
                {t("monitoring.offFor", {
                  title: checkTitle({ ...row, origin: layer, entry_id: row.id, params: stringParams(row.params) }),
                  here,
                })}
              </span>
              {canEdit && (
                <span className={styles.actions}>
                  <TurnBackOn id={row.id} onChanged={onChanged} />
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** "Built-in checks run every 1 min on every server of Paris", which operators change for the site. */
function BuiltinInterval({
  target,
  interval,
  canEdit,
  onChanged,
}: {
  target: Target;
  interval: CheckIntervalOf;
  canEdit: boolean;
  onChanged: () => void;
}) {
  const siteId = target.kind === "server" ? target.siteId : target.id;
  const where =
    target.kind === "server" ? t("monitoring.onEveryServerOf", { site: target.siteName }) : t("monitoring.onEveryServerHere");
  if (!canEdit) {
    return (
      <span className={admin.dim}>{t("monitoring.builtinRun", { every: every(interval.check_interval_ms), where })}</span>
    );
  }
  return (
    <span className={cx(admin.dim, styles.builtin)}>
      {rich("monitoring.builtinRun", {
        every: (
          <IntervalControl
            label={t("monitoring.builtinHowOften")}
            value={interval.check_interval_origin === "site" ? interval.check_interval_ms : null}
            inherit={{ ms: BUILTIN_INTERVAL_MS, label: t("monitoring.inherit.builtin") }}
            save={async (ms) => {
              await api.setCheckInterval(siteId, ms);
              onChanged();
            }}
          />
        ),
        where,
      })}
    </span>
  );
}

/** Interval of the built-in checks before any site sets one (ADR-0016). */
const BUILTIN_INTERVAL_MS = 60_000;

const BUILTIN_CHECKS = ["cpu", "memory", "disk", "diskio"];

/**
 * How often one check runs, changed for the target: its own row, or a
 * copy of the inherited check; going back removes the copy.
 */
function CheckInterval({
  target,
  data,
  sensor,
  title,
  onChanged,
}: {
  target: Target;
  data: Data;
  sensor: EffectiveSensor;
  title: string;
  onChanged: () => void;
}) {
  const [open, setOpen] = useState(false);
  const row = data.rows.find((r) => r.enabled && r.name === sensor.name && r.instance === sensor.instance);
  const inherited = inheritedInterval(target, data, sensor);
  const inherit: Inherit | undefined =
    inherited === undefined
      ? undefined
      : {
          ms: inherited,
          label: target.kind === "server" ? t("monitoring.inherit.siteDefault") : t("monitoring.inherit.default"),
        };
  // A check that follows the default says nothing until asked: the default is told once, above.
  if (!row && inherit && !open) {
    return (
      <Button size="small" aria-label={t("monitoring.howOftenCheck", { title })} onClick={() => setOpen(true)}>
        {t("monitoring.changeInterval")}
      </Button>
    );
  }
  return (
    <IntervalControl
      label={t("monitoring.howOftenCheck", { title })}
      value={row || !inherit ? sensor.interval_ms : null}
      inherit={inherit}
      save={async (ms) => {
        await saveCheckInterval(ownerOf(target), sensor, row, ms);
        onChanged();
      }}
    />
  );
}

/** The interval `sensor` gets without the target's own row; undefined when it has none to fall back to. */
function inheritedInterval(target: Target, data: Data, sensor: EffectiveSensor): number | undefined {
  if (target.kind === "server") {
    return data.siteSensors?.find((s) => s.name === sensor.name && s.instance === sensor.instance)?.interval_ms;
  }
  const builtin = BUILTIN_CHECKS.includes(sensor.name) && sensor.kind === sensor.name && sensor.instance === "";
  return builtin ? data.interval.check_interval_ms : undefined;
}

export function TurnBackOn({ id, onChanged }: { id: string; onChanged: () => void }) {
  const [error, setError] = useState<string | null>(null);
  return (
    <>
      <Button
        size="small"
        onClick={() =>
          void api
            .deleteSensor(id)
            .then(onChanged, (e: unknown) => setError(t("monitoring.notChanged", { error: describeError(e) })))
        }
      >
        {t("monitoring.turnBackOn")}
      </Button>
      {error && (
        <span role="alert" className={admin.hintError}>
          {error}
        </span>
      )}
    </>
  );
}

/**
 * Add a check: the catalogue, then the form of the chosen check with its
 * few fields prefilled, how often, its alert and where it applies.
 */
export function AddCheck({
  target,
  intervalMs,
  onDone,
  onCancel,
}: {
  target: Target;
  /** Prefilled: how often the built-in checks run. */
  intervalMs: number;
  onDone: () => void;
  onCancel: () => void;
}) {
  const usable = usePolledData(api.usablePlugins, { intervalMs: 300_000 });
  const sites = usePolledData(api.sites, { intervalMs: 300_000 });
  const usage = usePolledData(api.checkUsage, { intervalMs: 300_000 });
  const [chosen, setChosen] = useState<CatalogueEntry | null>(null);
  const siteId = target.kind === "server" ? target.siteId : target.id;
  const customerId = sites.data?.sites.find((s) => s.id === siteId)?.customer_id ?? null;
  const osFamily = target.kind === "server" ? target.osFamily : null;
  const entries = useMemo(
    () =>
      target.kind === "tag"
        ? // A tag's checks run on agents, never from a probe; plugins are chosen per site.
          entriesFor(CATALOGUE, null).filter((e) => !e.type?.probe)
        : entriesFor([...CATALOGUE, ...pluginEntries(usable.data?.plugins ?? [], siteId, customerId)], osFamily),
    [target.kind, usable.data, siteId, customerId, osFamily],
  );
  const top = useMemo(() => mostUsed(entries, usage.data?.checks ?? []), [entries, usage.data]);
  const systems = [...new Set(entries.flatMap((e) => e.systems))];
  const [deviceType, setDeviceType] = useState<CheckType | null>(null);

  // A device has no agent: its checks run from the central server or a relay (ADR-0148).
  if (osFamily === "device") {
    return (
      <div className={cx(styles.editor, styles.add)}>
        {deviceType ? (
          <CheckForm
            key={deviceType.label}
            target={target}
            type={deviceType}
            intervalMs={intervalMs}
            onDone={onDone}
            onBack={() => setDeviceType(null)}
            onCancel={onCancel}
          />
        ) : (
          <div className={styles.buttons} role="group" aria-label={t("monitoring.addCheckForm")}>
            {DEVICE_CHECK_TYPES.map((type) => (
              <Button key={type.label} onClick={() => setDeviceType(type)}>
                {type.label}
              </Button>
            ))}
            <Button variant="ghost" onClick={onCancel}>
              {t("monitoring.cancel")}
            </Button>
          </div>
        )}
      </div>
    );
  }

  return (
    <div className={cx(styles.editor, styles.add)}>
      {chosen?.type ? (
        <CheckForm
          key={chosen.id}
          target={target}
          type={chosen.type}
          intervalMs={intervalMs}
          onDone={onDone}
          onBack={() => setChosen(null)}
          onCancel={onCancel}
        />
      ) : (
        <CheckCatalogue entries={entries} mostUsed={top} systems={systems} onChoose={setChosen} onCancel={onCancel} />
      )}
    </div>
  );
}

/**
 * Who runs a check that may run anywhere (ADR-0150): this server's agent,
 * the default, or one of the site's probes.
 */
function RunBySelect({ siteId, value, onChange }: { siteId: string; value: string; onChange: (value: string) => void }) {
  const probes = useProbes(siteId);
  const id = useId();
  return (
    <div className={admin.field}>
      <label htmlFor={id}>{t("devices.check.from")}</label>
      <select id={id} className={fieldClass} value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="">{t("monitoring.runBy.agent")}</option>
        {probes.map((probe) => (
          <option key={probeValue(probe)} value={probeValue(probe)}>
            {probeLabel(probe)}
          </option>
        ))}
      </select>
      <span className={admin.fieldNote}>{t("monitoring.runBy.hint")}</span>
    </div>
  );
}

/** The form of one catalogue entry. */
function CheckForm({
  target,
  type,
  intervalMs: initialInterval,
  onDone,
  onBack,
  onCancel,
}: {
  target: Target;
  type: CheckType;
  intervalMs: number;
  onDone: () => void;
  onBack: () => void;
  onCancel: () => void;
}) {
  const [intervalMs, setIntervalMs] = useState(initialInterval);
  const [values, setValues] = useState<Record<string, string>>(() => initialValues(type));
  const [scope, setScope] = useState<"own" | "site">("own");
  const [alert, setAlert] = useState(true);
  const [probe, setProbe] = useState("");
  const [tested, setTested] = useState<JmxTested | null>(null);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const found = checkErrors(type, values);
    setErrors(found);
    if (Object.keys(found).length > 0) return;
    if (jolokia && needsJolokiaTrust(tested, values.fingerprint)) return setFailure(t("checks.jolokia.needTrust"));
    const owner = scope === "site" ? siteOwner(target) : ownerOf(target);
    const { sensor, threshold, more } = checkRequests(type, values, intervalMs);
    if ((type.probe || type.anyRunner) && probe) sensor.probe = probe;
    if (type.template) sensor.default_alerts = alert;
    setBusy(true);
    setFailure(null);
    try {
      await api.createSensor(owner, sensor);
      if (alert && threshold) await saveThreshold(owner, threshold);
      if (alert) for (const rule of more) await saveThreshold(owner, rule);
      onDone();
    } catch (e) {
      setFailure(
        e instanceof ApiError && e.status === 409
          ? t("monitoring.exists")
          : t("monitoring.notAdded", { error: describeError(e) }),
      );
    } finally {
      setBusy(false);
    }
  }

  // A Java check over HTTPS from a probe: its certificate is tested there (ADR-0183).
  const jolokia = type.kind === "jmx" && values.tls === "verify" && target.kind === "server" && (type.probe || probe !== "");

  return (
    <form className={styles.form} onSubmit={(e) => void submit(e)} noValidate aria-label={t("monitoring.addCheckForm")}>
      <div className={styles.formHead}>
        <h3 className={styles.formTitle}>{type.label}</h3>
        <Button size="small" onClick={onBack} disabled={busy}>
          {t("monitoring.backToCatalogue")}
        </Button>
      </div>
      <div className={styles.fields}>
        {type.fields
          .filter((field) => !field.advanced)
          .map((field) => (
            <FormField
              key={`${type.label}/${field.key}`}
              field={field}
              value={values[field.key] ?? ""}
              error={errors[field.key]}
              onChange={(value) => setValues((v) => ({ ...v, [field.key]: value }))}
            />
          ))}
      </div>
      {type.fields.some((field) => field.advanced) && (
        <details className={styles.more} open={type.fields.some((f) => f.advanced && errors[f.key])}>
          <summary>{t("monitoring.moreOptions")}</summary>
          <div className={styles.fields}>
            {type.fields
              .filter((field) => field.advanced)
              .map((field) => (
                <FormField
                  key={`${type.label}/${field.key}`}
                  field={field}
                  value={values[field.key] ?? ""}
                  error={errors[field.key]}
                  onChange={(value) => setValues((v) => ({ ...v, [field.key]: value }))}
                />
              ))}
          </div>
        </details>
      )}
      {jolokia && (
        <JolokiaCertificate
          serverId={target.id}
          request={jmxTestRequest(values, probe || undefined)}
          pinned={values.fingerprint}
          onTrust={(fingerprint) => setValues((v) => ({ ...v, fingerprint: fingerprint ?? "" }))}
          onTested={setTested}
        />
      )}
      <div className={admin.field}>
        <span>{t("monitoring.howOften")}</span>
        <IntervalSelect label={t("monitoring.howOftenToCheck")} value={intervalMs} onChange={(ms) => setIntervalMs(ms ?? initialInterval)} />
      </div>
      {type.noAlert ? (
        <p className={admin.fieldNote}>{t("monitoring.pluginNoAlert")}</p>
      ) : (
        <>
          <Switch
            checked={alert}
            onChange={setAlert}
            label={
              type.template
                ? t("monitoring.templateAlerts")
                : type.severity === "critical"
                  ? t("monitoring.raiseCritical")
                  : t("monitoring.raiseWarning")
            }
          />
          {alert && type.template && <p className={admin.fieldNote}>{t("monitoring.templateAlertsNote")}</p>}
          {alert && !type.template && <SlowNote durationS={type.duration_s} intervalS={intervalMs / 1000} />}
        </>
      )}
      {type.probe && target.kind === "server" && (
        <ProbeSelect siteId={target.siteId} value={probe} onChange={setProbe} label={t("devices.check.from")} />
      )}
      {type.anyRunner && target.kind === "server" && (
        <RunBySelect siteId={target.siteId} value={probe} onChange={setProbe} />
      )}
      {target.kind === "server" && !type.probe && !probe && (
        <fieldset className={styles.scope}>
          <legend>{t("monitoring.addTo")}</legend>
          <SegmentedControl
            label={t("monitoring.addTo")}
            options={[
              { value: "own", label: t("monitoring.origin.server") },
              { value: "site", label: t("monitoring.everyServerOf", { site: target.siteName }) },
            ]}
            value={scope}
            onChange={setScope}
          />
        </fieldset>
      )}
      <div className={styles.buttons}>
        <Button variant="k" type="submit" disabled={busy}>
          {busy ? t("monitoring.adding") : t("monitoring.addCheckButton")}
        </Button>
        <Button onClick={onCancel} disabled={busy}>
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

export const stringParams = (params: SensorConfigEntry["params"]) =>
  Object.fromEntries(Object.entries(params).map(([key, value]) => [key, String(value)]));

const initialValues = (type: CheckType) => Object.fromEntries(type.fields.map((f) => [f.key, f.initial ?? ""]));

/** One field of the form, typed as it says: a line, a password, several lines or a choice. */
export function FormField({
  field,
  value,
  error,
  onChange,
}: {
  field: CheckField;
  value: string;
  error?: string;
  onChange: (value: string) => void;
}) {
  const id = useId();
  const hintId = `${id}-hint`;
  if (!field.input || field.input === "text") {
    return <TextField label={field.label} placeholder={field.placeholder} hint={field.hint} value={value} error={error} onChange={onChange} />;
  }
  const common = {
    id,
    className: cx(fieldClass, error && admin.fieldError),
    value,
    "aria-invalid": error ? true : undefined,
    "aria-describedby": hintId,
  } as const;
  return (
    <div className={admin.field}>
      <label htmlFor={id}>{field.label}</label>
      {field.input === "select" ? (
        <select {...common} onChange={(e) => onChange(e.target.value)}>
          {field.options?.map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
      ) : field.input === "lines" ? (
        <textarea {...common} rows={3} placeholder={field.placeholder} spellCheck={false} onChange={(e) => onChange(e.target.value)} />
      ) : (
        <input {...common} type="password" autoComplete="new-password" placeholder={field.placeholder} onChange={(e) => onChange(e.target.value)} />
      )}
      <span id={hintId} className={error ? styles.error : admin.fieldNote} role={error ? "alert" : undefined}>
        {error ?? field.hint ?? " "}
      </span>
    </div>
  );
}

function TextField({
  label,
  placeholder,
  hint,
  value,
  error,
  onChange,
}: {
  label: string;
  placeholder: string;
  hint?: string;
  value: string;
  error?: string;
  onChange: (value: string) => void;
}) {
  const id = useId();
  const hintId = `${id}-hint`;
  return (
    <div className={admin.field}>
      <label htmlFor={id}>{label}</label>
      <input
        id={id}
        className={cx(fieldClass, error && admin.fieldError)}
        value={value}
        placeholder={placeholder}
        spellCheck={false}
        autoCapitalize="none"
        onChange={(e) => onChange(e.target.value)}
        aria-invalid={error ? true : undefined}
        aria-describedby={hintId}
      />
      <span id={hintId} className={error ? styles.error : admin.fieldNote} role={error ? "alert" : undefined}>
        {error ?? hint ?? " "}
      </span>
    </div>
  );
}
