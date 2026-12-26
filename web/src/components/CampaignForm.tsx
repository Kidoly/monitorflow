"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { type FormEvent, type ReactNode, useEffect, useState } from "react";

import { t } from "@/i18n";
import {
  ApiError,
  type CampaignDetail,
  type CampaignRequest,
  type CampaignSoftware,
  type CampaignWindow,
  type Customer,
  type Me,
  type NextWindow,
  type Server,
  type ServerUpgrade,
  type Site,
  type SoftwareEntry,
  type UpdateSpec,
  api,
  describeError,
  isAbortError,
} from "@/lib/api";
import {
  type CampaignDraft,
  type WaveDraft,
  MANAGER_NAMES,
  THIRD_PARTY_MANAGERS,
  WINDOWS_CLASSIFICATIONS,
  campaignTargets,
  classificationName,
  copyName,
  describeUpdate,
  draftFromCampaign,
  editMode,
  includesApps,
  includesOs,
  managerFits,
  emptyDraft,
  newWindow,
  planWaves,
  requestFromCampaign,
  toRequest,
  updateSources,
  validateCampaign,
  MAJOR_UPGRADES,
  MAX_PARALLEL,
  majorConfirmText,
  nextWindowText,
  releaseLabel,
  runsRelease,
  shortWindow,
  softwareFamilies,
  splitNames,
} from "@/lib/campaigns";
import { formatDuration, formatOs } from "@/lib/format";
import { shortTime } from "@/lib/mirrors";
import { administersCustomer, multiCustomer, multiSite, useMe } from "@/lib/me";
import { CAMPAIGNS_PATH, SOFTWARE_CATALOG_PATH, campaignHref } from "@/lib/routes";
import { UUID } from "@/lib/uuid";
import { Switch } from "@/components/ui/Switch";
import { SegmentedControl } from "@/components/ui/SegmentedControl";

import { CampaignServerPicker } from "./CampaignServerPicker";
import { BackLink } from "./CampaignUi";
import { MajorUpgradeChecks } from "./MajorUpgrade";
import { CampaignWindowCard } from "./CampaignWindowCard";
import own from "./Campaigns.module.css";
import { Button, ButtonLink, fieldClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner, EmptyState, LoadingBlock, NoPermission, NotFound, PageHeader } from "./ui/PageState";

/** Command validity choices; the API takes 60 s to 7 days. */
const TTLS = [900, 3600, 4 * 3600, 86_400, 604_800];

/** `/campaigns/new/`; `?edit=<id>` edits a campaign, `?from=<id>` starts a copy of one (ADR-0179). */
export function NewCampaignPage() {
  const me = useMe();
  const params = useSearchParams();
  const editId = params.get("edit");
  const sourceId = editId ?? params.get("from");
  if (!me || !administersCustomer(me)) {
    return (
      <NoPermission title={t("campaigns.form.adminTitle")}>
        {multiCustomer(me) ? t("campaigns.form.adminCustomer") : t("campaigns.form.adminSites")}
      </NoPermission>
    );
  }
  if (sourceId !== null) {
    return <FromCampaign key={sourceId} id={sourceId} edit={editId !== null} me={me} />;
  }
  // From a server's Updates tab: a major upgrade of that server (ADR-0182).
  const major = params.get("major");
  if (major !== null && UUID.test(major)) {
    return <CampaignForm me={me} initial={{ ...emptyDraft(), update: "major", serverIds: [major] }} />;
  }
  return <CampaignForm me={me} />;
}

/** The form filled with the campaign `id`, to edit it or to create a copy. */
function FromCampaign({ id, edit, me }: { id: string; edit: boolean; me: Me }) {
  const valid = UUID.test(id);
  /** Undefined until loaded, null when not found. */
  const [campaign, setCampaign] = useState<CampaignDetail | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!valid) return;
    const controller = new AbortController();
    api.campaign(id, controller.signal).then(setCampaign, (e: unknown) => {
      if (isAbortError(e)) return;
      if (e instanceof ApiError && e.status === 404) setCampaign(null);
      else setError(describeError(e));
    });
    return () => controller.abort();
  }, [id, valid]);

  if (!valid || campaign === null) {
    return (
      <NotFound
        title={t("campaigns.notFound")}
        actions={<ButtonLink href={CAMPAIGNS_PATH}>{t("campaigns.backToCampaigns")}</ButtonLink>}
      >
        {t("campaigns.notFoundText")}
      </NotFound>
    );
  }
  if (!campaign) {
    return error ? <Banner tone="bad">{error}</Banner> : <LoadingBlock label={t("campaigns.form.loadingCampaign")} />;
  }
  if (edit && editMode(campaign) === "busy") {
    return (
      <EmptyState actions={<ButtonLink href={campaignHref(campaign.id)}>{campaign.name}</ButtonLink>}>
        <strong>{t("campaigns.form.busyTitle")}</strong> {t("campaigns.form.busy", { name: campaign.name })}
      </EmptyState>
    );
  }
  const initial = draftFromCampaign(campaign);
  if (!edit) initial.name = copyName(campaign.name);
  return <CampaignForm me={me} initial={initial} source={campaign} edit={edit} />;
}

interface Inventory {
  customers: Customer[];
  sites: Site[];
  servers: Server[];
}

export function CampaignForm({
  me,
  initial,
  source,
  edit = false,
}: {
  me: Me;
  /** The draft to start from; empty by default. */
  initial?: CampaignDraft;
  /** The campaign edited (with `edit`) or copied. */
  source?: CampaignDetail;
  edit?: boolean;
}) {
  const router = useRouter();
  const [inventory, setInventory] = useState<Inventory | null>(null);
  // Agent versions the server holds (ADR-0053); none when unreadable.
  const [agentVersions, setAgentVersions] = useState<string[]>([]);
  const [draft, setDraft] = useState<CampaignDraft>(() => initial ?? emptyDraft());
  const [submitted, setSubmitted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Saved, but the start that followed was refused.
  const [startFailed, setStartFailed] = useState<{ id: string; error: string } | null>(null);
  // When the windows typed would next open, as the server works it out (ADR-0199).
  const [next, setNext] = useState<{ key: string; window: NextWindow | null } | null>(null);
  const windowsKey = JSON.stringify(toRequest(draft).windows);
  useEffect(() => {
    const windows = JSON.parse(windowsKey) as CampaignWindow[];
    if (windows.length === 0) return;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      api.campaignNextWindow(windows, controller.signal).then(
        (answer) => setNext({ key: windowsKey, window: answer.next_window }),
        // Windows not finished typing: say nothing until they are.
        () => setNext({ key: windowsKey, window: null }),
      );
    }, 400);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [windowsKey]);
  // The software catalogue of the customer, read once a software campaign is chosen (ADR-0188).
  const [catalog, setCatalog] = useState<{ customerId: string; software: SoftwareEntry[] } | null>(null);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const softwareUpdate = draft.update === "software";

  useEffect(() => {
    if (!softwareUpdate || !draft.customerId) return;
    const controller = new AbortController();
    const customerId = draft.customerId;
    api.softwareCatalog(customerId, controller.signal).then(
      (list) => {
        setCatalog({ customerId, software: list.software });
        setCatalogError(null);
      },
      (e: unknown) => {
        if (!isAbortError(e)) setCatalogError(describeError(e));
      },
    );
    return () => controller.abort();
  }, [softwareUpdate, draft.customerId]);

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    api.agentReleases(signal).then(
      (releases) => {
        setAgentVersions(releases.versions);
        setDraft((d) => (d.agentVersion ? d : { ...d, agentVersion: releases.latest ?? "" }));
      },
      () => setAgentVersions([]),
    );
    Promise.all([api.customers(signal), api.sites(signal), api.servers(signal)]).then(
      ([customers, sites, servers]) => {
        const administered = customers.customers.filter((c) => administersCustomer(me, c.id));
        setInventory({ customers: administered, sites: sites.sites, servers: servers.servers });
        setDraft((d) => (d.customerId ? d : { ...d, customerId: administered[0]?.id ?? "" }));
      },
      (e: unknown) => {
        if (!isAbortError(e)) setError(describeError(e));
      },
    );
    return () => controller.abort();
  }, [me]);

  const set = (patch: Partial<CampaignDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const mode = edit && source ? editMode(source) : null;
  // A run under way keeps its servers, batches and update (ADR-0173).
  const locked = mode === "running";

  if (!inventory) {
    return error ? <Banner tone="bad">{error}</Banner> : <LoadingBlock label={t("campaigns.form.loading")} />;
  }
  if (inventory.customers.length === 0) {
    return (
      <EmptyState actions={<ButtonLink href={CAMPAIGNS_PATH}>{t("campaigns.backToCampaigns")}</ButtonLink>}>
        {multiCustomer(me) ? t("campaigns.form.noCustomer") : t("campaigns.form.noSite")}
      </EmptyState>
    );
  }

  const sites = inventory.sites.filter((s) => s.customer_id === draft.customerId);
  const servers = inventory.servers
    .filter((s) => s.customer_id === draft.customerId && s.revoked_at === null && s.kind !== "device")
    .sort((a, b) => a.site_name.localeCompare(b.site_name) || a.hostname.localeCompare(b.hostname));
  const major = draft.update === "major";
  const agentUpdate = draft.update === "agent";
  const wholeSystem = agentUpdate || major;
  const appsOnly = !wholeSystem && !softwareUpdate && draft.sources === "apps" ? draft.managers : null;
  // Software goes to the systems of the managers of the entries chosen (ADR-0188).
  const chosenManagers = [
    ...(catalog?.software ?? []).filter((e) => draft.softwareIds.includes(e.id)).map((e) => e.manager),
    ...(source?.software?.packages ?? []).filter((p) => draft.softwareIds.includes(p.catalog_id)).map((p) => p.manager),
  ];
  const families = softwareFamilies(chosenManagers);
  const targets = campaignTargets(
    inventory.servers,
    draft.customerId,
    draft.siteId,
    draft.serverIds,
    agentUpdate,
    appsOnly,
    softwareUpdate && families,
    draft.tagId,
  ).filter((s) => !major || runsRelease(s.os_version, draft.majorFrom));
  const noPackages = (s: Server) =>
    major
      ? !runsRelease(s.os_version, draft.majorFrom)
      : softwareUpdate
        ? !families.includes(s.os_family)
        : appsOnly
          ? !appsOnly.some((m) => managerFits(m, s.os_family))
          : !agentUpdate && s.package_updates === false;
  const what = whatOf(draft);
  // OS updates of Windows servers take approved classifications and held updates (ADR-0188).
  const osUpdate = !wholeSystem && !softwareUpdate && includesOs(draft.sources);
  const appsUpdate = !wholeSystem && !softwareUpdate && includesApps(draft.sources);
  const wingetApps = appsUpdate && draft.managers.includes("winget");
  const flatpakApps = appsUpdate && draft.managers.includes("flatpak");
  const snapApps = appsUpdate && draft.managers.includes("snap");
  const leftOut = servers.filter(
    (s) => noPackages(s) && (s.site_id === draft.siteId || draft.serverIds.includes(s.id) || s.tags?.some((g) => g.id === draft.tagId)),
  ).length;
  const request =
    locked && source
      ? {
          ...requestFromCampaign(source, draft),
          name: draft.name,
          windows: toRequest(draft).windows,
          failure_threshold: toRequest(draft).failure_threshold,
          // Changes while a run is under way, like the windows (ADR-0188, ADR-0200).
          ...((draft.recurring || source.recurring) && { recurring: draft.recurring && !source.major_upgrade }),
          ...((draft.retryOffline || source.retry_offline) && {
            retry_offline: draft.retryOffline && !source.major_upgrade,
          }),
        }
      : toRequest(draft);
  // Locked, the batches stay those frozen: check them against the servers they hold.
  const frozen = source?.waves.flatMap((w) => w.servers.map((s) => s.server_id)) ?? [];
  const errors = validateCampaign(request, locked ? frozen : targets.map((t) => t.id));

  // A new campaign, a draft or a finished one is saved as a draft, then started if asked;
  // one scheduled, paused or running keeps its state and is only saved.
  const draftable = !edit || !source || source.state === "draft" || mode === "next";

  async function save(start: boolean) {
    setSubmitted(true);
    setError(null);
    if (errors.length > 0) return;
    setBusy(true);
    let saved: CampaignDetail;
    try {
      saved = edit && source ? await api.updateCampaign(source.id, request) : await api.createCampaign(request);
    } catch (e) {
      setError(t(edit ? "campaigns.form.saveFailed" : "campaigns.form.createFailed", { error: describeError(e) }));
      setBusy(false);
      return;
    }
    if (start) {
      try {
        await api.campaignAction(saved.id, "start");
      } catch (e) {
        // Saved already: never save it twice; its page can start it.
        setStartFailed({ id: saved.id, error: describeError(e) });
        return;
      }
    }
    router.push(campaignHref(saved.id));
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    void save(false);
  }

  // The form is named after the campaign; the heading leaves the name to the link above it.
  const title = edit && source ? t("campaigns.form.editTitle", { name: source.name }) : t("campaigns.newCampaign");
  const heading = edit && source ? t("campaigns.form.editHeading") : title;
  const meta = edit
    ? mode === "running"
      ? t("campaigns.form.runningMeta")
      : mode === "next" && source
        ? t("campaigns.form.nextMeta", { name: source.name })
        : t("campaigns.form.editMeta")
    : source
      ? t("campaigns.form.copyMeta", { name: source.name })
      : t("campaigns.form.meta");
  const siteName = sites.find((s) => s.id === draft.siteId)?.name ?? null;
  const plan = targets.length > 0 ? planWaves(targets.map((s) => s.id), toRequest(draft).waves) : null;
  const batches = plan && "waves" in plan ? plan.waves.length : 1;
  const addWindow = (
    <Button
      size={draft.windows.length === 0 ? undefined : "small"}
      onClick={() => set({ windows: [...draft.windows, newWindow("weekly")] })}
    >
      {draft.windows.length === 0 ? t("campaigns.form.addWindow") : t("campaigns.form.otherWindow")}
    </Button>
  );
  const saveStart = major ? (
    <InlineConfirm
      trigger={t("campaigns.form.saveStart")}
      triggerVariant="k"
      title={majorConfirmText(request.major_upgrade!, targets.length)}
      consequence={t("campaigns.major.confirmNote")}
      confirmLabel={t("campaigns.form.saveStart")}
      confirmVariant="k"
      onConfirm={() => save(true)}
    />
  ) : (
    <Button variant="k" disabled={busy} onClick={() => void save(true)}>
      {t("campaigns.form.saveStart")}
    </Button>
  );

  return (
    <div className={cx(own.page, own.formPage)}>
      <BackLink href={source ? campaignHref(source.id) : CAMPAIGNS_PATH}>{source ? source.name : t("campaigns.label")}</BackLink>
      <PageHeader detail title={heading} />
      <Banner tone="info">{meta}</Banner>
      <form className={own.formLayout} onSubmit={submit} aria-label={title} noValidate>
        <div className={own.steps}>
          <Step number={1} title={t("campaigns.step.target")}>
            <div className={own.fieldRow}>
              <label className={own.field}>
                {t("campaigns.form.name")}
                <input
                  className={fieldClass}
                  value={draft.name}
                  onChange={(e) => set({ name: e.target.value })}
                  maxLength={64}
                  required
                />
              </label>
              {multiCustomer(me) && (
                <label className={own.field}>
                  {t("campaigns.fact.customer")}
                  <select
                    className={fieldClass}
                    value={draft.customerId}
                    disabled={locked}
                    onChange={(e) => set({ customerId: e.target.value, siteId: "", tagId: "", serverIds: [], waves: [], softwareIds: [] })}
                  >
                    {inventory.customers.map((c) => (
                      <option key={c.id} value={c.id}>
                        {c.name}
                      </option>
                    ))}
                  </select>
                </label>
              )}
            </div>
            <Locked locked={locked}>
              <TargetChoice
                draft={draft}
                set={set}
                sites={sites}
                servers={servers}
                targets={targets}
                unavailable={(s) =>
                  noPackages(s)
                    ? major
                      ? t("campaigns.major.notOnRelease", { release: releaseLabel(draft.majorFrom) })
                      : t(softwareUpdate ? "campaigns.form.notWindows" : "campaigns.form.noPackages")
                    : null
                }
                showSite={multiSite(me)}
                leftOut={
                  leftOut > 0
                    ? t(
                        softwareUpdate
                          ? "campaigns.form.leftOutSoftware"
                          : appsOnly
                            ? "campaigns.form.leftOutApps"
                            : "campaigns.form.leftOut",
                        { count: leftOut },
                      )
                    : null
                }
              />
              <BatchChoice draft={draft} set={set} targets={targets} />
            </Locked>
          </Step>

          <Step number={2} title={t("campaigns.step.what")}>
            <Locked locked={locked}>
              <WhatChoice draft={draft} set={set} agent={agentVersions.length > 0} />
              {what === "os" && !major && (
                <div className={own.subchoice}>
                  <span id="campaign-which" className={own.subLabel}>
                    {t("campaigns.what.which")}
                  </span>
                  <SegmentedControl
                    className={own.pillChoice}
                    labelledBy="campaign-which"
                    options={[
                      { value: "all" as const, label: t("campaigns.what.all") },
                      { value: "security" as const, label: t("campaigns.what.security") },
                      { value: "packages" as const, label: t("campaigns.what.packages") },
                    ]}
                    value={draft.update === "security" || draft.update === "packages" ? draft.update : "all"}
                    onChange={(update) => set({ update })}
                  />
                  {draft.update === "packages" && (
                    <label className={own.field}>
                      {t("campaigns.form.packageList")}
                      <textarea
                        className={own.textarea}
                        value={draft.packages}
                        onChange={(e) => set({ packages: e.target.value })}
                        rows={2}
                        placeholder={t("campaigns.form.packagePlaceholder")}
                      />
                    </label>
                  )}
                  <Switch
                    rowClassName={own.inline}
                    checked={includesApps(draft.sources)}
                    onChange={(apps) => set({ sources: updateSources(true, apps) })}
                    label={t("campaigns.what.alsoApps")}
                  />
                </div>
              )}
              {what === "os" && (
                <div className={own.subchoice}>
                  <Switch
                    checked={major}
                    onChange={(on) => set({ update: on ? "major" : "all", ...(on && { sources: "os" as const }) })}
                    label={t("campaigns.what.major")}
                    note={t("campaigns.what.majorHint")}
                  />
                  {major && <MajorFields draft={draft} targets={targets} onChange={set} />}
                </div>
              )}
              {includesApps(draft.sources) && !wholeSystem && !softwareUpdate && (
                <div className={own.subchoice}>
                  <div className={own.row} role="group" aria-label={t("campaigns.form.managers")}>
                    {THIRD_PARTY_MANAGERS.map((manager) => (
                      <label key={manager} className={own.inline}>
                        <input
                          type="checkbox"
                          checked={draft.managers.includes(manager)}
                          onChange={(e) =>
                            set({
                              managers: e.target.checked
                                ? THIRD_PARTY_MANAGERS.filter((m) => m === manager || draft.managers.includes(m))
                                : draft.managers.filter((m) => m !== manager),
                            })
                          }
                        />
                        {MANAGER_NAMES[manager]}
                      </label>
                    ))}
                  </div>
                  <p className={own.note}>
                    {t("campaigns.form.appsNote")} {draft.sources === "apps" && t("campaigns.form.appsOnlyNote")}
                  </p>
                </div>
              )}
              {softwareUpdate && (
                <SoftwareChoice
                  draft={draft}
                  set={set}
                  catalog={catalog?.customerId === draft.customerId ? catalog.software : null}
                  error={catalogError}
                  source={source}
                />
              )}
              {draft.update === "agent" && (
                <div className={own.fieldRow}>
                  <label className={own.field}>
                    {t("campaigns.form.agentVersion")}
                    <select className={fieldClass} value={draft.agentVersion} onChange={(e) => set({ agentVersion: e.target.value })}>
                      {agentVersions.map((v) => (
                        <option key={v} value={v}>
                          {v}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
              )}
              {(osUpdate || wingetApps) && (
                <WindowsSettings
                  draft={draft}
                  set={set}
                  servers={targets.filter((s) => s.os_family === "windows").length}
                  os={osUpdate}
                  apps={wingetApps}
                />
              )}
              {(osUpdate || flatpakApps || snapApps) && (
                <LinuxSettings
                  draft={draft}
                  set={set}
                  servers={targets.filter((s) => s.os_family !== "windows").length}
                  os={osUpdate}
                  flatpak={flatpakApps}
                  snap={snapApps}
                />
              )}
            </Locked>
          </Step>

          <Step number={3} title={t("campaigns.step.when")}>
            {draft.windows.length === 0 && <p className={own.note}>{t("campaigns.form.noWindow")}</p>}
            {draft.windows.map((window, i) => (
              <CampaignWindowCard
                key={i}
                index={i}
                window={window}
                bare={draft.windows.length === 1}
                onChange={(w) => set({ windows: replace(draft.windows, i, w) })}
                onRemove={() => set({ windows: draft.windows.filter((_, j) => j !== i) })}
                // "+ Other window" ends the last window's hours, as in the mockup.
                trailing={i === draft.windows.length - 1 ? addWindow : undefined}
              />
            ))}
            {draft.windows.length === 0 && <div>{addWindow}</div>}
            {!major && (
              <div className={own.stepPart}>
                <Switch
                  checked={draft.recurring}
                  onChange={(recurring) => set({ recurring })}
                  label={t("campaigns.form.recurring")}
                  note={t("campaigns.form.recurringNote")}
                />
              </div>
            )}
          </Step>

          <Step number={4} title={t("campaigns.step.safety")}>
            <Locked locked={locked}>
              {!wholeSystem && (
                <Switch
                  checked={draft.allowReboot}
                  onChange={(allowReboot) => set({ allowReboot })}
                  label={t("campaigns.form.reboot")}
                  note={t("campaigns.form.rebootNote")}
                />
              )}
            </Locked>
            {/* "Stop a batch when more than [0] [servers of a batch fail]": the fields inside the sentence. */}
            <div className={own.sentenceBlock}>
              <div className={own.sentence}>
                <span id="campaign-stop">{t("campaigns.form.stopWhen")}</span>
                <input
                  className={fieldClass}
                  type="number"
                  min={0}
                  aria-labelledby="campaign-stop"
                  value={draft.thresholdValue}
                  onChange={(e) => set({ thresholdValue: e.target.value })}
                />
                <select
                  className={fieldClass}
                  aria-label={t("campaigns.form.unit")}
                  value={draft.thresholdUnit}
                  onChange={(e) => set({ thresholdUnit: e.target.value as CampaignDraft["thresholdUnit"] })}
                >
                  <option value="count">{t("campaigns.form.unitCount")}</option>
                  <option value="percent">{t("campaigns.form.unitPercent")}</option>
                </select>
              </div>
              <p className={own.note}>{t("campaigns.form.thresholdNote")}</p>
            </div>
            <Locked locked={locked} quiet={!wholeSystem}>
              <div className={own.sentenceBlock}>
                <label className={own.sentence}>
                  {t("campaigns.form.ttl")}
                  <select className={fieldClass} value={draft.ttl} onChange={(e) => set({ ttl: Number(e.target.value) })}>
                    {[...new Set([...TTLS, draft.ttl])].sort((a, b) => a - b).map((seconds) => (
                      <option key={seconds} value={seconds}>
                        {formatDuration(seconds)}
                      </option>
                    ))}
                  </select>
                </label>
                <p className={own.note}>
                  {t("campaigns.form.ttlNote")} {source && expiredText(source)}
                </p>
              </div>
            </Locked>
            {!major && (
              <div className={own.optionBox}>
                <Switch
                  checked={draft.retryOffline}
                  onChange={(retryOffline) => set({ retryOffline })}
                  label={t("campaigns.form.offline")}
                  note={t("campaigns.form.offlineNote")}
                />
              </div>
            )}
          </Step>
        </div>

        <aside className={own.aside} aria-labelledby="campaign-summary">
          <h2 id="campaign-summary" className={own.asideTitle}>
            {t("campaigns.summary.title")}
          </h2>
          <dl className={own.summary}>
            <div>
              <dt>{t("campaigns.summary.target")}</dt>
              <dd>
                {targets.length === 0
                  ? t("campaigns.summary.noTarget")
                  : t(siteName ? "campaigns.summary.targetSite" : "campaigns.summary.targetServers", {
                      count: targets.length,
                      site: siteName ?? "",
                      batches: t("campaigns.summary.batches", { count: batches }),
                    })}
              </dd>
            </div>
            <div>
              <dt>{t("campaigns.summary.installs")}</dt>
              <dd>{installsText(request, draft, catalog?.software ?? [], source)}</dd>
            </div>
            <div>
              <dt>{t("campaigns.summary.when")}</dt>
              <dd>{t(request.recurring ? "campaigns.summary.recurring" : "campaigns.summary.once")}</dd>
              <dd>{request.windows.length === 0 ? t("campaigns.summary.anyTime") : request.windows.map(shortWindow).join(" ; ")}</dd>
              {request.windows.length > 0 && next?.key === windowsKey && next.window && (
                <dd className={own.note}>{t("campaigns.summary.next", { when: nextWindowText(next.window) })}</dd>
              )}
            </div>
            <div>
              <dt>{t("campaigns.summary.stops")}</dt>
              <dd>{stopText(request)}</dd>
              {request.retry_offline && <dd className={own.note}>{t("campaigns.summary.offline")}</dd>}
            </div>
          </dl>
          {submitted && errors.length > 0 && (
            <Banner tone="bad">
              <strong>{t("campaigns.form.fixFirst")}</strong>
              <ul className={own.errors}>
                {errors.map((e) => (
                  <li key={e}>{e}</li>
                ))}
              </ul>
            </Banner>
          )}
          {error && <Banner tone="bad">{error}</Banner>}
          {startFailed ? (
            <>
              <Banner tone="bad">{t("campaigns.form.startFailed", { error: startFailed.error })}</Banner>
              <ButtonLink variant="k" href={campaignHref(startFailed.id)}>
                {t("campaigns.form.openCampaign")}
              </ButtonLink>
            </>
          ) : (
            <div className={own.asideButtons}>
              {draftable ? (
                <>
                  {saveStart}
                  <Button type="submit" disabled={busy}>
                    {t("campaigns.form.saveDraft")}
                  </Button>
                </>
              ) : (
                <Button variant="k" type="submit" disabled={busy}>
                  {t("campaigns.form.save")}
                </Button>
              )}
              <ButtonLink variant="ghost" href={source ? campaignHref(source.id) : CAMPAIGNS_PATH}>
                {t("campaigns.form.cancel")}
              </ButtonLink>
            </div>
          )}
        </aside>
      </form>
    </div>
  );
}

/** A numbered step of the form: its number and title, then its fields. */
function Step({ number, title, children }: { number: number; title: string; children: ReactNode }) {
  const id = `campaign-step-${number}`;
  return (
    <section className={own.step} aria-labelledby={id}>
      <h2 id={id} className={own.stepTitle}>
        <span className={own.stepNumber} aria-hidden="true">
          {number}
        </span>
        {title}
      </h2>
      {children}
    </section>
  );
}

/** Fields fixed while a run is under way (ADR-0173): disabled, with why unless `quiet` (said already above). */
function Locked({ locked, quiet = false, children }: { locked: boolean; quiet?: boolean; children: ReactNode }) {
  return (
    <fieldset className={own.lockable} disabled={locked}>
      {locked && !quiet && <p className={own.note}>{t("campaigns.form.locked")}</p>}
      {children}
    </fieldset>
  );
}

/**
 * The servers targeted: a whole site or the servers with a tag (ADR-0240), with other
 * servers if wanted, or chosen servers; how many by system, and their list on request.
 */
function TargetChoice({
  draft,
  set,
  sites,
  servers,
  targets,
  unavailable,
  showSite,
  leftOut,
}: {
  draft: CampaignDraft;
  set: (patch: Partial<CampaignDraft>) => void;
  sites: Site[];
  servers: Server[];
  targets: Server[];
  unavailable: (server: Server) => string | null;
  showSite: boolean;
  leftOut: string | null;
}) {
  const [mode, setMode] = useState<"site" | "tag" | "servers">(
    draft.tagId ? "tag" : draft.siteId !== "" || draft.serverIds.length === 0 ? "site" : "servers",
  );
  const bySite = mode === "site";
  const [others, setOthers] = useState((draft.siteId !== "" || draft.tagId !== "") && draft.serverIds.length > 0);
  // The tags its servers carry: the campaign plans from the servers that have one now.
  const tags = [...new Map(servers.flatMap((s) => s.tags ?? []).map((g) => [g.id, g])).values()].sort((a, b) => a.name.localeCompare(b.name));
  const [list, setList] = useState(false);
  const families = new Map<string, number>();
  for (const s of targets) {
    const name = formatOs(s.os_family, null);
    families.set(name, (families.get(name) ?? 0) + 1);
  }
  const picker = (
    <CampaignServerPicker
      servers={servers}
      siteId={bySite ? draft.siteId : ""}
      tagId={mode === "tag" ? draft.tagId : ""}
      selected={draft.serverIds}
      onChange={(serverIds) => set({ serverIds })}
      unavailable={unavailable}
      showSite={showSite}
    />
  );
  return (
    <>
      <div className={own.subchoice}>
        <span id="campaign-target-mode" className={own.subLabel}>
          {t("campaigns.form.targetMode")}
        </span>
        <SegmentedControl
          className={own.pillChoice}
          labelledBy="campaign-target-mode"
          options={[
            { value: "site" as const, label: t("campaigns.form.wholeSite") },
            ...(tags.length > 0 || mode === "tag" ? [{ value: "tag" as const, label: t("campaigns.form.tagged") }] : []),
            { value: "servers" as const, label: t("campaigns.form.chosenServers") },
          ]}
          value={mode}
          onChange={(next) => {
            setMode(next);
            if (next === "servers") set({ siteId: "", tagId: "" });
            else if (next === "tag") set({ siteId: "", tagId: draft.tagId || (tags[0]?.id ?? "") });
            else set({ tagId: "", siteId: draft.siteId || (sites[0]?.id ?? "") });
          }}
        />
        {mode === "servers" && picker}
        {/* The site, how many servers it gives by system, and their list: one line. */}
        <div className={own.targetRow}>
          {bySite && (
            <select
              className={fieldClass}
              aria-label={t("campaigns.form.siteLabel")}
              value={draft.siteId}
              onChange={(e) => set({ siteId: e.target.value })}
            >
              {!draft.siteId && <option value="">{t("campaigns.form.chooseSite")}</option>}
              {sites.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </select>
          )}
          {mode === "tag" && (
            <select className={fieldClass} aria-label={t("campaigns.form.tagLabel")} value={draft.tagId} onChange={(e) => set({ tagId: e.target.value })}>
              {!tags.some((g) => g.id === draft.tagId) && <option value={draft.tagId}>{t("campaigns.form.tagGone")}</option>}
              {tags.map((g) => (
                <option key={g.id} value={g.id}>
                  {g.name}
                </option>
              ))}
            </select>
          )}
          <p className={own.targetLine} role="status">
            <span>
              <strong>{t("campaigns.servers", { count: targets.length })}</strong>
              {[...families].map(([name, count]) => ` · ${count} ${name}`).join("")}
            </span>
          </p>
          {targets.length > 0 && (
            <Button size="small" aria-expanded={list} onClick={() => setList(!list)}>
              {list ? t("campaigns.form.hideList") : t("campaigns.form.seeList")}
            </Button>
          )}
        </div>
      </div>
      {list && <p className={own.note}>{targets.map((s) => s.hostname).join(", ")}</p>}
      {leftOut && <p className={own.note}>{leftOut}</p>}
      {mode !== "servers" &&
        (others ? (
          <>
            <p className={own.note}>{t("campaigns.form.alsoServers")}</p>
            {picker}
          </>
        ) : (
          <div>
            <Button variant="ghost" size="small" onClick={() => setOthers(true)}>
              {t("campaigns.form.addOthers")}
            </Button>
          </div>
        ))}
    </>
  );
}

/** One batch for every server, until split; then each batch and how the servers fall into them. */
function BatchChoice({
  draft,
  set,
  targets,
}: {
  draft: CampaignDraft;
  set: (patch: Partial<CampaignDraft>) => void;
  targets: Server[];
}) {
  const split = () => set({ waves: [...draft.waves, { kind: "size", value: "1", servers: [] }] });
  return (
    <div className={own.batches}>
      <div className={own.batchesHead}>
        <div>
          <strong>{t("campaigns.form.batches")}</strong>
          {draft.waves.length === 0 && targets.length > 0 && (
            <p className={own.note}>{t("campaigns.form.oneBatch", { count: targets.length })}</p>
          )}
        </div>
        {draft.waves.length === 0 && <Button onClick={split}>{t("campaigns.form.split")}</Button>}
      </div>
      {draft.waves.map((wave, i) => (
        <WaveRow
          key={i}
          index={i}
          wave={wave}
          targets={targets}
          onChange={(w) => set({ waves: replace(draft.waves, i, w) })}
          onRemove={() => set({ waves: draft.waves.filter((_, j) => j !== i) })}
        />
      ))}
      {draft.waves.length > 0 && (
        <>
          <div>
            <Button onClick={split}>{t("campaigns.form.addBatch")}</Button>
          </div>
          <WavePlan draft={draft} targets={targets} />
        </>
      )}
    </div>
  );
}

/** "That is what happened to web-03 and proxy-01 on 13 Nov 21:55": the servers of the campaign's last run that it gave up. */
function expiredText(campaign: CampaignDetail): string | null {
  const expired = campaign.waves.flatMap((w) => w.servers).filter((s) => s.status === "expired" && s.finished_at);
  if (expired.length === 0) return null;
  const names = expired.slice(0, 3).map((s) => s.hostname);
  const more = expired.length - names.length;
  const at = expired.map((s) => s.finished_at!).sort().at(-1)!;
  return t("campaigns.form.ttlHappened", {
    count: expired.length,
    servers: [names.join(", "), more > 0 && t("campaigns.picker.more", { count: more })].filter(Boolean).join(" "),
    date: shortTime(new Date(at), new Date(0)),
  });
}

/** "Every security update, reboot allowed": what the request installs, as the campaign page will say it. */
function installsText(
  request: CampaignRequest,
  draft: CampaignDraft,
  catalog: SoftwareEntry[],
  source: CampaignDetail | undefined,
): string {
  const software: CampaignSoftware | null = request.software
    ? {
        action: request.software.action,
        packages: request.software.catalog_ids.map((id) => {
          const entry = catalog.find((e) => e.id === id);
          const kept = source?.software?.packages.find((p) => p.catalog_id === id);
          return { catalog_id: id, name: entry?.name ?? kept?.name ?? id, manager: entry?.manager ?? "winget", id: "", source: "" };
        }),
      }
    : null;
  const spec: UpdateSpec = {
    packages: request.packages,
    security_only: request.security_only,
    allow_reboot: request.allow_reboot,
    ...(request.include_os === false && { include_os: false }),
    ...(request.third_party && { third_party: request.third_party }),
  };
  return describeUpdate(spec, draft.update === "agent" ? (request.agent_version ?? null) : null, request.major_upgrade ?? null, software);
}

/** When the request stops a batch: "At the first failed server". */
function stopText({ failure_threshold: { value, unit } }: CampaignRequest): string {
  if (unit === "percent") return t("campaigns.summary.stopPercent", { value });
  return value === 0 ? t("campaigns.summary.stopFirst") : t("campaigns.summary.stopCount", { count: value });
}

/** Install or remove, and which entries of the customer's software catalogue (ADR-0188). */
function SoftwareChoice({
  draft,
  set,
  catalog,
  error,
  source,
}: {
  draft: CampaignDraft;
  set: (patch: Partial<CampaignDraft>) => void;
  /** Null while loading. */
  catalog: SoftwareEntry[] | null;
  error: string | null;
  source?: CampaignDetail;
}) {
  const toggle = (id: string, on: boolean) =>
    set({ softwareIds: on ? [...draft.softwareIds.filter((x) => x !== id), id] : draft.softwareIds.filter((x) => x !== id) });
  // Entries the campaign holds that were deleted from the catalogue since: shown, so they can be unticked.
  const gone = (source?.software?.packages ?? []).filter(
    (p) => draft.softwareIds.includes(p.catalog_id) && catalog !== null && !catalog.some((e) => e.id === p.catalog_id),
  );
  return (
    <>
      <SegmentedControl
        label={t("campaigns.form.softwareAction")}
        options={[
          { value: "install" as const, label: t("campaigns.form.install") },
          { value: "remove" as const, label: t("campaigns.form.uninstall") },
        ]}
        value={draft.softwareAction}
        onChange={(softwareAction) => set({ softwareAction })}
      />
      <p className={own.note}>{t("campaigns.form.softwareNote")}</p>
      {error ? (
        <Banner tone="bad">{t("campaigns.form.softwareFailed", { error })}</Banner>
      ) : catalog === null ? (
        <LoadingBlock label={t("campaigns.form.softwareLoading")} />
      ) : catalog.length === 0 && gone.length === 0 ? (
        <p className={own.note}>
          {t("campaigns.form.softwareEmpty")} <Link href={SOFTWARE_CATALOG_PATH}>{t("campaigns.software.link")}</Link>
        </p>
      ) : (
        <div className={own.fld} role="group" aria-label={t("campaigns.form.softwareList")}>
          {t("campaigns.form.softwareList")}
          <ul className={own.softwareList}>
            {catalog.map((entry) => (
              <li key={entry.id}>
                <label className={own.inline}>
                  <input
                    type="checkbox"
                    checked={draft.softwareIds.includes(entry.id)}
                    onChange={(e) => toggle(entry.id, e.target.checked)}
                  />
                  {entry.name}
                  <span className={own.dim}>
                    {entry.package_id} · {entry.manager}
                    {entry.manager === "winget" ? ` · ${entry.source}` : entry.mirror ? ` · ${entry.mirror}` : ""}
                  </span>
                </label>
              </li>
            ))}
            {gone.map((p) => (
              <li key={p.catalog_id}>
                <label className={own.inline}>
                  <input type="checkbox" checked onChange={(e) => toggle(p.catalog_id, e.target.checked)} />
                  {p.name}
                  <span className={own.dim}>
                    {p.id} · {t("campaigns.form.softwareGone")}
                  </span>
                </label>
              </li>
            ))}
          </ul>
          <span className={own.note}>
            <Link href={SOFTWARE_CATALOG_PATH}>{t("campaigns.software.link")}</Link>
          </span>
        </div>
      )}
    </>
  );
}

/** What a campaign does, as four choices: the OS's updates, third-party apps, the agent, or software. */
type What = "os" | "apps" | "agent" | "software";

function whatOf(draft: Pick<CampaignDraft, "update" | "sources">): What {
  if (draft.update === "agent") return "agent";
  if (draft.update === "software") return "software";
  return draft.sources === "apps" ? "apps" : "os";
}

const WHATS: What[] = ["os", "apps", "agent", "software"];

/** The four choices of what to install, as cards with a line on each. */
function WhatChoice({
  draft,
  set,
  agent,
}: {
  draft: CampaignDraft;
  set: (patch: Partial<CampaignDraft>) => void;
  /** The server holds agent releases to update to (ADR-0053). */
  agent: boolean;
}) {
  const what = whatOf(draft);
  const choose = (next: What) => {
    switch (next) {
      case "os":
        // Back from another choice: every OS update, as by default.
        set({ update: draft.update === "agent" || draft.update === "software" ? "all" : draft.update, sources: draft.sources === "apps" ? "os" : draft.sources });
        break;
      case "apps":
        set({ update: "all", sources: "apps" });
        break;
      case "agent":
        set({ update: "agent", sources: "os" });
        break;
      case "software":
        set({ update: "software", sources: "os" });
        break;
    }
  };
  return (
    <div className={own.choices} role="radiogroup" aria-label={t("campaigns.step.what")}>
      {WHATS.filter((w) => w !== "agent" || agent).map((w) => (
        <label key={w} className={own.choice}>
          <input type="radio" name="campaign-what" checked={what === w} onChange={() => choose(w)} />
          <span>
            <strong>{t(`campaigns.what.${w}`)}</strong>
            <span className={own.note}>{t(`campaigns.what.${w}Help`)}</span>
          </span>
        </label>
      ))}
    </div>
  );
}

/**
 * Windows Update's approved classifications and held updates, and winget's held apps
 * (ADR-0188), folded under how many Windows servers they concern and what they approve.
 */
function WindowsSettings({
  draft,
  set,
  servers,
  os,
  apps,
}: {
  draft: CampaignDraft;
  set: (patch: Partial<CampaignDraft>) => void;
  servers: number;
  /** OS updates: classifications and held updates. */
  os: boolean;
  /** winget apps: held apps. */
  apps: boolean;
}) {
  // Classifications narrow all or security updates, not named packages: the API refuses them together.
  const classifications = os && draft.update !== "packages";
  const approved =
    draft.classifications.length === 0
      ? t("campaigns.what.windowsAll")
      : t("campaigns.what.windowsSome", { count: draft.classifications.length });
  return (
    <details className={own.windowsSettings}>
      <summary>
        <strong>{t("campaigns.what.windows")}</strong>
        <span className={own.dim}>
          {" · "}
          {t("campaigns.what.windowsServers", { count: servers })}
          {classifications && ` · ${approved}`}
        </span>
      </summary>
      <div className={own.windowsBody} role="group" aria-label={t("campaigns.form.windowsUpdate")}>
        {classifications && (
          <div className={own.fld} role="group" aria-label={t("campaigns.form.classifications")}>
            {t("campaigns.form.classifications")}
            <div className={own.row}>
              {WINDOWS_CLASSIFICATIONS.map((name) => (
                <label key={name} className={own.inline}>
                  <input
                    type="checkbox"
                    checked={draft.classifications.includes(name)}
                    onChange={(e) =>
                      set({
                        classifications: e.target.checked
                          ? WINDOWS_CLASSIFICATIONS.filter((c) => c === name || draft.classifications.includes(c))
                          : draft.classifications.filter((c) => c !== name),
                      })
                    }
                  />
                  {classificationName(name)}
                </label>
              ))}
            </div>
            {draft.classifications.length === 0 && (
              <span className={own.note}>{t("campaigns.form.everyClassification")}</span>
            )}
          </div>
        )}
        {os && (
          <label className={own.fld}>
            {t("campaigns.form.hold")}
            <textarea
              className={own.textarea}
              value={draft.hold}
              onChange={(e) => set({ hold: e.target.value })}
              rows={1}
              placeholder={t("campaigns.form.holdPlaceholder")}
              spellCheck={false}
            />
          </label>
        )}
        {apps && (
          <label className={own.fld}>
            {t("campaigns.form.appHold")}
            <textarea
              className={own.textarea}
              value={draft.appHold}
              onChange={(e) => set({ appHold: e.target.value })}
              rows={1}
              placeholder={t("campaigns.form.appHoldPlaceholder")}
              spellCheck={false}
            />
          </label>
        )}
      </div>
    </details>
  );
}

/** The draft fields of a campaign's exclusions (ADR-0237), as typed. */
type ExcludeField = "exclude" | "flatpakExclude" | "snapExclude";

/** The Linux packages, Flatpak apps and snaps the campaign leaves out, next to the Windows settings. */
function LinuxSettings({
  draft,
  set,
  servers,
  os,
  flatpak,
  snap,
}: {
  draft: CampaignDraft;
  set: (patch: Partial<CampaignDraft>) => void;
  servers: number;
  os: boolean;
  flatpak: boolean;
  snap: boolean;
}) {
  const fields = ([os && "exclude", flatpak && "flatpakExclude", snap && "snapExclude"] as const).filter(
    (f): f is ExcludeField => f !== false,
  );
  const count = fields.reduce((n, f) => n + splitNames(draft[f]).length, 0);
  return (
    <details className={own.windowsSettings}>
      <summary>
        <strong>{t("campaigns.what.linux")}</strong>
        <span className={own.dim}>
          {" · "}
          {t("campaigns.what.windowsServers", { count: servers })}
          {count > 0 && ` · ${t("campaigns.what.exclusions", { count })}`}
        </span>
      </summary>
      <div className={own.windowsBody}>
        {fields.map((f) => (
          <label key={f} className={own.fld}>
            {t(`campaigns.form.${f}`)}
            <textarea
              className={own.textarea}
              value={draft[f]}
              onChange={(e) => set({ [f]: e.target.value })}
              rows={1}
              placeholder={t(`campaigns.form.${f}Placeholder`)}
              spellCheck={false}
            />
          </label>
        ))}
        <span className={own.note}>{t("campaigns.form.excludeNote")}</span>
      </div>
    </details>
  );
}

function WaveRow({
  index,
  wave,
  targets,
  onChange,
  onRemove,
}: {
  index: number;
  wave: WaveDraft;
  targets: Server[];
  onChange: (wave: WaveDraft) => void;
  onRemove: () => void;
}) {
  const number = index + 1;
  const label = t("campaigns.wave.title", { number });
  return (
    <div className={own.row} role="group" aria-label={label}>
      <label className={own.fld}>
        {label}
        <select
          className={fieldClass}
          value={wave.kind}
          onChange={(e) => onChange({ ...wave, kind: e.target.value as WaveDraft["kind"] })}
        >
          <option value="size">{t("campaigns.form.bySize")}</option>
          <option value="percent">{t("campaigns.form.byPercent")}</option>
          <option value="servers">{t("campaigns.form.byServers")}</option>
        </select>
      </label>
      {wave.kind === "servers" ? (
        <label className={own.fld}>
          {t("campaigns.form.servers")}
          <select
            className={own.multiple}
            multiple
            value={wave.servers}
            onChange={(e) => onChange({ ...wave, servers: [...e.target.selectedOptions].map((o) => o.value) })}
          >
            {targets.map((t) => (
              <option key={t.id} value={t.id}>
                {t.hostname}
              </option>
            ))}
          </select>
        </label>
      ) : (
        <label className={own.fld}>
          {wave.kind === "size" ? t("campaigns.form.servers") : t("campaigns.form.percent")}
          <input
            className={fieldClass}
            type="number"
            min={1}
            max={wave.kind === "percent" ? 100 : undefined}
            value={wave.value}
            onChange={(e) => onChange({ ...wave, value: e.target.value })}
          />
        </label>
      )}
      <Button onClick={onRemove} aria-label={t("campaigns.form.removeBatch", { number })}>
        {t("campaigns.form.remove")}
      </Button>
    </div>
  );
}

/** How the targets would be split, as the server plans it. */
function WavePlan({ draft, targets }: { draft: CampaignDraft; targets: Server[] }) {
  if (targets.length === 0) return null;
  const plan = planWaves(
    targets.map((t) => t.id),
    toRequest(draft).waves,
  );
  if ("error" in plan) return <p className={own.note}>{t("campaigns.form.cannotPlan", { error: plan.error })}</p>;
  const sizes = plan.waves.map((w, i) => t("campaigns.form.planBatch", { number: i + 1, count: w.length })).join(", ");
  return <p className={own.note}>{t("campaigns.form.plan", { sizes })}</p>;
}

function replace<T>(list: T[], index: number, item: T): T[] {
  return list.map((x, i) => (i === index ? item : x));
}

/**
 * The fields of a major upgrade (ADR-0182): the releases, how many servers of a batch at once,
 * the checks and rollback of every server targeted, and the box for servers without a snapshot.
 */
function MajorFields({
  draft,
  targets,
  onChange,
}: {
  draft: CampaignDraft;
  targets: Server[];
  onChange: (patch: Partial<CampaignDraft>) => void;
}) {
  const [servers, setServers] = useState<ServerUpgrade[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const customerId = draft.customerId;
  useEffect(() => {
    const controller = new AbortController();
    api.majorUpgrades({ customer_id: customerId }, controller.signal).then(
      (list) => setServers(list.servers),
      (e: unknown) => {
        if (!isAbortError(e)) setError(describeError(e));
      },
    );
    return () => controller.abort();
  }, [customerId]);
  const ids = new Set(targets.map((s) => s.id));
  const shown = (servers ?? []).filter((s) => ids.has(s.server_id));
  const limited = shown.filter((s) => !s.rollback.available).length;
  return (
    <>
      <div className={own.row}>
        <label className={own.fld}>
          {t("campaigns.form.majorRelease")}
          <select className={fieldClass} value={draft.majorFrom} onChange={(e) => onChange({ majorFrom: e.target.value })}>
            {MAJOR_UPGRADES.map((u) => (
              <option key={u.from} value={u.from}>
                {t("campaigns.form.majorPair", { from: u.fromLabel, to: u.toLabel })}
              </option>
            ))}
          </select>
        </label>
        <label className={own.fld}>
          {t("campaigns.form.parallel")}
          <input
            className={fieldClass}
            type="number"
            min={1}
            max={MAX_PARALLEL}
            value={draft.parallel}
            onChange={(e) => onChange({ parallel: e.target.value })}
          />
        </label>
      </div>
      <p className={own.note}>{t("campaigns.form.majorNote")}</p>
      {error && <Banner tone="bad">{error}</Banner>}
      {!servers && !error && <LoadingBlock label={t("campaigns.major.loading")} />}
      {servers && shown.length === 0 && <p className={own.note}>{t("campaigns.major.noServer", { release: releaseLabel(draft.majorFrom) })}</p>}
      {shown.length > 0 && <MajorUpgradeChecks servers={shown} />}
      {limited > 0 && (
        <>
          <Banner tone="warn">{t("campaigns.major.limited", { count: limited })}</Banner>
          <Switch
            rowClassName={own.inline}
            checked={draft.acceptLimited}
            onChange={(acceptLimited) => onChange({ acceptLimited })}
            label={t("campaigns.form.acceptLimited")}
          />
        </>
      )}
    </>
  );
}
