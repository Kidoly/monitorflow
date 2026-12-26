"use client";

import { type DragEvent, type FormEvent, type ReactNode, useCallback, useRef, useState } from "react";

import { t } from "@/i18n";
import { formatCivilDate } from "@/components/ui/time";
import { type AddedServer, ApiError, type LicenseState, type LicenseView, api, describeError } from "@/lib/api";
import { formatDateTime } from "@/lib/format";
import {
  addsCentralServers,
  centralServers,
  coverageNote,
  formatDay,
  licenseSummary,
  supportHref,
  tierIncludes,
  tierName,
  tierOf,
} from "@/lib/license";
import { administersEverything, useMe } from "@/lib/me";
import { usePolledData } from "@/lib/usePolledData";

import own from "./License.module.css";
import sys from "./settings/System.module.css";
import { Button, buttonClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner, NoPermission, PageHeader } from "./ui/PageState";
import { missingText } from "./ui/Missing";
import { Label } from "./ui/StatusLabel";
import { LoadState } from "./LoadState";

/** `/settings/license/`: global administrators only, like the API (ADR-0100, ADR-0147). */
export function LicensePage() {
  const me = useMe();
  if (!administersEverything(me)) {
    return <NoPermission title={t("license.noPermission")} />;
  }
  return <LicenseAdmin />;
}

/** Where subscriptions are described, outside the product (ADR-0147). */
const ABOUT_SUBSCRIPTIONS = "https://github.com/Kidoly/monitorflow#licence";

function LicenseAdmin() {
  const fetcher = useCallback((signal: AbortSignal) => api.license(signal), []);
  const { data, error, refresh } = usePolledData(fetcher);
  // Installing a key is a form page of its own, opened in place.
  const [installing, setInstalling] = useState(false);

  const keyless = !data?.state || data.state === "none";
  if (data?.available && installing) {
    return (
      <InstallForm
        replacing={!keyless}
        onClose={() => setInstalling(false)}
        onInstalled={() => {
          setInstalling(false);
          refresh();
        }}
      />
    );
  }
  const header = (
    <PageHeader
      title={t("license.title")}
      actions={
        data?.available && (
          <Button onClick={() => setInstalling(true)}>
            {keyless ? t("license.install.open") : t("license.install.openReplace")}
          </Button>
        )
      }
    />
  );
  if (!data) {
    return (
      <div className={sys.page}>
        {header}
        <LoadState what={t("license.what")} error={error} onRetry={refresh} />
      </div>
    );
  }
  if (!data.available) {
    return (
      <div className={sys.page}>
        {header}
        <Banner tone="neutral">{t("license.notIncluded")}</Banner>
      </div>
    );
  }
  return (
    <div className={sys.page}>
      {header}
      {keyless ? <Community /> : <Subscription view={data} onRemoved={refresh} />}
      {(data.added?.length ?? 0) > 0 && <AddedServers view={data} onRemoved={refresh} />}
    </div>
  );
}

/** A list of what a plan gives, each line opened by its mark. */
function Lines({ mark, lines, label }: { mark: string; lines: string[]; label?: string }) {
  return (
    <ul className={sys.checks} aria-label={label}>
      {lines.map((line) => (
        <li key={line}>
          <b aria-hidden="true">{mark}</b>
          {line}
        </li>
      ))}
    </ul>
  );
}

/** No key: the free edition this server runs, then what a subscription adds (ADR-0147). */
function Community() {
  return (
    <>
      <section className={cx(sys.card, own.plan)} aria-labelledby="license-status">
        <div className={own.planHead}>
          <h2 id="license-status" className={own.planName}>
            {t("license.summary.none")}
          </h2>
          <span className={cx(sys.tag, sys.ok)}>{t("license.community.tag")}</span>
        </div>
        <Lines
          mark="✓"
          lines={[t("license.community.everything"), t("license.community.unlimited"), t("license.community.help")]}
        />
      </section>
      <div className={sys.pair}>
        <section className={cx(sys.card, own.plan)} aria-labelledby="plan-subscription">
          <h2 id="plan-subscription" className={sys.title}>
            {t("license.plans.subscription")}
          </h2>
          <Lines mark="+" lines={[t("license.plans.tested"), t("license.plans.support")]} />
        </section>
        <section className={cx(sys.card, own.plan)} aria-labelledby="plan-enterprise">
          <h2 id="plan-enterprise" className={sys.title}>
            {tierName("enterprise")}
          </h2>
          <Lines mark="+" lines={[t("license.plans.everything"), t("license.plans.central")]} />
        </section>
      </div>
      <div>
        <a className={buttonClass()} href={ABOUT_SUBSCRIPTIONS} target="_blank" rel="noreferrer">
          {t("license.none.about")}
        </a>
      </div>
    </>
  );
}

/** The few words of a key's state next to its plan. */
function stateWord(state: LicenseState | undefined): string | null {
  switch (state) {
    case "valid":
      return t("license.state.valid");
    case "expires_soon":
      return t("license.state.expiresSoon");
    case "expired":
      return t("license.state.expired");
    case "invalid":
      return t("license.state.invalid");
    default:
      return null;
  }
}

/** A key is installed: its plan and state, what it includes, its facts, and removing it. */
function Subscription({ view, onRemoved }: { view: LicenseView; onRemoved: () => void }) {
  const [summary, tone] = licenseSummary(view);
  const license = view.license;
  const note = coverageNote(view);
  const current = view.state === "valid" || view.state === "expires_soon";
  const word = stateWord(view.state);
  return (
    <>
      <section className={cx(sys.card, own.plan)} aria-labelledby="license-status">
        <div className={own.planHead}>
          <h2 id="license-status" className={own.planName}>
            {license ? tierName(tierOf(license)) : t("license.facts.title")}
          </h2>
          {word && <Label tone={tone}>{word}</Label>}
        </div>
        <p className={own.summary}>{summary}</p>
        {license && (
          <Lines mark="✓" lines={tierIncludes(tierOf(license))} label={t("license.includes.title")} />
        )}
        {license && !current && <p className={sys.lede}>{t("license.includes.lapsed")}</p>}
      </section>
      {note && <Banner tone="neutral">{note}</Banner>}
      {license && (
        <section className={cx(sys.card, sys.rows)} aria-labelledby="license-facts">
          <div className={sys.head}>
            <h2 id="license-facts" className={sys.title}>
              {t("license.facts.title")}
            </h2>
          </div>
          <Fact label={t("license.facts.for")}>{license.customer}</Fact>
          {license.managed_servers != null && (
            <Fact label={t("license.facts.managed")}>
              {t("license.facts.managedValue", { inUse: view.managed_servers_in_use ?? 0, covered: license.managed_servers })}
            </Fact>
          )}
          {addsCentralServers(license) && (
            <Fact label={t("license.facts.allows")}>
              {t("license.facts.allowsValue", { servers: centralServers(license.server_instances) })}
            </Fact>
          )}
          <Fact label={t("license.facts.validUntil")}>{formatDay(license.expires)}</Fact>
          <Fact label={t("license.facts.support")}>
            <Support contact={license.support} />
          </Fact>
          <Fact label={t("license.facts.installed")}>
            {view.installed_by
              ? t("license.facts.installedBy", {
                  when: view.installed_at ? formatDateTime(view.installed_at) : missingText("unknown"),
                  name: view.installed_by,
                })
              : view.installed_at
                ? formatDateTime(view.installed_at)
                : missingText("unknown")}
          </Fact>
          <Fact label={t("license.facts.issued")}>{formatDay(license.issued)}</Fact>
          <Fact label={t("license.facts.id")} mono>
            {license.id}
          </Fact>
        </section>
      )}
      <div>
        <InlineConfirm
          trigger={t("license.remove.trigger")}
          title={t("license.remove.title")}
          consequence={t("license.remove.consequence")}
          confirmLabel={t("license.remove.confirm")}
          onConfirm={async () => {
            await api.removeLicense();
            onRemoved();
          }}
          describeError={describeError}
        />
      </div>
    </>
  );
}

/** One fact of the key: its name at the left, its value at the right. */
function Fact({ label, mono, children }: { label: string; mono?: boolean; children: ReactNode }) {
  return (
    <div className={sys.row}>
      <div className={cx(sys.rowText, sys.rowLabel)}>{label}</div>
      <div className={cx(own.value, mono && own.mono)}>{children}</div>
    </div>
  );
}

/** Where to ask for support, as a link only when it is an email or `https://` address. */
function Support({ contact }: { contact?: string | null }) {
  if (!contact) return <span className={sys.dim}>{missingText("notSet")}</span>;
  const href = supportHref(contact);
  return href ? <a href={href}>{contact}</a> : <>{contact}</>;
}

/** The central servers added with `install-server.sh --join`, and freeing a place. */
function AddedServers({ view, onRemoved }: { view: LicenseView; onRemoved: () => void }) {
  const added: AddedServer[] = view.added ?? [];
  const allowed = view.license?.server_instances;
  return (
    <section className={sys.card} aria-labelledby="license-added">
      <div className={sys.head}>
        <h2 id="license-added" className={sys.title}>
          {t("license.added.title")}
        </h2>
        <span className={sys.dim}>
          {allowed
            ? t("license.added.countOf", { count: added.length + 1, allowed })
            : t("license.added.count", { count: added.length + 1 })}
        </span>
      </div>
      <ul className={own.added}>
        {added.map((server) => (
          <li key={server.name} className={sys.item}>
            <span className={sys.itemName}>{server.name}</span>
            <Label tone={server.running ? "ok" : "neutral"} small>
              {server.running ? t("license.added.running") : t("license.added.notRunning")}
            </Label>
            <span className={sys.dim}>{t("license.added.when", { when: formatDateTime(server.admitted_at) })}</span>
            <InlineConfirm
              layout="row"
              trigger={t("license.added.removeTrigger")}
              triggerName={t("license.added.removeName", { name: server.name })}
              title={t("license.added.removeTitle", { name: server.name })}
              consequence={t("license.added.removeConsequence")}
              confirmLabel={t("license.added.removeName", { name: server.name })}
              onConfirm={async () => {
                await api.removeAddedServer(server.name);
                onRemoved();
              }}
              describeError={describeError}
            />
          </li>
        ))}
      </ul>
    </section>
  );
}

/** The form page to install or replace a key: a file dropped or chosen, or the key pasted. */
function InstallForm({
  replacing,
  onClose,
  onInstalled,
}: {
  replacing: boolean;
  onClose: () => void;
  onInstalled: () => void;
}) {
  const [text, setText] = useState("");
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [over, setOver] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);

  async function read(file: File | undefined) {
    if (file) setText(await file.text());
  }

  function drop(event: DragEvent) {
    event.preventDefault();
    setOver(false);
    void read(event.dataTransfer.files[0]);
  }

  async function install(event: FormEvent) {
    event.preventDefault();
    setSaving(true);
    setFailure(null);
    try {
      await api.installLicense(text);
      setText("");
      onInstalled();
    } catch (e) {
      setFailure(e instanceof ApiError && e.status === 400 ? `${e.message.replace(/\b\d{4}-\d{2}-\d{2}\b/g, formatCivilDate)}.` : describeError(e));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className={sys.page}>
      <button type="button" className={sys.back} onClick={onClose}>
        ← {t("license.title")}
      </button>
      <form className={cx(sys.card, sys.formCard)} onSubmit={(e) => void install(e)} aria-labelledby="license-install">
        <h1 id="license-install" className={sys.formTitle}>
          {replacing ? t("license.install.replaceTitle") : t("license.install.title")}
        </h1>
        <div
          className={cx(sys.drop, over && sys.over)}
          onDragOver={(e) => {
            e.preventDefault();
            setOver(true);
          }}
          onDragLeave={() => setOver(false)}
          onDrop={drop}
        >
          {t("license.install.drop")}
          <Button onClick={() => fileRef.current?.click()}>{t("license.install.choose")}</Button>
          <input
            ref={fileRef}
            type="file"
            hidden
            aria-label={t("license.install.file")}
            accept=".txt,.lic,.license,text/plain"
            onChange={(e) => void read(e.target.files?.[0])}
          />
        </div>
        <p className={sys.or}>{t("license.install.or")}</p>
        <textarea
          className={own.textarea}
          aria-label={t("license.install.key")}
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder="-----BEGIN MONITORFLOW LICENSE-----"
          spellCheck={false}
        />
        {failure && (
          <p className={sys.error} role="alert">
            {failure}
          </p>
        )}
        <div className={sys.formActions}>
          <Button type="submit" variant="k" disabled={saving || !text.trim()}>
            {saving ? t("license.install.checking") : replacing ? t("license.install.replace") : t("license.install.install")}
          </Button>
          <Button onClick={onClose} disabled={saving}>
            {t("license.install.cancel")}
          </Button>
        </div>
      </form>
    </div>
  );
}
