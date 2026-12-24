"use client";

import { type ReactNode, useCallback, useState } from "react";

import { t } from "@/i18n";
import { activeLocale } from "@/i18n/locale";
import {
  type ServerDetail,
  type WazuhAlert,
  type WazuhLink,
  type WazuhServer,
  type WazuhVulnerability,
  api,
  describeError,
} from "@/lib/api";
import { administersEverything, useMe } from "@/lib/me";
import { type Polled, usePolledData } from "@/lib/usePolledData";
import { WAZUH_READ_MS, stateTone } from "@/lib/wazuh";

import { LoadState } from "./LoadState";
import own from "./Wazuh.module.css";
import { ChooseAgent, agentActions, decide } from "./WazuhAgent";
import { ReadingBanners } from "./WazuhPage";
import { Button, buttonClass } from "./ui/Button";
import { type Column, DataTable } from "./ui/DataTable";
import { type Fact, FactsBox } from "./ui/FactsBox";
import { missingText } from "./ui/Missing";
import { Page } from "./ui/Page";
import { Banner, EmptyState } from "./ui/PageState";
import { RelativeTime } from "./ui/RelativeTime";
import { RowMenu } from "./ui/RowMenu";
import { Label } from "./ui/StatusLabel";
import { TableBox } from "./ui/TableBox";
import { formatDate } from "./ui/time";
import type { Tone } from "./ui/tone";

const SEVERITIES: Record<string, Tone> = { critical: "bad", high: "warn", medium: "neutral", low: "neutral" };
const RANK = ["critical", "high", "medium", "low"];

function Severity({ value }: { value: string }) {
  const known = RANK.includes(value) ? (value as "critical") : "none";
  return (
    <Label small tone={SEVERITIES[value] ?? "neutral"}>
      {t(`wazuh.severity.${known}`)}
    </Label>
  );
}

/** The Wazuh tab of a server (ADR-0247): its agent, its vulnerabilities, its serious alerts. */
export function ServerWazuhTab({ server }: { server: ServerDetail }) {
  const fetcher = useCallback((signal: AbortSignal) => api.serverWazuh(server.id, signal), [server.id]);
  const { data, error, updatedAt, refresh } = usePolledData(fetcher);
  if (!data || !updatedAt) return <LoadState what={t("wazuh.page.what")} error={error} onRetry={refresh} />;
  const row = data.server;
  if (!data.enabled || !row) return <EmptyState title={t("wazuh.page.off")}>{t("wazuh.page.offBody")}</EmptyState>;
  return (
    <Page>
      <ReadingBanners reading={data} now={updatedAt} />
      <Agent row={row} now={updatedAt} dashboard={data.dashboard_url} onChanged={refresh} />
      {row.agent &&
        (data.indexer ? (
          <>
            {/* A new agent is another machine's data: the lists start again. */}
            <Alerts key={`alerts-${row.agent.id}`} serverId={server.id} now={updatedAt} />
            <Vulnerabilities key={`vulnerabilities-${row.agent.id}`} serverId={server.id} known={row.vulnerabilities !== null || data.failing_since !== null || data.indexer_failing_since !== null} />
          </>
        ) : (
          <Banner tone="plain">{t("wazuh.tab.noIndexer")}</Banner>
        ))}
    </Page>
  );
}

/** The agent and its state, and for global administrators, which one it is. */
function Agent({ row, now, dashboard, onChanged }: { row: WazuhServer; now: Date; dashboard: string | null; onChanged: () => void }) {
  const admin = administersEverything(useMe());
  const [choosing, setChoosing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { agent, state } = row;
  async function act(link: WazuhLink | "automatic") {
    setError(null);
    try {
      await decide(row.server_id, link);
      onChanged();
    } catch (e) {
      setError(describeError(e));
    }
  }
  const stateLabel = <Label tone={stateTone(state)}>{t(`wazuh.agent.${state}`)}</Label>;
  const facts: Fact[] = agent
    ? [
        { label: t("wazuh.tab.state"), value: stateLabel },
        { label: t("wazuh.tab.agentName"), value: t("wazuh.choose.option", { name: agent.name, id: agent.id }) },
        { label: t("wazuh.tab.version"), value: agent.version ?? missingText("unknown") },
        {
          label: t("wazuh.tab.lastContact"),
          value: agent.last_keep_alive ? <RelativeTime value={agent.last_keep_alive} now={now} /> : missingText("never"),
        },
      ]
    : [{ label: t("wazuh.tab.state"), value: stateLabel }];
  const explained = state === "connected" || state === "disconnected" ? null : t(`wazuh.tab.${state}`);
  return (
    <>
      <FactsBox
        title={t("wazuh.tab.agent")}
        columns={agent ? 2 : 1}
        facts={facts}
        actions={
          <>
            {dashboard && (
              <a className={buttonClass({ size: "small" })} href={dashboard} target="_blank" rel="noreferrer">
                {t("wazuh.page.open")}
              </a>
            )}
            {admin && !choosing && (
              <RowMenu
                label={t("wazuh.action.menu", { server: row.hostname })}
                items={agentActions(row, (link) => void act(link), () => setChoosing(true))}
              />
            )}
          </>
        }
      />
      {explained && <Banner tone={state === "missing" || state === "never_connected" ? "warn" : "plain"}>{explained}</Banner>}
      {error && <Banner tone="bad">{error}</Banner>}
      {choosing && (
        <ChooseAgent
          server={row}
          onCancel={() => setChoosing(false)}
          onDone={() => {
            setChoosing(false);
            onChanged();
          }}
        />
      )}
    </>
  );
}

/** The box of one list read from Wazuh for this page: loading, failed, empty, or its table. */
function ListBox<D>({
  title,
  what,
  polled,
  meta,
  isEmpty,
  empty,
  children,
}: {
  title: string;
  what: string;
  polled: Polled<D>;
  meta: (data: D) => ReactNode;
  isEmpty: (data: D) => boolean;
  empty: (data: D) => string;
  children: (data: D) => ReactNode;
}) {
  const { data, error, refresh } = polled;
  return (
    <TableBox title={title} meta={data && !isEmpty(data) ? meta(data) : undefined} actions={data && error ? <Button size="small" onClick={refresh}>{t("ui.page.retry")}</Button> : undefined}>
      {!data ? (
        <div className={own.body}>
          <LoadState what={what} error={error} onRetry={refresh} describe={() => t("wazuh.tab.unavailable")} />
        </div>
      ) : isEmpty(data) ? (
        <p className={own.body}>{empty(data)}</p>
      ) : (
        children(data)
      )}
    </TableBox>
  );
}

/** "50 of 212" when only the first are shown, else how many. */
const shownOf = (shown: number, total: number) =>
  total > shown ? t("wazuh.tab.shown", { shown, total }) : total.toLocaleString(activeLocale());

const alertColumns = (now: Date): Column<WazuhAlert>[] => [
  {
    key: "at",
    header: t("wazuh.tab.column.when"),
    cell: (a) => (a.at ? <RelativeTime value={a.at} now={now} /> : missingText("unknown")),
  },
  { key: "severity", header: t("wazuh.tab.column.severity"), cell: (a) => <Severity value={a.severity} /> },
  {
    key: "title",
    header: t("wazuh.tab.column.alert"),
    cell: (a) => (
      <span className={own.agent}>
        {a.title}
        <span className={own.sub}>
          {a.level === null ? t("wazuh.tab.rule", { id: a.rule_id }) : t("wazuh.tab.ruleLevel", { id: a.rule_id, level: a.level })}
        </span>
      </span>
    ),
  },
  { key: "techniques", header: t("wazuh.tab.column.techniques"), cell: (a) => a.techniques.join(", ") || missingText("none") },
];

function Alerts({ serverId, now }: { serverId: string; now: Date }) {
  const fetcher = useCallback((signal: AbortSignal) => api.serverWazuhAlerts(serverId, signal), [serverId]);
  const polled = usePolledData(fetcher, { intervalMs: WAZUH_READ_MS });
  return (
    <ListBox
      title={t("wazuh.tab.alerts")}
      what={t("wazuh.tab.alertsWhat")}
      polled={polled}
      meta={(d) => `${shownOf(d.alerts.length, d.total)} · ${t("wazuh.tab.days", { count: d.days })}`}
      isEmpty={(d) => d.alerts.length === 0}
      empty={(d) => t("wazuh.tab.noAlert", { count: d.days })}
    >
      {(d) => (
        <DataTable
          bare
          dense
          label={t("wazuh.tab.alerts")}
          columns={alertColumns(now)}
          rows={d.alerts.map((alert, n) => ({ ...alert, n }))}
          rowKey={(a) => String(a.n)}
          pageSize={10}
        />
      )}
    </ListBox>
  );
}

const vulnerabilityColumns = (): Column<WazuhVulnerability>[] => [
  {
    key: "id",
    header: t("wazuh.tab.column.vulnerability"),
    sortValue: (v) => v.id,
    cell: (v) =>
      v.reference ? (
        <a className={own.reference} href={v.reference} target="_blank" rel="noreferrer">
          {v.id}
        </a>
      ) : (
        v.id
      ),
  },
  {
    key: "severity",
    header: t("wazuh.tab.column.severity"),
    sortValue: (v) => (RANK.includes(v.severity) ? RANK.indexOf(v.severity) : RANK.length),
    cell: (v) => <Severity value={v.severity} />,
  },
  {
    key: "score",
    header: t("wazuh.tab.column.score"),
    sortValue: (v) => v.score,
    cell: (v) => v.score?.toLocaleString(activeLocale(), { minimumFractionDigits: 1 }) ?? missingText("unknown"),
  },
  {
    key: "package",
    header: t("wazuh.tab.column.package"),
    sortValue: (v) => v.package,
    cell: (v) => (
      <span className={own.agent}>
        {v.package}
        <span className={own.sub}>{v.version}</span>
      </span>
    ),
  },
  {
    key: "detected",
    header: t("wazuh.tab.column.detected"),
    sortValue: (v) => v.detected_at,
    cell: (v) => (v.detected_at ? formatDate(new Date(v.detected_at)) : missingText("unknown")),
  },
];

/** `known` is false when Wazuh lists nothing on any server, which rather says that its detector is off. */
function Vulnerabilities({ serverId, known }: { serverId: string; known: boolean }) {
  const fetcher = useCallback((signal: AbortSignal) => api.serverWazuhVulnerabilities(serverId, signal), [serverId]);
  const polled = usePolledData(fetcher, { intervalMs: WAZUH_READ_MS });
  return (
    <ListBox
      title={t("wazuh.tab.vulnerabilities")}
      what={t("wazuh.tab.vulnerabilitiesWhat")}
      polled={polled}
      meta={(d) => shownOf(d.vulnerabilities.length, d.total)}
      isEmpty={(d) => d.vulnerabilities.length === 0}
      empty={() => (known ? t("wazuh.tab.noVulnerability") : t("wazuh.tab.unknownVulnerabilities"))}
    >
      {(d) => (
        <DataTable
          bare
          dense
          label={t("wazuh.tab.vulnerabilities")}
          columns={vulnerabilityColumns()}
          rows={d.vulnerabilities}
          rowKey={(v) => `${v.id}/${v.package}/${v.version}`}
          pageSize={10}
        />
      )}
    </ListBox>
  );
}
