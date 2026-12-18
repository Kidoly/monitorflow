"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { type DragEvent, type FormEvent, Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  ApiError,
  type Dashboard,
  type DashboardSpec,
  type DashboardSummary,
  type Panel,
  type Server,
  type Sharing,
  type TimeRangeLabel,
  type Within,
  api,
  describeError,
  isUnauthorized,
} from "@/lib/api";
import {
  DASHBOARD_REFRESH_MS,
  MAX_PANELS,
  RANGES,
  copyName,
  copySpec,
  dropMissingServers,
  isRange,
  movePanel,
  newPanel,
  placePanel,
  placesOf,
  rangeLabel,
  readyMade,
  readyMades,
  serversWithin,
  sharingLabel,
  withinOf,
} from "@/lib/dashboards";
import { t } from "@/i18n";
import { displayHref } from "@/lib/display";
import { modifiesCustomer, modifiesSite, multiCustomer, useMe, useMultiCustomer } from "@/lib/me";
import { DASHBOARDS_PATH, NEW_DASHBOARD_PATH, dashboardHref, readyMadeHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { usePolledData } from "@/lib/usePolledData";
import { useUrlParams } from "@/lib/urlState";
import { UUID } from "@/lib/uuid";
import { Button, ButtonLink, fieldClass } from "@/components/ui/Button";
import { InfoTip } from "@/components/ui/Hint";
import { type Column, DataTable, PrimaryCell } from "@/components/ui/DataTable";
import { Page } from "@/components/ui/Page";
import { Banner, EmptyState, ErrorState, LoadingBlock, NotFound, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import type { RowMenuItem } from "@/components/ui/RowMenu";
import { Label } from "@/components/ui/StatusLabel";
import { TableBox } from "@/components/ui/TableBox";
import { formatDay } from "@/components/ui/time";
import { Toast } from "@/components/ui/Toast";

import admin from "./AdminPages.module.css";
import {
  DashboardEditBar,
  DefaultMark,
  EditSettings,
  MoreMenu,
  PeriodChoice,
  createdNow,
  forgetCreated,
  rememberCreated,
  unsaved,
  useLeavePrompt,
} from "./DashboardEditBar";
import { DashboardPanel } from "./DashboardPanel";
import { ADD_KEY, PanelFormSlot, PanelStatus, PanelTools, PlacedNote, cellClass, editKey, usePanelFlow } from "./DashboardPanelFlow";
import { DisplayLinks } from "./DisplayLinks";
import styles from "./Dashboards.module.css";
import { PanelForm } from "./PanelForm";

/** `/dashboards/`: the ready-made dashboards and those the user sees. */
export function DashboardsPage() {
  const scope = useScope();
  const multi = useMultiCustomer();
  const fetcher = useCallback((signal: AbortSignal) => api.dashboards(signal), []);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher, { intervalMs: DASHBOARD_REFRESH_MS });
  const columns: Column<DashboardSummary>[] = [
    {
      key: "name",
      header: t("dashboards.list.name"),
      cell: (d) => (
        <PrimaryCell
          title={d.name}
          href={scopedHref(dashboardHref(d.id), scope)}
          sub={t("dashboards.list.panels", { count: d.panels })}
        />
      ),
      sortValue: (d) => d.name,
    },
    { key: "shared", header: t("dashboards.list.shared"), cell: (d) => sharingLabel(d.shared_with, multi), sortValue: (d) => sharingLabel(d.shared_with, multi) },
    {
      key: "updated",
      header: t("dashboards.list.changed"),
      cell: (d) => (
        <>
          {formatDay(new Date(d.updated_at), new Date())}
          {d.updated_by_username && <span className={admin.dim}>{t("dashboards.list.by", { name: d.updated_by_username })}</span>}
        </>
      ),
      sortValue: (d) => d.updated_at,
    },
  ];
  const newHref = scopedHref(NEW_DASHBOARD_PATH, scope);
  return (
    <Page>
      <PageHeader
        title={t("dashboards.list.title")}
        meta={<RefreshLine updatedAt={updatedAt} stale={stale} intervalMs={DASHBOARD_REFRESH_MS} />}
        actions={
          // With none of their own, the empty state below has the button.
          data?.dashboards.length !== 0 && (
            <ButtonLink variant="k" href={newHref}>
              {t("dashboards.list.new")}
            </ButtonLink>
          )
        }
      />
      {stale && updatedAt && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      <section className={styles.section} aria-labelledby="ready-made">
        <div className={styles.boxHead}>
          <h2 id="ready-made" className={styles.sectionTitle}>
            {t("dashboards.list.readyMade")}
          </h2>
          <InfoTip label={t("dashboards.list.about")}>{t("dashboards.list.readyNote")}</InfoTip>
        </div>
        <ul className={styles.cards}>
          {readyMades().map((d) => (
            <li key={d.id}>
              <Link href={scopedHref(readyMadeHref(d.id), scope)} className={styles.card}>
                <b>{d.name}</b>
                <span className={styles.cardNote}>{d.description}</span>
              </Link>
            </li>
          ))}
        </ul>
      </section>
      {!data ? (
        error !== null && !isUnauthorized(error) ? (
          <ErrorState what={t("dashboards.list.what")} error={describeError(error)} onRetry={refresh} />
        ) : (
          <LoadingBlock label={t("dashboards.list.loading")} />
        )
      ) : data.dashboards.length === 0 ? (
        <EmptyState
          title={t("dashboards.list.none")}
          actions={
            <ButtonLink variant="k" href={newHref}>
              {t("dashboards.list.new")}
            </ButtonLink>
          }
        >
          {/* The same words as the Shared with list: one company has sites, not customers. */}
          {multi ? t("dashboards.list.noneText") : t("dashboards.list.noneTextOne")}
        </EmptyState>
      ) : (
        <TableBox title={t("dashboards.list.mine")} meta={data.dashboards.length}>
          <DataTable bare label={t("dashboards.list.mine")} columns={columns} rows={data.dashboards} rowKey={(d) => d.id} />
        </TableBox>
      )}
    </Page>
  );
}

/** The page of one dashboard: `?id=` or `?ready=`. */
export function DashboardView() {
  const params = useSearchParams();
  const router = useRouter();
  const { customerId, siteId } = useScope();
  const id = params.get("id");
  const ready = params.get("ready");
  // A new dashboard was `?new=1` here before it had its own address: links and bookmarks still work.
  const isNew = params.get("new") === "1";
  useEffect(() => {
    if (isNew) router.replace(scopedHref(NEW_DASHBOARD_PATH, { customerId, siteId }));
  }, [isNew, router, customerId, siteId]);
  if (isNew) return <LoadingBlock label={t("dashboards.view.loading")} />;
  return <DashboardPage key={`${id}/${ready}`} id={id} ready={ready} isNew={false} />;
}

/** `/dashboards/new/`: the editor of a new dashboard (ADR-0215). */
export function DashboardNew() {
  return <DashboardPage id={null} ready={null} isNew />;
}

/** What the editor changes before Save. */
interface Draft {
  name: string;
  shared_with: Sharing;
  spec: DashboardSpec;
}

const EMPTY: Draft = { name: "", shared_with: { kind: "personal" }, spec: { version: 1, range: "6h", panels: [] } };

/** Where a dashboard can be shared, for `me`: only me, then what it edits. */
function sharingOptions(me: ReturnType<typeof useMe>, servers: Server[], current: Sharing): { value: string; label: string; sharing: Sharing }[] {
  const { sites, customers } = placesOf(servers);
  const options: { value: string; label: string; sharing: Sharing }[] = [
    { value: "personal", label: t("dashboards.sharing.personal"), sharing: { kind: "personal" } },
  ];
  for (const c of customers) {
    if (modifiesCustomer(me, c.id)) options.push({ value: `customer:${c.id}`, label: multiCustomer(me) ? t("dashboards.sharing.customer", { name: c.name }) : t("dashboards.sharing.allSites"), sharing: { kind: "customer", id: c.id } });
  }
  for (const s of sites) {
    if (modifiesSite(me, s.customerId, s.id)) options.push({ value: `site:${s.id}`, label: t("dashboards.sharing.site", { name: s.name }), sharing: { kind: "site", id: s.id } });
  }
  const value = sharingValue(current);
  if (!options.some((o) => o.value === value)) options.push({ value, label: sharingLabel(current, multiCustomer(me)), sharing: current });
  return options;
}

const sharingValue = (s: Sharing) => (s.kind === "personal" ? "personal" : `${s.kind}:${s.id}`);

function DashboardPage({ id, ready, isNew }: { id: string | null; ready: string | null; isNew: boolean }) {
  const me = useMe();
  const router = useRouter();
  const scope = useScope();
  const [params, setParams] = useUrlParams();
  const builtIn = readyMade(ready);
  const valid = isNew || builtIn !== undefined || (id !== null && UUID.test(id));

  // A dashboard just created shows at once, saying it was saved.
  const [saved, setSaved] = useState<Dashboard | null>(() => createdNow(id));
  const [toast, setToast] = useState<string | null>(() => (createdNow(id) ? t("dashboards.view.saved") : null));
  const [loadError, setLoadError] = useState<unknown>(null);
  const [draft, setDraft] = useState<Draft | null>(isNew ? EMPTY : null);
  const [servers, setServers] = useState<Server[] | null>(null);
  const [editing, setEditing] = useState<number | "new" | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ tone: "bad" | "info"; text: string } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [dragged, setDragged] = useState<number | null>(null);
  const flow = usePanelFlow(draft !== null);
  const deleteButton = useRef<HTMLButtonElement>(null);
  const moreMenu = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    if (createdNow(id)) forgetCreated();
  }, [id]);

  // Chosen from the ⋯ menu: the confirmation takes the focus.
  useEffect(() => {
    if (confirmDelete) deleteButton.current?.focus();
  }, [confirmDelete]);

  useEffect(() => {
    if (!id || !UUID.test(id) || isNew) return;
    const controller = new AbortController();
    api.dashboard(id, controller.signal).then(setSaved, (e: unknown) => {
      if (!controller.signal.aborted) setLoadError(e);
    });
    return () => controller.abort();
  }, [id, isNew]);

  // Servers for the editor's lists, once editing starts.
  const isEditing = draft !== null;
  useEffect(() => {
    if (!isEditing || servers) return;
    const controller = new AbortController();
    api.servers(controller.signal).then(
      (list) => setServers(list.servers),
      () => {
        if (!controller.signal.aborted) setServers([]);
      },
    );
    return () => controller.abort();
  }, [isEditing, servers]);

  // The editor takes chosen servers that are gone out of the panels, and says so.
  const known = useMemo(
    () => (servers && servers.length > 0 ? new Set(servers.filter((s) => !s.revoked_at).map((s) => s.id)) : null),
    [servers],
  );
  const cleaned = draft && known ? dropMissingServers(draft.spec, known) : null;
  const editDraft: Draft | null = draft && cleaned ? { ...draft, spec: cleaned.spec } : draft;

  const shown: Draft | null = editDraft ?? (saved ? { name: saved.name, shared_with: saved.shared_with, spec: saved.spec } : null) ??
    (builtIn ? { name: builtIn.name, shared_with: { kind: "personal" }, spec: builtIn.spec } : null);
  const withinKey = JSON.stringify(
    builtIn
      ? scope.customerId
        ? { kind: "customer", id: scope.customerId }
        : { kind: "all" }
      : shown
        ? withinOf(shown.shared_with)
        : { kind: "all" },
  );
  const within = useMemo(() => JSON.parse(withinKey) as Within, [withinKey]);
  const urlRange = params.get("range");
  // Editing shows the period being chosen, the one Save keeps; viewing, the address may override it.
  const range: TimeRangeLabel = !draft && isRange(urlRange) ? urlRange : (shown?.spec.range ?? "6h");
  const panels = shown?.spec.panels ?? [];
  const request = JSON.stringify({ range, within, panels });
  const fetcher = useCallback(
    (signal: AbortSignal) => api.dashboardData(JSON.parse(request) as Parameters<typeof api.dashboardData>[0], signal),
    [request],
  );
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher, {
    intervalMs: DASHBOARD_REFRESH_MS,
    enabled: valid && shown !== null && panels.length > 0,
  });

  useEffect(() => {
    if (shown?.name) document.title = `${shown.name} · MonitorFlow`;
  }, [shown?.name]);

  const choosable = useMemo(() => (servers ? serversWithin(servers, within) : []), [servers, within]);

  const dirty = editDraft !== null && unsaved(editDraft, saved ?? EMPTY);
  useLeavePrompt(dirty);

  if (!valid || (loadError instanceof ApiError && loadError.status === 404)) {
    return (
      <NotFound
        title={t("dashboards.view.notFound")}
        actions={<ButtonLink href={scopedHref(DASHBOARDS_PATH, scope)}>{t("dashboards.view.back")}</ButtonLink>}
      />
    );
  }
  if (!shown) {
    return loadError !== null && !isUnauthorized(loadError) ? (
      <ErrorState what={t("dashboards.view.what")} error={describeError(loadError)} />
    ) : (
      <LoadingBlock label={t("dashboards.view.loading")} />
    );
  }

  const canEdit = saved?.can_edit ?? isNew;
  const byId = new Map(data?.panels.map((p) => [p.id, p]));

  function setPanels(next: Panel[]) {
    if (editDraft) setDraft({ ...editDraft, spec: { ...editDraft.spec, panels: next } });
  }

  function startEditing() {
    if (!saved) return;
    setDraft({ name: saved.name, shared_with: saved.shared_with, spec: saved.spec });
    setMessage(null);
  }

  function cancel() {
    if (isNew) return router.push(scopedHref(DASHBOARDS_PATH, scope));
    setDraft(null);
    setEditing(null);
    setMessage(null);
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!editDraft) return;
    if (!editDraft.name.trim()) return setMessage({ tone: "bad", text: t("dashboards.view.nameRequired") });
    setBusy(true);
    setMessage(null);
    try {
      const body = { name: editDraft.name.trim(), shared_with: editDraft.shared_with, spec: editDraft.spec };
      const result = saved ? await api.updateDashboard(saved.id, { ...body, revision: saved.revision }) : await api.createDashboard(body);
      setSaved(result);
      setDraft(null);
      setEditing(null);
      if (saved) {
        // The saved period is what shows now, not an override from before.
        setParams({ range: null });
        setToast(t("dashboards.view.saved"));
      } else {
        rememberCreated(result);
        router.replace(scopedHref(dashboardHref(result.id), scope));
      }
    } catch (e) {
      setMessage({ tone: "bad", text: describeError(e) });
    } finally {
      setBusy(false);
    }
  }

  async function copy() {
    if (!shown) return;
    setBusy(true);
    try {
      const result = await api.createDashboard({
        name: copyName(shown.name),
        shared_with: { kind: "personal" },
        spec: { ...copySpec(shown.spec, within), range },
      });
      router.push(scopedHref(dashboardHref(result.id), scope));
    } catch (e) {
      setMessage({ tone: "bad", text: describeError(e) });
      setBusy(false);
    }
  }

  async function remove() {
    if (!saved) return;
    setBusy(true);
    try {
      await api.deleteDashboard(saved.id);
      router.push(scopedHref(DASHBOARDS_PATH, scope));
    } catch (e) {
      setMessage({ tone: "bad", text: describeError(e) });
      setBusy(false);
    }
  }

  function onDrop(event: DragEvent, to: number) {
    event.preventDefault();
    if (dragged !== null && dragged !== to) arrange(placePanel(panels, dragged, to));
    setDragged(null);
  }

  /** The panels moved, resized or removed: the note of the last one placed goes. */
  function arrange(next: Panel[]) {
    setPanels(next);
    flow.arranged();
  }

  function openForm(target: number | "new") {
    flow.open(target === "new" ? ADD_KEY : editKey(panels[target]!));
    setEditing(target);
  }

  // The panel form, where it was asked for: in place of the panel it changes, or of Add a panel.
  const panelForm = (target: number | "new") =>
    draft && editing === target && servers ? (
      <PanelFormSlot wide={target !== "new"}>
        <PanelForm
          initial={target === "new" ? newPanel(panels) : panels[target]!}
          isNew={target === "new"}
          servers={choosable}
          within={within}
          range={range}
          onCancel={() => {
            setEditing(null);
            flow.cancel();
          }}
          onDone={(panel) => {
            setPanels(target === "new" ? [...panels, panel] : panels.map((p, i) => (i === target ? panel : p)));
            setEditing(null);
            flow.done(panel, target === "new" ? "added" : "changed");
          }}
        />
      </PanelFormSlot>
    ) : null;

  // Viewing, a range is a look at another period, kept in the address; the star marks the dashboard's own.
  const rangeButtons = (
    <div className={styles.ranges} role="group" aria-label={t("dashboards.view.range")}>
      {RANGES.map((r) => (
        <Button
          key={r}
          size="small"
          aria-pressed={r === range}
          title={r === shown.spec.range ? t("dashboards.view.defaultRange") : undefined}
          onClick={() => setParams({ range: r === shown.spec.range ? null : r })}
        >
          {rangeLabel(r)}
          {r === shown.spec.range && <DefaultMark />}
        </Button>
      ))}
    </div>
  );

  const listHref = scopedHref(DASHBOARDS_PATH, scope);
  // Copy and Delete for those who may change it; a dashboard they cannot change keeps Copy in sight.
  const menu: RowMenuItem[] =
    canEdit && saved
      ? [
          ...(draft ? [] : [{ label: t("dashboards.view.copy"), onSelect: () => void copy() }]),
          { label: t("dashboards.view.delete"), danger: true, onSelect: () => setConfirmDelete(true) },
        ]
      : [];
  const deleteBox = confirmDelete && saved && (
    <div className={styles.confirm} role="group" aria-label={t("dashboards.view.deleteGroup")}>
      <span>{t("dashboards.view.deleteText", { name: saved.name })}</span>
      <Button
        onClick={() => {
          setConfirmDelete(false);
          moreMenu.current?.querySelector("button")?.focus();
        }}
        disabled={busy}
      >
        {t("dashboards.view.cancel")}
      </Button>
      <Button ref={deleteButton} variant="danger" onClick={() => void remove()} disabled={busy}>
        {t("dashboards.view.deleteNamed", { name: saved.name })}
      </Button>
    </div>
  );
  const banner = message && <Banner tone={message.tone}>{message.text}</Banner>;

  const header = draft ? (
    <>
      <DashboardEditBar
        heading={isNew ? t("dashboards.view.new") : t("dashboards.view.editing", { name: saved?.name ?? draft.name })}
        backHref={listHref}
        name={draft.name}
        onName={(name) => setDraft({ ...draft, name })}
        dirty={dirty}
        busy={busy}
        panelOpen={editing === null ? null : editing === "new" ? "new" : "edit"}
        onSave={(e) => void save(e)}
        onCancel={cancel}
        onLeave={() => router.push(listHref)}
        onDropPanel={() => {
          setEditing(null);
          flow.cancel();
        }}
        menu={menu}
        menuRef={moreMenu}
        error={banner}
      >
        {deleteBox}
      </DashboardEditBar>
      <EditSettings>
        <label className={admin.field}>
          {t("dashboards.view.sharedWith")}
          <select
            className={fieldClass}
            value={sharingValue(draft.shared_with)}
            onChange={(e) => {
              const option = sharingOptions(me, servers ?? [], draft.shared_with).find((o) => o.value === e.target.value);
              if (option) setDraft({ ...draft, shared_with: option.sharing });
            }}
          >
            {sharingOptions(me, servers ?? [], draft.shared_with).map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
          {/* "Only me" says it all; a shared one adds who may change it. */}
          {draft.shared_with.kind !== "personal" && <span className={admin.fieldNote}>{t("dashboards.view.everyone")}</span>}
        </label>
        <PeriodChoice value={draft.spec.range} onChange={(r) => setDraft({ ...draft, spec: { ...draft.spec, range: r } })} />
      </EditSettings>
    </>
  ) : (
    <>
      <Link href={listHref} className={styles.back}>
        ← {t("dashboards.list.title")}
      </Link>
      <PageHeader
        title={shown.name}
        status={
          <Label tone="neutral">
            {builtIn ? t("dashboards.view.readyMade") : sharingLabel(saved?.shared_with ?? shown.shared_with, multiCustomer(me))}
          </Label>
        }
        meta={panels.length > 0 ? <RefreshLine updatedAt={updatedAt} stale={stale} intervalMs={DASHBOARD_REFRESH_MS} /> : undefined}
        actions={
          <>
            {panels.length > 0 && rangeButtons}
            {panels.length > 0 && (saved || builtIn) && (
              <ButtonLink href={scopedHref(displayHref(saved ? { id: saved.id } : { ready: builtIn!.id }), scope)}>
                {t("dashboards.view.show")}
              </ButtonLink>
            )}
            {canEdit && <Button onClick={startEditing}>{t("dashboards.view.edit")}</Button>}
            {menu.length > 0 ? (
              <MoreMenu ref={moreMenu} items={menu} disabled={busy} />
            ) : (
              <Button onClick={() => void copy()} disabled={busy}>
                {t("dashboards.view.copy")}
              </Button>
            )}
          </>
        }
      />
      {deleteBox}
      {banner}
    </>
  );

  return (
    <Page>
      <div className={`${styles.contents} ${styles.palette}`}>
        {header}
        {cleaned && cleaned.dropped > 0 && (
          <Banner tone="info">
            {t("dashboards.view.dropped", { count: cleaned.dropped })}
          </Banner>
        )}
        {stale && updatedAt && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
        {!data && error !== null && !isUnauthorized(error) && <Banner tone="bad">{t("dashboards.view.panelsFailed", { error: describeError(error) })}</Banner>}

        {draft && panels.length === 0 && editing === null && (
          <section className={styles.section} aria-labelledby="start-from">
            <div className={styles.boxHead}>
              <h2 id="start-from" className={styles.sectionTitle}>
                {t("dashboards.view.startFrom")}
              </h2>
              <InfoTip label={t("dashboards.list.about")}>{t("dashboards.view.startNote")}</InfoTip>
            </div>
            <ul className={styles.cards}>
              {readyMades().map((d) => (
                <li key={d.id}>
                  <button
                    type="button"
                    className={styles.card}
                    onClick={() => editDraft && setDraft({ ...editDraft, name: editDraft.name || d.name, spec: d.spec })}
                  >
                    <b>{d.name}</b>
                    <span className={styles.cardNote}>{d.description}</span>
                  </button>
                </li>
              ))}
            </ul>
          </section>
        )}
        {panels.length === 0 && editing === "new" ? (
          panelForm("new")
        ) : panels.length === 0 ? (
          <EmptyState
            title={t("dashboards.view.noPanels")}
            actions={
              draft ? (
                <Button variant="k" data-flow={ADD_KEY} onClick={() => openForm("new")} disabled={!servers}>
                  {isNew ? t("dashboards.view.orAdd") : t("dashboards.view.addPanel")}
                </Button>
              ) : (
                canEdit && <Button onClick={startEditing}>{t("dashboards.view.edit")}</Button>
              )
            }
          >
            {t("dashboards.view.noPanelsText")}
          </EmptyState>
        ) : (
          <div className={styles.grid}>
            {panels.map((panel, index) =>
              editing === index ? (
                <Fragment key={panel.id}>{panelForm(index)}</Fragment>
              ) : (
                <div
                  key={panel.id}
                  className={`${styles[`w${panel.width}`]} ${cellClass}`}
                  data-panel={panel.id}
                  data-placed={flow.placed?.id === panel.id && flow.placed.outlined ? "" : undefined}
                  draggable={draft !== null && editing === null}
                  onDragStart={() => setDragged(index)}
                  onDragOver={(e) => draft && e.preventDefault()}
                  onDrop={(e) => onDrop(e, index)}
                  data-dragging={dragged === index || undefined}
                >
                  {draft && flow.placed?.id === panel.id && <PlacedNote verb={flow.placed.verb} />}
                  <DashboardPanel panel={panel} data={byId.get(panel.id)} window={data} scope={scope} />
                  {draft && (
                    <PanelTools
                      panel={panel}
                      first={index === 0}
                      last={index === panels.length - 1}
                      disabled={editing !== null}
                      canEdit={servers !== null}
                      onEdit={() => openForm(index)}
                      onMove={(delta) => arrange(movePanel(panels, index, delta))}
                      onWidth={(width) => arrange(panels.map((p, i) => (i === index ? { ...p, width } : p)))}
                      onRemove={() => {
                        arrange(panels.filter((_, i) => i !== index));
                        flow.removed(panel, panels[index + 1] ?? panels[index - 1]);
                      }}
                    />
                  )}
                </div>
              ),
            )}
          </div>
        )}
        {draft && panels.length > 0 && editing === "new" && panelForm("new")}
        {draft && panels.length > 0 && editing !== "new" && (
          <div className={styles.addRow}>
            <Button
              variant="k"
              data-flow={ADD_KEY}
              onClick={() => openForm("new")}
              disabled={!servers || editing !== null || panels.length >= MAX_PANELS}
            >
              {t("dashboards.view.addPanel")}
            </Button>
            {panels.length >= MAX_PANELS && <span className={styles.muted}>{t("dashboards.view.maxPanels", { max: MAX_PANELS })}</span>}
          </div>
        )}
        {draft && <PanelStatus said={flow.said} />}
        {draft && panels.length > 1 && <p className={admin.footnote}>{t("dashboards.view.footnote")}</p>}
        {!draft && saved?.can_link && <DisplayLinks dashboard={saved} />}
        <Toast message={toast} onClose={() => setToast(null)} />
      </div>
    </Page>
  );
}
