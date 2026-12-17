"use client";

import { type DragEvent, type FormEvent, useId, useRef, useState } from "react";

import { rich, t } from "@/i18n";
import {
  ApiError,
  type Customer,
  type InstalledPlugin,
  type PluginInspection,
  type Site,
  api,
  describeError,
} from "@/lib/api";
import { customerWide, placeLabel } from "@/lib/customers";
import { administersEverything, useMe, useMultiCustomer } from "@/lib/me";
import { usePolledData } from "@/lib/usePolledData";

import own from "./Plugins.module.css";
import sys from "./settings/System.module.css";
import { Button, buttonClass, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner, ErrorState, NoPermission, PageHeader } from "./ui/PageState";
import { Label } from "./ui/StatusLabel";
import { LoadState, isForbidden } from "./LoadState";

const GUIDE = "https://github.com/Kidoly/monitorflow/blob/main/docs/plugins.md";

/** `/settings/plugins/`: global administrators only, like the API (ADR-0103). */
export function PluginsPage() {
  const me = useMe();
  if (!administersEverything(me)) {
    return (
      <NoPermission title={t("plugins.needAdmin")}>{t("plugins.needAdminBody")}</NoPermission>
    );
  }
  return <Plugins />;
}

const kindWord = (kind: InstalledPlugin["kind"]) => t(`plugins.kind.${kind}`);

/** A place as the editor keys it: `everything`, `customer:ID` or `site:ID`. */
type PlaceKey = string;

/** One choice of where a plugin may be used. */
interface PlaceChoice {
  key: PlaceKey;
  label: string;
}

/**
 * Where a plugin may be used, widest first (ADR-0104): customers only for
 * someone who sees several (`multiCustomer`), sites once there are
 * several; with neither the choice is just on or off.
 */
export function placeChoices(customers: Customer[], sites: Site[], multiCustomer: boolean): PlaceChoice[] {
  const choices: PlaceChoice[] = [{ key: "everything", label: multiCustomer ? t("plugins.everyCustomer") : t("plugins.everyServer") }];
  if (multiCustomer) {
    for (const c of customers) choices.push({ key: `customer:${c.id}`, label: t("plugins.allOf", { name: c.name }) });
  }
  if (multiCustomer || sites.length > 1) {
    for (const s of sites) {
      choices.push({ key: `site:${s.id}`, label: placeLabel(s.customer_name, s.name, multiCustomer, " / ") });
    }
  }
  return choices;
}

function placeKey(place: InstalledPlugin["places"][number]): PlaceKey {
  if (place.site_id) return `site:${place.site_id}`;
  return place.customer_id ? `customer:${place.customer_id}` : "everything";
}

/** Where a plugin may be used, in a few words. */
export function placesSummary(plugin: InstalledPlugin, multiCustomer: boolean): string {
  if (plugin.places.length === 0) return t("plugins.nowhere");
  if (plugin.places.some((p) => !p.customer_id && !p.site_id)) return t("plugins.everywhere");
  return plugin.places
    .map((p) =>
      p.site_id
        ? placeLabel(p.customer_name, p.site_name ?? "", multiCustomer, " / ")
        : customerWide(t("plugins.allOf", { name: p.customer_name ?? "" }), multiCustomer),
    )
    .join(", ");
}

function errorText(e: unknown): string {
  return e instanceof ApiError && e.status < 500 ? e.message : describeError(e);
}

function Plugins() {
  const { data, error, refresh } = usePolledData(api.plugins);
  const customers = usePolledData(api.customers, { intervalMs: 60_000 });
  const multi = useMultiCustomer();
  const sites = usePolledData(api.sites, { intervalMs: 60_000 });
  const [placing, setPlacing] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  // "+ Trust a publisher" opens its form as the page, in place (FormEditeur).
  const [trusting, setTrusting] = useState(false);

  if (trusting) return <PublisherForm onClose={() => setTrusting(false)} />;

  const header = (
    <PageHeader
      title={t("plugins.title")}
      sub={<p className={sys.lede}>{t("plugins.meta")}</p>}
      actions={
        <a className={buttonClass()} href={GUIDE} target="_blank" rel="noreferrer">
          {t("plugins.guide")}
        </a>
      }
    />
  );
  if (!data || isForbidden(error)) {
    return (
      <div className={sys.page}>
        {header}
        <LoadState what={t("plugins.what")} error={error} onRetry={refresh} forbidden={t("plugins.needAdmin")} />
      </div>
    );
  }

  const allCustomers = customers.data?.customers ?? [];
  const allSites = sites.data?.sites ?? [];
  const choices = placeChoices(allCustomers, allSites, multi);
  const editing = data.plugins.find((p) => p.id === placing);

  async function act(action: () => Promise<unknown>) {
    setActionError(null);
    try {
      await action();
      refresh();
    } catch (e) {
      setActionError(errorText(e));
    }
  }

  const upload = (
    <Upload
      empty={data.plugins.length === 0}
      onInstalled={(plugin, isNew) => {
        refresh();
        if (isNew) setPlacing(plugin.id);
      }}
    />
  );
  return (
    <div className={sys.page}>
      {header}
      {actionError && <Banner tone="bad">{actionError}</Banner>}
      {data.plugins.length === 0 ? (
        upload
      ) : (
        <>
          <section className={cx(sys.card, sys.rows)} aria-labelledby="plugins-installed">
            <div className={sys.head}>
              <h2 id="plugins-installed" className={sys.title}>
                {t("plugins.installed")}
              </h2>
            </div>
            <ul className={own.list} aria-label={t("plugins.installed")}>
              {data.plugins.map((p) => (
                <PluginRow
                  key={p.id}
                  plugin={p}
                  multi={multi}
                  onPlace={() => setPlacing(p.id)}
                  onSwitch={() => void act(() => api.setPluginEnabled(p.id, !p.enabled))}
                  onRemoved={refresh}
                />
              ))}
            </ul>
          </section>
          {upload}
        </>
      )}
      {editing && (
        <PlacesForm
          key={editing.id}
          plugin={editing}
          choices={choices}
          onCancel={() => setPlacing(null)}
          onSaved={() => {
            setPlacing(null);
            refresh();
          }}
        />
      )}
      <Publishers onTrust={() => setTrusting(true)} />
    </div>
  );
}

/** One installed plugin: what it is, asks for and where it runs, then its actions. */
function PluginRow({
  plugin: p,
  multi,
  onPlace,
  onSwitch,
  onRemoved,
}: {
  plugin: InstalledPlugin;
  multi: boolean;
  onPlace: () => void;
  onSwitch: () => void;
  onRemoved: () => void;
}) {
  const asks = p.capabilities.slice(1).join(". ");
  return (
    <li className={sys.row}>
      <div className={sys.rowText}>
        <div className={sys.rowLabel}>
          <strong>{p.title}</strong> <span className={sys.dim}>{p.version}</span>
        </div>
        <div className={sys.rowNote}>
          {t("plugins.signedBy", {
            kind: kindWord(p.kind),
            publisher: p.publisher ?? t("plugins.untrustedKey", { fingerprint: p.fingerprint }),
          })}
        </div>
        {asks && <div className={sys.rowNote}>{t("plugins.asksLine", { asks })}</div>}
        <div className={sys.rowNote}>{t("plugins.whereLine", { where: placesSummary(p, multi) })}</div>
      </div>
      <div className={own.state}>
        {p.enabled ? <Label tone="ok">{t("plugins.on")}</Label> : <Label tone="neutral">{t("plugins.off")}</Label>}
        {p.enabled && (
          <span className={sys.dim}>
            {p.kind === "check" ? t("plugins.checks", { count: p.checks }) : t("plugins.channels", { count: p.channels })}
          </span>
        )}
      </div>
      <div className={sys.actions}>
        <Button size="small" onClick={onPlace}>
          {t("plugins.where")}
        </Button>
        <Button size="small" onClick={onSwitch}>
          {p.enabled ? t("plugins.turnOff") : t("plugins.turnOn")}
        </Button>
        <InlineConfirm
          layout="row"
          trigger={t("plugins.remove")}
          triggerName={t("plugins.removeName", { name: p.title })}
          title={t("plugins.removeTitle", { name: p.title })}
          consequence={t("plugins.removeConsequence")}
          confirmLabel={t("plugins.remove")}
          onConfirm={async () => {
            await api.removePlugin(p.id);
            onRemoved();
          }}
          describeError={errorText}
        />
      </div>
    </li>
  );
}

/**
 * Drop or choose a file, read what it asks for, then install it. With no
 * plugin yet it is the page's large empty box; with some, a compact one
 * under the list.
 */
function Upload({ empty, onInstalled }: { empty: boolean; onInstalled: (plugin: InstalledPlugin, isNew: boolean) => void }) {
  const [file, setFile] = useState<File | null>(null);
  const [shown, setShown] = useState<PluginInspection | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [over, setOver] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const id = useId();

  async function choose(chosen: File | null) {
    setFile(chosen);
    setShown(null);
    setError(null);
    if (!chosen) return;
    setBusy(true);
    try {
      setShown(await api.inspectPlugin(chosen));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function install() {
    if (!file || !shown) return;
    setBusy(true);
    setError(null);
    try {
      const plugin = await api.installPlugin(file, shown.sha256);
      setFile(null);
      setShown(null);
      onInstalled(plugin, shown.update === null);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  function drop(event: DragEvent) {
    event.preventDefault();
    setOver(false);
    const dropped = event.dataTransfer.files[0];
    if (dropped && !busy) void choose(dropped);
  }

  return (
    <>
      <section
        className={cx(sys.drop, empty && sys.dropLarge, over && sys.over)}
        aria-labelledby={`${id}-title`}
        onDragOver={(e) => {
          e.preventDefault();
          if (!busy) setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={drop}
      >
        {empty ? (
          <>
            <h2 id={`${id}-title`} className={sys.dropTitle}>
              {t("plugins.emptyTitle")}
            </h2>
            <p className={sys.lede}>{t("plugins.dropNote")}</p>
          </>
        ) : (
          <h2 id={`${id}-title`} className={own.dropLine}>
            {t("plugins.dropAnother")}
          </h2>
        )}
        <Button variant={empty ? "k" : "default"} disabled={busy} onClick={() => input.current?.click()}>
          {t("plugins.choose")}
        </Button>
        <input
          key={file ? "chosen" : "empty"}
          ref={input}
          className="visually-hidden"
          tabIndex={-1}
          type="file"
          accept=".mfplugin"
          aria-label={t("plugins.file")}
          disabled={busy}
          onChange={(e) => void choose(e.target.files?.[0] ?? null)}
        />
        {busy && !shown && <p className={own.dropStatus}>{t("plugins.checking")}</p>}
        {error && (
          <p className={sys.error} role="alert">
            {error}
          </p>
        )}
      </section>
      {shown && (
        <section className={sys.card} aria-labelledby={`${id}-shown`}>
          <div>
            <h2 id={`${id}-shown`} className={sys.title}>
              {shown.title} {shown.version}
              {shown.update && <span className={sys.dim}> {t("plugins.installedVersion", { version: shown.update.from_version })}</span>}
            </h2>
            {shown.description && <p className={sys.note}>{shown.description}</p>}
            <p className={sys.note}>
              {t("plugins.signedByKey", {
                publisher: shown.official ? "MonitorFlow" : shown.publisher,
                fingerprint: shown.fingerprint,
              })}
            </p>
          </div>
          <div>
            <span id={`${id}-asks`} className={own.label}>
              {t("plugins.asks")}
            </span>
            <ul className={own.asks} aria-labelledby={`${id}-asks`}>
              {(shown.update ? shown.update.adds : shown.capabilities).map((c) => (
                <li key={c}>{c}</li>
              ))}
            </ul>
            {shown.update && shown.update.adds.length === 0 && <p className={sys.note}>{t("plugins.nothingNew")}</p>}
            {shown.update && shown.update.drops.length > 0 && (
              <p className={sys.note}>{t("plugins.drops", { drops: shown.update.drops.join(", ") })}</p>
            )}
          </div>
          <div className={sys.formActions}>
            <Button variant="k" disabled={busy} onClick={() => void install()}>
              {busy
                ? t("plugins.installing")
                : shown.update
                  ? t("plugins.updateTo", { version: shown.version })
                  : t("plugins.installButton")}
            </Button>
            <Button disabled={busy} onClick={() => void choose(null)}>
              {t("plugins.cancel")}
            </Button>
          </div>
        </section>
      )}
    </>
  );
}

function PlacesForm({
  plugin,
  choices,
  onCancel,
  onSaved,
}: {
  plugin: InstalledPlugin;
  choices: PlaceChoice[];
  onCancel: () => void;
  onSaved: () => void;
}) {
  const [chosen, setChosen] = useState<Set<PlaceKey>>(() => new Set(plugin.places.map(placeKey)));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = useId();
  const everything = chosen.has("everything");

  function toggle(key: PlaceKey, on: boolean) {
    setChosen((current) => {
      const next = new Set(current);
      if (on) next.add(key);
      else next.delete(key);
      return next;
    });
  }

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    const places = everything
      ? [{}]
      : [...chosen].map((key) => {
          const [kind, value] = key.split(":");
          return kind === "site" ? { site_id: value } : { customer_id: value };
        });
    try {
      await api.setPluginPlaces(plugin.id, places);
      onSaved();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  }

  const use = plugin.kind === "check" ? t("plugins.asCheck") : t("plugins.asChannel");
  return (
    <form className={sys.card} onSubmit={(e) => void submit(e)} aria-labelledby={`${id}-title`}>
      <div>
        <h2 id={`${id}-title`} className={sys.title}>
          {t("plugins.whereTitle", { name: plugin.title })}
        </h2>
        <p className={sys.note}>{t("plugins.whereNote", { use })}</p>
      </div>
      <div className={own.places}>
        {choices.map((choice) => (
          <label key={choice.key}>
            <input
              type="checkbox"
              checked={chosen.has(choice.key)}
              disabled={choice.key !== "everything" && everything}
              onChange={(e) => toggle(choice.key, e.target.checked)}
            />{" "}
            {choice.label}
          </label>
        ))}
      </div>
      {error && (
        <p className={sys.error} role="alert">
          {error}
        </p>
      )}
      <div className={sys.formActions}>
        <Button type="submit" variant="k" disabled={busy}>
          {busy ? t("plugins.saving") : t("plugins.save")}
        </Button>
        <Button onClick={onCancel} disabled={busy}>
          {t("plugins.cancel")}
        </Button>
      </div>
    </form>
  );
}

/** The publishers whose plugins may be installed: MonitorFlow, then those trusted here. */
function Publishers({ onTrust }: { onTrust: () => void }) {
  const { data, error, refresh } = usePolledData(api.pluginPublishers, { intervalMs: 60_000 });
  const id = useId();
  return (
    <section className={sys.card} aria-labelledby={id}>
      <div className={sys.head}>
        <div className={sys.rowText}>
          <h2 id={id} className={sys.title}>
            {t("plugins.publishers")}
          </h2>
          <p className={sys.note}>{t("plugins.publishersNote")}</p>
        </div>
        <Button onClick={onTrust}>{t("plugins.addPublisher")}</Button>
      </div>
      {error !== null && !data && <ErrorState what={t("plugins.publishersWhat")} error={describeError(error)} onRetry={refresh} />}
      <ul className={own.items} aria-label={t("plugins.publishers")}>
        {/* MonitorFlow's own keys are built in: always trusted, never removed. */}
        <li className={sys.item}>
          <strong className={sys.itemName}>MonitorFlow</strong>
          <span className={sys.tag}>{t("plugins.builtIn")}</span>
        </li>
        {data?.publishers.map((p) => (
          <li key={p.id} className={sys.item}>
            <strong className={sys.itemName}>{p.name}</strong>
            <span className={sys.mono} title={t("plugins.keyOf", { name: p.name })}>
              {p.fingerprint}
            </span>
            <span className={cx(sys.dim, own.signed)}>
              {p.plugins.length ? p.plugins.join(", ") : t("plugins.none")}
            </span>
            <InlineConfirm
              layout="row"
              trigger={t("plugins.remove")}
              triggerName={t("plugins.removeName", { name: p.name })}
              title={t("plugins.stopTrusting", { name: p.name })}
              consequence={t("plugins.stopConsequence")}
              confirmLabel={t("plugins.remove")}
              onConfirm={async () => {
                await api.removePluginPublisher(p.id);
                refresh();
              }}
              describeError={errorText}
            />
          </li>
        ))}
      </ul>
      <p className={sys.note}>{rich("plugins.keygenNote", { command: <span className={sys.mono}>monitorflow-plugin keygen</span> })}</p>
    </section>
  );
}

/** "Trust a publisher" as a page of its own (FormEditeur): a name and the key `monitorflow-plugin keygen` printed. */
function PublisherForm({ onClose }: { onClose: () => void }) {
  const [name, setName] = useState("");
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = useId();

  async function add(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await api.addPluginPublisher(name, key);
      onClose();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  }

  return (
    <div className={sys.page}>
      <button type="button" className={sys.back} onClick={onClose}>
        {t("plugins.back")}
      </button>
      <form className={cx(sys.card, sys.formCard)} onSubmit={(e) => void add(e)} aria-labelledby={id}>
        <h1 id={id} className={sys.formTitle}>
          {t("plugins.trustTitle")}
        </h1>
        <label className={sys.field}>
          {t("plugins.name")}
          <input
            className={fieldClass}
            required
            maxLength={80}
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="Acme IT"
          />
        </label>
        <label className={sys.field}>
          {t("plugins.publicKey")}
          <input
            className={cx(fieldClass, own.monoInput)}
            required
            spellCheck={false}
            autoComplete="off"
            value={key}
            onChange={(e) => setKey(e.target.value)}
            placeholder={t("plugins.keyPlaceholder")}
          />
        </label>
        <p className={sys.note}>{t("plugins.trustNote")}</p>
        {error && (
          <p className={sys.error} role="alert">
            {error}
          </p>
        )}
        <div className={sys.formActions}>
          <Button type="submit" variant="k" disabled={busy}>
            {busy ? t("plugins.adding") : t("plugins.trust")}
          </Button>
          <Button onClick={onClose} disabled={busy}>
            {t("plugins.cancel")}
          </Button>
        </div>
      </form>
    </div>
  );
}
