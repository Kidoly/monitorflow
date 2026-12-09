"use client";

import { useCallback } from "react";

import { t } from "@/i18n";
import { type Server, api, describeError, isUnauthorized } from "@/lib/api";
import { formatOs } from "@/lib/format";
import { useBulkRunner, useSelection } from "@/lib/bulk";
import { administersCustomer, modifiesSite, multiCustomer, multiSite, useMe } from "@/lib/me";
import { ADD_DEVICE_PATH, DISCOVERY_PATH, serverHref, TOKENS_PATH } from "@/lib/routes";
import { type Scope, scopedHref, useScope } from "@/lib/scope";
import { isPresence, isServerState, PRESENCES, presence, presenceHref, serverState } from "@/lib/serverState";
import { REFRESH_MS, usePolledData } from "@/lib/usePolledData";
import { useUrlParams } from "@/lib/urlState";
import { Button, ButtonLink } from "@/components/ui/Button";
import { BulkBar } from "@/components/ui/BulkBar";
import { type Column, DataTable, PrimaryCell, useUrlSort } from "@/components/ui/DataTable";
import { FilterBar, NoMatches } from "@/components/ui/FilterBar";
import { Page } from "@/components/ui/Page";
import { EmptyState, ErrorState, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { RelativeTime } from "@/components/ui/RelativeTime";
import { StatusLabel, statusWord } from "@/components/ui/StatusLabel";

import { BulkSilence, type SilencePeriod } from "./BulkSilence";
import { FleetAdminActions } from "./FleetAdminActions";
import styles from "./FleetOverview.module.css";
import { FleetTree, type TreeRow } from "./FleetTree";

// Other pages import the interval from here.
export { REFRESH_MS };

/** A server and whether it can be reached. */
interface Row extends TreeRow {
  server: Server;
}

function inScope(item: { customer_id?: string; site_id: string }, scope: Scope): boolean {
  return (!scope.customerId || item.customer_id === scope.customerId) && (!scope.siteId || item.site_id === scope.siteId);
}

function toRows(servers: Server[]): Row[] {
  return servers.map((server) => ({
    key: server.id,
    customer: { id: server.customer_id, name: server.customer_name },
    site: { id: server.site_id, name: server.site_name },
    presence: presence(server),
    name: server.hostname,
    href: serverHref(server.id),
    server,
  }));
}

const byName = new Intl.Collator("en", { numeric: true });
const offlineFirst = (a: Row, b: Row) =>
  PRESENCES.indexOf(a.presence) - PRESENCES.indexOf(b.presence) || byName.compare(a.server.hostname, b.server.hostname);

/**
 * The fleet: filters, then every server by site, offline first, each one
 * online or offline (ADR-0197). Its incidents are on the Incidents page
 * and its own page. Refreshes every 15 s.
 */
export function FleetOverview() {
  const scope = useScope();
  const me = useMe();
  const [params] = useUrlParams();
  const [sort, setSort] = useUrlSort();
  const fetcher = useCallback((signal: AbortSignal) => api.servers(signal), []);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher);

  const now = updatedAt ?? new Date();
  const all = data ? toRows(data.servers.filter((s) => inScope(s, scope))) : [];

  const status = params.get("status");
  // `state` comes from the status strip at the top of every page (ADR-0130).
  const state = params.get("state");
  const query = params.get("q")?.trim().toLowerCase() ?? "";
  const filtered = all.filter(
    (r) =>
      (!isPresence(status) || r.presence === status) &&
      (!isServerState(state) || serverState(r.server) === state) &&
      (!scope.siteId && params.get("site") ? r.server.site_id === params.get("site") : true) &&
      (!params.get("os") || r.server.os_family === params.get("os")) &&
      (!query || `${r.server.hostname} ${r.server.peer_id}`.toLowerCase().includes(query)),
  );
  const anyFilter = ["state", "status", "site", "os", "q"].some((k) => params.get(k));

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
  // One site: its name on every row says nothing.
  const severalSites = multiSite(me);
  const siteFilter = severalSites && !scope.siteId;
  const families = [...new Set(all.map((r) => r.server.os_family))].sort();
  const presences = PRESENCES.filter((p) => all.some((r) => r.presence === p));
  const canEnroll = administersCustomer(me, scope.customerId ?? undefined);
  // Operators add devices (ADR-0148); the API checks the site.
  const canAddDevice = me?.roles.some((grant) => grant.role !== "viewer") ?? false;
  const enroll = (canEnroll || canAddDevice) && (
    <>
      {canAddDevice && <ButtonLink href={scopedHref(DISCOVERY_PATH, scope)}>{t("discovery.scanNetwork")}</ButtonLink>}
      {canAddDevice && <ButtonLink href={scopedHref(ADD_DEVICE_PATH, scope)}>{t("devices.add")}</ButtonLink>}
      {canEnroll && (
        <ButtonLink variant="k" href={scopedHref(TOKENS_PATH, scope)}>
          {t("fleet.addServers")}
        </ButtonLink>
      )}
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
              : [
                  formatOs(r.server.os_family, r.server.os_version),
                  t("fleet.agent", { version: r.server.agent_version ?? t("fleet.agentUnknown") }),
                  r.server.via_relay && t("fleet.via", { relay: r.server.via_relay }),
                ]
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
      cell: (r) => <StatusLabel kind="server" value={r.presence} />,
      sortValue: (r) => PRESENCES.indexOf(r.presence),
    },
    ...(severalSites
      ? [{ key: "site", header: t("fleet.column.site"), cell: (r: Row) => r.server.site_name, sortValue: (r: Row) => r.server.site_name }]
      : []),
    {
      key: "seen",
      header: t("fleet.column.lastSeen"),
      className: styles.muted,
      // A device has no agent to hear from: its checks say how it is.
      cell: (r) =>
        r.server.kind === "device" ? null : r.server.last_heartbeat ? (
          <RelativeTime value={r.server.last_heartbeat} now={now} stale={stale} />
        ) : (
          t("fleet.never")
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
            <Button onClick={refresh}>{t("fleet.refresh")}</Button>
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
          <FilterBar
            search={{ name: "q", label: t("fleet.search"), placeholder: t("fleet.searchPlaceholder"), width: 240 }}
            clears={["state"]}
            filters={[
              // No state filter: the status strip's counts above set `state`.
              ...(!siteFilter ? [] : [{ name: "site", label: t("fleet.filter.site"), options: sites.map(([value, label]) => ({ value, label })) }]),
              { name: "status", label: t("fleet.filter.status"), options: presences.map((p) => ({ value: p, label: statusWord("server", p)[0] })) },
              { name: "os", label: t("fleet.filter.os"), options: families.map((f) => ({ value: f, label: formatOs(f, null) })) },
            ]}
          />
          {!data ? (
            <DataTable label={t("fleet.table")} columns={columns} rows={[]} rowKey={(r) => r.key} loading />
          ) : filtered.length === 0 ? (
            <NoMatches names={["q", "state", "status", "os", ...(siteFilter ? ["site"] : [])]}>
              {t("fleet.noMatch")}
            </NoMatches>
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
                <FleetAdminActions servers={chosen} bulk={bulk} onChanged={refresh} />
              </BulkBar>
              <FleetTree
                rows={filtered}
                columns={columns}
                sort={sort}
                onSortChange={setSort}
                defaultOrder={offlineFirst}
                multiCustomer={multiCustomer(me)}
                filtered={anyFilter}
                groupedOut={["site"]}
                presenceHref={(p, place) =>
                  "siteId" in place
                    ? scopedHref(`${presenceHref(p)}&site=${place.siteId}`, scope)
                    : scopedHref(presenceHref(p), { customerId: place.customerId, siteId: null })
                }
                selection={{ selected: selection.selected, onChange: selection.change, rowLabel: (r) => r.server.hostname }}
              />
            </div>
          )}
          {data && anyFilter && filtered.length > 0 && (
            <p className={styles.summary}>
              {t("fleet.shown", { count: filtered.length, total: all.length })}
            </p>
          )}
        </>
      )}
    </Page>
  );
}
