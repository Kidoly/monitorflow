"use client";

import { useState } from "react";

import { rich, t } from "@/i18n";
import { type WazuhLink, type WazuhReading, type WazuhServer, type WazuhServerList, api, describeError } from "@/lib/api";
import { administersEverything, useMe, useMultiCustomer, useMultiSite } from "@/lib/me";
import { WAZUH_SETTINGS_PATH, serverHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { useUrlParams } from "@/lib/urlState";
import { usePolledData } from "@/lib/usePolledData";
import { WAZUH_FILTERS, filterOf, timeSince, worstFirst } from "@/lib/wazuh";

import { LoadState } from "./LoadState";
import { AgentCell, ChooseAgent, Counts, agentActions, decide } from "./WazuhAgent";
import { Button, ButtonLink, buttonClass } from "./ui/Button";
import { type Column, DataTable, PrimaryCell, useUrlSort } from "./ui/DataTable";
import { FilterBar, NoMatches } from "./ui/FilterBar";
import { Page } from "./ui/Page";
import { Banner, EmptyState, PageHeader, StaleBanner } from "./ui/PageState";
import { RelativeTime } from "./ui/RelativeTime";
import { RowMenu } from "./ui/RowMenu";
import { TableBox } from "./ui/TableBox";

/** `/wazuh/`: every server the user reads, and what Wazuh says of it (ADR-0247). */
export function WazuhPage() {
  const me = useMe();
  const admin = administersEverything(me);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(api.wazuhServers);
  const header = (
    <PageHeader
      title={t("wazuh.name")}
      meta={data?.enabled && data.read_at && updatedAt && rich("wazuh.page.read", { when: <RelativeTime value={data.read_at} now={updatedAt} /> })}
      sub={t("wazuh.page.intro")}
      actions={
        data?.enabled && (
          <>
            {data.dashboard_url && (
              <a className={buttonClass()} href={data.dashboard_url} target="_blank" rel="noreferrer">
                {t("wazuh.page.open")}
              </a>
            )}
            {admin && <ButtonLink href={WAZUH_SETTINGS_PATH}>{t("wazuh.page.settings")}</ButtonLink>}
          </>
        )
      }
    />
  );
  if (!data || !updatedAt) {
    return (
      <Page>
        {header}
        <LoadState what={t("wazuh.page.what")} error={error} onRetry={refresh} />
      </Page>
    );
  }
  return (
    <Page>
      {header}
      {stale && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {!data.enabled ? (
        <EmptyState
          title={t("wazuh.page.off")}
          actions={
            admin && (
              <ButtonLink variant="k" href={WAZUH_SETTINGS_PATH}>
                {t("wazuh.page.connect")}
              </ButtonLink>
            )
          }
        >
          {admin ? t("wazuh.about") : t("wazuh.page.offBody")}
        </EmptyState>
      ) : (
        <>
          <ReadingBanners reading={data} now={updatedAt} />
          <Coverage data={data} now={updatedAt} admin={admin} onChanged={refresh} />
        </>
      )}
    </Page>
  );
}

/** Why what is shown may be old: Wazuh or its indexer silent, or most agents lost at once. */
export function ReadingBanners({ reading, now }: { reading: WazuhReading; now: Date }) {
  return (
    <>
      {reading.failing_since ? (
        <Banner tone="bad">{t("wazuh.page.failing", { time: timeSince(reading.failing_since, now) })}</Banner>
      ) : reading.read_at === null ? (
        <Banner tone="info">{t("wazuh.page.waiting")}</Banner>
      ) : null}
      {reading.indexer_failing_since && (
        <Banner tone="warn">{t("wazuh.page.indexerFailing", { time: timeSince(reading.indexer_failing_since, now) })}</Banner>
      )}
      {reading.outage_since && (
        <Banner tone="warn">{rich("wazuh.page.outage", { when: <RelativeTime value={reading.outage_since} now={now} /> })}</Banner>
      )}
    </>
  );
}

function Coverage({ data, now, admin, onChanged }: { data: WazuhServerList; now: Date; admin: boolean; onChanged: () => void }) {
  const customers = useMultiCustomer();
  const sites = useMultiSite();
  const scope = useScope();
  const [params] = useUrlParams();
  const [sort, setSort] = useUrlSort();
  const [choosing, setChoosing] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmed, setConfirmed] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);

  const servers = data.servers.filter(
    (s) => (!scope.customerId || s.customer_id === scope.customerId) && (!scope.siteId || s.site_id === scope.siteId),
  );
  const filter = WAZUH_FILTERS.find((f) => f === params.get("state"));
  const query = (params.get("q") ?? "").trim().toLowerCase();
  const rows = servers.filter(
    (s) => (!filter || filterOf(s) === filter) && (!query || s.hostname.toLowerCase().includes(query) || (s.agent?.name.toLowerCase().includes(query) ?? false)),
  );
  const count = (f: string) => servers.filter((s) => filterOf(s) === f).length;
  // Only what the filters show is confirmed.
  const toConfirm = rows.filter((s) => s.candidate !== null).map((s) => s.server_id);

  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    setConfirmed(null);
    try {
      await action();
      onChanged();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  const columns: Column<WazuhServer>[] = [
    {
      key: "server",
      header: t("wazuh.column.server"),
      sortValue: (s) => s.hostname,
      cell: (s) => (
        <PrimaryCell
          title={s.hostname}
          href={scopedHref(serverHref(s.server_id, "wazuh"), scope)}
          sub={[customers && s.customer_name, sites && s.site_name].filter(Boolean).join(" · ") || undefined}
        />
      ),
    },
    {
      key: "agent",
      header: t("wazuh.column.agent"),
      sortValue: (s) => WAZUH_FILTERS.indexOf(filterOf(s)),
      cell: (s) => <AgentCell server={s} now={now} />,
    },
    ...(data.indexer
      ? [
          {
            key: "vulnerabilities",
            header: t("wazuh.column.vulnerabilities"),
            sortValue: (s: WazuhServer) => s.vulnerabilities && s.vulnerabilities.critical * 1e6 + s.vulnerabilities.high,
            cell: (s: WazuhServer) => s.agent && <Counts counts={s.vulnerabilities} />,
          },
          {
            key: "alerts",
            header: t("wazuh.column.alerts"),
            sortValue: (s: WazuhServer) => s.alerts && s.alerts.critical * 1e6 + s.alerts.high,
            cell: (s: WazuhServer) => s.agent && <Counts counts={s.alerts} />,
          },
        ]
      : []),
  ];

  if (servers.length === 0) return <EmptyState>{t("wazuh.page.none")}</EmptyState>;
  return (
    <>
      <FilterBar
        filters={[
          {
            kind: "chips",
            name: "state",
            label: t("wazuh.filter.label"),
            all: { label: t("wazuh.filter.all"), count: servers.length },
            // A state nothing is in is not worth a button.
            options: WAZUH_FILTERS.filter((f) => count(f) > 0 || f === filter).map((f) => ({
              value: f,
              label: t(`wazuh.filter.${f}`),
              count: count(f),
              tone: f === "disconnected" ? "bad" : f === "missing" ? "warn" : undefined,
            })),
          },
        ]}
        search={{ name: "q", label: t("wazuh.page.search"), placeholder: t("wazuh.page.search") }}
      />
      {error && <Banner tone="bad">{error}</Banner>}
      {confirmed !== null && (
        <Banner tone="ok" role="status">
          {t("wazuh.action.confirmed", { count: confirmed })}
        </Banner>
      )}
      {rows.length === 0 ? (
        <NoMatches names={["state", "q"]}>{t("wazuh.page.noMatch")}</NoMatches>
      ) : (
        <TableBox
          title={t("wazuh.page.servers")}
          meta={rows.length}
          actions={
            admin &&
            toConfirm.length > 0 && (
              <Button
                size="small"
                disabled={busy}
                onClick={() => void run(async () => setConfirmed((await api.confirmWazuhAgents(toConfirm)).confirmed))}
              >
                {t("wazuh.action.confirmAll", { count: toConfirm.length })}
              </Button>
            )
          }
        >
          <DataTable
            key={`${filter}/${query}`}
            bare
            label={t("wazuh.page.servers")}
            columns={columns}
            rows={rows}
            rowKey={(s) => s.server_id}
            sort={sort}
            onSortChange={setSort}
            defaultOrder={worstFirst}
            rowMuted={(s) => s.state === "excluded"}
            rowActions={
              admin
                ? (s) => (
                    <RowMenu
                      label={t("wazuh.action.menu", { server: s.hostname })}
                      disabled={busy}
                      items={agentActions(
                        s,
                        (link: WazuhLink | "automatic") => void run(() => decide(s.server_id, link)),
                        () => setChoosing(s.server_id),
                      )}
                    />
                  )
                : undefined
            }
            rowDetail={(s) =>
              choosing === s.server_id ? (
                <ChooseAgent
                  server={s}
                  onCancel={() => setChoosing(null)}
                  onDone={() => {
                    setChoosing(null);
                    onChanged();
                  }}
                />
              ) : null
            }
          />
        </TableBox>
      )}
    </>
  );
}
