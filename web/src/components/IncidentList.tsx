"use client";

import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { type ReactNode, useCallback, useEffect, useId, useMemo, useState } from "react";

import { t } from "@/i18n";
import { type EffectiveSensor, type Incident, type Server, type Site, api, describeError, isUnauthorized } from "@/lib/api";
import { type IncidentFilters, apiQuery, filtersFromQuery, incidentTitle, isOffline } from "@/lib/incidents";
import { administersEverything, modifiesSite, multiCustomer, multiSite, useMe } from "@/lib/me";
import { NOTIFICATIONS_PATH, incidentPageHref, incidentPeerHref, incidentsHref } from "@/lib/routes";
import { type Scope, scopedHref, useScope } from "@/lib/scope";
import { incidentValue } from "@/lib/rules";
import { seriesTitle, sensorOf } from "@/lib/sensors";
import { RowMenu } from "@/components/ui/RowMenu";
import { type Selection, oncePer, useBulkRunner, useSelection } from "@/lib/bulk";
import { usePolledData } from "@/lib/usePolledData";
import { replaceParams } from "@/lib/urlState";
import { Button, ButtonLink } from "@/components/ui/Button";
import { BulkBar, SelectBox } from "@/components/ui/BulkBar";
import { cx } from "@/components/ui/cx";
import { FilterBar, NoMatches } from "@/components/ui/FilterBar";
import { Page } from "@/components/ui/Page";
import { TabPanel, Tabs } from "@/components/ui/Tabs";
import { Banner, EmptyState, ErrorState, LoadingBlock, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { formatDay, formatDuration, formatExact, formatSince } from "@/components/ui/time";

import { AcknowledgeButton } from "./AcknowledgeButton";
import { type SilencePeriod, useBulkSilence } from "./BulkSilence";
import { type Pause, PauseButton } from "./PauseButton";
import styles from "./IncidentList.module.css";

/** A threshold incident's value; offline ones have none. */
const value = (i: Incident, v: number) => (isOffline(i) ? "" : incidentValue(i, v));

/** The first unit of a duration, as the list's last column: "10 d", "4 h", "20 min". */
export function shortDuration(seconds: number): string {
  return formatDuration(seconds).split(" ").slice(0, 2).join(" ");
}

/** Incidents per "Load more". */
export const PAGE_SIZE = 50;
/** The API's largest page, which caps how far "Load more" goes. */
const MAX_LIMIT = 500;
/** A section longer than this gathers incidents of one kind under a line each. */
export const GROUP_FROM = 10;
/** Incidents of one kind that make a group. */
const GROUP_MIN = 3;
/** Rows an opened group shows before "+ 12 others". */
const GROUP_PREVIEW = 5;

/** The incidents list for the page's query string, which holds its filters. */
export function IncidentsView() {
  const search = useSearchParams().toString();
  const filters = useMemo(() => filtersFromQuery(new URLSearchParams(search)), [search]);
  // New filters start from the first page instead of extending the old list.
  return <IncidentList key={search} filters={filters} />;
}

interface Loaded {
  incidents: Incident[];
  more: boolean;
}

/** Sites of the scope's customer; null is every site. */
function scopeSites(scope: Scope, sites: Site[]): Set<string> | null {
  if (scope.siteId) return new Set([scope.siteId]);
  if (!scope.customerId) return null;
  return new Set(sites.filter((s) => s.customer_id === scope.customerId).map((s) => s.id));
}

type SectionKey = "critical" | "warning" | "resolved";

const SECTIONS = [
  { key: "critical", title: "incidents.list.critical", select: "incidents.list.selectCritical", holds: (i: Incident) => i.state === "open" && i.severity === "critical" },
  { key: "warning", title: "incidents.list.warning", select: "incidents.list.selectWarning", holds: (i: Incident) => i.state === "open" && i.severity === "warning" },
  { key: "resolved", title: "incidents.list.resolved", select: "incidents.list.selectResolved", holds: (i: Incident) => i.state === "resolved" },
] as const;

/** One incident, or several of one kind under one line. */
type Item = { kind: "row"; incident: Incident } | { kind: "group"; key: string; name: string; incidents: Incident[] };

/** The kind of check an incident is about, without its instance: "Disk used", "Offline". */
const kindOf = (i: Incident) => (isOffline(i) ? "offline" : i.metric);
const kindName = (i: Incident) => (isOffline(i) ? t("incidents.offline") : seriesTitle(undefined, i.metric, ""));

/**
 * A short section lists its incidents one by one; a long one gathers
 * three or more of a kind under one line, in the order the first of each
 * came (the API's: newest first).
 */
export function itemsOf(incidents: Incident[]): Item[] {
  if (incidents.length <= GROUP_FROM) return incidents.map((incident) => ({ kind: "row", incident }));
  const byKind = new Map<string, Incident[]>();
  for (const i of incidents) byKind.set(kindOf(i), [...(byKind.get(kindOf(i)) ?? []), i]);
  const items: Item[] = [];
  const done = new Set<string>();
  for (const i of incidents) {
    const key = kindOf(i);
    const same = byKind.get(key) ?? [];
    if (same.length < GROUP_MIN) items.push({ kind: "row", incident: i });
    else if (!done.has(key)) {
      done.add(key);
      items.push({ kind: "group", key, name: kindName(i), incidents: same });
    }
  }
  return items;
}

export function IncidentList({ filters }: { filters: IncidentFilters }) {
  const scope = useScope();
  const [limit, setLimit] = useState(PAGE_SIZE);
  const [sites, setSites] = useState<Site[]>([]);
  const [servers, setServers] = useState<Server[]>([]);
  const [search, setSearch] = useState("");

  // Filter choices and customer names load once; a failure leaves the choices in the URL.
  useEffect(() => {
    const controller = new AbortController();
    api.sites(controller.signal).then((r) => setSites(r.sites), () => {});
    api.servers(controller.signal).then((r) => setServers(r.servers), () => {});
    return () => controller.abort();
  }, []);

  const fetcher = useCallback(
    async (signal: AbortSignal): Promise<Loaded> => {
      const page = await api.incidents({ ...apiQuery(filters), limit }, signal);
      return { incidents: page.incidents, more: page.next_cursor !== null };
    },
    [filters, limit],
  );
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher);
  async function acknowledge(ids: string[], note: string) {
    await api.acknowledgeIncidents(ids, note);
    refresh();
  }
  const selection = useSelection();
  const rowName = (i: Incident) => t("incidents.bulk.row", { title: incidentTitle(i), host: i.hostname });
  const bulk = useBulkRunner<Incident>(selection, (i) => i.id, rowName, refresh);

  const me = useMe();
  const inScope = scopeSites(scope, sites);
  const visible = (i: Incident) => !inScope || inScope.has(i.site_id);
  const customers = new Map(sites.map((s) => [s.id, s.customer_name]));
  const customerIds = new Map(sites.map((s) => [s.id, s.customer_id]));
  const place = (i: Incident) => [multiSite(me) && i.site_name, multiCustomer(me) && customers.get(i.site_id)].filter(Boolean).join(" · ");
  const words = search.trim().toLocaleLowerCase();
  // The search looks through the incidents loaded: the API has no text search.
  const found = (i: Incident) =>
    !words || [incidentTitle(i), i.hostname, place(i)].some((text) => text.toLocaleLowerCase().includes(words));
  const all = data?.incidents.filter(visible) ?? [];
  const incidents = all.filter(found);
  const now = updatedAt ?? new Date();
  const filtered = Boolean(
    filters.severity || filters.serverId || filters.groupId || (filters.siteId && !scope.siteId),
  );
  // Open or History tab; a notification's incidents (`all`) have no tab, their banner says what they are.
  const history = filters.state === "all" ? null : filters.state === "resolved";

  const siteChoices = sites.filter((s) => !scope.customerId || s.customer_id === scope.customerId);
  const serverChoices = servers
    .filter((s) => (!scope.customerId || s.customer_id === scope.customerId) && (!filters.siteId || s.site_id === filters.siteId))
    .sort((a, b) => a.hostname.localeCompare(b.hostname, "en", { numeric: true }));

  // Checked rows a filter or a refresh took away are out of reach.
  const chosen = incidents.filter((i) => selection.selected.has(i.id));
  // One at a time, so each succeeds or fails on its own (the route refuses a whole batch for one read-only site).
  const acknowledgeChosen = (note: string) =>
    bulk.run(chosen, {
      done: (count) => t("incidents.bulk.acknowledged", { count }),
      skipped: (count) => t("incidents.bulk.alreadyAcknowledged", { count }),
      allowed: (i) => i.state !== "open" || Boolean(i.acknowledged_at) || Boolean(i.can_acknowledge),
      act: async (i) => {
        if (i.state !== "open" || i.acknowledged_at) return "skipped";
        const { acknowledged } = await api.acknowledgeIncidents([i.id], note);
        return acknowledged.length > 0 ? "done" : "skipped";
      },
    });

  const writable = (i: Incident) => modifiesSite(me, i.customer_id ?? customerIds.get(i.site_id) ?? "", i.site_id);

  // Its server, or its relay for a relay's offline incident: once each, however many incidents share it.
  function silenceChosen(period: SilencePeriod) {
    const silence = oncePer(
      (i: Incident) => i.server_id ?? i.relay_id ?? i.id,
      async (i) => {
        const target = i.server_id
          ? { scope: "server" as const, target_id: i.server_id }
          : { scope: "relay" as const, target_id: i.relay_id ?? "" };
        await api.createSilence({ ...target, ...period });
        return "done" as const;
      },
    );
    return bulk.run(chosen, {
      done: (count) => t("incidents.bulk.silenced", { count }),
      skipped: (count) => t("incidents.bulk.alreadyResolved", { count }),
      allowed: writable,
      act: async (i) => (i.state === "open" ? silence(i) : "skipped"),
    });
  }
  const silenceMenu = useBulkSilence(t("incidents.bulk.silenceSubmit"), silenceChosen, (choice) =>
    t("incidents.bulk.silenceItem", { choice }),
  );

  /**
   * Pauses the check that opened each incident (ADR-0151), found from its
   * server's sensors as the Sensors tab does: once per check however many
   * of its incidents are checked. Offline incidents have no check.
   */
  function pauseChosen(pause: Pause) {
    const sensors = new Map<string, Promise<EffectiveSensor[]>>();
    const sensorsOf = (id: string) => {
      let list = sensors.get(id);
      if (!list) {
        list = api.serverSensors(id).then((r) => r.sensors);
        sensors.set(id, list);
      }
      return list;
    };
    const calls = new Map<string, Promise<unknown>>();
    return bulk.run(chosen, {
      done: (count) => t("incidents.bulk.paused", { count }),
      skipped: (count) => t("incidents.bulk.nothingToPause", { count }),
      allowed: writable,
      act: async (i) => {
        if (i.state !== "open" || !i.server_id || isOffline(i)) return "skipped";
        const sensor = sensorOf(await sensorsOf(i.server_id), i.metric);
        if (!sensor) return "skipped";
        const check = { name: sensor.name, instance: sensor.instance };
        const key = `${i.server_id}\t${check.name}\t${check.instance}`;
        let call = calls.get(key);
        if (!call) {
          call = api.createSilence({ scope: "server", target_id: i.server_id, ...pause, checks: [check] });
          calls.set(key, call);
        }
        await call;
        return "done";
      },
    });
  }

  const row = (i: Incident) => (
    <IncidentRow
      key={i.id}
      incident={i}
      now={now}
      place={place(i)}
      scope={scope}
      label={t("ui.bulk.selectRow", { name: rowName(i) })}
      selection={selection}
    />
  );

  const acknowledgeable = all.filter((i) => i.state === "open" && i.can_acknowledge && !i.acknowledged_at);
  const body = (
    <>
      <FilterBar
        filters={[
          {
            name: "severity",
            label: t("incidents.filter.severity"),
            options: [
              { value: "critical", label: t("sensors.severity.critical") },
              { value: "warning", label: t("sensors.severity.warning") },
            ],
          },
          ...(scope.siteId || !multiSite(me) ? [] : [{ name: "site", label: t("incidents.filter.site"), options: siteChoices.map((s) => ({ value: s.id, label: s.name })) }]),
          { name: "server", label: t("incidents.filter.server"), options: serverChoices.map((s) => ({ value: s.id, label: s.hostname })) },
        ]}
        // Another site's server would match nothing.
        onChange={(next) => next.get("site") !== (filters.siteId ?? null) && next.get("server") && replaceParams({ server: null })}
      />
      {stale && updatedAt && (
        <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />
      )}
      {filters.groupId && (
        <Banner tone="info">
          {t("incidents.group.banner")}{" "}
          <Link href={scopedHref(incidentsHref({ ...filters, groupId: null, state: "open" }), scope)}>{t("incidents.group.showAll")}</Link>
          {acknowledgeable.length > 1 && (
            <>
              {" "}
              <AcknowledgeButton
                size="small"
                variant="k"
                label={t("incidents.group.acknowledgeAll", { count: acknowledgeable.length })}
                onAcknowledge={(note) => acknowledge(acknowledgeable.map((i) => i.id), note)}
                describeError={describeError}
              />
            </>
          )}
        </Banner>
      )}
      {!data ? (
        error !== null && !isUnauthorized(error) ? (
          <ErrorState what={t("incidents.load.list")} error={describeError(error)} onRetry={refresh} />
        ) : (
          <LoadingBlock label={t("incidents.loading")} />
        )
      ) : all.length === 0 ? (
        filtered ? (
          <NoMatches names={["severity", "server", "group", ...(scope.siteId ? [] : ["site"])]}>
            {t("incidents.noMatch")}
          </NoMatches>
        ) : (
          <EmptyState
            actions={
              administersEverything(me) ? (
                <ButtonLink href={NOTIFICATIONS_PATH}>{t("incidents.setUpNotifications")}</ButtonLink>
              ) : (
                <ButtonLink href={scopedHref("/", scope)}>{t("incidents.backToFleet")}</ButtonLink>
              )
            }
          >
            {history ? t("incidents.history.empty") : t("incidents.empty")}
          </EmptyState>
        )
      ) : incidents.length === 0 ? (
        <EmptyState actions={<Button onClick={() => setSearch("")}>{t("incidents.list.clearSearch")}</Button>}>
          {t("incidents.list.noSearchMatch", { text: search.trim() })}
        </EmptyState>
      ) : (
        // One block, so the bar floats over the sections only.
        <div className={styles.list}>
          {SECTIONS.map((section) => {
            const held = incidents.filter(section.holds);
            return (
              held.length > 0 && (
                <IncidentSection
                  key={section.key}
                  tone={section.key}
                  title={t(section.title)}
                  selectLabel={t(section.select)}
                  incidents={held}
                  selection={selection}
                  row={row}
                />
              )
            );
          })}
          {data.more && limit < MAX_LIMIT && (
            <div>
              <Button onClick={() => setLimit((n) => Math.min(MAX_LIMIT, n + PAGE_SIZE))}>{t("ui.table.loadMore")}</Button>
            </div>
          )}
          <div className={styles.bulk}>
            <BulkBar count={chosen.length} onClear={selection.clear} summary={bulk.summary} onDismiss={bulk.dismiss}>
              <AcknowledgeButton
                size="small"
                variant="k"
                name={t("incidents.bulk.acknowledgeName", { count: chosen.length })}
                disabled={bulk.busy}
                onAcknowledge={acknowledgeChosen}
                describeError={describeError}
              />
              <PauseButton
                name={t("incidents.bulk.pauseName", { count: chosen.length })}
                disabled={bulk.busy}
                onPause={pauseChosen}
                describeError={describeError}
              />
              <RowMenu label={t("incidents.bulk.moreName", { count: chosen.length })} disabled={bulk.busy} items={silenceMenu.items} />
              {silenceMenu.form}
            </BulkBar>
          </div>
        </div>
      )}
    </>
  );
  return (
    <Page>
      <PageHeader
        title={
          <>
            {t("incidents.title")}
            {data && (
              <span className={styles.titleCount}>
                {" "}
                {all.length}
                {data.more ? "+" : ""}
              </span>
            )}
          </>
        }
        // The search sits in the header's own row, not in `actions`, so
        // that a phone gives it the whole width under the title.
        status={
          <label className={styles.search}>
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
              <circle cx="11" cy="11" r="7" />
              <path d="m20 20-3.5-3.5" />
            </svg>
            <input
              type="search"
              aria-label={t("incidents.list.search")}
              placeholder={t("incidents.list.searchPlaceholder")}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
          </label>
        }
        meta={<RefreshLine updatedAt={updatedAt} stale={stale} />}
      />
      {history === null ? (
        body
      ) : (
        <>
          <Tabs
            idBase="incidents"
            label={t("incidents.tabs.label")}
            tabs={[
              { id: "open", label: t("incidents.tabs.open") },
              { id: "history", label: t("incidents.tabs.history") },
            ]}
            selected={history ? "history" : "open"}
            onSelect={(id) => replaceParams({ state: id === "history" ? "resolved" : null })}
          />
          <TabPanel idBase="incidents" id={history ? "history" : "open"}>
            <div className={styles.panel}>{body}</div>
          </TabPanel>
        </>
      )}
    </Page>
  );
}

/** Critical, Warnings or Resolved: a box with a line to check them all, then rows and groups. */
function IncidentSection({
  tone,
  title,
  selectLabel,
  incidents,
  selection,
  row,
}: {
  tone: SectionKey;
  title: string;
  selectLabel: string;
  incidents: Incident[];
  selection: Selection;
  row: (i: Incident) => ReactNode;
}) {
  const id = useId();
  return (
    <section className={cx(styles.box, styles[`box-${tone}`])} aria-labelledby={id}>
      <div className={styles.head}>
        <SelectBox label={selectLabel} keys={incidents.map((i) => i.id)} selected={selection.selected} onChange={selection.change} />
        <h2 id={id} className={cx(styles.headTitle, styles[`text-${tone}`])}>
          {title}
        </h2>
        <span className={styles.headCount}>{incidents.length}</span>
      </div>
      <ul className={styles.rows}>
        {itemsOf(incidents).map((item) =>
          item.kind === "row" ? row(item.incident) : <IncidentGroup key={item.key} name={item.name} incidents={item.incidents} tone={tone} selection={selection} row={row} />,
        )}
      </ul>
    </section>
  );
}

/** Incidents of one kind under one line: closed at first, then the first five, then all. */
function IncidentGroup({
  name,
  incidents,
  tone,
  selection,
  row,
}: {
  name: string;
  incidents: Incident[];
  tone: SectionKey;
  selection: Selection;
  row: (i: Incident) => ReactNode;
}) {
  const [shown, setShown] = useState<"none" | "some" | "all">("none");
  const listId = useId();
  const rows = shown === "all" ? incidents : shown === "some" ? incidents.slice(0, GROUP_PREVIEW) : [];
  const rest = incidents.length - rows.length;
  return (
    <li className={styles.group}>
      <div className={styles.groupHead}>
        <SelectBox
          label={t("incidents.list.selectGroup", { count: incidents.length, name })}
          keys={incidents.map((i) => i.id)}
          selected={selection.selected}
          onChange={selection.change}
        />
        <button
          type="button"
          className={styles.groupToggle}
          aria-expanded={shown !== "none"}
          aria-controls={listId}
          onClick={() => setShown(shown === "none" ? "some" : "none")}
        >
          <span className={styles.chevron} aria-hidden="true">
            {shown === "none" ? "▸" : "▾"}
          </span>
          <span className={styles.groupName}>{name}</span>{" "}
          <span className={cx(styles.groupCount, styles[`text-${tone}`])}>{incidents.length}</span>
        </button>
      </div>
      <ul id={listId} className={styles.rows}>
        {rows.map(row)}
      </ul>
      {shown !== "none" && rest > 0 && (
        <button type="button" className={styles.more} onClick={() => setShown("all")}>
          {t("incidents.list.others", { count: rest })}
        </button>
      )}
    </li>
  );
}

/** One incident: its box, tone, title, where, last value, how long, and who is on it. */
function IncidentRow({
  incident: i,
  now,
  place,
  scope,
  label,
  selection,
}: {
  incident: Incident;
  now: Date;
  place: string;
  scope: Scope;
  label: string;
  selection: Selection;
}) {
  const open = i.state === "open";
  const opened = new Date(i.opened_at);
  const lasted = ((i.resolved_at ? Date.parse(i.resolved_at) : now.getTime()) - opened.getTime()) / 1000;
  const severity = t(`sensors.severity.${i.severity}`);
  const when = formatDay(opened, now);
  const age = open
    ? t("incidents.list.openFor", { when, duration: formatDuration(lasted) })
    : t("incidents.list.lasted", { when, resolved: formatSince(new Date(i.resolved_at ?? i.opened_at), now), duration: formatDuration(lasted) });
  const peak = i.peak_value !== null && i.peak_value !== i.last_value ? t("incidents.peak", { value: value(i, i.peak_value) }) : null;
  const acknowledged = open && i.acknowledged_at;
  return (
    <li className={cx(styles.row, !open && styles.resolved, selection.selected.has(i.id) && styles.selected)}>
      <SelectBox label={label} keys={[i.id]} selected={selection.selected} onChange={selection.change} />
      <span className={cx(styles.dot, open ? styles[`dot-${i.severity}`] : styles.dotResolved)} role="img" aria-label={open ? severity : t("incidents.was", { severity })} />
      <span className={styles.title}>
        <Link href={scopedHref(incidentPageHref(i), scope)} className={styles.titleLink}>
          {incidentTitle(i)}
        </Link>
        {i.silenced_until ? (
          <>
            {" "}
            <span className={styles.tag}>{i.in_maintenance ? t("incidents.inMaintenance") : t("incidents.silenced")}</span>{" "}
            <span className={styles.small}>{t("incidents.silencedUntil", { when: formatDay(new Date(i.silenced_until), now) })}</span>
          </>
        ) : (
          !open && i.silenced && (
            <>
              {" "}
              <span className={styles.tag}>{t("incidents.wasSilenced")}</span>
            </>
          )
        )}
      </span>
      <span className={styles.server}>
        <Link href={scopedHref(incidentPeerHref(i), scope)}>{i.hostname}</Link>
        {place && <span className={styles.small}> · {place}</span>}
      </span>
      <span className={styles.value} title={peak ?? undefined}>
        {value(i, i.last_value)}
        {peak && <span className="visually-hidden"> ({peak})</span>}
      </span>
      <span className={styles.age}>
        <time dateTime={i.opened_at} title={`${formatExact(opened)} · ${age}`}>
          {open ? shortDuration(lasted) : formatSince(new Date(i.resolved_at ?? i.opened_at), now)}
        </time>
        <span className="visually-hidden">{age}</span>
        {acknowledged && (
          <>
            <span className={styles.owner} aria-hidden="true" title={i.acknowledged_note ?? undefined}>
              {i.acknowledged_by ?? t("incidents.someone")}
            </span>
            <span className="visually-hidden">
              {t("incidents.acknowledgedBy", {
                name: i.acknowledged_by ?? t("incidents.someone"),
                when: formatSince(new Date(i.acknowledged_at!), now),
              }).replace(/^ · /, "")}
              {i.acknowledged_note && `: ${i.acknowledged_note}`}
            </span>
          </>
        )}
      </span>
    </li>
  );
}
