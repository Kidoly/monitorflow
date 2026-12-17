"use client";

import { type FormEvent, useCallback, useEffect, useId, useState } from "react";

import { t } from "@/i18n";
import {
  type ApiKey,
  type ApiKeyArea,
  type ApiKeyExpiry,
  type Customer,
  type Role,
  type Site,
  api,
  describeError,
} from "@/lib/api";
import { administersCustomer, administersEverything, administersSite, useMe, useMultiCustomer } from "@/lib/me";
import { API_DOCS_PATH } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";
import { Switch } from "@/components/ui/Switch";

import { AdminLayout } from "./AdminLayout";
import s from "./settings/Access.module.css";
import { Button, ButtonLink, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner, EmptyState, ErrorState, LoadingBlock, PageHeader } from "./ui/PageState";
import { RowMenu } from "./ui/RowMenu";
import { SecretField } from "./ui/SecretField";
import { SegmentedControl } from "./ui/SegmentedControl";
import { formatAgo, formatDay } from "./ui/time";

const MAX_NAME = 80;

const ROLES: Role[] = ["viewer", "operator", "approver", "administrator"];

/** What a key may do, in the words of the glossary. */
export const accessWord = (role: Role) => t(`apiKeys.access.${role}`);

export const areaWord = (area: ApiKeyArea) => t(`apiKeys.area.${area}`);

const AREAS: ApiKeyArea[] = ["servers", "alerts", "updates", "remediation", "dashboards", "administration"];

const EXPIRIES: ApiKeyExpiry[] = ["1y", "90d", "30d", "never"];

/** Up to this many reaches, the form picks one on a segmented control; a select beyond. */
const FEW_REACHES = 4;

/** Where a key reaches, in plain words; customers only for `multiCustomer` (ADR-0104). */
export function reachWords(key: ApiKey, multiCustomer: boolean): string {
  if (key.site_id) return multiCustomer ? `${key.customer_name} › ${key.site_name}` : `${key.site_name}`;
  if (key.customer_id) return `${key.customer_name}`;
  return t("apiKeys.everything");
}

/** "Read and change · Alerts and checks, Servers" */
export function accessWords(key: ApiKey): string {
  const areas = key.areas ? key.areas.map(areaWord).join(", ") : t("apiKeys.everyArea");
  return `${accessWord(key.role)} · ${areas}`;
}

/**
 * `/settings/api-keys/` (ADR-0101): the keys an administrator could have made,
 * "Turn off", and a form for a new one whose secret is shown once.
 */
export function ApiKeysPage() {
  return <AdminLayout>{() => <ApiKeys />}</AdminLayout>;
}

/** A key expiring within this many days says so in the warning colour. */
const SOON_DAYS = 30;

function ApiKeys() {
  const fetcher = useCallback((signal: AbortSignal) => api.apiKeys(signal), []);
  const { data, error, refresh } = usePolledData(fetcher, {
    intervalMs: 60_000,
  });
  const [customers, setCustomers] = useState<Customer[]>([]);
  const [sites, setSites] = useState<Site[]>([]);
  const [creating, setCreating] = useState(false);
  const [created, setCreated] = useState<{
    name: string;
    secret: string;
  } | null>(null);
  const [turningOff, setTurningOff] = useState<string | null>(null);
  const now = new Date();
  const multiCustomer = useMultiCustomer();

  useEffect(() => {
    const controller = new AbortController();
    api.customers(controller.signal).then(
      (list) => setCustomers(list.customers),
      () => undefined,
    );
    api.sites(controller.signal).then(
      (list) => setSites(list.sites),
      () => undefined,
    );
    return () => controller.abort();
  }, []);

  if (creating) {
    return (
      <div className={s.page}>
        <button type="button" className={s.back} onClick={() => setCreating(false)}>
          <span aria-hidden="true">← </span>
          {t("apiKeys.title")}
        </button>
        <NewKey
          customers={customers}
          sites={sites}
          onCancel={() => setCreating(false)}
          onCreated={(key) => {
            setCreated(key);
            setCreating(false);
            refresh();
          }}
        />
      </div>
    );
  }

  const newKey = (
    <Button variant="k" onClick={() => setCreating(true)}>
      {t("apiKeys.newKeyButton")}
    </Button>
  );
  const header = (
    <PageHeader
      title={t("apiKeys.title")}
      sub={<p className={s.lead}>{t("apiKeys.meta")}</p>}
      actions={
        <>
          <ButtonLink href={API_DOCS_PATH} variant="default">
            {t("apiKeys.docsButton")}
          </ButtonLink>
          {data && newKey}
        </>
      }
    />
  );
  if (!data) {
    return (
      <div className={s.page}>
        {header}
        {error ? <ErrorState what={t("apiKeys.what")} error={describeError(error)} onRetry={refresh} /> : <LoadingBlock />}
      </div>
    );
  }

  return (
    <div className={s.page}>
      {header}
      {created && (
        <>
          <Banner tone="warn">
            {t("apiKeys.copyNow", { name: created.name })}
          </Banner>
          <SecretField label={t("apiKeys.keyLabel")} value={created.secret} copyName={t("apiKeys.copyKey")} />
        </>
      )}
      {data.keys.length === 0 ? (
        <EmptyState title={t("apiKeys.emptyTitle")} actions={newKey} />
      ) : (
        <ul className={s.list} aria-label={t("apiKeys.title")}>
          {data.keys.map((key) => {
            const expires = key.expires_at ? new Date(key.expires_at) : null;
            const soon = expires !== null && expires.getTime() - now.getTime() < SOON_DAYS * 86_400_000;
            return (
              <li key={key.id}>
                <div className={s.row}>
                  <div className={s.rowMain}>
                    <div className={s.rowName}>
                      <strong>{key.name}</strong>
                      <span className={s.key}>mfk_{key.prefix}…</span>
                      <span className={cx(s.pill, s.pillSmall)}>
                        {accessWord(key.role)} · {reachWords(key, multiCustomer)}
                      </span>
                    </div>
                    <div className={s.rowSub}>
                      {key.areas && <>{t("apiKeys.onlyAreas", { areas: key.areas.map(areaWord).join(", ") })} · </>}
                      {key.last_used_at
                        ? t("apiKeys.usedAgo", { ago: formatAgo(new Date(key.last_used_at), now) })
                        : t("apiKeys.unused")}{" "}
                      · {t("apiKeys.byName", { name: key.created_by_username })} ·{" "}
                      {expires ? (
                        <span className={cx(soon && s.warnText)} title={formatDay(expires, now)}>
                          {t("apiKeys.expiresAgo", { ago: formatAgo(expires, now) })}
                        </span>
                      ) : (
                        t("apiKeys.noExpiry")
                      )}
                    </div>
                  </div>
                  <RowMenu
                    label={t("apiKeys.actionsFor", { name: key.name })}
                    size="default"
                    items={[{ label: t("apiKeys.turnOff"), danger: true, onSelect: () => setTurningOff(key.id) }]}
                  />
                </div>
                {turningOff === key.id && (
                  <div className={s.rowDetail}>
                    <InlineConfirm
                      trigger={t("apiKeys.turnOff")}
                      title={t("apiKeys.turnOffTitle", { name: key.name })}
                      consequence={t("apiKeys.turnOffConsequence")}
                      confirmLabel={t("apiKeys.turnOff")}
                      pendingLabel={t("apiKeys.turningOff")}
                      describeError={describeError}
                      onClose={() => setTurningOff(null)}
                      onConfirm={async () => {
                        await api.revokeApiKey(key.id);
                        refresh();
                      }}
                    />
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

/**
 * Reaches the user may give a key, as `everything`, `c:<id>` or `s:<id>`;
 * customers only for `multiCustomer` (ADR-0104).
 */
export function reachOptions(
  me: Parameters<typeof administersEverything>[0],
  multiCustomer: boolean,
  customers: Customer[],
  sites: Site[],
): { value: string; label: string }[] {
  const options: { value: string; label: string }[] = [];
  if (administersEverything(me)) options.push({ value: "everything", label: t("apiKeys.everything") });
  if (multiCustomer) {
    for (const c of customers) {
      if (administersCustomer(me, c.id)) options.push({ value: `c:${c.id}`, label: c.name });
    }
  }
  for (const site of sites) {
    if (administersSite(me, site.customer_id, site.id)) {
      options.push({
        value: `s:${site.id}`,
        label: multiCustomer ? `${site.customer_name} › ${site.name}` : site.name,
      });
    }
  }
  return options;
}

function NewKey({
  customers,
  sites,
  onCancel,
  onCreated,
}: {
  customers: Customer[];
  sites: Site[];
  onCancel: () => void;
  onCreated: (key: { name: string; secret: string }) => void;
}) {
  const me = useMe();
  const multiCustomer = useMultiCustomer();
  const reaches = reachOptions(me, multiCustomer, customers, sites);
  const [name, setName] = useState("");
  const [role, setRole] = useState<Role>("viewer");
  const [reach, setReach] = useState(reaches[0]?.value ?? "everything");
  const [limited, setLimited] = useState(false);
  const [areas, setAreas] = useState<ApiKeyArea[]>(["servers", "alerts"]);
  const [expires, setExpires] = useState<ApiKeyExpiry>("1y");
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!name.trim()) return setFailure(t("apiKeys.nameMissing"));
    if (limited && areas.length === 0) return setFailure(t("apiKeys.areaMissing"));
    setBusy(true);
    setFailure(null);
    try {
      const [kind, id] = reach.split(":");
      const created = await api.createApiKey({
        name: name.trim(),
        role,
        expires,
        ...(kind === "c" ? { customer_id: id } : {}),
        ...(kind === "s" ? { site_id: id } : {}),
        ...(limited ? { areas } : {}),
      });
      onCreated({ name: created.key.name, secret: created.secret });
    } catch (e) {
      setFailure(describeError(e));
      setBusy(false);
    }
  }

  const titleId = useId();
  return (
    <form className={s.form} onSubmit={(e) => void submit(e)} aria-labelledby={titleId}>
      <h2 id={titleId} className={s.formTitle}>
        {t("apiKeys.newKey")}
      </h2>
      <label className={s.field}>
        {t("apiKeys.nameField")}
        <input
          className={fieldClass}
          required
          maxLength={MAX_NAME}
          value={name}
          placeholder={t("apiKeys.namePlaceholder")}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      <fieldset className={s.field}>
        <legend>{t("apiKeys.access")}</legend>
        <SegmentedControl
          label={t("apiKeys.access")}
          options={ROLES.map((r) => ({ value: r, label: accessWord(r) }))}
          value={role}
          onChange={setRole}
        />
      </fieldset>
      {reaches.length > 1 &&
        (reaches.length <= FEW_REACHES ? (
          <fieldset className={s.field}>
            <legend>{t("apiKeys.on")}</legend>
            <SegmentedControl label={t("apiKeys.on")} options={reaches} value={reach} onChange={setReach} />
          </fieldset>
        ) : (
          <label className={s.field}>
            {t("apiKeys.on")}
            <select className={fieldClass} value={reach} onChange={(e) => setReach(e.target.value)}>
              {reaches.map((r) => (
                <option key={r.value} value={r.value}>
                  {r.label}
                </option>
              ))}
            </select>
          </label>
        ))}
      <fieldset className={s.field}>
        <legend>{t("apiKeys.expiresField")}</legend>
        <SegmentedControl
          label={t("apiKeys.expiresField")}
          options={EXPIRIES.map((x) => ({ value: x, label: t(`apiKeys.expiry.${x}`) }))}
          value={expires}
          onChange={setExpires}
        />
      </fieldset>
      <p className={s.hint}>{t("apiKeys.accessNote")}</p>
      <details className={s.advanced} open={limited || undefined}>
        <summary>
          <span>
            <span className={s.arrow} aria-hidden="true">
              ▸
            </span>{" "}
            {t("signIn.advanced")}
          </span>
          <span className={s.advancedNote}>{t("apiKeys.areasNote")}</span>
        </summary>
        <div className={s.advancedBody}>
          <fieldset className={s.field}>
            <legend>{t("apiKeys.areas")}</legend>
            <Switch checked={limited} onChange={setLimited} label={t("apiKeys.someAreas")} />
            {limited &&
              AREAS.map((area) => (
                <label key={area} className={s.check}>
                  <input
                    type="checkbox"
                    checked={areas.includes(area)}
                    onChange={(e) => setAreas(e.target.checked ? [...areas, area] : areas.filter((a) => a !== area))}
                  />
                  {areaWord(area)}
                </label>
              ))}
            <span className={s.hint}>{multiCustomer ? t("apiKeys.listNoteCustomers") : t("apiKeys.listNote")}</span>
          </fieldset>
        </div>
      </details>
      {failure && (
        <p className={s.error} role="alert">
          {failure}
        </p>
      )}
      <div className={s.actions}>
        <Button type="submit" variant="k" disabled={busy}>
          {busy ? t("apiKeys.making") : t("apiKeys.make")}
        </Button>
        <Button onClick={onCancel} disabled={busy}>
          {t("apiKeys.cancel")}
        </Button>
      </div>
    </form>
  );
}
