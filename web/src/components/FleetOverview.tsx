"use client";

import { useCallback, useEffect, useState } from "react";

import { t } from "@/i18n";
import { type Server, type TagColor, api, describeError, isUnauthorized } from "@/lib/api";
import { updateAvailable } from "@/lib/agentVersion";
import { formatOs } from "@/lib/format";
import { useBulkRunner, useSelection } from "@/lib/bulk";
import { administersCustomer, modifiesSite, multiCustomer, multiSite, useMe } from "@/lib/me";
import { ADD_DEVICE_PATH, DISCOVERY_PATH, serverHref, TOKENS_PATH } from "@/lib/routes";
import { type Scope, scopedHref, useScope } from "@/lib/scope";
import { isPresence, isServerState, type Presence, PRESENCES, presence, serverState } from "@/lib/serverState";
import { REFRESH_MS, usePolledData } from "@/lib/usePolledData";
import { useUrlParams } from "@/lib/urlState";
import { Button, ButtonLink } from "@/components/ui/Button";
import { BulkBar } from "@/components/ui/BulkBar";
import { cx } from "@/components/ui/cx";
import { type Column, DataTable, PrimaryCell, useUrlSort } from "@/components/ui/DataTable";
import { NoMatches } from "@/components/ui/FilterBar";
import { Page } from "@/components/ui/Page";
import { EmptyState, ErrorState, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { RelativeTime } from "@/components/ui/RelativeTime";
import { RowMenu } from "@/components/ui/RowMenu";
import { STATUS_TONES, statusWord } from "@/components/ui/StatusLabel";

import { BulkSilence, type SilencePeriod } from "./BulkSilence";
import { FleetAdminActions } from "./FleetAdminActions";
import { type FleetChip, FleetFilters } from "./FleetFilters";
import styles from "./FleetOverview.module.css";
import { type FleetGroup, FleetTable } from "./FleetTable";

// Other pages import the interval from here.
export { REFRESH_MS };

/** A server, whether it can be reached and whether its agent is behind. */
interface Row {
  key: string;
  presence: Presence;
  /** The release its agent could update to, when it runs an older one. */
  behind: string | null;
  server: Server;
}

/** What a server runs, for the quick filters: Linux, Windows or a device. */
type Platform = "linux" | "windows" | "device";
const PLATFORMS: readonly Platform[] = ["linux", "windows", "device"];
const platform = (s: Server): Platform => (s.kind === "device" ? "device" : s.os_family === "windows" ? "windows" : "linux");

/** The quick filter `show`: a presence, `behind` or a platform. */
const SHOW = "show";

function inScope(item: { customer_id?: string; site_id: string }, scope: Scope): boolean {
  return (!scope.customerId || item.customer_id === scope.customerId) && (!scope.siteId || item.site_id === scope.siteId);
}

function toRows(servers: Server[], latest: string | null): Row[] {
  return servers.map((server) => ({
    key: server.id,
    presence: presence(server),
    behind: server.kind !== "device" && updateAvailable(server.agent_version, latest) ? latest : null,
    server,
  }));
}

const byName = new Intl.Collator("en", { numeric: true });

/** Tags shown as quick filters; the others are in the "More tags" list (ADR-0240). */
const QUICK_TAGS = 6;

/** The tags the servers carry, each with how many carry it, the most used first, then by name. */
function fleetTags(rows: Row[]): { id: string; name: string; color: TagColor; total: number }[] {
  const byId = new Map<string, { id: string; name: string; color: TagColor; total: number }>();
  for (const r of rows) {
    for (const g of r.server.tags ?? []) {
      const seen = byId.get(g.id);
      if (seen) seen.total += 1;
      else byId.set(g.id, { id: g.id, name: g.name, color: g.color, total: 1 });
    }
  }
  return [...byId.values()].sort((a, b) => b.total - a.total || byName.compare(a.name, b.name));
}
const offlineFirst = (a: Row, b: Row) =>
  PRESENCES.indexOf(a.presence) - PRESENCES.indexOf(b.presence) || byName.compare(a.server.hostname, b.server.hostname);
/** Whatever cannot be reached, or waits for its agent, needs a look. */
const groupOf = (r: Row): FleetGroup => (r.presence === "online" ? "online" : "look");

/** What the search matches: name, system, site, address, tags. */
const haystack = (r: Row) =>
  [
    r.server.hostname,
    r.server.peer_id,
    formatOs(r.server.os_family, r.server.os_version),
    r.server.site_name,
    r.server.address ?? "",
    ...(r.server.tags ?? []).map((g) => g.name),
  ]
    .join(" ")
    .toLowerCase();

function matchesShow(r: Row, show: string | null): boolean {
  if (!show) return true;
  if (show === "behind") return r.behind !== null;
  if (isPresence(show)) return r.presence === show;
  return (PLATFORMS as readonly string[]).includes(show) ? platform(r.server) === show : true;
}

/**
 * The fleet (ADR-0204): quick filters with their counts and a search, then
 * every server in one table, those that need a look first, then those
 * online; each one online or offline (ADR-0197), its agent marked when a
 * newer release waits. Its incidents are on the Incidents page and its own
 * page. Refreshes every 15 s.
 */
export function FleetOverview() {
  const scope = useScope();
  const me = useMe();
  const [params] = useUrlParams();
  const [sort, setSort] = useUrlSort();
  const fetcher = useCallback((signal: AbortSignal) => api.servers(signal), []);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher);
  // The release agents update to, as a server's page shows it; any user reads it.
  const [latest, setLatest] = useState<string | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    api.agentReleases(controller.signal).then((r) => setLatest(r.latest), () => {});
    return () => controller.abort();
  }, []);

  const now = updatedAt ?? new Date();
  const all = data ? toRows(data.servers.filter((s) => inScope(s, scope)), latest) : [];

  // One site: its name on every row says nothing.
  const severalSites = multiSite(me);
  const siteFilter = severalSites && !scope.siteId;
  const show = params.get(SHOW);
  // `state` comes from the status strip at the top of every page (ADR-0130).
  const state = params.get("state");
  const site = siteFilter ? params.get("site") : null;
  // The tags its servers carry (ADR-0240): none, no tag filter.
  const tags = fleetTags(all);
  const tag = tags.length > 0 ? params.get("tag") : null;
  const tagged = (r: Row, id: string) => (r.server.tags ?? []).some((g) => g.id === id);
  const query = params.get("q")?.trim().toLowerCase() ?? "";
  // The quick filters count what the other filters leave.
  const others = all.filter(
    (r) =>
      (!isServerState(state) || serverState(r.server) === state) &&
      (!site || r.server.site_id === site) &&
      (!query || haystack(r).includes(query)),
  );
  const narrowed = tag ? others.filter((r) => tagged(r, tag)) : others;
  const filtered = narrowed.filter((r) => matchesShow(r, show));
  // A tag's count leaves the chosen tag aside, so the other tags keep theirs.
  const shownOthers = others.filter((r) => matchesShow(r, show));
  const tagChips: FleetChip[] = tags.slice(0, QUICK_TAGS).map((g) => ({
    value: g.id,
    label: g.name,
    color: g.color,
    count: shownOthers.filter((r) => tagged(r, g.id)).length,
  }));
  const moreTags = tags.slice(QUICK_TAGS);
  const anyFilter = [SHOW, "state", "site", "tag", "q"].some((k) => params.get(k));

  const selection = useSelection();
  const bulk = useBulkRunner<Server>(selection, (s) => s.id, (s) => s.hostname, refresh);
  // Checked servers a filter took away are out of reach.
  const chosen = filtered.filter((r) => selection.selected.has(r.key)).map((r) => r.server);
  const writable = (s: Server) => modifiesSite(me, s.customer_id, s.site_id);
  const silenceChosen = (period: SilencePeriod) =>
    bulk.run(chosen, {
      done: (count) => t("fleet.bulk.silenced", { count }),
      allowed: writable,
      act: async (s) => {
        await api.createSilence({ scope: "server", target_id: s.id, ...period });
        return "done";
      },
    });

  const sites = [...new Map(all.map((r) => [r.server.site_id, r.server.site_name])).entries()].sort((a, b) =>
    byName.compare(a[1], b[1]),
  );
  const count = (test: (r: Row) => boolean) => narrowed.filter(test).length;
  const platforms = PLATFORMS.filter((p) => all.some((r) => platform(r.server) === p));
  const chips: FleetChip[] = [
    ...PRESENCES.filter((p) => p !== "online" && all.some((r) => r.presence === p)).map((p) => ({
      value: p,
      label: statusWord("server", p)[0],
      count: count((r) => r.presence === p),
      tone: STATUS_TONES.server[p],
    })),
    ...(all.some((r) => r.behind) ? [{ value: "behind", label: t("fleet.chip.behind"), count: count((r) => r.behind !== null), tone: "warn" as const }] : []),
    // One kind of system: its chip would repeat All.
    ...(platforms.length > 1
      ? platforms.map((p) => ({ value: p, label: t(`fleet.chip.${p}`), count: count((r) => platform(r.server) === p) }))
      : []),
  ];

  const canEnroll = administersCustomer(me, scope.customerId ?? undefined);
  // Operators add devices (ADR-0148); the API checks the site.
  const canAddDevice = me?.roles.some((grant) => grant.role !== "viewer") ?? false;
  const addItems = [
    ...(canEnroll ? [{ label: t("fleet.addServers"), href: scopedHref(TOKENS_PATH, scope) }] : []),
    ...(canAddDevice ? [{ label: t("devices.add"), href: scopedHref(ADD_DEVICE_PATH, scope) }] : []),
  ];
  const add =
    addItems.length > 1 ? (
      <span className={styles.add}>
        <RowMenu label={t("fleet.addMenu")} trigger={`+ ${t("fleet.add")}`} size="default" items={addItems} />
      </span>
    ) : (
      addItems.map((item) => (
        <ButtonLink key={item.href} variant="k" href={item.href}>
          {item.label}
        </ButtonLink>
      ))
    );
  const enroll = (canEnroll || canAddDevice) && (
    <>
      {canAddDevice && <ButtonLink href={scopedHref(DISCOVERY_PATH, scope)}>{t("discovery.scanNetwork")}</ButtonLink>}
      {add}
    </>
  );

  const columns: Column<Row>[] = [
    {
      key: "host",
      header: t("fleet.column.server"),
      className: styles.host,
      cell: (r) => (
        <PrimaryCell
          title={r.server.hostname}
          href={scopedHref(serverHref(r.server.id), scope)}
          sub={
            r.server.kind === "device"
              ? t("devices.line", { address: r.server.address ?? "" })
              : [formatOs(r.server.os_family, r.server.os_version), r.server.via_relay && t("fleet.via", { relay: r.server.via_relay })]
                  .filter(Boolean)
                  .join(" · ")
          }
        />
      ),
      sortValue: (r) => r.server.hostname,
    },
    {
      key: "status",
      header: t("fleet.column.status"),
      cell: (r) => <span className={cx(styles.state, styles[STATUS_TONES.server[r.presence]])}>{statusWord("server", r.presence)[0]}</span>,
      sortValue: (r) => PRESENCES.indexOf(r.presence),
    },
    {
      key: "agent",
      header: t("fleet.column.agent"),
      className: styles.wide,
      cell: (r) =>
        r.server.kind === "device" ? (
          <span className={styles.muted}>{t("fleet.noAgent")}</span>
        ) : !r.server.agent_version ? (
          <span className={styles.muted}>{t("fleet.agentUnknownCell")}</span>
        ) : r.behind ? (
          <span className={styles.behind} title={t("fleet.agentBehind", { version: r.behind })}>
            {r.server.agent_version} <span aria-hidden="true">↑</span>
            <span className="visually-hidden">, {t("fleet.agentBehind", { version: r.behind })}</span>
          </span>
        ) : (
          <span className={styles.muted}>{r.server.agent_version}</span>
        ),
      sortValue: (r) => r.server.agent_version,
    },
    ...(severalSites
      ? [
          {
            key: "site",
            header: t("fleet.column.site"),
            // Someone who sees two customers reads whose site it is.
            cell: (r: Row) =>
              multiCustomer(me) ? <PrimaryCell title={r.server.site_name} sub={r.server.customer_name} /> : r.server.site_name,
            className: cx(styles.site, styles.wide),
            sortValue: (r: Row) => r.server.site_name,
          },
        ]
      : []),
    {
      key: "seen",
      header: t("fleet.column.lastSeen"),
      className: styles.wide,
      // A device has no agent to hear from: its checks say how it is.
      cell: (r) =>
        r.server.kind === "device" ? null : (
          <span className={r.presence === "offline" ? styles.bad : styles.muted}>
            {r.server.last_heartbeat ? <RelativeTime value={r.server.last_heartbeat} now={now} stale={stale} /> : t("fleet.never")}
          </span>
        ),
      sortValue: (r) => r.server.last_heartbeat,
    },
  ];

  return (
    <Page>
      <PageHeader
        title={t("fleet.title")}
        meta={<RefreshLine updatedAt={updatedAt} stale={stale} />}
        actions={
          <>
            <Button onClick={refresh}>
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
                <path d="M21 12a9 9 0 1 1-2.6-6.4M21 4v5h-5" />
              </svg>
              {t("fleet.refresh")}
            </Button>
            {enroll}
          </>
        }
      />
      {stale && updatedAt && (
        <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />
      )}
      {!data && error !== null && !isUnauthorized(error) ? (
        <ErrorState what={t("fleet.servers")} error={describeError(error)} onRetry={refresh} />
      ) : data && all.length === 0 ? (
        <EmptyState title={t("fleet.empty.title")} actions={enroll}>
          {t("fleet.empty.text")}
        </EmptyState>
      ) : (
        <>
          <FleetFilters
            chips={{ name: SHOW, label: t("fleet.chip.label"), all: { label: t("fleet.chip.all"), count: narrowed.length }, options: chips }}
            toggles={{ name: "tag", label: t("fleet.filter.tags"), options: tagChips }}
            selects={[
              ...(siteFilter
                ? [{ name: "site", label: t("fleet.filter.site"), all: t("fleet.filter.allSites"), options: sites.map(([value, label]) => ({ value, label })) }]
                : []),
              ...(moreTags.length > 0
                ? [{ name: "tag", label: t("fleet.filter.moreTags"), all: t("fleet.filter.moreTags"), options: moreTags.map((g) => ({ value: g.id, label: g.name })) }]
                : []),
            ]}
            search={{ name: "q", label: t("fleet.search"), placeholder: t("fleet.searchPlaceholder") }}
            clears={["state"]}
          />
          {!data ? (
            <DataTable label={t("fleet.table")} columns={columns} rows={[]} rowKey={(r) => r.key} loading />
          ) : filtered.length === 0 ? (
            <NoMatches names={[SHOW, "q", "state", ...(siteFilter ? ["site"] : []), ...(tags.length > 0 ? ["tag"] : [])]}>{t("fleet.noMatch")}</NoMatches>
          ) : (
            // One block, so the bar takes no gap of the page while it is empty.
            <div>
              {/* Acknowledging is on the Incidents page, which acknowledges the chosen ones (ADR-0177). */}
              <BulkBar count={chosen.length} onClear={selection.clear} summary={bulk.summary} onDismiss={bulk.dismiss}>
                <BulkSilence
                  label={t("fleet.bulk.silenceName", { count: chosen.length })}
                  submitLabel={t("fleet.bulk.silenceSubmit")}
                  disabled={bulk.busy}
                  onSilence={silenceChosen}
                />
                <FleetAdminActions servers={chosen} latest={latest} bulk={bulk} onChanged={refresh} />
              </BulkBar>
              <FleetTable
                label={t("fleet.table")}
                rows={filtered}
                rowKey={(r) => r.key}
                group={groupOf}
                columns={columns}
                sort={sort}
                onSortChange={setSort}
                defaultOrder={offlineFirst}
                selection={{ selected: selection.selected, onChange: selection.change, rowLabel: (r) => r.server.hostname }}
              />
            </div>
          )}
          {data && anyFilter && filtered.length > 0 && (
            <p className={styles.summary}>{t("fleet.shown", { count: filtered.length, total: all.length })}</p>
          )}
        </>
      )}
    </Page>
  );
}
