"use client";

import Link from "next/link";
import { type FormEvent, useId, useState } from "react";

import { Card } from "@/components/fleetSettings/ui/Card";
import { BackButton, Field, FormActions, FormCard } from "@/components/fleetSettings/ui/Form";
import fleet from "@/components/fleetSettings/Fleet.module.css";
import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { Banner, ErrorState, LoadingBlock, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { Label } from "@/components/ui/StatusLabel";
import { Switch } from "@/components/ui/Switch";
import { rich, t } from "@/i18n";
import { ApiError, type Customer, type Me, type Relay, type Server, type Site, api, describeError } from "@/lib/api";
import { formatSeconds } from "@/lib/format";
import { OFFLINE_AFTER_S } from "@/lib/incidents";
import { administersCustomer, administersEverything, modifiesSite, multiCustomer, useRefreshMe } from "@/lib/me";
import { AUTO_UPDATE_PATH, siteHref } from "@/lib/routes";
import { scopedHref } from "@/lib/scope";
import { usePolledData } from "@/lib/usePolledData";

import { AdminLayout } from "./AdminLayout";
import styles from "./SitesAdmin.module.css";

/** What the design asks of new names; the site name labels every stored metric. */
const SITE_NAME = /^[a-z0-9-]+$/;
const MAX_NAME = 64;

/**
 * `/settings/sites/`: a card per site, grouped by customer when there are
 * several, with its automatic updates and offline alerts. New site and New
 * customer open their form in place of the list. Without customers to show
 * (ADR-0104) adding a first other customer is a quiet box at the bottom.
 */
export function SitesAdminPage() {
  return <AdminLayout>{(me) => <SitesAdmin me={me} />}</AdminLayout>;
}

interface Data {
  customers: Customer[];
  sites: Site[];
  servers: Server[];
  relays: Relay[];
}

/** A site with its online servers and relay names, from the servers and relays lists. */
interface Row extends Site {
  online: number;
  relayNames: string[];
}

/** The form shown in place of the list, if any. */
type Form = "site" | "customer" | null;

async function load(signal: AbortSignal): Promise<Data> {
  const [{ customers }, { sites }, { servers }, { relays }] = await Promise.all([
    api.customers(signal),
    api.sites(signal),
    api.servers(signal),
    api.relays(signal),
  ]);
  return { customers, sites, servers, relays };
}

function rowsOf(data: Data, customer: Customer): Row[] {
  return data.sites
    .filter((site) => site.customer_id === customer.id)
    .map((site) => ({
      ...site,
      online: data.servers.filter((s) => s.site_id === site.id && !s.revoked_at && s.status === "online").length,
      relayNames: data.relays.filter((r) => r.site_id === site.id && !r.revoked_at).map((r) => r.peer_id),
    }));
}

export function SitesAdmin({ me }: { me: Me }) {
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(load);
  const [form, setForm] = useState<Form>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const multi = multiCustomer(me);
  const creatable = data?.customers.filter((customer) => administersCustomer(me, customer.id)) ?? [];

  const done = (message: string) => {
    setForm(null);
    setNotice(message);
    refresh();
  };

  if (form === "site" && data) {
    return (
      <div className={cx(fleet.page, fleet.narrow)}>
        <BackButton onClick={() => setForm(null)}>{t("settings.sites.label")}</BackButton>
        <CreateSite customers={creatable} multiCustomer={multi} onCreated={done} onCancel={() => setForm(null)} />
      </div>
    );
  }
  if (form === "customer" && data) {
    return (
      <div className={cx(fleet.page, fleet.narrow)}>
        <BackButton onClick={() => setForm(null)}>{t("settings.sites.label")}</BackButton>
        <CreateCustomer own={multi ? undefined : data.customers[0]} onCreated={done} onCancel={() => setForm(null)} />
      </div>
    );
  }

  return (
    <div className={fleet.page}>
      <PageHeader
        title={t("settings.sites.label")}
        meta={data || error ? <RefreshLine updatedAt={updatedAt} stale={stale} /> : undefined}
        actions={
          creatable.length > 0 && (
            <Button
              variant="k"
              onClick={() => {
                setNotice(null);
                setForm("site");
              }}
            >
              {t("sites.add")}
            </Button>
          )
        }
        sub={
          <p className={fleet.description}>
            {multi ? t("sites.permanentCustomers") : t("sites.permanent")}{" "}
            {rich("sites.autoUpdateNote", { link: <Link href={AUTO_UPDATE_PATH}>{t("sites.autoUpdateLink")}</Link> })}
          </p>
        }
      />
      {notice && (
        <Banner tone="ok" role="status">
          {notice}
        </Banner>
      )}
      {stale && updatedAt && (
        <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />
      )}
      {!data && error ? <ErrorState what={t("sites.what")} error={describeError(error)} onRetry={refresh} /> : null}
      {!data && !error && <LoadingBlock label={t("sites.loading")} />}
      {data?.customers.map((customer) => (
        <CustomerSites
          key={customer.id}
          me={me}
          customer={customer}
          rows={rowsOf(data, customer)}
          canChange={administersCustomer(me, customer.id)}
          canRename={multi && administersEverything(me)}
          multiCustomer={multi}
          onChanged={refresh}
        />
      ))}
      {data && administersEverything(me) && (
        <Card look="dashed" aria-label={multi ? t("sites.newCustomer") : t("sites.severalCustomers")}>
          <div className={styles.quiet}>
            <div className={fleet.settingText}>
              <span className={fleet.settingLabel}>{multi ? t("sites.newCustomer") : t("sites.severalCustomers")}</span>
              <p className={styles.quietNote}>{multi ? t("sites.newCustomerNote") : t("sites.severalCustomersNote")}</p>
            </div>
            <Button
              onClick={() => {
                setNotice(null);
                setForm("customer");
              }}
            >
              {t("sites.addCustomer")}
            </Button>
          </div>
        </Card>
      )}
    </div>
  );
}

function CustomerSites({
  me,
  customer,
  rows,
  canChange,
  canRename,
  multiCustomer,
  onChanged,
}: {
  me: Me;
  customer: Customer;
  rows: Row[];
  canChange: boolean;
  canRename: boolean;
  multiCustomer: boolean;
  onChanged: () => void;
}) {
  const titleId = useId();
  return (
    // Without customers the page title already names the list: no second heading.
    <section
      className={styles.customer}
      aria-labelledby={multiCustomer ? titleId : undefined}
      aria-label={multiCustomer ? undefined : t("settings.sites.label")}
    >
      {multiCustomer && (
        <div className={styles.customerHead}>
          <h2 id={titleId} className={styles.customerName}>
            {customer.name}
          </h2>
          {canRename && <RenameCustomer customer={customer} onRenamed={onChanged} />}
        </div>
      )}
      {rows.length === 0 ? (
        <p className={fleet.description}>{t("sites.none")}</p>
      ) : (
        <ul className={cx(fleet.grid, styles.cards)} aria-label={multiCustomer ? t("sites.sitesOf", { name: customer.name }) : undefined}>
          {rows.map((site) => (
            <li key={site.id}>
              <SiteCard
                site={site}
                level={multiCustomer ? 3 : 2}
                canChange={canChange}
                canAlert={modifiesSite(me, site.customer_id, site.id)}
                onChanged={onChanged}
              />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** One site: its servers and relays, then a line for its updates and one for its offline alerts. */
function SiteCard({
  site,
  level,
  canChange,
  canAlert,
  onChanged,
}: {
  site: Row;
  level: 2 | 3;
  canChange: boolean;
  canAlert: boolean;
  onChanged: () => void;
}) {
  const titleId = useId();
  const Heading = level === 3 ? "h3" : "h2";
  const servers =
    site.server_count === 0 ? (
      <span className={fleet.muted}>{t("sites.noServer")}</span>
    ) : (
      rich("sites.onlineOf", {
        online: <span className={styles.online}>{t("sites.online", { count: site.online })}</span>,
        total: site.server_count,
      })
    );
  const relays =
    site.relayNames.length === 0
      ? t("sites.noRelay")
      : t("sites.relays", { count: site.relayNames.length, names: site.relayNames.join(", ") });
  return (
    <Card aria-labelledby={titleId} className={styles.site}>
      <div className={styles.siteHead}>
        <div className={styles.siteText}>
          <Heading id={titleId} className={styles.siteName}>
            <Link href={scopedHref("/", { customerId: site.customer_id, siteId: site.id })}>{site.name}</Link>
          </Heading>
          <p className={styles.siteFacts}>
            {servers} · {relays}
          </p>
        </div>
        <ButtonLink href={siteHref(site.id)}>{t("sites.alertsAndChecks")}</ButtonLink>
      </div>
      <AutoUpdate site={site} canChange={canChange} onChanged={onChanged} />
      <OfflineAlert site={site} canChange={canAlert} onChanged={onChanged} />
    </Card>
  );
}

/** The site's override, as the segmented control names it. */
type Override = "inherit" | "on" | "off";

const overrideOf = (value: boolean | null): Override => (value === null ? "inherit" : value ? "on" : "off");

/**
 * Whether the server updates the site's agents and relays automatically
 * (ADR-0055): the server-wide setting unless the site overrides it, with a
 * choice for its customer's administrators.
 */
function AutoUpdate({ site, canChange, onChanged }: { site: Row; canChange: boolean; onChanged: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const current = overrideOf(site.agent_auto_update);
  async function change(next: Override) {
    setBusy(true);
    setError(null);
    try {
      await api.setAgentAutoUpdate(site.id, next === "inherit" ? null : next === "on");
      onChanged();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className={fleet.setting}>
      <div className={fleet.settingText}>
        <span className={fleet.settingLabel}>{t("sites.autoUpdate")}</span>
        {canChange && current === "inherit" && (
          <p className={fleet.settingNote}>
            {site.agent_auto_update_effective ? t("sites.serverDefaultOn") : t("sites.serverDefaultOff")}
          </p>
        )}
      </div>
      {canChange ? (
        <SegmentedControl
          label={t("sites.autoUpdateFor", { name: site.name })}
          value={current}
          disabled={busy}
          onChange={(next) => void change(next)}
          options={[
            { value: "inherit", label: t("sites.serverDefault") },
            { value: "on", label: t("sites.on") },
            { value: "off", label: t("sites.off") },
          ]}
        />
      ) : (
        // Without the choice, what applies now.
        <Label tone={site.agent_auto_update_effective ? "ok" : "neutral"}>
          {site.agent_auto_update_effective ? t("sites.automatic") : t("sites.manual")}
        </Label>
      )}
      {error && (
        <p className={cx(fleet.error, styles.full)} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/**
 * Whether the site's servers and relays open a critical incident when they
 * stop reporting (ADR-0072): a switch for operators of the site. To tell
 * nobody for a while, a silence keeps it watched (ADR-0079).
 */
function OfflineAlert({ site, canChange, onChanged }: { site: Row; canChange: boolean; onChanged: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const on = site.offline_alerts !== false;
  async function change(next: boolean) {
    setBusy(true);
    setError(null);
    try {
      await api.setOfflineAlerts("sites", site.id, next);
      onChanged();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className={fleet.setting}>
      <div className={fleet.settingText}>
        <span className={fleet.settingLabel}>{t("sites.offlineAlert", { duration: formatSeconds(OFFLINE_AFTER_S) })}</span>
        <p className={fleet.settingNote}>{t("sites.offlineAlertNote")}</p>
      </div>
      {canChange ? (
        <Switch
          checked={on}
          disabled={busy}
          onChange={(next) => void change(next)}
          aria-label={t("sites.offlineAlertFor", { name: site.name })}
        />
      ) : (
        <Label tone={on ? "ok" : "neutral"}>{on ? t("server.offline.on") : t("server.offline.off")}</Label>
      )}
      {error && (
        <p className={cx(fleet.error, styles.full)} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/** New site, in place of the list: its name, and its customer when the user may add to several. */
function CreateSite({
  customers,
  multiCustomer,
  onCreated,
  onCancel,
}: {
  customers: Customer[];
  multiCustomer: boolean;
  onCreated: (message: string) => void;
  onCancel: () => void;
}) {
  const refreshMe = useRefreshMe();
  const [customerId, setCustomerId] = useState(customers[0]?.id ?? "");
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const wanted = name.trim();
    if (!SITE_NAME.test(wanted)) {
      setError(t("sites.badName"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const site = await api.createSite(customerId, wanted);
      // A second site shows site names everywhere.
      refreshMe();
      onCreated(t("sites.created", { name: site.name }));
    } catch (e) {
      setError(
        e instanceof ApiError && e.status === 409
          ? t("sites.exists", { name: wanted })
          : t("sites.createFailed", { error: describeError(e) }),
      );
      setBusy(false);
    }
  }

  return (
    <FormCard title={t("sites.newSite")} onSubmit={submit} noValidate>
      {multiCustomer && customers.length > 1 && (
        <Field label={t("sites.customer")}>
          <select className={fieldClass} value={customerId} onChange={(e) => setCustomerId(e.target.value)}>
            {customers.map((customer) => (
              <option key={customer.id} value={customer.id}>
                {customer.name}
              </option>
            ))}
          </select>
        </Field>
      )}
      <Field label={t("sites.name")} hint={t("sites.nameHint")} error={error ?? undefined}>
        <input
          className={cx(fieldClass, fleet.mono)}
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={t("sites.namePlaceholder")}
          maxLength={MAX_NAME}
          required
          spellCheck={false}
          autoCapitalize="none"
          autoFocus
          aria-invalid={error ? true : undefined}
        />
      </Field>
      <FormActions>
        <Button variant="k" type="submit" disabled={busy || name.trim() === ""}>
          {t("sites.create")}
        </Button>
        <Button variant="ghost" onClick={onCancel} disabled={busy}>
          {t("sites.cancel")}
        </Button>
      </FormActions>
    </FormCard>
  );
}

/** Turns the customer's name into a field with Save and Cancel. */
function RenameCustomer({ customer, onRenamed }: { customer: Customer; onRenamed: () => void }) {
  const [name, setName] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (name === null) {
    return (
      <Button size="small" aria-label={t("sites.renameName", { name: customer.name })} onClick={() => setName(customer.name)}>
        {t("sites.rename")}
      </Button>
    );
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    const wanted = (name ?? "").trim();
    setBusy(true);
    setError(null);
    try {
      await api.renameCustomer(customer.id, wanted);
      setName(null);
      onRenamed();
    } catch (e) {
      setError(
        e instanceof ApiError && e.status === 409
          ? t("sites.customerExists", { name: wanted })
          : t("sites.renameFailed", { error: describeError(e) }),
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className={styles.rename} onSubmit={submit} aria-label={t("sites.renameName", { name: customer.name })}>
      <input
        className={fieldClass}
        value={name}
        onChange={(e) => setName(e.target.value)}
        maxLength={MAX_NAME}
        aria-label={t("sites.newName")}
        autoFocus
      />
      <Button variant="k" type="submit" disabled={busy || name.trim() === ""}>
        {t("sites.save")}
      </Button>
      <Button variant="ghost" onClick={() => setName(null)} disabled={busy}>
        {t("sites.cancel")}
      </Button>
      {error && (
        <p className={cx(fleet.error, styles.full)} role="alert">
          {error}
        </p>
      )}
    </form>
  );
}

/**
 * New customer, in place of the list. Customers group sites for MSPs: each
 * one's users can be limited to it. For a single company the first other
 * customer shows customers everywhere (ADR-0104), its own sites staying
 * under `own`.
 */
function CreateCustomer({
  own,
  onCreated,
  onCancel,
}: {
  own?: Customer;
  onCreated: (message: string) => void;
  onCancel: () => void;
}) {
  const refreshMe = useRefreshMe();
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const wanted = name.trim();
    setBusy(true);
    setError(null);
    try {
      const customer = await api.createCustomer(wanted);
      // A second customer shows customers everywhere.
      refreshMe();
      onCreated(
        own
          ? t("sites.customerCreatedOwn", { name: customer.name, own: own.name })
          : t("sites.customerCreated", { name: customer.name }),
      );
    } catch (e) {
      setError(
        e instanceof ApiError && e.status === 409
          ? t("sites.customerExists", { name: wanted })
          : t("sites.createCustomerFailed", { error: describeError(e) }),
      );
      setBusy(false);
    }
  }

  return (
    <FormCard title={t("sites.newCustomer")} onSubmit={submit} noValidate>
      <Field label={t("sites.customerName")} error={error ?? undefined}>
        <input
          className={fieldClass}
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={t("sites.customerPlaceholder")}
          maxLength={MAX_NAME}
          required
          autoFocus
        />
      </Field>
      <p className={styles.formNote}>{t("sites.customerNote")}</p>
      <FormActions>
        <Button variant="k" type="submit" disabled={busy || name.trim() === ""}>
          {t("sites.createCustomer")}
        </Button>
        <Button variant="ghost" onClick={onCancel} disabled={busy}>
          {t("sites.cancel")}
        </Button>
      </FormActions>
    </FormCard>
  );
}
