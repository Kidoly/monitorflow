"use client";

import { usePathname, useSearchParams } from "next/navigation";
import { useCallback, useState } from "react";

import { t } from "@/i18n";
import {
  type Campaign,
  type CampaignAction,
  type CampaignDetail,
  type CampaignServer,
  type CampaignServerStatus,
  type CampaignState,
  type Site,
  api,
  describeError,
  type MajorUpgradeSpec,
} from "@/lib/api";
import {
  CAMPAIGN_STATES,
  SERVER_STATUSES,
  campaignStateWord,
  campaignSubline,
  canAct,
  isFinal,
  serverStatusWord,
  shortWindow,
  majorConfirmText,
} from "@/lib/campaigns";
import { administersCustomer, multiCustomer, readsCustomers, useMe } from "@/lib/me";
import { shortTime } from "@/lib/mirrors";
import { NEW_CAMPAIGN_PATH, SOFTWARE_CATALOG_PATH, campaignHref, serverHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { usePolledData } from "@/lib/usePolledData";

import own from "./Campaigns.module.css";
import { Button, ButtonLink } from "./ui/Button";
import { InlineConfirm } from "./ui/InlineConfirm";
import { type Column, DataTable, PrimaryCell, useUrlSort } from "./ui/DataTable";
import { FilterBar, NoMatches } from "./ui/FilterBar";
import { Banner, EmptyState, NoPermission, PageHeader, RefreshLine, StaleBanner } from "./ui/PageState";
import { StatTiles } from "./ui/StatTiles";
import { Label } from "./ui/StatusLabel";
import { LoadState } from "./LoadState";

const DAY_MS = 86_400_000;

/** "Batch 2 of 3", or how many waves before the first is queued. */
/**
 * Start of a major upgrade campaign, only after a confirmation naming the
 * releases and the servers (ADR-0182), from its page or its row.
 */
export function StartMajor({
  campaign,
  spec,
  row = false,
  onStart,
}: {
  campaign: Pick<Campaign, "name" | "progress">;
  spec: MajorUpgradeSpec;
  row?: boolean;
  onStart: () => Promise<void>;
}) {
  return (
    <InlineConfirm
      layout={row ? "row" : "box"}
      trigger={actionLabel("start")}
      triggerName={row ? `${actionLabel("start")} ${campaign.name}` : undefined}
      triggerVariant={row ? "default" : "k"}
      title={majorConfirmText(spec, campaign.progress.total)}
      consequence={t("campaigns.major.confirmNote")}
      confirmLabel={actionLabel("start")}
      confirmVariant="k"
      onConfirm={onStart}
      describeError={(e) => t("campaigns.failed", { action: actionLabel("start"), error: describeError(e) })}
    />
  );
}

export function waveText(campaign: Pick<Campaign, "current_wave" | "wave_count">): string {
  if (campaign.current_wave === null) return t("campaigns.batches", { count: campaign.wave_count });
  return t("campaigns.batchOf", { current: campaign.current_wave + 1, total: campaign.wave_count });
}

/** A campaign state as a tinted word. */
export function CampaignStateLabel({ state }: { state: CampaignState }) {
  return <Label tone={CAMPAIGN_STATES[state]}>{campaignStateWord(state)}</Label>;
}

/** A server's status in a campaign as a tinted word. */
export function ServerStatusLabel({ status }: { status: CampaignServerStatus }) {
  return <Label tone={SERVER_STATUSES[status]}>{serverStatusWord(status)}</Label>;
}

/** "3 / 4" in bold, then what is not succeeded: "· 1 failed · 1 in progress". */
export function ProgressText({ campaign }: { campaign: Pick<Campaign, "progress" | "state"> }) {
  const { total, succeeded, failed, in_progress, cancelled } = campaign.progress;
  const rest = [
    failed > 0 && t("campaigns.progress.failed", { count: failed }),
    in_progress > 0 && t("campaigns.progress.inProgress", { count: in_progress }),
    cancelled > 0 && t("campaigns.progress.cancelled", { count: cancelled }),
  ].filter(Boolean);
  const count = `${succeeded} / ${total}`;
  if (campaign.state === "draft" || campaign.state === "scheduled") return <span className={own.dim}>{count}</span>;
  return (
    <>
      <strong>{count}</strong>
      {rest.length > 0 && <span className={own.dim}> · {rest.join(" · ")}</span>}
    </>
  );
}

/** Running, paused, scheduled, failed, draft, then the finished; newest first within each. */
const RANK: Record<CampaignState, number> = {
  running: 0,
  paused: 1,
  scheduled: 2,
  failed: 3,
  draft: 4,
  stopped: 5,
  completed: 6,
};
const byRank = (a: Campaign, b: Campaign) => RANK[a.state] - RANK[b.state] || b.created_at.localeCompare(a.created_at);

const ROW_ACTIONS: CampaignAction[] = ["start", "pause", "resume"];
const actionLabel = (action: CampaignAction) => t(`campaigns.action.${action}`);

interface Listing {
  campaigns: Campaign[];
  more: boolean;
  sites: Site[];
  /** The newest running campaign with its servers. */
  running: CampaignDetail | null;
}

/** One fetch for the page's single timer: campaigns, site names and the running campaign's servers. */
async function fetchListing(signal: AbortSignal): Promise<Listing> {
  const [list, sites] = await Promise.all([api.campaigns(signal), api.sites(signal)]);
  const running = list.campaigns.find((c) => c.state === "running");
  return {
    campaigns: list.campaigns,
    more: list.next_cursor !== null,
    sites: sites.sites,
    running: running ? await api.campaign(running.id, signal) : null,
  };
}

/** `/campaigns/`: counters, the campaigns table and the servers of the running campaign. */
export function CampaignListPage() {
  const me = useMe();
  if (!readsCustomers(me)) {
    return multiCustomer(me) ? (
      <NoPermission title={t("campaigns.role.customerTitle")}>{t("campaigns.role.customer")}</NoPermission>
    ) : (
      <NoPermission title={t("campaigns.role.sitesTitle")}>{t("campaigns.role.sites")}</NoPermission>
    );
  }
  return <CampaignList />;
}

function CampaignList() {
  const me = useMe();
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetchListing);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const params = useSearchParams();
  const pathname = usePathname();
  const scope = useScope();
  const [sort, setSort] = useUrlSort();

  const act = useCallback(
    async (campaign: Campaign, action: CampaignAction) => {
      setBusy(true);
      setActionError(null);
      try {
        await api.campaignAction(campaign.id, action);
        refresh();
      } catch (e) {
        setActionError(t("campaigns.actionFailed", { action: actionLabel(action), name: campaign.name, error: describeError(e) }));
      } finally {
        setBusy(false);
      }
    },
    [refresh],
  );

  const newCampaign = administersCustomer(me) && (
    <ButtonLink variant="k" href={NEW_CAMPAIGN_PATH}>
      {t("campaigns.newCampaign")}
    </ButtonLink>
  );
  const header = (
    <PageHeader
      title={t("campaigns.title")}
      meta={updatedAt !== null || error !== null ? <RefreshLine updatedAt={updatedAt} stale={stale} /> : undefined}
      actions={
        <>
          <ButtonLink href={SOFTWARE_CATALOG_PATH}>{t("campaigns.software.link")}</ButtonLink>
          {newCampaign}
        </>
      }
    />
  );
  if (!data || !updatedAt) {
    return (
      <div className={own.page}>
        {header}
        <LoadState what={t("campaigns.what")} error={error} onRetry={refresh} />
      </div>
    );
  }

  const now = updatedAt;
  const inScope = data.campaigns.filter((c) => !scope.customerId || c.customer_id === scope.customerId);
  const state = params.get("state") as CampaignState | null;
  const search = (params.get("q") ?? "").trim().toLowerCase();
  const rows = inScope.filter(
    (c) => (!state || c.state === state) && (!search || c.name.toLowerCase().includes(search)),
  );
  const customers = new Set(inScope.map((c) => c.customer_id));
  const siteName = (id: string) => data.sites.find((s) => s.id === id)?.name ?? t("campaigns.aSite");
  const tile = (label: string, value: CampaignState, tone: "info" | "neutral" | "bad" | "ok", count: number) => {
    const next = new URLSearchParams(params);
    if (state === value) next.delete("state");
    else next.set("state", value);
    const query = next.toString();
    return { label, value: count, tone, href: query ? `${pathname}?${query}` : pathname, active: state === value };
  };
  const count = (s: CampaignState) => inScope.filter((c) => c.state === s).length;
  const recent = inScope.filter(
    (c) => c.state === "completed" && c.finished_at && now.getTime() - new Date(c.finished_at).getTime() <= 30 * DAY_MS,
  ).length;
  const running = data.running && inScope.some((c) => c.id === data.running!.id) ? data.running : null;

  const columns: Column<Campaign>[] = [
    {
      key: "name",
      header: t("campaigns.column.campaign"),
      className: own.wide,
      sortValue: (c) => c.name,
      cell: (c) => (
        <PrimaryCell
          title={c.name}
          href={campaignHref(c.id)}
          sub={multiCustomer(me) && customers.size > 1 ? `${c.customer_name} · ${campaignSubline(c)}` : campaignSubline(c)}
        />
      ),
    },
    {
      key: "state",
      header: t("campaigns.column.state"),
      className: own.wrap,
      sortValue: (c) => RANK[c.state],
      cell: (c) => (
        <>
          <CampaignStateLabel state={c.state} />
          {(c.state === "running" || c.state === "paused") && c.current_wave !== null && (
            <span className={own.dim}> {waveText(c).toLowerCase()}</span>
          )}
          {c.state === "failed" && c.error && <span className={own.dim}> {c.error}</span>}
        </>
      ),
    },
    {
      key: "target",
      header: t("campaigns.column.target"),
      cell: (c) =>
        c.site_id ? `${siteName(c.site_id)} (${c.progress.total})` : t("campaigns.servers", { count: c.progress.total }),
    },
    { key: "progress", header: t("campaigns.column.progress"), className: own.wrap, cell: (c) => <ProgressText campaign={c} /> },
    {
      key: "window",
      header: t("campaigns.column.window"),
      className: `${own.dim} ${own.wrap}`,
      cell: (c) =>
        c.windows.length === 0
          ? t("campaigns.anyTime")
          : `${shortWindow(c.windows[0]!)}${c.windows.length > 1 ? ` +${c.windows.length - 1}` : ""}${
              c.recurring ? ` · ${t("campaigns.fact.recurring")}` : ""
            }`,
    },
  ];

  return (
    <div className={own.page}>
      {header}
      {stale && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {actionError && <Banner tone="bad">{actionError}</Banner>}
      <StatTiles
        dense
        tiles={[
          tile(t("campaigns.tile.running"), "running", "info", count("running")),
          tile(t("campaigns.tile.scheduled"), "scheduled", "neutral", count("scheduled")),
          tile(t("campaigns.tile.failed"), "failed", "bad", count("failed")),
          tile(t("campaigns.tile.succeeded"), "completed", "ok", recent),
        ]}
      />
      <FilterBar
        label={t("campaigns.filters")}
        filters={[]}
        search={{ name: "q", label: t("campaigns.search"), placeholder: t("campaigns.searchPlaceholder"), width: 200 }}
      />
      {inScope.length === 0 ? (
        <EmptyState
          title={t("campaigns.empty.title")}
          actions={newCampaign || <ButtonLink href={scopedHref("/", scope)}>{t("campaigns.backToFleet")}</ButtonLink>}
        >
          {t("campaigns.empty.text")}
        </EmptyState>
      ) : rows.length === 0 ? (
        <NoMatches names={["state", "q"]}>{t("campaigns.noMatch")}</NoMatches>
      ) : (
        <DataTable
          dense
          label={t("campaigns.label")}
          columns={columns}
          rows={rows}
          rowKey={(c) => c.id}
          sort={sort}
          onSortChange={setSort}
          defaultOrder={byRank}
          rowMuted={(c) => isFinal(c.state) && c.state !== "failed"}
          rowActions={(c) =>
            administersCustomer(me, c.customer_id) &&
            ROW_ACTIONS.filter((a) => canAct(a, c.state)).map((a) =>
              a === "start" && c.major_upgrade ? (
                <StartMajor
                  key={a}
                  campaign={c}
                  spec={c.major_upgrade}
                  row
                  onStart={async () => {
                    await api.campaignAction(c.id, "start");
                    refresh();
                  }}
                />
              ) : (
                <Button key={a} size="small" disabled={busy} onClick={() => void act(c, a)}>
                  {actionLabel(a)} <span className="visually-hidden">{c.name}</span>
                </Button>
              ),
            )
          }
        />
      )}
      {running && <RunningServers campaign={running} sites={data.sites} now={now} />}
      {data.more && <p className={own.note}>{t("campaigns.showing", { count: data.campaigns.length })}</p>}
    </div>
  );
}

interface Target extends CampaignServer {
  wave: number;
}

/** Every server of the running campaign, current wave first. */
function RunningServers({ campaign, sites, now }: { campaign: CampaignDetail; sites: Site[]; now: Date }) {
  const servers: Target[] = campaign.waves.flatMap((w) => w.servers.map((s) => ({ ...s, wave: w.index })));
  const current = campaign.current_wave ?? 0;
  const order = (a: Target, b: Target) =>
    Number(a.wave !== current) - Number(b.wave !== current) || a.wave - b.wave || a.hostname.localeCompare(b.hostname);
  const columns: Column<Target>[] = [
    {
      key: "server",
      header: t("campaigns.column.serverOf", { campaign: campaign.name }),
      cell: (s) => (
        <PrimaryCell
          title={s.hostname}
          href={serverHref(s.server_id)}
          sub={sites.find((site) => site.id === s.site_id)?.name}
        />
      ),
    },
    {
      key: "wave",
      header: t("campaigns.column.batch"),
      cell: (s) => t("campaigns.batchOfShort", { current: s.wave + 1, total: campaign.wave_count }),
    },
    {
      key: "state",
      header: t("campaigns.column.state"),
      cell: (s) => (
        <>
          <ServerStatusLabel status={s.status} />
          {s.finished_at && <span className={own.dim}> {shortTime(new Date(s.finished_at), now)}</span>}
        </>
      ),
    },
    {
      key: "result",
      header: t("campaigns.column.result"),
      cell: (s) => s.error ?? (s.exit_code === null ? null : t("campaigns.exit", { code: String(s.exit_code) })),
    },
  ];
  return (
    <DataTable
      dense
      label={t("campaigns.runningServers")}
      columns={columns}
      rows={servers}
      rowKey={(s) => s.server_id}
      defaultOrder={order}
    />
  );
}
