"use client";

import { useRouter, useSearchParams } from "next/navigation";
import { type FormEvent, type ReactNode, useEffect, useState } from "react";

import { t } from "@/i18n";
import {
  type NetworkScan,
  type NetworkScanRequest,
  type ScanEvery,
  type Site,
  type SnmpCredentialsRequest,
  api,
  describeError,
} from "@/lib/api";
import { MAX_ADDRESSES } from "@/lib/addresses";
import { placeLabel } from "@/lib/customers";
import { DEFAULT_PORTS, splitTargets, validTarget } from "@/lib/discovery";
import { modifiesSite, multiCustomer, multiSite, useMe } from "@/lib/me";
import { DISCOVERY_PATH, discoveryHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { Breadcrumb } from "@/components/ui/Breadcrumb";
import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { Page } from "@/components/ui/Page";
import { LoadingBlock, NotFound, PageHeader } from "@/components/ui/PageState";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { Switch } from "@/components/ui/Switch";

import admin from "./AdminPages.module.css";
import { ProbeSelect } from "./AddDevice";
import { LoadState } from "./LoadState";
import styles from "./NetworkScanForm.module.css";
import {
  NetworkSuggestions,
  TooManyAddresses,
  checkAddresses,
  countWords,
  durationWords,
  useScanPreview,
  useScanRoom,
  useSiteNetworks,
} from "./ScanAddresses";
import { ScanPorts, addPorts } from "./ScanPorts";
import { NEW_CREDENTIALS, SnmpFields, snmpProblem, snmpRequest } from "./SnmpCredentials";

/** The sites the user may scan, read once. */
export function useScannableSites(): Site[] | null {
  const me = useMe();
  const [sites, setSites] = useState<Site[] | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    api
      .sites(controller.signal)
      .then(({ sites }) => setSites(sites.filter((site) => modifiesSite(me, site.customer_id, site.id))))
      .catch(() => {
        if (!controller.signal.aborted) setSites([]);
      });
    return () => controller.abort();
  }, [me]);
  return sites;
}

const EVERY = ["", "hour", "day", "week"] as const;

/** One numbered step of the form. */
function Step({ n, title, children }: { n: number; title: string; children: ReactNode }) {
  const id = `scan-step-${n}`;
  return (
    <section className={admin.panel} aria-labelledby={id}>
      <h2 id={id} className={styles.stepTitle}>
        <span className={styles.stepNumber} aria-hidden="true">
          {n}
        </span>
        {title}
      </h2>
      {children}
    </section>
  );
}

/**
 * A new scan, or the change of `scan`, in three steps (where to look, what
 * to try, afterwards) beside what will happen. The button stays off, with
 * its reason, until the scan can be sent.
 */
export function ScanForm({ scan, sites }: { scan?: NetworkScan; sites: Site[] }) {
  const me = useMe();
  const scope = useScope();
  const router = useRouter();
  const [siteId, setSiteId] = useState(scan?.site_id ?? scope.siteId ?? sites[0]?.id ?? "");
  const [name, setName] = useState(scan?.name ?? "");
  const [targets, setTargets] = useState(scan?.targets.join("\n") ?? "");
  const [ports, setPorts] = useState<number[]>(scan?.ports ?? DEFAULT_PORTS);
  const [portDraft, setPortDraft] = useState("");
  const [probe, setProbe] = useState(scan ? (scan.probe_relay_id ?? "central") : "");
  const [every, setEvery] = useState<ScanEvery | "">(scan?.every ?? "");
  const [notify, setNotify] = useState(scan?.notify ?? false);
  const [snmp, setSnmp] = useState(false);
  const [removeSnmp, setRemoveSnmp] = useState(false);
  const [credentials, setCredentials] = useState<SnmpCredentialsRequest>(NEW_CREDENTIALS);
  const [split, setSplit] = useState(false);
  // The parts of a split already created, so a retry after a failure skips them.
  const [created, setCreated] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const entries = splitTargets(targets);
  const bad = entries.find((entry) => !validTarget(entry));
  // Only a new scan splits: changing one into several is another thing.
  const room = useScanRoom(siteId, !scan);
  const networks = useSiteNetworks(siteId);
  const check = bad || entries.length === 0 ? null : checkAddresses(entries, room);
  const plan = split ? (check?.plan ?? null) : null;
  // A port still being typed counts, as the field adds it when left.
  const typed = addPorts(ports, portDraft);
  const portList = "ports" in typed ? typed.ports : null;
  const ownSnmp = snmp || (scan?.snmp !== null && scan?.snmp !== undefined && !removeSnmp);
  // How long it takes, once the addresses and ports would be taken: the server knows the pace.
  const preview = useScanPreview(
    siteId && check && check.count !== null && !check.tooMany && !check.problem && portList
      ? { site_id: siteId, targets: entries, ports: portList, snmp: ownSnmp }
      : null,
  );
  // Notifications compare a run with the one before: only a scan that runs again has one.
  // A scan saved with them before keeps the switch, to turn them off.
  const notifyAllowed = every !== "" || (scan?.notify === true && scan.every === null);
  const reason = !siteId
    ? t("discovery.why.site")
    : name.trim() === ""
      ? t("discovery.why.name")
      : entries.length === 0
        ? t("discovery.why.targets")
        : bad || check?.problem
          ? t("discovery.why.fixTargets")
          : check?.tooMany && !plan
            ? t("discovery.why.tooMany")
            : portList === null
            ? t("discovery.why.fixPorts")
            : snmp
              ? snmpProblem(credentials, false)
              : null;

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (reason) return;
    const body: NetworkScanRequest = {
      name: name.trim(),
      targets: entries,
      ports: portList ?? [],
      every: every || null,
      notify: notify && notifyAllowed,
      ...(probe && { probe }),
      ...(snmp && { snmp: snmpRequest(credentials) }),
      ...(removeSnmp && { remove_snmp: true }),
    };
    setBusy(true);
    setError(null);
    if (plan) {
      const done = [...created];
      try {
        for (const [i, part] of plan.entries()) {
          if (done.includes(part.join(","))) continue;
          const partName = t("discovery.split.name", {
            name: body.name.slice(0, 110),
            n: String(i + 1),
            total: String(plan.length),
          });
          await api.createNetworkScan({ ...body, site_id: siteId, name: partName, targets: part });
          done.push(part.join(","));
        }
        router.push(scopedHref(DISCOVERY_PATH, scope));
      } catch (e) {
        setCreated(done);
        setError(t("discovery.split.failed", { done: done.length, total: plan.length, error: describeError(e) }));
        setBusy(false);
      }
      return;
    }
    try {
      const saved = scan
        ? await api.updateNetworkScan(scan.id, body)
        : await api.createNetworkScan({ ...body, site_id: siteId });
      router.push(scopedHref(discoveryHref(saved.id), scope));
    } catch (e) {
      setError(t("discovery.form.failed", { error: describeError(e) }));
      setBusy(false);
    }
  }

  return (
    <form
      className={styles.layout}
      onSubmit={(e) => void submit(e)}
      aria-label={scan ? t("discovery.form.editTitle", { name: scan.name }) : t("discovery.form.newTitle")}
      noValidate
    >
      <div className={styles.steps}>
        <Step n={1} title={t("discovery.step.where")}>
          <label className={admin.field}>
            {t("discovery.form.name")}
            <input
              className={fieldClass}
              value={name}
              placeholder={t("discovery.form.namePlaceholder")}
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          <label className={admin.field}>
            {t("discovery.form.targets")}
            <textarea
              className={`${fieldClass} ${styles.addresses}`}
              rows={Math.min(Math.max(targets.split("\n").length, 2), 16)}
              value={targets}
              placeholder={t("discovery.form.targetsPlaceholder")}
              spellCheck={false}
              onChange={(e) => setTargets(e.target.value)}
              aria-invalid={bad ? true : undefined}
            />
            {bad || check?.problem ? (
              <span role="alert" className={admin.formError}>
                {bad ? t("discovery.error.target", { entry: bad }) : check?.problem}
              </span>
            ) : (
              !check?.tooMany && <span className={admin.fieldNote}>{t("discovery.form.targetsHint")}</span>
            )}
          </label>
          {entries.length === 0 && <NetworkSuggestions networks={networks} onPick={setTargets} />}
          {check && (
            <TooManyAddresses
              entries={entries}
              check={check}
              networks={networks}
              split={split}
              onSplit={setSplit}
              onReplace={(entry, by) => {
                setTargets(entries.map((e) => (e === entry ? by : e)).join("\n"));
                setSplit(false);
              }}
            />
          )}
          <div className={admin.formGrid}>
            {!scan && multiSite(me) && (
              <label className={admin.field}>
                {t("discovery.form.site")}
                <select
                  className={fieldClass}
                  value={siteId}
                  onChange={(e) => {
                    setSiteId(e.target.value);
                    setProbe("");
                  }}
                >
                  {sites.map((site) => (
                    <option key={site.id} value={site.id}>
                      {placeLabel(site.customer_name, site.name, multiCustomer(me))}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {siteId && (
              <ProbeSelect key={siteId} siteId={siteId} value={probe} onChange={setProbe} label={t("discovery.form.from")} />
            )}
          </div>
        </Step>
        <Step n={2} title={t("discovery.step.what")}>
          <ScanPorts ports={ports} onChange={setPorts} draft={portDraft} onDraft={setPortDraft} />
          <div className={styles.divider}>
            <Switch checked={snmp} onChange={setSnmp} label={t("discovery.form.snmp")} note={t("discovery.form.snmpHint")} />
            {snmp && (
              <fieldset className={admin.panel} aria-label={t("discovery.form.snmp")}>
                <SnmpFields value={credentials} onChange={setCredentials} />
              </fieldset>
            )}
            {scan?.snmp && !snmp && (
              <Switch checked={removeSnmp} onChange={setRemoveSnmp} label={t("discovery.form.removeSnmp")} />
            )}
          </div>
        </Step>
        <Step n={3} title={t("discovery.step.then")}>
          <div className={admin.field}>
            <span id="scan-every">{t("discovery.form.every")}</span>
            <SegmentedControl
              labelledBy="scan-every"
              value={every}
              onChange={setEvery}
              options={EVERY.map((value) => ({
                value,
                label: value ? t(`discovery.every.${value}`) : scan ? t("discovery.every.none") : t("discovery.form.once"),
              }))}
            />
          </div>
          <Switch
            checked={notify && notifyAllowed}
            onChange={setNotify}
            disabled={!notifyAllowed}
            label={t("discovery.form.notify")}
            note={notifyAllowed ? undefined : t("discovery.form.notifyRepeats")}
          />
        </Step>
      </div>
      <aside className={`${admin.panel} ${styles.summary}`} aria-labelledby="scan-summary">
        <h2 id="scan-summary" className={styles.summaryTitle}>
          {t("discovery.summary.title")}
        </h2>
        <dl className={styles.facts}>
          <div>
            <dt>{t("discovery.summary.addresses")}</dt>
            <dd className={bad || check?.problem || (check?.tooMany && !plan) ? styles.bad : undefined}>
              {entries.length === 0
                ? t("discovery.summary.noAddresses")
                : !check || check.count === null
                  ? entries.join(", ")
                  : plan
                    ? t("discovery.summary.inScans", { count: countWords(check.count), scans: plan.length })
                    : check.tooMany
                      ? t("discovery.summary.tooMany", { count: countWords(check.count), max: MAX_ADDRESSES })
                      : t("discovery.summary.count", { count: countWords(check.count) })}
            </dd>
          </div>
          <div>
            <dt>{t("discovery.summary.ports")}</dt>
            <dd>
              {portList === null
                ? t("discovery.summary.badPorts")
                : portList.length === 0
                  ? t("discovery.summary.noPorts")
                  : t("discovery.summary.portCount", { count: portList.length })}
            </dd>
          </div>
          {preview && preview.seconds !== null && (
            <div>
              <dt>{t("discovery.summary.estimate")}</dt>
              <dd>
                {t("discovery.summary.estimateText", {
                  addresses: preview.addresses,
                  per: preview.tries_per_address,
                  tries: preview.tries,
                  duration: durationWords(preview.seconds),
                })}
              </dd>
            </div>
          )}
          <div>
            <dt>{t("discovery.summary.pace")}</dt>
            <dd>{t("discovery.summary.paceText")}</dd>
          </div>
          <div>
            <dt>{t("discovery.summary.after")}</dt>
            <dd>{t("discovery.summary.afterText")}</dd>
          </div>
        </dl>
        <div className={styles.actions}>
          <Button variant="k" type="submit" disabled={busy || reason !== null} aria-describedby={reason ? "scan-reason" : undefined}>
            {busy
              ? t("discovery.form.saving")
              : scan
                ? t("discovery.form.save")
                : plan
                  ? t("discovery.split.create", { count: plan.length })
                  : t("discovery.form.create")}
          </Button>
          {reason && (
            <p id="scan-reason" className={styles.reason}>
              {reason}
            </p>
          )}
          {error && (
            <p className={admin.formError} role="alert">
              {error}
            </p>
          )}
          <ButtonLink variant="ghost" href={scopedHref(scan ? discoveryHref(scan.id) : DISCOVERY_PATH, scope)}>
            {t("discovery.form.cancel")}
          </ButtonLink>
        </div>
      </aside>
    </form>
  );
}

/** Fleet › Network scans › New network scan (ADR-0154). */
export function NewNetworkScanPage() {
  const scope = useScope();
  const sites = useScannableSites();
  return (
    <Page>
      <Breadcrumb parents={[{ label: t("discovery.title"), href: scopedHref(DISCOVERY_PATH, scope) }]} />
      <PageHeader detail title={t("discovery.form.newTitle")} sub={t("discovery.form.intro")} />
      {!sites ? (
        <LoadingBlock />
      ) : sites.length === 0 ? (
        <p className={admin.sectionNote}>{t("discovery.form.noSite")}</p>
      ) : (
        <ScanForm sites={sites} />
      )}
    </Page>
  );
}

/** Fleet › Network scans › a scan › Change (ADR-0154). */
export function EditNetworkScanPage() {
  const id = useSearchParams().get("id") ?? "";
  const scope = useScope();
  const sites = useScannableSites();
  const [scan, setScan] = useState<NetworkScan | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [attempt, setAttempt] = useState(0);
  // Read once: a form that reloads under the person typing would lose their changes.
  useEffect(() => {
    if (!id) return;
    const controller = new AbortController();
    api.networkScan(id, controller.signal).then(setScan, (e: unknown) => {
      if (!controller.signal.aborted) setError(e);
    });
    return () => controller.abort();
  }, [id, attempt]);
  if (!scan) {
    if (error && describeError(error).toLowerCase().includes("not found")) {
      return (
        <Page>
          <NotFound title={t("discovery.view.notFound")} />
        </Page>
      );
    }
    return (
      <Page>
        <LoadState
          what={t("discovery.title")}
          error={error}
          onRetry={() => {
            setError(null);
            setAttempt((n) => n + 1);
          }}
        />
      </Page>
    );
  }
  const allowed = sites?.some((s) => s.id === scan.site_id);
  return (
    <Page>
      <Breadcrumb
        parents={[
          { label: t("discovery.title"), href: scopedHref(DISCOVERY_PATH, scope) },
          { label: scan.name, href: scopedHref(discoveryHref(scan.id), scope) },
        ]}
      />
      <PageHeader detail title={t("discovery.form.editTitle", { name: scan.name })} />
      {!sites ? (
        <LoadingBlock />
      ) : allowed ? (
        <ScanForm scan={scan} sites={sites} />
      ) : (
        <p className={admin.sectionNote}>{t("discovery.form.noSite")}</p>
      )}
    </Page>
  );
}
