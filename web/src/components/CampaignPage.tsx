"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { useCallback, useEffect, useState } from "react";

import { t } from "@/i18n";
import {
  ApiError,
  type CampaignAction,
  type CampaignDetail,
  type CampaignRun,
  type CampaignServer,
  type CampaignWave,
  type Me,
  type Server,
  type Site,
  api,
  describeError,
  isAbortError,
} from "@/lib/api";
import {
  canAct,
  canDelete,
  canRelaunch,
  describeSources,
  classificationName,
  MANAGER_NAMES,
  describeUpdate,
  upgradeStepText,
  failedServers,
  isFinal,
  needsAttention,
  nextWindowText,
  serverStatusWord,
  shortWindow,
  stateLabel,
} from "@/lib/campaigns";
import { formatHourMinute } from "@/lib/clock";
import { formatDateTime, formatDuration } from "@/lib/format";
import { administersCustomer, multiCustomer, readsCustomers, useMe } from "@/lib/me";
import { shortTime } from "@/lib/mirrors";
import { presence } from "@/lib/serverState";
import { CAMPAIGNS_PATH, copyCampaignHref, editCampaignHref, serverHref } from "@/lib/routes";
import { usePolling } from "@/lib/usePolling";
import { UUID } from "@/lib/uuid";

import { CampaignBar, CampaignStateTag, RunStateLabel, ServerStatusLabel, StartMajor, WarnIcon } from "./CampaignList";
import own from "./Campaigns.module.css";
import { BackLink } from "./CampaignUi";
import { REFRESH_MS } from "./FleetOverview";
import { cx } from "./ui/cx";
import { Button, ButtonLink } from "./ui/Button";
import { type Column, DataTable } from "./ui/DataTable";
import { FactsBox } from "./ui/FactsBox";
import { InlineConfirm } from "./ui/InlineConfirm";
import { Banner, LoadingBlock, NoPermission, NotFound, PageHeader } from "./ui/PageState";
import { RowMenu, type RowMenuItem } from "./ui/RowMenu";
import { Missing } from "./ui/Missing";
import { RelativeTime } from "./ui/RelativeTime";
import { Label, StatusLabel } from "./ui/StatusLabel";
import type { Tone } from "./ui/tone";

/** `/campaigns/view/?id=…` (ADR-0020 routing). */
export function CampaignView() {
  const id = useSearchParams().get("id");
  const me = useMe();
  if (!me || !readsCustomers(me)) {
    return multiCustomer(me) ? (
      <NoPermission title={t("campaigns.role.customerTitle")}>{t("campaigns.role.customerShort")}</NoPermission>
    ) : (
      <NoPermission title={t("campaigns.role.sitesTitle")}>{t("campaigns.role.sitesShort")}</NoPermission>
    );
  }
  return <CampaignPage key={id} id={id} me={me} />;
}

/** Nothing changes any more: a draft, or a final campaign without commands in flight. */
function settled(campaign: CampaignDetail | null | undefined): boolean {
  if (!campaign) return campaign === null;
  return campaign.state === "draft" || (isFinal(campaign.state) && campaign.progress.in_progress === 0);
}

export function CampaignPage({ id, me }: { id: string | null; me: Me }) {
  const valid = id !== null && UUID.test(id);
  /** Undefined until loaded, null when not found or out of scope. */
  const [campaign, setCampaign] = useState<CampaignDetail | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  // The site's name for "where"; a campaign without one, or sites unread, does without.
  const [sites, setSites] = useState<Site[]>([]);
  const load = useCallback(
    async (signal?: AbortSignal) => {
      try {
        setCampaign(await api.campaign(id ?? "", signal));
        setError(null);
      } catch (e) {
        if (isAbortError(e)) return;
        if (e instanceof ApiError && e.status === 404) setCampaign(null);
        else setError(describeError(e));
      }
    },
    [id],
  );
  // Polls while the runner or agents may still change something; an
  // action's answer restarts it.
  usePolling(load, REFRESH_MS, valid && !settled(campaign));
  useEffect(() => {
    if (campaign) document.title = `${campaign.name} · MonitorFlow`;
  }, [campaign]);
  const siteId = campaign?.site_id ?? null;
  useEffect(() => {
    if (!siteId) return;
    const controller = new AbortController();
    api.sites(controller.signal).then(
      (list) => setSites(list.sites),
      () => setSites([]),
    );
    return () => controller.abort();
  }, [siteId]);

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
    return error ? <Banner tone="bad">{error}</Banner> : <LoadingBlock label={t("campaigns.loading")} />;
  }
  const site = campaign.site_id ? (sites.find((s) => s.id === campaign.site_id)?.name ?? t("campaigns.aSite")) : null;
  const toRunAgain = failedServers(campaign);
  const where = site
    ? t("campaigns.card.site", { site, count: campaign.progress.total })
    : t("campaigns.servers", { count: campaign.progress.total });
  const summary = [describeUpdate(campaign.spec, campaign.agent_version, campaign.major_upgrade ?? null, campaign.software ?? null), where, windowsText(campaign)];
  const facts = [
    ...(multiCustomer(me) ? [{ label: t("campaigns.fact.customer"), value: campaign.customer_name }] : []),
    ...approvalFacts(campaign),
    ...(campaign.sources
      ? [
          {
            label: t("campaigns.fact.snapshots"),
            value: t(campaign.sources.mode === "replace" ? "campaigns.fact.replace" : "campaigns.fact.add", {
              sources: describeSources(campaign.sources),
            }),
          },
        ]
      : []),
  ];

  return (
    <div className={own.page}>
      <BackLink href={CAMPAIGNS_PATH}>{t("campaigns.label")}</BackLink>
      <PageHeader
        detail
        title={campaign.name}
        status={
          <CampaignStateTag
            campaign={campaign}
            large
            extra={needsAttention(campaign) && toRunAgain > 0 ? t("campaigns.toRunAgain", { count: toRunAgain }) : null}
          />
        }
        sub={<p className={own.intro}>{summary.join(" · ")}</p>}
        actions={
          administersCustomer(me, campaign.customer_id) && <Actions campaign={campaign} onChange={setCampaign} />
        }
      />
      {error && <Banner tone="warn">{t("campaigns.refreshFailed", { error })}</Banner>}
      {campaign.error && <Banner tone="bad" role="status">{campaign.error}</Banner>}
      <Progress campaign={campaign} />
      {toRunAgain > 0 && (
        <ToRunAgain
          campaign={campaign}
          admin={administersCustomer(me, campaign.customer_id)}
          onChange={setCampaign}
        />
      )}
      {campaign.progress.succeeded > 0 && <Succeeded campaign={campaign} />}
      <Configuration campaign={campaign} site={site} />
      {facts.length > 0 && <FactsBox columns={2} facts={facts} />}
      {campaign.waves.map((wave) => (
        <Wave
          key={wave.index}
          wave={wave}
          // The batch under way is open; a finished run's are told above, so they stay closed.
          current={!isFinal(campaign.state) && wave.index === (campaign.current_wave ?? 0)}
          several={campaign.waves.length > 1}
        />
      ))}
      {(campaign.previous_runs ?? 0) > 0 && (
        <EarlierRuns key={campaign.previous_runs} id={campaign.id} />
      )}
    </div>
  );
}

/** "Every day 04:00–05:00", the windows one after the other, or "any time". */
function windowsText(campaign: Pick<CampaignDetail, "windows">): string {
  return campaign.windows.length === 0 ? t("campaigns.anyTime") : campaign.windows.map(shortWindow).join(" ; ");
}

/** The campaign's servers whose status is one of `statuses`. */
function serversIn(campaign: CampaignDetail, statuses: CampaignServer["status"][]): number {
  return campaign.waves.reduce((sum, w) => sum + w.servers.filter((s) => statuses.includes(s.status)).length, 0);
}

/**
 * "14 / 16 servers updated", the bar, the servers by what happened to them, and beside it
 * a short history: created, start requested, batches started, end.
 */
function Progress({ campaign }: { campaign: CampaignDetail }) {
  const { total, succeeded, in_progress, pending, cancelled } = campaign.progress;
  const expired = serversIn(campaign, ["expired"]);
  const failed = failedServers(campaign) - expired - cancelled;
  const final = isFinal(campaign.state);
  // The class of the dot, the words, and whether the line shows.
  const legend: [string | undefined, string, number][] = [
    [own.barOk, t("campaigns.legend.succeeded", { count: succeeded }), succeeded],
    [own.barFailed, t("campaigns.legend.expired", { count: expired }), expired],
    // Said even at zero once some did not get it: nothing failed to install.
    [failed > 0 ? own.barBad : own.dotMuted, t("campaigns.legend.failed", { count: failed }), failed > 0 || expired > 0 ? 1 : 0],
    [own.barFailed, t("campaigns.legend.cancelled", { count: cancelled }), cancelled],
    [own.barRunning, t("campaigns.legend.inProgress", { count: in_progress }), in_progress],
    [own.dotMuted, t("campaigns.legend.setAside", { count: campaign.progress.set_aside ?? 0 }), campaign.progress.set_aside ?? 0],
    [own.dotMuted, t("campaigns.legend.pending", { count: pending }), final ? 0 : pending],
  ];
  return (
    <section className={cx(own.panel, own.progressPanel)} aria-label={t("campaigns.progressLabel")}>
      <div className={own.progressMain}>
        <p className={own.figure}>
          <span className={own.big}>
            {succeeded}
            <span className={own.total}> / {total}</span>
          </span>
          <span>{t(campaign.software ? "campaigns.detail.done" : "campaigns.detail.updated", { count: total })}</span>
        </p>
        <CampaignBar progress={campaign.progress} expired={expired} large />
        <ul className={own.legend}>
          {legend
            .filter(([, , shown], i) => i === 0 || shown > 0)
            .map(([className, text]) => (
              // A line that says nothing happened (no dot of its own) reads greyer.
              <li key={text} className={className === own.dotMuted ? own.quiet : undefined}>
                <span className={cx(own.dot, className)} aria-hidden="true" />
                {text}
              </li>
            ))}
        </ul>
      </div>
      <History campaign={campaign} expired={expired} />
    </section>
  );
}

/** The few moments that tell the run: created, start requested, batches started, its end. */
function History({ campaign, expired }: { campaign: CampaignDetail; expired: number }) {
  const now = new Date();
  const started = campaign.waves.filter((w) => w.started_at);
  // A long run shows its first and last batch only.
  const shown = started.length > 2 ? [started[0]!, started.at(-1)!] : started;
  const items: { label: string; at: string; note?: string; tone?: string | undefined }[] = [
    { label: t("campaigns.history.created"), at: campaign.created_at },
    // Start moves a campaign to Scheduled until its window opens: until a batch is queued, it is only requested.
    ...(campaign.started_at && campaign.current_wave === null
      ? [{ label: t("campaigns.fact.startRequested"), at: campaign.started_at }]
      : []),
    ...shown.map((w) => ({ label: t("campaigns.history.batch", { number: w.index + 1 }), at: w.started_at! })),
    ...(campaign.finished_at
      ? [
          {
            label: stateLabel(campaign).word,
            at: campaign.finished_at,
            note: expired > 0 ? t("campaigns.legend.expired", { count: expired }) : undefined,
            tone: failedServers(campaign) > 0 ? own.barFailed : own.barOk,
          },
        ]
      : []),
  ];
  return (
    <ol className={own.history} aria-label={t("campaigns.history.label")}>
      {items.map((item) => (
        <li key={`${item.label}-${item.at}`}>
          <span className={`${own.dot} ${item.tone ?? own.dotMuted}`} aria-hidden="true" />
          <span>
            <span className={own.dim}>{item.label}</span>
            <br />
            <time dateTime={item.at} title={formatDateTime(item.at)}>
              {shortTime(new Date(item.at), now)}
            </time>
            {item.note && ` · ${item.note}`}
          </span>
        </li>
      ))}
    </ol>
  );
}

/** A server of the campaign that did not succeed, with what happened to it. */
const TO_RUN_AGAIN: CampaignServer["status"][] = ["expired", "failed", "skipped", "cancelled"];

/** What happened to a server left to run again: a word, then when or why. */
function happened(server: CampaignServer, now: Date): { word: string; tone: Tone; detail: string | null } {
  const at = server.finished_at ? shortTime(new Date(server.finished_at), now) : null;
  switch (server.status) {
    case "expired":
      return { word: t("campaigns.again.notReceived"), tone: "warn", detail: at && t("campaigns.again.expiredAt", { time: at }) };
    case "cancelled":
      return { word: serverStatusWord("cancelled"), tone: "neutral", detail: at && t("campaigns.again.cancelledAt", { time: at }) };
    default:
      return {
        word: serverStatusWord(server.status),
        tone: "bad",
        // The agent's or the server's own words (ADR-0136).
        detail: server.error ?? (server.exit_code === null ? null : t("campaigns.exit", { code: String(server.exit_code) })),
      };
  }
}

/**
 * "2 servers to run again": why, the button that runs them again once the campaign is over,
 * and each one with what happened, its agent's state and a way to its page.
 */
function ToRunAgain({
  campaign,
  admin,
  onChange,
}: {
  campaign: CampaignDetail;
  admin: boolean;
  onChange: (c: CampaignDetail) => void;
}) {
  const now = new Date();
  const rows = campaign.waves.flatMap((w) => w.servers).filter((s) => TO_RUN_AGAIN.includes(s.status));
  const [agents, setAgents] = useState<Map<string, Server> | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    api.servers(controller.signal).then(
      (list) => setAgents(new Map(list.servers.map((s) => [s.id, s]))),
      () => setAgents(new Map()),
    );
    return () => controller.abort();
  }, []);
  const count = failedServers(campaign);
  const statuses = new Set(rows.map((s) => (s.status === "skipped" ? "failed" : s.status)));
  const lastExpiry = rows
    .filter((s) => s.status === "expired" && s.finished_at)
    .map((s) => s.finished_at!)
    .sort()
    .at(-1);
  const reason =
    statuses.size !== 1
      ? t("campaigns.again.mixed")
      : statuses.has("expired")
        ? t("campaigns.again.expired", { time: lastExpiry ? formatHourMinute(new Date(lastExpiry)) : "" })
        : statuses.has("cancelled")
          ? t("campaigns.again.cancelled")
          : t("campaigns.again.failed");
  return (
    <section className={own.again} aria-labelledby="campaign-again">
      <div className={own.againHead}>
        <div className={own.againText}>
          <div className={own.againTitle}>
            <WarnIcon />
            <h2 id="campaign-again" className={own.panelTitle}>
              {t("campaigns.toRunAgain", { count })}
            </h2>
          </div>
          <p className={own.attentionNote}>{reason}</p>
        </div>
        {admin && canRelaunch(campaign) && (
          <div className={own.solidWarn}>
            <InlineConfirm
              trigger={t("campaigns.again.run", { count })}
              title={t("campaigns.relaunchFailed.title", { name: campaign.name })}
              consequence={t("campaigns.relaunchFailed.consequence")}
              confirmLabel={t("campaigns.relaunchFailed.confirm")}
              triggerVariant="k"
              confirmVariant="k"
              pendingLabel={t("campaigns.relaunch.pending")}
              onConfirm={async () => onChange(await api.relaunchCampaign(campaign.id, "failed"))}
              describeError={(e) => t("campaigns.relaunch.failed", { error: describeError(e) })}
            />
          </div>
        )}
      </div>
      <table className={own.againTable}>
        <thead>
          <tr>
            <th scope="col">{t("campaigns.column.server")}</th>
            <th scope="col">{t("campaigns.again.what")}</th>
            <th scope="col">{t("campaigns.again.agent")}</th>
            <th scope="col">
              <span className="visually-hidden">{t("campaigns.again.view")}</span>
            </th>
          </tr>
        </thead>
        <tbody>
          {rows.map((s) => {
            const what = happened(s, now);
            const agent = agents?.get(s.server_id);
            return (
              <tr key={s.server_id}>
                <td>
                  <Link href={serverHref(s.server_id)}>
                    <b>{s.hostname}</b>
                  </Link>
                </td>
                <td>
                  <span className={cx(own.what, own[`what-${what.tone}`])}>{what.word}</span>
                  {what.detail && <div className={own.note}>{what.detail}</div>}
                </td>
                <td>
                  {!agents ? null : agent ? (
                    <>
                      <StatusLabel kind="server" value={presence(agent)} />
                      {presence(agent) !== "online" && agent.last_heartbeat && (
                        <>
                          {" "}
                          <span className={own.note}>
                            <RelativeTime value={agent.last_heartbeat} now={now} />
                          </span>
                        </>
                      )}
                    </>
                  ) : (
                    <Missing word="unknown" className={own.dim} />
                  )}
                </td>
                <td className={own.againView}>
                  <ButtonLink size="small" href={serverHref(s.server_id)}>
                    {t("campaigns.again.view")}{" "}
                    <span className="visually-hidden">{s.hostname}</span>
                  </ButtonLink>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </section>
  );
}

/** The servers that succeeded, as a grid of names and times; each opens the server's commands. */
function Succeeded({ campaign }: { campaign: CampaignDetail }) {
  const now = new Date();
  const servers = campaign.waves
    .flatMap((w) => w.servers)
    .filter((s) => s.status === "succeeded")
    .sort((a, b) => a.hostname.localeCompare(b.hostname));
  const allZero = servers.every((s) => s.exit_code === 0);
  return (
    <section className={own.panel} aria-labelledby="campaign-succeeded">
      <div className={own.panelHead}>
        <h2 id="campaign-succeeded" className={own.panelTitle}>
          <span className={own.okMark} aria-hidden="true">
            ✓
          </span>{" "}
          {t("campaigns.succeeded.title", { count: servers.length })}
        </h2>
        <span className={own.note}>
          {allZero ? t("campaigns.succeeded.allZero") : t("campaigns.succeeded.details")}
        </span>
      </div>
      <ul className={own.okGrid}>
        {servers.map((s) => (
          <li key={s.server_id}>
            <Link href={serverHref(s.server_id, "commands")}>
              <span>{s.hostname}</span>
              {s.finished_at && (
                <time className={own.dim} dateTime={s.finished_at} title={formatDateTime(s.finished_at)}>
                  {shortTime(new Date(s.finished_at), now)}
                </time>
              )}
            </Link>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** What, where, when and how safely, in four boxes. */
function Configuration({ campaign, site }: { campaign: CampaignDetail; site: string | null }) {
  const { spec } = campaign;
  const wholeSystem = campaign.agent_version !== null || !!campaign.major_upgrade;
  const zones = [...new Set(campaign.windows.flatMap((w) => (w.kind === "once" ? [] : [w.timezone])))];
  const { value, unit } = campaign.failure_threshold;
  const boxes: [string, string, (string | false | null)[]][] = [
    [
      t("campaigns.config.what"),
      describeUpdate({ ...spec, allow_reboot: false }, campaign.agent_version, campaign.major_upgrade ?? null, campaign.software ?? null),
      [!wholeSystem && t(spec.allow_reboot ? "campaigns.config.reboot" : "campaigns.config.noReboot")],
    ],
    [
      t("campaigns.config.where"),
      site
        ? t(campaign.server_ids?.length ? "campaigns.config.siteAndServers" : "campaigns.config.site", { site })
        : t("campaigns.config.chosen"),
      [`${t("campaigns.servers", { count: campaign.progress.total })}, ${t("campaigns.batches", { count: campaign.wave_count })}`],
    ],
    [
      t("campaigns.config.when"),
      windowsText(campaign),
      [
        zones.join(", "),
        campaign.recurring === true && t("campaigns.fact.recurring"),
        // When it will run: not for a run that is over and will not come back.
        !!campaign.next_window &&
          (!isFinal(campaign.state) || campaign.recurring === true) &&
          t("campaigns.summary.next", { when: nextWindowText(campaign.next_window) }),
      ],
    ],
    [
      t("campaigns.config.safety"),
      unit === "percent"
        ? t("campaigns.config.stopPercent", { value })
        : value === 0
          ? t("campaigns.config.stopFirst")
          : t("campaigns.config.stopCount", { count: value }),
      [
        campaign.wave_count > 1 && t("campaigns.config.batchesWait"),
        campaign.retry_offline === true && t("campaigns.config.offline"),
        t("campaigns.config.expiresAfter", { duration: formatDuration(campaign.command_ttl_s) }),
      ],
    ],
  ];
  return (
    <section className={own.panel} aria-labelledby="campaign-config">
      <h2 id="campaign-config" className={own.panelTitle}>
        {t("campaigns.config.title")}
      </h2>
      <dl className={own.config}>
        {boxes.map(([label, main, subs]) => (
          <div key={label}>
            <dt className={own.dim}>{label}</dt>
            <dd>{main}</dd>
            {subs.filter(Boolean).map((sub) => (
              <dd key={sub as string} className={own.note}>
                {sub}
              </dd>
            ))}
          </div>
        ))}
      </dl>
    </section>
  );
}

/** The runs that ended before the campaign was edited or run again (ADR-0173), newest first. */
function EarlierRuns({ id }: { id: string }) {
  const [runs, setRuns] = useState<CampaignRun[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    api.campaignRuns(id, controller.signal).then(
      (list) => setRuns(list.runs),
      (e: unknown) => {
        if (!isAbortError(e)) setError(describeError(e));
      },
    );
    return () => controller.abort();
  }, [id]);
  return (
    <section aria-labelledby="campaign-runs-title" className={own.runs}>
      <h2 id="campaign-runs-title" className={own.runsTitle}>
        {t("campaigns.runs.title")}
      </h2>
      {error ? (
        <Banner tone="warn">{t("campaigns.runs.failed", { error })}</Banner>
      ) : !runs ? (
        <LoadingBlock label={t("campaigns.runs.loading")} />
      ) : (
        runs.map((run) => <Run key={run.number} run={run} />)
      )}
    </section>
  );
}

function Run({ run }: { run: CampaignRun }) {
  const title = t("campaigns.runs.run", { number: run.number });
  const { succeeded, total } = run.progress;
  return (
    <details className={own.wave} aria-label={title}>
      <summary>
        <strong>{title}</strong>
        <RunStateLabel state={run.state} />
        <span>{t("campaigns.runs.succeeded", { succeeded, total })}</span>
        <span className={own.dim}>
          {run.started_at && t("campaigns.wave.started", { time: formatDateTime(run.started_at) })}
          {t("campaigns.wave.finished", { time: formatDateTime(run.finished_at) })}
        </span>
      </summary>
      <div className={own.runBody}>
        <p className={own.dim}>
          {run.settings.name} ·{" "}
          {describeUpdate(
            run.settings.spec,
            run.settings.agent_version,
            run.settings.major_upgrade ?? null,
            run.settings.software ?? null,
          )}
        </p>
        {run.error && <p className={own.dim}>{run.error}</p>}
        {run.waves.map((wave) => (
          <Wave key={wave.index} wave={wave} current={false} several={run.waves.length > 1} />
        ))}
      </div>
    </details>
  );
}

const actionLabel = (action: CampaignAction) => t(`campaigns.action.${action}`);

type Confirm = "relaunch" | "stop" | "delete";

/** Start, pause or resume, Edit, and the rest under More, each confirmed in place. */
function Actions({ campaign, onChange }: { campaign: CampaignDetail; onChange: (c: CampaignDetail) => void }) {
  const router = useRouter();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<Confirm | null>(null);
  const close = () => setConfirm(null);

  async function act(action: CampaignAction) {
    setBusy(true);
    setError(null);
    try {
      onChange(await api.campaignAction(campaign.id, action));
    } catch (e) {
      setError(t("campaigns.failed", { action: actionLabel(action), error: describeError(e) }));
    } finally {
      setBusy(false);
    }
  }

  const more: RowMenuItem[] = [
    { label: t("campaigns.action.duplicate"), href: copyCampaignHref(campaign.id) },
    ...(canRelaunch(campaign) ? [{ label: t("campaigns.relaunch.trigger"), onSelect: () => setConfirm("relaunch") }] : []),
    // A draft is deleted rather than stopped.
    ...(canAct("stop", campaign.state) && campaign.state !== "draft"
      ? [{ label: t("campaigns.stop.trigger"), onSelect: () => setConfirm("stop"), danger: true }]
      : []),
    ...(canDelete(campaign) ? [{ label: t("campaigns.delete.trigger"), onSelect: () => setConfirm("delete"), danger: true }] : []),
  ];

  return (
    <div className={own.actions}>
      {/* A major upgrade starts after a confirmation naming the releases and the servers (ADR-0182). */}
      {campaign.major_upgrade && canAct("start", campaign.state) && (
        <StartMajor
          campaign={campaign}
          spec={campaign.major_upgrade}
          onStart={async () => onChange(await api.campaignAction(campaign.id, "start"))}
        />
      )}
      {(["start", "pause", "resume"] as const)
        .filter((action) => canAct(action, campaign.state) && !(action === "start" && campaign.major_upgrade))
        .map((action) => (
          <Button
            key={action}
            variant={action === "start" ? "k" : "default"}
            disabled={busy}
            onClick={() => void act(action)}
          >
            {actionLabel(action)}
          </Button>
        ))}
      {/* Always offered: the form says what can change now (ADR-0173). */}
      <ButtonLink href={editCampaignHref(campaign.id)}>{t("campaigns.action.edit")}</ButtonLink>
      <RowMenu
        label={t("campaigns.more", { name: campaign.name })}
        trigger={t("campaigns.action.more")}
        size="default"
        items={more}
      />
      {confirm === "relaunch" && (
        <InlineConfirm
          trigger={t("campaigns.relaunch.trigger")}
          title={t("campaigns.relaunch.title", { name: campaign.name })}
          consequence={t("campaigns.relaunch.consequence")}
          confirmLabel={t("campaigns.relaunch.confirm")}
          confirmVariant="k"
          pendingLabel={t("campaigns.relaunch.pending")}
          onConfirm={async () => onChange(await api.relaunchCampaign(campaign.id, "all"))}
          describeError={(e) => t("campaigns.relaunch.failed", { error: describeError(e) })}
          onClose={close}
        />
      )}
      {confirm === "stop" && (
        <InlineConfirm
          trigger={t("campaigns.stop.trigger")}
          title={t("campaigns.stop.title", { name: campaign.name })}
          consequence={t("campaigns.stop.consequence")}
          confirmLabel={t("campaigns.stop.confirm")}
          pendingLabel={t("campaigns.stop.pending")}
          onConfirm={async () => onChange(await api.campaignAction(campaign.id, "stop"))}
          describeError={(e) => t("campaigns.stop.failed", { error: describeError(e) })}
          onClose={close}
        />
      )}
      {confirm === "delete" && (
        <InlineConfirm
          trigger={t("campaigns.delete.trigger")}
          title={t("campaigns.delete.title", { name: campaign.name })}
          consequence={t("campaigns.delete.consequence")}
          confirmLabel={t("campaigns.delete.confirm")}
          pendingLabel={t("campaigns.delete.pending")}
          onConfirm={async () => {
            await api.deleteCampaign(campaign.id);
            router.push(CAMPAIGNS_PATH);
          }}
          describeError={(e) => t("campaigns.delete.failed", { error: describeError(e) })}
          onClose={close}
        />
      )}
      {error && (
        <p className={own.error} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/** Two columns, the result under the state, so a batch's table fits a phone without scrolling. */
const serverColumns = (): Column<CampaignServer>[] => [
  {
    key: "server",
    header: t("campaigns.column.server"),
    cell: (s) => (
      <Link href={serverHref(s.server_id)}>
        <b>{s.hostname}</b>
      </Link>
    ),
  },
  {
    key: "status",
    header: t("campaigns.column.state"),
    className: own.wrap,
    cell: (s) => {
      const step = upgradeStepText(s);
      const result = s.error ?? (s.exit_code === null ? null : t("campaigns.exit", { code: String(s.exit_code) }));
      return (
        <>
          <ServerStatusLabel status={s.status} />
          {step && <span className={own.dim}> {step}</span>}
          {/* Empty until it is: the status already says it is not done. */}
          {s.finished_at && <span className={own.dim}> {formatDateTime(s.finished_at)}</span>}
          {result && <div className={own.dim}>{result}</div>}
        </>
      );
    },
  },
];

const WAVE_TONES = { pending: "neutral", running: "info", done: "ok" } as const;

/**
 * A batch as a `<details>` block: a `<progress>` with its percentage, when
 * it ran, then its servers. The counters above tell the numbers; the
 * batch's state shows only when there are several.
 */
function Wave({ wave, current, several }: { wave: CampaignWave; current: boolean; several: boolean }) {
  const number = wave.index + 1;
  const title = t("campaigns.wave.title", { number });
  const { total, succeeded, failed, cancelled } = wave.progress;
  const done = succeeded + failed + cancelled;
  const percent = total ? Math.round((done * 100) / total) : 0;

  return (
    <section aria-label={title}>
      <details className={own.wave} open={current || wave.state === "running"}>
        <summary>
          <strong>{title}</strong>
          {several && <Label tone={WAVE_TONES[wave.state]}>{t(`campaigns.wave.${wave.state}`)}</Label>}
          <progress max={total} value={done} aria-label={t("campaigns.wave.progress", { number })} />
          <span>{percent} %</span>
          {wave.started_at && (
            <span className={own.dim}>
              {t("campaigns.wave.started", { time: formatDateTime(wave.started_at) })}
              {wave.finished_at && t("campaigns.wave.finished", { time: formatDateTime(wave.finished_at) })}
            </span>
          )}
        </summary>
        <DataTable
          dense
          label={t("campaigns.wave.servers", { number })}
          columns={serverColumns()}
          rows={wave.servers}
          rowKey={(s) => s.server_id}
        />
      </details>
    </section>
  );
}

/**
 * The software of a software campaign, or the approved classifications and held updates and apps
 * of an update (ADR-0188) and its exclusions (ADR-0237), each only when set.
 */
function approvalFacts(campaign: CampaignDetail): { label: string; value: string }[] {
  const { spec, software } = campaign;
  if (software) {
    return [
      {
        label: t("campaigns.fact.software"),
        value: software.packages.map((p) => `${p.name} (${p.id}, ${p.source || p.manager})`).join(", "),
      },
    ];
  }
  const appHold = (spec.third_party ?? []).flatMap((s) => s.hold ?? []);
  return [
    ...(spec.classifications?.length
      ? [{ label: t("campaigns.fact.classifications"), value: spec.classifications.map(classificationName).join(", ") }]
      : []),
    ...(spec.hold?.length ? [{ label: t("campaigns.fact.hold"), value: spec.hold.join(", ") }] : []),
    ...(appHold.length > 0 ? [{ label: t("campaigns.fact.appHold"), value: appHold.join(", ") }] : []),
    ...(spec.exclude?.length
      ? [
          {
            label: t("campaigns.fact.exclude"),
            value: spec.exclude
              .map((r) => (r.manager === "os" ? r.pattern : `${r.pattern} (${MANAGER_NAMES[r.manager]})`))
              .join(", "),
          },
        ]
      : []),
  ];
}
