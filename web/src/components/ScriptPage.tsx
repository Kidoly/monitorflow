"use client";

import { useRouter, useSearchParams } from "next/navigation";
import { type FormEvent, useCallback, useEffect, useState } from "react";

import { activeLocale, t } from "@/i18n";
import {
  ApiError,
  type BusinessService,
  type Customer,
  type Me,
  type Role,
  type ScriptDetail,
  type ScriptParameter,
  type ScriptRun,
  type Server,
  type Site,
  type Tag,
  api,
  describeError,
  isAbortError,
} from "@/lib/api";
import { acceptance } from "@/lib/commandKinds";
import { formatDateTime } from "@/lib/format";
import { multiSite, useMe, useMultiCustomer } from "@/lib/me";
import { SCRIPTS_PATH, scriptRunHref } from "@/lib/routes";
import { type TargetKind, envName, scheduledAt, targetOf, valuesOf } from "@/lib/scripts";
import { runsAgent } from "@/lib/serverState";
import { usePolling } from "@/lib/usePolling";
import { UUID } from "@/lib/uuid";
import { Breadcrumb } from "@/components/ui/Breadcrumb";
import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { type Column, DataTable } from "@/components/ui/DataTable";
import { FactsBox } from "@/components/ui/FactsBox";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Page } from "@/components/ui/Page";
import { Banner, LoadingBlock, NotFound, PageHeader } from "@/components/ui/PageState";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { Label } from "@/components/ui/StatusLabel";
import { TableBox } from "@/components/ui/TableBox";

import admin from "./AdminPages.module.css";
import { CampaignServerPicker } from "./CampaignServerPicker";
import { Card, PhoneRows } from "./RemediationUi";
import { RunsTable, ScriptForm } from "./ScriptLibrary";
import styles from "./Scripts.module.css";

const REFRESH_MS = 15_000;

const RANK: Record<Role, number> = { viewer: 0, operator: 1, approver: 2, administrator: 3 };

/**
 * Whether `me` holds `role` or above somewhere a script of `customerId` may
 * run (everywhere for a shared one); a site grant may be on one of its
 * sites. UX only: the API checks each server's site when the run is asked.
 */
export function mayRun(me: Me | null, role: Role, customerId: string | null): boolean {
  return (
    me?.roles.some(
      (grant) =>
        RANK[grant.role] >= RANK[role] &&
        (customerId === null || grant.site_id !== null || !grant.customer_id || grant.customer_id === customerId),
    ) ?? false
  );
}

/** `/remediation/scripts/view/?id=…` (ADR-0020 routing). */
export function ScriptView() {
  const id = useSearchParams().get("id");
  return <ScriptPage key={id} id={id} />;
}

export function ScriptPage({ id }: { id: string | null }) {
  const valid = id !== null && UUID.test(id);
  const router = useRouter();
  const me = useMe();
  /** Undefined until loaded, null when not found. */
  const [detail, setDetail] = useState<ScriptDetail | null | undefined>(undefined);
  const [runs, setRuns] = useState<ScriptRun[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<"run" | "edit" | null>(null);
  const [customers, setCustomers] = useState<Customer[]>([]);
  const load = useCallback(
    async (signal?: AbortSignal) => {
      try {
        const [script, list] = await Promise.all([
          api.script(id ?? "", signal),
          api.scriptRuns({ script_id: id ?? "", limit: 50 }, signal),
        ]);
        setDetail(script);
        setRuns(list.runs);
        setError(null);
      } catch (e) {
        if (isAbortError(e)) return;
        if (e instanceof ApiError && e.status === 404) setDetail(null);
        else setError(describeError(e));
      }
    },
    [id],
  );
  usePolling(load, REFRESH_MS, valid);
  useEffect(() => {
    if (detail) document.title = `${detail.script.name} · MonitorFlow`;
  }, [detail]);
  useEffect(() => {
    if (mode === "edit" && customers.length === 0) void api.customers().then((l) => setCustomers(l.customers), () => {});
  }, [mode, customers.length]);

  if (!valid || detail === null) {
    return (
      <NotFound title={t("scripts.notFound")} actions={<ButtonLink href={SCRIPTS_PATH}>{t("scripts.back")}</ButtonLink>}>
        {t("scripts.notFoundText")}
      </NotFound>
    );
  }
  if (!detail) return error ? <Banner tone="bad">{error}</Banner> : <LoadingBlock label={t("scripts.loading")} />;
  const { script } = detail;
  const deleted = script.deleted_at !== null;
  const facts = [
    { label: t("scripts.fact.interpreter"), value: t(`scripts.interpreter.${script.interpreter}`) },
    { label: t("scripts.fact.runRole"), value: t(`common.role.${script.run_role}`) },
    { label: t("scripts.fact.timeout"), value: t("scripts.seconds", { count: script.timeout_s }) },
    { label: t("scripts.fact.ai"), value: script.ai_allowed ? t("scripts.fact.aiYes") : t("scripts.fact.aiNo") },
    { label: t("scripts.fact.version"), value: t("scripts.versionNumber", { version: script.version }) },
    {
      label: t("scripts.fact.parameters"),
      value: script.parameters.length
        ? script.parameters.map((p) => `${p.name} (${envName(p.name)})`).join(", ")
        : t("scripts.fact.noParameters"),
    },
    { label: t("scripts.fact.updated"), value: formatDateTime(script.updated_at) },
  ];
  const versionColumns: Column<ScriptDetail["versions"][number]>[] = [
    { key: "version", header: t("scripts.column.version"), cell: (v) => t("scripts.versionNumber", { version: v.version }) },
    { key: "note", header: t("scripts.versions.note"), cell: (v) => v.note || t("scripts.versions.noNote"), className: admin.wrap },
    { key: "by", header: t("scripts.versions.by"), cell: (v) => v.created_by_name ?? t("scripts.runs.deletedUser") },
    { key: "at", header: t("scripts.versions.at"), cell: (v) => formatDateTime(v.created_at) },
  ];

  return (
    <Page>
      <Breadcrumb parents={[{ label: t("scripts.title"), href: SCRIPTS_PATH }]} />
      <PageHeader
        detail
        title={script.name}
        status={deleted ? <Label tone="neutral">{t("scripts.deleted")}</Label> : undefined}
        reason={script.description || undefined}
        actions={
          !deleted && (
            <>
              {mayRun(me, script.run_role, script.customer_id) && (
                <Button variant="k" onClick={() => setMode(mode === "run" ? null : "run")} aria-expanded={mode === "run"}>
                  {t("scripts.run.open")}
                </Button>
              )}
              {script.can_manage && (
                <Button onClick={() => setMode(mode === "edit" ? null : "edit")} aria-expanded={mode === "edit"}>
                  {t("scripts.edit")}
                </Button>
              )}
              {script.can_manage && (
                <InlineConfirm
                  trigger={t("scripts.delete")}
                  title={t("scripts.deleteTitle", { name: script.name })}
                  consequence={t("scripts.deleteConsequence")}
                  confirmLabel={t("scripts.deleteConfirm", { name: script.name })}
                  describeError={describeError}
                  onConfirm={async () => {
                    await api.deleteScript(script.id);
                    router.push(SCRIPTS_PATH);
                  }}
                />
              )}
            </>
          )
        }
      />
      {error && <Banner tone="bad">{error}</Banner>}
      {mode === "run" && (
        <RunForm
          script={detail}
          onStarted={(runId) => {
            setMode(null);
            router.push(scriptRunHref(runId));
          }}
          onCancel={() => setMode(null)}
        />
      )}
      {mode === "edit" && (
        <Card title={t("scripts.form.changeTitle", { name: script.name })}>
          <ScriptForm
            detail={detail}
            customers={customers}
            defaultCustomer={script.customer_id ?? ""}
            onSaved={(saved) => {
              setDetail(saved);
              setMode(null);
            }}
            onCancel={() => setMode(null)}
          />
        </Card>
      )}
      <FactsBox facts={facts} />
      <Card title={t("scripts.bodyTitle")} meta={t(`scripts.interpreter.${script.interpreter}`)}>
        <pre className={styles.pre}>{detail.body}</pre>
      </Card>
      <RunsTable title={t("scripts.runs.title")} runs={runs} empty={t("scripts.runs.none")} />
      <TableBox title={t("scripts.versions.title")} meta={detail.versions.length}>
        <PhoneRows>
          <DataTable
            bare
            label={t("scripts.versions.title")}
            columns={versionColumns}
            rows={detail.versions}
            rowKey={(v) => String(v.version)}
            detailInset
            rowDetail={(v) =>
              v.version !== script.version ? (
                <details>
                  <summary>{t("scripts.versions.show", { version: v.version })}</summary>
                  <pre className={styles.pre}>{v.body}</pre>
                </details>
              ) : null
            }
          />
        </PhoneRows>
      </TableBox>
    </Page>
  );
}

/** One input per parameter, by its type. */
function ValueField({ parameter, value, onChange }: { parameter: ScriptParameter; value: string; onChange: (v: string) => void }) {
  const label = parameter.label || parameter.name;
  const placeholder = parameter.default ?? undefined;
  const control =
    parameter.type === "choice" || parameter.type === "boolean" ? (
      <select className={fieldClass} value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="">{parameter.default ? t("scripts.run.default", { value: parameter.default }) : t("scripts.run.choose")}</option>
        {(parameter.type === "boolean" ? ["true", "false"] : parameter.choices).map((c) => (
          <option key={c} value={c}>
            {parameter.type === "boolean" ? t(c === "true" ? "scripts.run.yes" : "scripts.run.no") : c}
          </option>
        ))}
      </select>
    ) : (
      <input
        className={fieldClass}
        inputMode={parameter.type === "integer" ? "numeric" : undefined}
        value={value}
        placeholder={placeholder}
        onChange={(e) => onChange(e.target.value)}
      />
    );
  return (
    <label className={admin.field}>
      {parameter.required && parameter.default === null ? t("scripts.run.requiredLabel", { label }) : label}
      {control}
      <span className={admin.fieldNote}>{envName(parameter.name)}</span>
    </label>
  );
}

interface Places {
  servers: Server[];
  sites: Site[];
  services: BusinessService[];
  tags: Tag[];
}

/** Servers named in a warning; the rest are counted. */
const NAMED = 5;

/** The first names, then how many more. */
function namesOf(servers: Server[]): string[] {
  const names = servers.slice(0, NAMED).map((s) => s.hostname);
  return servers.length > NAMED ? [...names, t("scripts.run.more", { count: servers.length - NAMED })] : names;
}

/** Whether its agent said it does not run library scripts: off there, or too old to know them. */
function refusesScripts(server: Server): boolean {
  const said = acceptance(server.command_kinds?.run_script);
  return said === "off" || said === "unsupported";
}

/** Run now or at a time, on servers, a site, a business service or the servers with a tag. */
function RunForm({ script, onStarted, onCancel }: { script: ScriptDetail; onStarted: (runId: string) => void; onCancel: () => void }) {
  const me = useMe();
  const multiCustomer = useMultiCustomer();
  const [places, setPlaces] = useState<Places | null>(null);
  const [kind, setKind] = useState<TargetKind>("servers");
  const [servers, setServers] = useState<string[]>([]);
  const [site, setSite] = useState("");
  const [service, setService] = useState("");
  const [tag, setTag] = useState("");
  const [tagCustomer, setTagCustomer] = useState("");
  const [values, setValues] = useState<Record<string, string>>({});
  const [version, setVersion] = useState(String(script.script.version));
  const [when, setWhen] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const owner = script.script.customer_id;
  const windows = script.script.interpreter === "powershell";
  useEffect(() => {
    const controller = new AbortController();
    Promise.all([
      api.servers(controller.signal),
      api.sites(controller.signal),
      api.businessServices(controller.signal).catch(() => ({ services: [] })),
      api.tags(controller.signal).catch(() => ({ tags: [] })),
    ])
      .then(([s, si, bs, tg]) => setPlaces({ servers: s.servers, sites: si.sites, services: bs.services, tags: tg.tags }))
      .catch((e) => !isAbortError(e) && setPlaces({ servers: [], sites: [], services: [], tags: [] }));
    return () => controller.abort();
  }, []);
  const fits = (s: Server) => (windows ? s.os_family === "windows" : s.os_family !== "windows");
  const ofOwner = (customerId: string) => !owner || owner === customerId;
  const serverChoices = (places?.servers ?? []).filter((s) => runsAgent(s) && fits(s) && ofOwner(s.customer_id) && s.revoked_at === null);
  const tagChoices = (places?.tags ?? []).filter((g) => g.customer_id === null || ofOwner(g.customer_id));
  // A global tag runs on one customer's servers: the script's, the only one, or the one chosen.
  const global = tagChoices.find((g) => g.id === tag)?.customer_id === null;
  const tagCustomers = [...new Map((places?.sites ?? []).filter((s) => ofOwner(s.customer_id)).map((s) => [s.customer_id, s.customer_name]))];
  const runCustomer = !global ? "" : (owner ?? (tagCustomers.length === 1 ? tagCustomers[0]![0] : tagCustomer));
  const selectedVersion = script.versions.find((v) => String(v.version) === version) ?? script.versions[0];
  const parameters = selectedVersion?.parameters ?? script.script.parameters;

  // Known before the run: each would come back as skipped.
  const members = new Set(places?.services.find((s) => s.id === service)?.members.map((m) => m.server_id));
  const refusing = serverChoices.filter(
    (s) =>
      refusesScripts(s) &&
      ((kind === "site" && s.site_id === site) ||
        (kind === "business_service" && members.has(s.id)) ||
        (kind === "tag" && (s.tags ?? []).some((g) => g.id === tag) && (!runCustomer || s.customer_id === runCustomer))),
  );

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    const target = targetOf(kind, { servers, site, service, tag, tagCustomer: runCustomer });
    if (typeof target === "string") return setError(target);
    if (kind === "tag" && global && !runCustomer) return setError(t("scripts.run.noTagCustomer"));
    const given = valuesOf(parameters, values);
    if (typeof given === "string") return setError(given);
    setBusy(true);
    setError(null);
    try {
      const run = await api.runScript(script.script.id, {
        target,
        parameters: given,
        version: Number(version),
        scheduled_at: scheduledAt(when),
      });
      onStarted(run.run.id);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card title={t("scripts.run.title", { name: script.script.name })}>
      {!places ? (
        <p className={styles.muted}>{t("scripts.loading")}</p>
      ) : (
        <form className={styles.form} onSubmit={submit}>
          <SegmentedControl
            className={styles.segmented}
            label={t("scripts.run.on")}
            options={[
              { value: "servers", label: t("scripts.run.onServers") },
              { value: "site", label: t("scripts.run.onSite") },
              { value: "business_service", label: t("scripts.run.onService") },
              ...(tagChoices.length > 0 ? [{ value: "tag", label: t("scripts.run.onTag") }] : []),
            ]}
            value={kind}
            onChange={(v) => setKind(v as TargetKind)}
          />
          {kind === "servers" && (
            <fieldset className={admin.fieldset}>
              <legend className={admin.legend}>{t("scripts.run.servers")}</legend>
              {serverChoices.length === 0 ? (
                <p className={admin.fieldNote}>{windows ? t("scripts.run.noWindows") : t("scripts.run.noLinux")}</p>
              ) : (
                <CampaignServerPicker
                  servers={serverChoices}
                  siteId=""
                  selected={servers}
                  onChange={setServers}
                  unavailable={(s) => (refusesScripts(s) ? t("scripts.run.refuses") : null)}
                  showSite={multiCustomer || multiSite(me)}
                />
              )}
            </fieldset>
          )}
          {kind === "site" && (
            <label className={admin.field}>
              {t("scripts.run.site")}
              <select className={fieldClass} value={site} onChange={(e) => setSite(e.target.value)}>
                <option value="">{t("scripts.run.choose")}</option>
                {places.sites
                  .filter((s) => ofOwner(s.customer_id))
                  .map((s) => (
                    <option key={s.id} value={s.id}>
                      {multiCustomer ? `${s.customer_name} · ${s.name}` : s.name}
                    </option>
                  ))}
              </select>
              <span className={admin.fieldNote}>{t("scripts.run.agentsOnly")}</span>
            </label>
          )}
          {kind === "business_service" && (
            <label className={admin.field}>
              {t("scripts.run.service")}
              <select className={fieldClass} value={service} onChange={(e) => setService(e.target.value)}>
                <option value="">{t("scripts.run.choose")}</option>
                {places.services
                  .filter((s) => ofOwner(s.customer_id))
                  .map((s) => (
                    <option key={s.id} value={s.id}>
                      {s.name}
                    </option>
                  ))}
              </select>
              <span className={admin.fieldNote}>{t("scripts.run.agentsOnly")}</span>
            </label>
          )}
          {refusing.length > 0 && (
            <Banner tone="warn">
              {t("scripts.run.refusing", {
                count: refusing.length,
                names: new Intl.ListFormat(activeLocale(), { type: "conjunction" }).format(namesOf(refusing)),
              })}
            </Banner>
          )}
          {kind === "tag" && (
            <>
              <label className={admin.field}>
                {t("scripts.run.tag")}
                <select className={fieldClass} value={tag} onChange={(e) => setTag(e.target.value)}>
                  <option value="">{t("scripts.run.choose")}</option>
                  {tagChoices.map((g) => (
                    <option key={g.id} value={g.id}>
                      {multiCustomer ? `${g.customer_name ?? t("tags.global")} · ${g.name}` : g.name}
                    </option>
                  ))}
                </select>
                <span className={admin.fieldNote}>{t("scripts.run.tagNote")} {t("scripts.run.agentsOnly")}</span>
              </label>
              {global && !owner && tagCustomers.length > 1 && (
                <label className={admin.field}>
                  {t("scripts.run.tagCustomer")}
                  <select className={fieldClass} value={tagCustomer} onChange={(e) => setTagCustomer(e.target.value)}>
                    <option value="">{t("scripts.run.choose")}</option>
                    {tagCustomers.map(([id, name]) => (
                      <option key={id} value={id}>
                        {name}
                      </option>
                    ))}
                  </select>
                </label>
              )}
            </>
          )}
          {parameters.length > 0 && (
            <div className={styles.row}>
              {parameters.map((p) => (
                <ValueField key={p.name} parameter={p} value={values[p.name] ?? ""} onChange={(v) => setValues({ ...values, [p.name]: v })} />
              ))}
            </div>
          )}
          <div className={styles.row}>
            <label className={admin.field}>
              {t("scripts.run.version")}
              <select className={fieldClass} value={version} onChange={(e) => setVersion(e.target.value)}>
                {script.versions.map((v) => (
                  <option key={v.version} value={v.version}>
                    {v.version === script.script.version ? t("scripts.run.current", { version: v.version }) : t("scripts.versionNumber", { version: v.version })}
                  </option>
                ))}
              </select>
            </label>
            <label className={admin.field}>
              {t("scripts.run.when")}
              <input className={fieldClass} type="datetime-local" value={when} onChange={(e) => setWhen(e.target.value)} />
            </label>
          </div>
          <p className={admin.fieldNote}>{me ? t("scripts.run.approvalNote") : null}</p>
          <div className={admin.formFoot}>
            <Button type="submit" variant="k" disabled={busy}>
              {busy ? t("scripts.run.starting") : when ? t("scripts.run.schedule") : t("scripts.run.now")}
            </Button>
            <Button variant="ghost" onClick={onCancel} disabled={busy}>
              {t("scripts.form.cancel")}
            </Button>
            {error && (
              <p className={admin.formError} role="alert">
                {error}
              </p>
            )}
          </div>
        </form>
      )}
    </Card>
  );
}
