"use client";

import Link from "next/link";
import { type ReactNode, useCallback, useState } from "react";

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
  CAMPAIGN_GROUPS,
  CAMPAIGN_STATES,
  type CampaignGroup,
  SERVER_STATUSES,
  campaignStateWord,
  campaignSubline,
  canAct,
  failedServers,
  inGroup,
  isFinal,
  needsAttention,
  nextWindowText,
  serverStatusWord,
  shortWindow,
  majorConfirmText,
  stateLabel,
} from "@/lib/campaigns";
import { administersCustomer, multiCustomer, readsCustomers, useMe } from "@/lib/me";
import { shortTime } from "@/lib/mirrors";
import { NEW_CAMPAIGN_PATH, SOFTWARE_CATALOG_PATH, campaignHref, serverHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { usePolledData } from "@/lib/usePolledData";
import { useUrlParams } from "@/lib/urlState";

import own from "./Campaigns.module.css";
import { Tag } from "./CampaignUi";
import { Button, ButtonLink } from "./ui/Button";
import { cx } from "./ui/cx";
import { InlineConfirm } from "./ui/InlineConfirm";
import { type Column, DataTable, PrimaryCell } from "./ui/DataTable";
import { FilterBar, NoMatches } from "./ui/FilterBar";
import { Banner, EmptyState, NoPermission, PageHeader, RefreshLine, StaleBanner } from "./ui/PageState";
import { Label } from "./ui/StatusLabel";
import { LoadState } from "./LoadState";

/**
 * Start of a major upgrade campaign, only after a confirmation naming the
 * releases and the servers (ADR-0182), from its page or its card.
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

/** "Batch 2 of 3", or how many waves before the first is queued. */
export function waveText(campaign: Pick<Campaign, "current_wave" | "wave_count">): string {
  if (campaign.current_wave === null) return t("campaigns.batches", { count: campaign.wave_count });
  return t("campaigns.batchOf", { current: campaign.current_wave + 1, total: campaign.wave_count });
}

/** A campaign's state as a small round word, beside its name on its card and its page; "Finished" when servers are left to run again. */
export function CampaignStateTag({
  campaign,
  extra,
  large = false,
}: {
  campaign: Pick<Campaign, "state" | "progress">;
  /** Words after the state: "2 servers to run again". */
  extra?: string | null;
  large?: boolean;
}) {
  const { word, tone } = stateLabel(campaign);
  return (
    <Tag tone={extra ? "warn" : tone} large={large}>
      {extra ? `${word} · ${extra}` : word}
    </Tag>
  );
}

/** A plain campaign state as a tinted word, for earlier runs. */
export function RunStateLabel({ state }: { state: CampaignState }) {
  return <Label tone={CAMPAIGN_STATES[state]}>{campaignStateWord(state)}</Label>;
}

/** A server's status in a campaign as a tinted word. */
export function ServerStatusLabel({ status }: { status: CampaignServerStatus }) {
  return <Label tone={SERVER_STATUSES[status]}>{serverStatusWord(status)}</Label>;
}

/**
 * The servers of a campaign by status, one segment each: succeeded, in progress, to run again.
 * With `expired` (a campaign's page, which has its servers), those that never got their command
 * and the cancelled ones stay amber, and the rest of the failures turn red.
 */
export function CampaignBar({
  progress,
  expired,
  large = false,
}: {
  progress: Campaign["progress"];
  expired?: number;
  large?: boolean;
}) {
  const { total, succeeded, in_progress, cancelled } = progress;
  const failures = failedServers({ progress });
  const amber = expired === undefined ? failures : expired + cancelled;
  const segments = [
    [own.barOk, succeeded],
    [own.barRunning, in_progress],
    [own.barFailed, amber],
    [own.barBad, failures - amber],
  ] as const;
  return (
    <div className={`${own.bar} ${large ? own.barLarge : ""}`} aria-hidden="true">
      {total > 0 &&
        segments.map(
          ([className, count]) =>
            count > 0 && <span key={className} className={className} style={{ width: `${(count * 100) / total}%` }} />,
        )}
    </div>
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
// Those waiting for someone come first, then by state.
const rank = (c: Campaign) => (needsAttention(c) ? -1 : RANK[c.state]);
const ORDERS: Record<string, (a: Campaign, b: Campaign) => number> = {
  state: (a, b) => rank(a) - rank(b) || b.created_at.localeCompare(a.created_at),
  name: (a, b) => a.name.localeCompare(b.name),
  newest: (a, b) => b.created_at.localeCompare(a.created_at),
};

const CARD_ACTIONS: CampaignAction[] = ["start", "pause", "resume"];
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

/** `/campaigns/`: the campaigns to look at, filters by state, a card per campaign and the running campaign's servers. */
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
  const [params, setParams] = useUrlParams();
  const scope = useScope();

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

  const admin = administersCustomer(me);
  const header = (
    <PageHeader
      title={t("campaigns.title")}
      sub={<p className={own.intro}>{t("campaigns.intro")}</p>}
      meta={updatedAt !== null || error !== null ? <RefreshLine updatedAt={updatedAt} stale={stale} /> : undefined}
      actions={
        <>
          <ButtonLink href={SOFTWARE_CATALOG_PATH}>{t("campaigns.software.link")}</ButtonLink>
          {admin && (
            <ButtonLink variant="k" href={NEW_CAMPAIGN_PATH}>
              {t("campaigns.newCampaign")}
            </ButtonLink>
          )}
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
  const group = CAMPAIGN_GROUPS.find((g) => g === params.get("state")) ?? null;
  const search = (params.get("q") ?? "").trim().toLowerCase();
  const order = ORDERS[params.get("sort") ?? ""] ?? ORDERS.state!;
  const rows = inScope
    .filter((c) => (!group || inGroup(c, group)) && (!search || c.name.toLowerCase().includes(search)))
    .sort(order);
  const customers = new Set(inScope.map((c) => c.customer_id));
  const siteName = (id: string) => data.sites.find((s) => s.id === id)?.name ?? t("campaigns.aSite");
  const count = (g: CampaignGroup) => inScope.filter((c) => inGroup(c, g)).length;
  const attention = inScope.filter(needsAttention);
  const running = data.running && inScope.some((c) => c.id === data.running!.id) ? data.running : null;
  // Drafts get their filter only when there are some.
  const groups = CAMPAIGN_GROUPS.filter((g) => g !== "draft" || count(g) > 0 || group === g);
  const nothingPlanned = admin && count("scheduled") === 0 && (!group || group === "scheduled");

  return (
    <div className={own.page}>
      {header}
      {stale && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {actionError && <Banner tone="bad">{actionError}</Banner>}
      {attention.length > 0 && (
        <AttentionBanner campaigns={attention} filtered={group === "attention"} onFilter={() => setParams({ state: "attention" })} />
      )}
      {inScope.length === 0 ? (
        <EmptyState
          title={t("campaigns.empty.title")}
          actions={
            admin ? (
              <ButtonLink variant="k" href={NEW_CAMPAIGN_PATH}>
                {t("campaigns.newCampaign")}
              </ButtonLink>
            ) : (
              <ButtonLink href={scopedHref("/", scope)}>{t("campaigns.backToFleet")}</ButtonLink>
            )
          }
        >
          {t("campaigns.empty.text")}
        </EmptyState>
      ) : (
        <>
          <div className={own.toolbar}>
            <div className={own.groups} role="group" aria-label={t("campaigns.filters")}>
              {[null, ...groups].map((g) => (
                <button
                  key={g ?? "all"}
                  type="button"
                  className={cx(own.chip, (g ? count(g) : inScope.length) > 0 && own.chipFull)}
                  aria-pressed={group === g}
                  onClick={() => setParams({ state: g })}
                >
                  {t(g ? `campaigns.group.${g}` : "campaigns.group.all")}{" "}
                  <span className={g === "attention" && count(g) > 0 ? own.groupWarn : own.groupCount}>
                    {g ? count(g) : inScope.length}
                  </span>
                </button>
              ))}
            </div>
            <FilterBar
              label={t("campaigns.searchLabel")}
              clears={["state"]}
              filters={[
                {
                  name: "sort",
                  label: t("campaigns.sort"),
                  options: [
                    { value: "name", label: t("campaigns.sort.name") },
                    { value: "newest", label: t("campaigns.sort.newest") },
                  ],
                },
              ]}
              search={{ name: "q", label: t("campaigns.search"), placeholder: t("campaigns.searchPlaceholder"), width: 240 }}
            />
          </div>
          {rows.length === 0 ? (
            <NoMatches names={["state", "q"]}>{t("campaigns.noMatch")}</NoMatches>
          ) : (
            <ul className={own.cards} aria-label={t("campaigns.label")}>
              {rows.map((c) => (
                <CampaignCard
                  key={c.id}
                  campaign={c}
                  now={now}
                  where={c.site_id ? siteName(c.site_id) : null}
                  customer={multiCustomer(me) && customers.size > 1 ? c.customer_name : null}
                  actions={
                    administersCustomer(me, c.customer_id) &&
                    CARD_ACTIONS.filter((a) => canAct(a, c.state)).map((a) =>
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
              ))}
            </ul>
          )}
          {nothingPlanned && (
            <div className={own.nextHint}>
              <div>
                <strong className={own.nextHintTitle}>{t("campaigns.noScheduled.title")}</strong>
                <p className={own.note}>{t("campaigns.noScheduled.text")}</p>
              </div>
              <ButtonLink href={NEW_CAMPAIGN_PATH}>{t("campaigns.noScheduled.action")}</ButtonLink>
            </div>
          )}
        </>
      )}
      {running && <RunningServers campaign={running} sites={data.sites} now={now} />}
      {data.more && <p className={own.note}>{t("campaigns.showing", { count: data.campaigns.length })}</p>}
    </div>
  );
}

/** "1 campaign to look at": the campaigns with servers to run again, and the way to them. */
function AttentionBanner({ campaigns, filtered, onFilter }: { campaigns: Campaign[]; filtered: boolean; onFilter: () => void }) {
  const [one] = campaigns;
  const shown = campaigns.slice(0, 3).map((c) => c.name);
  return (
    <section className={own.attention} aria-labelledby="campaigns-attention">
      <WarnIcon />
      <div className={own.attentionText}>
        <strong id="campaigns-attention" className={own.attentionTitle}>
          {t("campaigns.attention.title", { count: campaigns.length })}
        </strong>
        <p className={own.attentionNote}>
          {campaigns.length === 1
            ? t("campaigns.attention.one", { name: one!.name, what: attentionText(one!) })
            : [shown.join(", "), campaigns.length > shown.length && t("campaigns.picker.more", { count: campaigns.length - shown.length })]
                .filter(Boolean)
                .join(" ")}
        </p>
      </div>
      {campaigns.length === 1 ? (
        <ButtonLink className={own.attnButton} href={campaignHref(one!.id)}>
          {t("campaigns.attention.open")}
        </ButtonLink>
      ) : (
        !filtered && (
          <Button className={own.attnButton} onClick={onFilter}>
            {t("campaigns.attention.show")}
          </Button>
        )
      )}
    </section>
  );
}

/** Why a campaign waits for someone: its servers that did not get the update, those to run again, or its error. */
function attentionText(campaign: Campaign): string {
  const count = failedServers(campaign);
  if (count > 0 && campaign.progress.expired === count) return t("campaigns.notReceived", { count });
  if (count > 0) return t("campaigns.toRunAgain", { count });
  return campaign.error ?? campaignStateWord(campaign.state);
}

export function WarnIcon() {
  return (
    <svg className={own.warnIcon} width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
      <path d="M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" />
    </svg>
  );
}

/** One campaign: its name and state, what and where, its servers by status, and when it ran or runs. */
function CampaignCard({
  campaign: c,
  now,
  where,
  customer,
  actions,
}: {
  campaign: Campaign;
  now: Date;
  /** The site's name, when the campaign has one. */
  where: string | null;
  customer: string | null;
  actions: ReactNode;
}) {
  const { total, succeeded, in_progress } = c.progress;
  const toRunAgain = failedServers(c);
  const target = where ? t("campaigns.card.site", { site: where, count: total }) : t("campaigns.servers", { count: total });
  const window =
    c.windows.length === 0
      ? t("campaigns.anyTime")
      : `${shortWindow(c.windows[0]!)}${c.windows.length > 1 ? ` +${c.windows.length - 1}` : ""}`;
  const line = [customer, campaignSubline(c), target, window, c.recurring && t("campaigns.fact.recurring")].filter(Boolean);
  const [whenLabel, whenValue] = when(c, now, window);
  return (
    <li className={own.card}>
      <div className={own.cardMain}>
        <div className={own.cardTitle}>
          <Link className={own.cardLink} href={campaignHref(c.id)}>
            {c.name}
          </Link>
          {/* A campaign waiting for someone says why rather than its state, which the filters tell. */}
          {needsAttention(c) && toRunAgain > 0 ? (
            <Tag tone="warn">{t("campaigns.toRunAgain", { count: toRunAgain })}</Tag>
          ) : (
            <CampaignStateTag campaign={c} />
          )}
        </div>
        <p className={own.note}>{line.join(" · ")}</p>
        {c.state === "failed" && c.error && <p className={own.note}>{c.error}</p>}
      </div>
      <div className={own.cardProgress}>
        <p className={own.cardCounts}>
          <span>
            <strong>{succeeded}</strong> {t(c.software ? "campaigns.card.done" : "campaigns.card.upToDate", { total })}
          </span>
          {toRunAgain > 0 ? (
            <span className={own.warnText}>
              {[
                (c.progress.expired ?? 0) > 0 && t("campaigns.card.notReceived", { count: c.progress.expired ?? 0 }),
                toRunAgain > (c.progress.expired ?? 0) &&
                  t(isFinal(c.state) ? "campaigns.toRunAgainShort" : "campaigns.progress.failed", {
                    count: toRunAgain - (c.progress.expired ?? 0),
                  }),
              ]
                .filter(Boolean)
                .join(" · ")}
            </span>
          ) : (c.progress.set_aside ?? 0) > 0 ? (
            <span className={own.dim}>{t("campaigns.card.setAside", { count: c.progress.set_aside ?? 0 })}</span>
          ) : (
            in_progress > 0 && <span className={own.dim}>{t("campaigns.progress.inProgress", { count: in_progress })}</span>
          )}
        </p>
        <CampaignBar progress={c.progress} />
      </div>
      <div className={own.cardWhen}>
        <p>
          <span className={own.dim}>{whenLabel}</span>
          <span>{whenValue}</span>
        </p>
        {actions && <div className={own.cardActions}>{actions}</div>}
      </div>
      <svg className={own.chevron} width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
        <path d="m9 6 6 6-6 6" />
      </svg>
    </li>
  );
}

/** The card's last column: where a run stands, when it starts, or when the last one ended. */
function when(c: Campaign, now: Date, window: string): [string, string] {
  switch (c.state) {
    case "running":
    case "paused":
      return [campaignStateWord(c.state), waveText(c)];
    case "scheduled":
      return [t("campaigns.card.starts"), c.next_window ? nextWindowText(c.next_window, now) : window];
    case "draft":
      return [t("campaigns.card.notStarted"), window];
    default:
      return [t("campaigns.card.lastRun"), lastRun(c, now)];
  }
}

/** "17 Nov 04:00–05:00": from the first batch of the last run to its end, or its end alone. */
function lastRun(c: Campaign, now: Date): string {
  if (!c.finished_at) return t("campaigns.card.never");
  const end = new Date(c.finished_at);
  if (!c.first_batch_at) return shortTime(end, now);
  const start = new Date(c.first_batch_at);
  // shortTime writes the date for any other day than its second argument.
  return `${shortTime(start, now)}–${shortTime(end, start)}`;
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
  // Two columns, the batch and result under them, so the table fits a phone without scrolling.
  const columns: Column<Target>[] = [
    {
      key: "server",
      header: t("campaigns.column.serverOf", { campaign: campaign.name }),
      cell: (s) => (
        <PrimaryCell
          title={s.hostname}
          href={serverHref(s.server_id)}
          sub={[
            sites.find((site) => site.id === s.site_id)?.name,
            t("campaigns.batchOf", { current: s.wave + 1, total: campaign.wave_count }),
          ]
            .filter(Boolean)
            .join(" · ")}
        />
      ),
    },
    {
      key: "state",
      header: t("campaigns.column.state"),
      className: own.wrap,
      cell: (s) => {
        const result = s.error ?? (s.exit_code === null ? null : t("campaigns.exit", { code: String(s.exit_code) }));
        return (
          <>
            <ServerStatusLabel status={s.status} />
            {s.finished_at && <span className={own.dim}> {shortTime(new Date(s.finished_at), now)}</span>}
            {result && <div className={own.dim}>{result}</div>}
          </>
        );
      },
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
