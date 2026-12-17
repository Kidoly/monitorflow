"use client";

import { type ReactNode, useCallback, useEffect, useId, useState } from "react";

import { rich, t } from "@/i18n";
import {
  type PublicAddress,
  type RemoteAccessSettings,
  type RetentionSettings,
  type ServerSettings,
  api,
  describeError,
} from "@/lib/api";
import { formatDuration } from "@/lib/format";
import { administersEverything, useMe } from "@/lib/me";
import { usePolledData } from "@/lib/usePolledData";

import own from "./GeneralSettings.module.css";
import sys from "./settings/System.module.css";
import { Button, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner, NoPermission, PageHeader } from "./ui/PageState";
import { Switch } from "./ui/Switch";
import { LoadState } from "./LoadState";

/** While a retention change runs. */
const APPLYING_REFRESH_MS = 3_000;
/** How long "Saved." stays in the bar. */
const SAVED_MS = 4_000;

/** `/settings/general/`: global administrators only, like the API (ADR-0069). */
export function SettingsPage() {
  const me = useMe();
  if (!administersEverything(me)) {
    return (
      <NoPermission title={t("settings.page.noPermission")}>{t("settings.page.askOne")}</NoPermission>
    );
  }
  return <Settings />;
}

/**
 * Polled settings, replaced by what a save sent back until a later read
 * brings them: the fields show the saved values at once, with no flash of
 * the old ones.
 */
function useSettings<T>(fetcher: (signal: AbortSignal) => Promise<T>, intervalMs?: number) {
  const { data, error, updatedAt, refresh } = usePolledData(fetcher, intervalMs ? { intervalMs } : undefined);
  const [saved, setSaved] = useState<{ value: T; at: Date } | null>(null);
  const fresh = saved !== null && (updatedAt === null || updatedAt <= saved.at);
  const keep = useCallback(
    (value: T | undefined) => {
      if (value) setSaved({ value, at: new Date() });
      refresh();
    },
    [refresh],
  );
  return { data: fresh ? saved.value : data, error, refresh, keep };
}

/** What a part of the page holds that is not saved yet. */
interface Draft {
  /** Fields changed: the bar counts them. */
  changes: number;
  valid: boolean;
  /** Saving deletes data, so the bar asks first. */
  confirm: boolean;
  /** Sends the changes; the failure's words, or null. */
  save: () => Promise<string | null>;
  reset: () => void;
}

const NOTHING: Draft = { changes: 0, valid: true, confirm: false, save: async () => null, reset: () => {} };

/** Fields over `base`: only what was typed is kept, the rest follows the server. */
function useEdits<F extends object>(base: F | null) {
  const [edits, setEdits] = useState<Partial<F>>({});
  const fields: F | null = base && { ...base, ...edits };
  const changed = base ? (Object.keys(edits) as (keyof F)[]).filter((key) => edits[key] !== base[key]) : [];
  const edit = useCallback(<K extends keyof F>(key: K, value: F[K]) => {
    setEdits((current) => ({ ...current, [key]: value }));
  }, []);
  const reset = useCallback(() => setEdits({}), []);
  return { fields, changed, edit, reset };
}

function Settings() {
  const [applying, setApplying] = useState(false);
  const fetchServer = useCallback((signal: AbortSignal) => api.serverSettings(signal), []);
  const server = useSettings(fetchServer, applying ? APPLYING_REFRESH_MS : undefined);
  const nowApplying = server.data?.retention?.applying ?? false;
  if (nowApplying !== applying) setApplying(nowApplying);
  const fetchAddress = useCallback((signal: AbortSignal) => api.publicAddress(signal), []);
  const address = useSettings(fetchAddress);
  const fetchRemote = useCallback((signal: AbortSignal) => api.remoteAccessSettings(signal), []);
  const remote = useSettings(fetchRemote);

  const addressDraft = useAddressDraft(address.data, address.keep);
  const serverDraft = useServerDraft(server.data, server.keep);
  const retentionDraft = useRetentionDraft(server.data?.retention ?? null, server.keep);
  const remoteDraft = useRemoteDraft(remote.data, remote.keep);
  // Saved in this order: the address first, as the install commands follow it.
  const drafts = [addressDraft, serverDraft, retentionDraft, remoteDraft];

  return (
    <div className={sys.page}>
      <PageHeader title={t("settings.general.label")} sub={<p className={sys.lede}>{t("settings.page.meta")}</p>} />
      <section className={cx(sys.card, sys.rows)} aria-label={t("settings.page.addresses")}>
        <CardHead title={t("settings.page.addresses")} />
        {address.data ? (
          <AddressRow value={address.data} draft={addressDraft} />
        ) : (
          <div className={sys.inset}>
            <LoadState what={t("settings.page.theAddress")} error={address.error} onRetry={address.refresh} />
          </div>
        )}
        {server.data && <PackagesRow settings={server.data} draft={serverDraft} />}
        {address.data && !address.data.certified && (
          <div className={sys.inset}>
            <Refused value={address.data} />
          </div>
        )}
      </section>
      {server.data ? (
        <>
          <SessionsCard settings={server.data} draft={serverDraft} />
          <RetentionCard retention={server.data.retention} draft={retentionDraft} />
        </>
      ) : (
        <LoadState what={t("settings.page.theSettings")} error={server.error} onRetry={server.refresh} />
      )}
      <section className={cx(sys.card, sys.rows)} aria-label={t("remote.settings.title")}>
        <CardHead title={t("remote.settings.title")} note={t("remote.settings.note")} />
        {remote.data ? (
          <RemoteRows draft={remoteDraft} />
        ) : (
          <div className={sys.inset}>
            <LoadState what={t("remote.settings.what")} error={remote.error} onRetry={remote.refresh} />
          </div>
        )}
      </section>
      <SaveBar drafts={drafts} />
    </div>
  );
}

/** The changes of every card, held at the bottom of the window until saved or cancelled. */
function SaveBar({ drafts }: { drafts: Draft[] }) {
  const [busy, setBusy] = useState(false);
  const [errors, setErrors] = useState<string[]>([]);
  const [saved, setSaved] = useState(false);
  const changes = drafts.reduce((count, draft) => count + draft.changes, 0);
  const valid = drafts.every((draft) => draft.changes === 0 || draft.valid);
  const confirm = drafts.some((draft) => draft.changes > 0 && draft.confirm);

  useEffect(() => {
    if (!saved) return;
    const timer = setTimeout(() => setSaved(false), SAVED_MS);
    return () => clearTimeout(timer);
  }, [saved]);

  async function save() {
    setBusy(true);
    setErrors([]);
    setSaved(false);
    const failed: string[] = [];
    for (const draft of drafts) {
      if (draft.changes === 0) continue;
      const error = await draft.save();
      if (error) failed.push(error);
    }
    setErrors(failed);
    setSaved(failed.length === 0);
    setBusy(false);
  }

  function cancel() {
    for (const draft of drafts) draft.reset();
    setErrors([]);
  }

  if (changes === 0 && errors.length === 0 && !saved) return null;
  return (
    <div className={sys.saveBar}>
      <span className={sys.dim} role="status">
        {changes > 0 ? t("settings.page.unsaved", { count: changes }) : saved ? t("settings.page.saved") : ""}
      </span>
      {changes > 0 && (
        <>
          <Button onClick={cancel} disabled={busy}>
            {t("ui.cancel")}
          </Button>
          {confirm && valid ? (
            <InlineConfirm
              trigger={t("settings.page.saveConfirm")}
              triggerVariant="k"
              title={t("settings.page.deleteTitle")}
              consequence={t("settings.page.deleteConsequence")}
              confirmLabel={t("settings.page.deleteConfirm")}
              onConfirm={save}
              describeError={describeError}
            />
          ) : (
            <Button variant="k" disabled={busy || !valid} onClick={() => void save()}>
              {t("settings.page.save")}
            </Button>
          )}
        </>
      )}
      {errors.length > 0 && (
        <div className={own.barErrors} role="alert">
          {errors.map((error) => (
            <p key={error} className={sys.error}>
              {error}
            </p>
          ))}
        </div>
      )}
    </div>
  );
}

function CardHead({ title, note }: { title: string; note?: ReactNode }) {
  return (
    <div className={sys.head}>
      <h2 className={sys.title}>{title}</h2>
      {note && <p className={sys.note}>{note}</p>}
    </div>
  );
}

interface RowIds {
  label: string;
  note: string | undefined;
}

/** One setting: its words at the left, its control at the right. */
function Row({ label, note, children }: { label: ReactNode; note?: ReactNode; children: (ids: RowIds) => ReactNode }) {
  const id = useId();
  const ids = { label: `${id}-label`, note: note ? `${id}-note` : undefined };
  return (
    <div className={sys.row}>
      <div className={sys.rowText}>
        <div id={ids.label} className={sys.rowLabel}>
          {label}
        </div>
        {note && (
          <div id={ids.note} className={sys.rowNote}>
            {note}
          </div>
        )}
      </div>
      {children(ids)}
    </div>
  );
}

/** A whole number with its unit in the box: "12 hours". */
function UnitField({
  ids,
  unit,
  value,
  min,
  max,
  disabled,
  onChange,
}: {
  ids: RowIds;
  unit: string;
  value: string;
  min: number;
  max: number;
  disabled?: boolean;
  onChange: (value: string) => void;
}) {
  const unitId = useId();
  const number = Number(value);
  const valid = Number.isInteger(number) && number >= min && number <= max;
  return (
    <div className={cx(sys.control, sys.w150)}>
      <label className={sys.unit}>
        <input
          type="number"
          inputMode="numeric"
          min={min}
          max={max}
          value={value}
          disabled={disabled}
          aria-labelledby={`${ids.label} ${unitId}`}
          aria-describedby={ids.note}
          aria-invalid={!valid || undefined}
          onChange={(e) => onChange(e.target.value)}
        />
        <span id={unitId}>{unit}</span>
      </label>
    </div>
  );
}

/** A value the server's configuration sets, shown where its field would be. */
function Fixed({ children }: { children: ReactNode }) {
  return (
    <div className={sys.control}>
      <span className={sys.fixed}>{children}</span>
    </div>
  );
}

/** Why a value cannot be changed here. */
function Locked({ name }: { name: string }) {
  return <>{rich("settings.page.locked", { name: <code>{name}</code>, file: <code>.env</code> })}</>;
}

/** A row's note, then the sentence a locked value adds to it. */
function withLocked(note: ReactNode, locked: boolean, name: string): ReactNode {
  if (!locked) return note;
  return (
    <>
      {note} <Locked name={name} />
    </>
  );
}

const whole = (text: string, min: number, max: number) => {
  const value = Number(text);
  return Number.isInteger(value) && value >= min && value <= max;
};

// Addresses

const OTHER_ADDRESS = "other";

/** This page's host name, which hosts often reach the server at too; loopback names are left out. */
function pageHost(): string | null {
  if (typeof window === "undefined") return null;
  const host = window.location.hostname.replace(/^\[(.*)\]$/, "$1");
  return host && !/^(localhost|127\.[\d.]+|::1)$/i.test(host) ? host : null;
}

type AddressFields = { choice: string; typed: string };

/** The address agents reach: one of the certificate's names, the page's host, or one typed. */
function useAddressDraft(value: PublicAddress | undefined, keep: (address: PublicAddress) => void) {
  const { fields, edit, reset } = useEdits<AddressFields>(value ? { choice: value.address, typed: "" } : null);
  if (!value || !fields) return { ...NOTHING, fields: null, edit };
  const other = fields.choice === OTHER_ADDRESS;
  const address = other ? fields.typed.trim() : fields.choice;
  const draft: Draft = {
    changes: other || fields.choice !== value.address ? 1 : 0,
    valid: address !== "",
    confirm: false,
    reset,
    save: async () => {
      try {
        keep(await api.setPublicAddress({ address }));
        reset();
        return null;
      } catch (e) {
        return t("install.address.failed", { error: describeError(e) });
      }
    },
  };
  return { ...draft, fields, edit };
}

function AddressRow({ value, draft }: { value: PublicAddress; draft: ReturnType<typeof useAddressDraft> }) {
  const { fields, edit } = draft;
  if (!fields) return null;
  const certified = (name: string) => value.names.some((n) => n.toLowerCase() === name.toLowerCase());
  const choices = [value.address, ...value.names.filter((n) => !n.startsWith("*.")), pageHost() ?? ""].filter(
    (name, i, all) => name && all.findIndex((n) => n.toLowerCase() === name.toLowerCase()) === i,
  );
  return (
    <Row label={t("settings.page.address")} note={t("settings.page.addressFieldNote")}>
      {(ids) => (
        <div className={cx(sys.control, sys.w260, own.stack)}>
          <select
            className={fieldClass}
            aria-labelledby={ids.label}
            aria-describedby={ids.note}
            value={fields.choice}
            onChange={(e) => edit("choice", e.target.value)}
          >
            {choices.map((name) => (
              <option key={name} value={name}>
                {name}
                {name === value.default
                  ? t("install.address.default")
                  : certified(name)
                    ? ""
                    : t("install.address.notCertified")}
              </option>
            ))}
            <option value={OTHER_ADDRESS}>{t("install.address.other")}</option>
          </select>
          {fields.choice === OTHER_ADDRESS && (
            <input
              className={fieldClass}
              aria-label={t("install.address.otherLabel")}
              value={fields.typed}
              onChange={(e) => edit("typed", e.target.value)}
              placeholder="monitor.example.com"
              spellCheck={false}
              autoCapitalize="none"
              autoFocus
            />
          )}
        </div>
      )}
    </Row>
  );
}

/** Agents refuse an address the server's certificate does not name. */
function Refused({ value }: { value: PublicAddress }) {
  return (
    <Banner tone="warn">
      <strong>{t("install.address.refused", { address: value.address })}</strong>{" "}
      {rich(value.names.length > 0 ? "install.address.refusedWhyNames" : "install.address.refusedWhy", {
        list: value.names.join(", "),
        address: value.address,
        names: <code>SERVER_NAMES</code>,
        env: <code>.env</code>,
        key: <code>server_names</code>,
        file: <code>server.toml</code>,
      })}
    </Banner>
  );
}

// Sessions and the package address: one `PUT /api/settings/server`.

type ServerFields = { hours: string; minutes: string; url: string };

const MIRROR_URL = /^https?:\/\/[^\s/?#@]+(\/[^\s?#]*)?$/;

function serverFields(settings: ServerSettings): ServerFields {
  const mirror = settings.mirror_public_url;
  return {
    hours: String(settings.session_lifetime.value / 3600),
    minutes: String(settings.session_idle_timeout.value / 60),
    // The default is the placeholder: the field holds only an address set here.
    url: mirror.value === mirror.default ? "" : (mirror.value ?? ""),
  };
}

function useServerDraft(settings: ServerSettings | undefined, keep: (settings: ServerSettings) => void) {
  const { fields, changed, edit, reset } = useEdits(settings ? serverFields(settings) : null);
  if (!settings || !fields) return { ...NOTHING, fields: null, edit, urlValid: true };
  const { session_lifetime: lifetime, session_idle_timeout: idle, mirror_public_url: mirror } = settings;
  const url = fields.url.trim();
  const urlValid = url === "" || MIRROR_URL.test(url);
  const draft: Draft = {
    changes: changed.length,
    valid:
      (lifetime.locked || whole(fields.hours, 1, 720)) && (idle.locked || whole(fields.minutes, 5, 1440)) && urlValid,
    confirm: false,
    reset,
    save: async () => {
      try {
        keep(
          await api.setServerSettings({
            session_lifetime: lifetime.locked ? null : Number(fields.hours) * 3600,
            session_idle_timeout: idle.locked ? null : Number(fields.minutes) * 60,
            // Untouched, the address stays as it is, even when it is the default.
            mirror_public_url: mirror.locked ? null : changed.includes("url") ? url || null : mirror.value,
          }),
        );
        reset();
        return null;
      } catch (e) {
        return t("settings.page.saveFailed", { what: t("settings.page.theSignIn"), error: describeError(e) });
      }
    },
  };
  return { ...draft, fields, edit, urlValid };
}

type ServerDraft = ReturnType<typeof useServerDraft>;

function PackagesRow({ settings, draft }: { settings: ServerSettings; draft: ServerDraft }) {
  const mirror = settings.mirror_public_url;
  const { fields, edit } = draft;
  if (!fields) return null;
  const valid = draft.urlValid;
  const note = (
    <>
      {withLocked(t("settings.page.packagesNote"), mirror.locked, "MIRROR_PUBLIC_URL")}
      {!valid && <span className={own.invalid}> {t("settings.page.packagesUrl")}</span>}
    </>
  );
  return (
    <Row label={t("settings.page.packages")} note={note}>
      {(ids) =>
        mirror.locked ? (
          <Fixed>
            <code>{mirror.value}</code>
          </Fixed>
        ) : (
          <div className={cx(sys.control, sys.w260)}>
            <input
              className={cx(fieldClass, own.mono)}
              aria-labelledby={ids.label}
              aria-describedby={ids.note}
              value={fields.url}
              onChange={(e) => edit("url", e.target.value)}
              placeholder={mirror.default ?? "http://monitor.example.com:7480"}
              aria-invalid={!valid}
              spellCheck={false}
              autoCapitalize="none"
            />
          </div>
        )
      }
    </Row>
  );
}

function SessionsCard({ settings, draft }: { settings: ServerSettings; draft: ServerDraft }) {
  const { session_lifetime: lifetime, session_idle_timeout: idle } = settings;
  const { fields, edit } = draft;
  if (!fields) return null;
  return (
    <section className={cx(sys.card, sys.rows)} aria-label={t("settings.page.signIn")}>
      <CardHead title={t("settings.page.signIn")} note={t("settings.page.signInNote")} />
      <Row
        label={t("settings.page.lifetime")}
        note={withLocked(
          t("settings.page.lifetimeNote", { duration: formatDuration(lifetime.default) }),
          lifetime.locked,
          "SESSION_LIFETIME",
        )}
      >
        {(ids) =>
          lifetime.locked ? (
            <Fixed>{formatDuration(lifetime.value)}</Fixed>
          ) : (
            <UnitField
              ids={ids}
              unit={t("settings.page.unitHours")}
              value={fields.hours}
              min={1}
              max={720}
              onChange={(value) => edit("hours", value)}
            />
          )
        }
      </Row>
      <Row
        label={t("settings.page.idle")}
        note={withLocked(
          t("settings.page.default", { value: formatDuration(idle.default) }),
          idle.locked,
          "SESSION_IDLE_TIMEOUT",
        )}
      >
        {(ids) =>
          idle.locked ? (
            <Fixed>{formatDuration(idle.value)}</Fixed>
          ) : (
            <UnitField
              ids={ids}
              unit={t("settings.page.unitMinutes")}
              value={fields.minutes}
              min={5}
              max={1440}
              onChange={(value) => edit("minutes", value)}
            />
          )
        }
      </Row>
    </section>
  );
}

// Retention

/** Days of a `-retentionPeriod` value in days, like `90d`. */
export function retentionDays(value: string): number | null {
  const match = /^(\d+)d$/.exec(value);
  return match ? Number(match[1]) : null;
}

type RetentionFields = { metrics: string; logs: string };

function retentionFields(retention: RetentionSettings): RetentionFields {
  const shown = (value: string) => String(retentionDays(value) ?? "");
  return { metrics: shown(retention.metrics.value), logs: shown(retention.logs.value) };
}

function useRetentionDraft(retention: RetentionSettings | null, keep: (settings: ServerSettings) => void) {
  const { fields, changed, edit, reset } = useEdits(retention ? retentionFields(retention) : null);
  if (!retention || !fields) return { ...NOTHING, fields: null, edit };
  const { metrics, logs, applying, updater_alive: alive, max_days: max } = retention;
  const days = (text: string, locked: boolean) => (!locked && whole(text, 1, max) ? Number(text) : null);
  const newMetrics = days(fields.metrics, metrics.locked);
  const newLogs = days(fields.logs, logs.locked);
  const change = (value: number | null, kept: { value: string }) =>
    value !== null && value !== retentionDays(kept.value) ? value : null;
  const metricsChange = change(newMetrics, metrics);
  const logsChange = change(newLogs, logs);
  const shorter =
    (metricsChange !== null && metricsChange < (retentionDays(metrics.value) ?? 0)) ||
    (logsChange !== null && logsChange < (retentionDays(logs.value) ?? 0));
  const draft: Draft = {
    changes: changed.length,
    valid:
      alive &&
      !applying &&
      (metricsChange !== null || logsChange !== null) &&
      (metrics.locked || newMetrics !== null) &&
      (logs.locked || newLogs !== null),
    confirm: shorter,
    reset,
    save: async () => {
      try {
        keep(await api.setRetention({ metrics_days: metricsChange, logs_days: logsChange }));
        reset();
        return null;
      } catch (e) {
        return t("settings.page.retentionFailed", { error: describeError(e) });
      }
    },
  };
  return { ...draft, fields, edit };
}

function RetentionCard({
  retention,
  draft,
}: {
  retention: RetentionSettings | null;
  draft: ReturnType<typeof useRetentionDraft>;
}) {
  const title = t("settings.page.retention");
  const { fields, edit } = draft;
  if (!retention || !fields) {
    return (
      <section className={cx(sys.card, sys.rows)} aria-label={title}>
        <CardHead title={title} />
        <p className={cx(sys.inset, sys.dim)}>{t("settings.page.noUpdater")}</p>
      </section>
    );
  }
  const { metrics, logs, applying, max_days: max } = retention;
  const fallback = (value: string) =>
    t("settings.page.default", { value: t("format.days", { count: retentionDays(value) ?? 0 }) });
  const kinds = [
    { key: "metrics", label: t("settings.page.keepMetrics"), kept: metrics, env: "METRICS_RETENTION", fallback: retention.default_metrics },
    { key: "logs", label: t("settings.page.keepLogs"), kept: logs, env: "LOGS_RETENTION", fallback: retention.default_logs },
  ] as const;
  return (
    <section className={cx(sys.card, sys.rows)} aria-label={title}>
      <CardHead title={title} />
      {kinds.map((kind) => (
        <Row key={kind.key} label={kind.label} note={withLocked(fallback(kind.fallback), kind.kept.locked, kind.env)}>
          {(ids) =>
            kind.kept.locked ? (
              <Fixed>{kind.kept.value}</Fixed>
            ) : (
              <UnitField
                ids={ids}
                unit={t("settings.page.unitDays")}
                value={fields[kind.key]}
                min={1}
                max={max}
                disabled={applying}
                onChange={(value) => edit(kind.key, value)}
              />
            )
          }
        </Row>
      ))}
      {(applying || !retention.updater_alive || retention.error) && (
        <div className={cx(sys.inset, own.foot)}>
          {applying && (
            <Banner tone="plain" role="status">
              {t("settings.page.applying")}
            </Banner>
          )}
          {!retention.updater_alive && (
            <Banner tone="warn">
              {rich("settings.page.updaterDown", { strong: <strong>{t("settings.page.updaterDownStrong")}</strong> })}
            </Banner>
          )}
          {retention.error && (
            <Banner tone="bad">
              {rich("settings.page.lastFailed", {
                strong: <strong>{t("settings.page.lastFailedStrong")}</strong>,
                error: retention.error,
              })}
            </Banner>
          )}
        </div>
      )}
    </section>
  );
}

// Remote terminals and desktops (ADR-0190)

const ROLES: RemoteAccessSettings["min_role"][] = [null, "administrator", "approver", "operator"];

/** Bytes in a MiB, the unit of the largest file transfer on screen. */
const MIB = 1024 * 1024;

type RemoteFields = {
  role: RemoteAccessSettings["min_role"];
  record: boolean;
  clipboard: boolean;
  files: boolean;
  idle: string;
  days: string;
  maxMib: string;
};

function remoteFields(settings: RemoteAccessSettings): RemoteFields {
  return {
    role: settings.min_role,
    record: settings.record,
    clipboard: settings.desktop_clipboard,
    files: settings.desktop_files,
    idle: String(settings.idle_timeout_minutes),
    days: String(settings.retention_days),
    // In MiB on screen; bytes in the API (ADR-0198). Older servers send none.
    maxMib: String(Math.round((settings.files_max_bytes ?? 1 << 30) / MIB)),
  };
}

function useRemoteDraft(settings: RemoteAccessSettings | undefined, keep: (settings: RemoteAccessSettings) => void) {
  const { fields, changed, edit, reset } = useEdits(settings ? remoteFields(settings) : null);
  if (!settings || !fields) return { ...NOTHING, fields: null, edit, problem: null };
  const maxValid = whole(fields.maxMib, 1, 16384);
  const timesValid = whole(fields.idle, 1, 1440) && whole(fields.days, 1, 3650);
  const problem = !timesValid ? t("remote.settings.invalid") : !maxValid ? t("files.settings.maxInvalid") : null;
  const draft: Draft = {
    changes: changed.length,
    valid: problem === null,
    confirm: false,
    reset,
    save: async () => {
      try {
        keep(
          await api.setRemoteAccessSettings({
            min_role: fields.role,
            record: fields.record,
            idle_timeout_minutes: Number(fields.idle),
            retention_days: Number(fields.days),
            desktop_clipboard: fields.clipboard,
            desktop_files: fields.files,
            files_max_bytes: Number(fields.maxMib) * MIB,
          }),
        );
        reset();
        return null;
      } catch (e) {
        return t("settings.page.saveFailed", { what: t("remote.settings.what"), error: describeError(e) });
      }
    },
  };
  return { ...draft, fields, edit, problem };
}

function RemoteRows({ draft }: { draft: ReturnType<typeof useRemoteDraft> }) {
  const { fields, edit, problem } = draft;
  if (!fields) return null;
  const toggle = (key: "record" | "clipboard" | "files", label: string, note: string) => (
    <Row label={label} note={note}>
      {(ids) => (
        <Switch
          checked={fields[key]}
          onChange={(on) => edit(key, on)}
          aria-labelledby={ids.label}
          aria-describedby={ids.note}
        />
      )}
    </Row>
  );
  return (
    <>
      <Row label={t("remote.settings.who")}>
        {(ids) => (
          <div className={cx(sys.control, sys.w220)}>
            <select
              className={fieldClass}
              aria-labelledby={ids.label}
              value={fields.role ?? ""}
              onChange={(e) => edit("role", (e.target.value || null) as RemoteAccessSettings["min_role"])}
            >
              {ROLES.map((role) => (
                <option key={role ?? "nobody"} value={role ?? ""}>
                  {t(`remote.settings.${role ?? "nobody"}`)}
                </option>
              ))}
            </select>
          </div>
        )}
      </Row>
      <Row label={t("remote.settings.idle")}>
        {(ids) => (
          <UnitField
            ids={ids}
            unit={t("settings.page.unitMinutes")}
            value={fields.idle}
            min={1}
            max={1440}
            onChange={(value) => edit("idle", value)}
          />
        )}
      </Row>
      {toggle("record", t("remote.settings.record"), t("remote.settings.recordNote"))}
      <Row label={t("remote.settings.retention")}>
        {(ids) => (
          <UnitField
            ids={ids}
            unit={t("settings.page.unitDays")}
            value={fields.days}
            min={1}
            max={3650}
            onChange={(value) => edit("days", value)}
          />
        )}
      </Row>
      {toggle("clipboard", t("remote.settings.clipboard"), t("remote.settings.clipboardNote"))}
      {toggle("files", t("remote.settings.files"), t("remote.settings.filesNote"))}
      <Row label={t("files.settings.max")}>
        {(ids) => (
          <UnitField
            ids={ids}
            unit={t("format.bytes.2")}
            value={fields.maxMib}
            min={1}
            max={16384}
            onChange={(value) => edit("maxMib", value)}
          />
        )}
      </Row>
      {problem && (
        <p className={cx(sys.inset, sys.error)} role="alert">
          {problem}
        </p>
      )}
    </>
  );
}
