"use client";

import { useCallback, useState } from "react";

import { t } from "@/i18n";
import { type ProcessEntry, type ServerDetail, api, describeError } from "@/lib/api";
import { errorCode } from "@/lib/files";
import { formatBytes, formatNumber, formatPercent } from "@/lib/format";
import { PROCESSES_REFRESH_MS, busiestFirst, matchesProcess, processKey } from "@/lib/processes";
import { usePolledData } from "@/lib/usePolledData";
import { type Column, DataTable } from "@/components/ui/DataTable";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Banner, EmptyState, ErrorState, SkeletonLines, StaleBanner } from "@/components/ui/PageState";
import { RowMenu } from "@/components/ui/RowMenu";
import { SearchField } from "@/components/ui/SearchField";

import styles from "./ServerProcessesTab.module.css";
import pageStyles from "./ServerPage.module.css";

/** Why a request failed, in the reader's words; the server's own sentence otherwise. */
function explain(error: unknown): string {
  switch (errorCode(error)) {
    case "agent_busy":
      return t("processes.busy");
    case "changed":
      return t("processes.changed");
    default:
      return describeError(error);
  }
}

/** The Processes tab (ADR-0241): what runs on a server, refreshed while shown, and ending one. */
export function ServerProcessesTab({ server }: { server: ServerDetail }) {
  const [filter, setFilter] = useState("");
  const [ending, setEnding] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const fetcher = useCallback((signal: AbortSignal) => api.processes(server.id, signal), [server.id]);
  // Paused while a row asks to confirm: a refresh would move the row away from the pointer.
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher, {
    intervalMs: PROCESSES_REFRESH_MS,
    enabled: ending === null,
  });

  if (!data) {
    return error ? <ErrorState what={t("processes.what")} error={explain(error)} onRetry={refresh} /> : <SkeletonLines />;
  }
  const rows = data.processes.filter((p) => matchesProcess(p, filter));
  const hidden = <span className={styles.muted}>{t("processes.notVisible")}</span>;

  const columns: Column<ProcessEntry>[] = [
    {
      key: "name",
      header: t("processes.col.name"),
      sortValue: (p) => p.name.toLowerCase(),
      cell: (p) => <span className={styles.name}>{p.name}</span>,
    },
    { key: "pid", header: t("processes.col.pid"), sortValue: (p) => p.pid, cell: (p) => <span className={styles.number}>{p.pid}</span> },
    {
      key: "user",
      header: t("processes.col.user"),
      sortValue: (p) => p.user?.toLowerCase() ?? null,
      cell: (p) => p.user ?? hidden,
    },
    {
      key: "cpu",
      header: t("processes.col.cpu"),
      sortValue: (p) => p.cpu_percent,
      cell: (p) => <span className={styles.number}>{formatPercent(p.cpu_percent / 100)}</span>,
    },
    {
      key: "memory",
      header: t("processes.col.memory"),
      sortValue: (p) => p.memory_bytes,
      cell: (p) => <span className={styles.number}>{formatBytes(p.memory_bytes)}</span>,
    },
    {
      key: "command",
      header: t("processes.col.command"),
      cell: (p) =>
        p.command_line ? (
          <span className={styles.command} title={p.command_line}>
            {p.command_line}
          </span>
        ) : (
          hidden
        ),
    },
  ];

  return (
    <div className={pageStyles.tab}>
      <p className={styles.intro}>
        {t("processes.intro", { account: data.account, processors: formatNumber(data.processors), memory: formatBytes(data.memory_total_bytes) })}{" "}
        {data.can_end ? t("processes.intro.canEnd") : t("processes.intro.cannotEnd")}
      </p>
      {stale && updatedAt && <StaleBanner error={explain(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {data.hidden && <Banner tone="info">{t("processes.hidepid", { account: data.account })}</Banner>}
      {data.truncated && <Banner tone="info">{t("processes.truncated", { shown: formatNumber(data.processes.length) })}</Banner>}
      {done && (
        <Banner tone="ok" role="status">
          {done}
        </Banner>
      )}
      <SearchField
        label={t("processes.filter")}
        placeholder={t("processes.filter.placeholder")}
        width={320}
        value={filter}
        onChange={(e) => setFilter(e.target.value)}
      />
      {rows.length === 0 ? (
        <EmptyState title={filter.trim() ? t("processes.noMatch") : t("processes.empty")}>
          {filter.trim() ? t("processes.noMatchNote", { filter: filter.trim() }) : null}
        </EmptyState>
      ) : (
        <DataTable
          label={t("processes.table.label", { server: server.hostname })}
          columns={columns}
          rows={rows}
          rowKey={processKey}
          defaultOrder={busiestFirst}
          summary={(shown, total) => t("processes.summary", { shown: formatNumber(shown), total: formatNumber(total) })}
          rowActions={(p) =>
            data.can_end && (
              <RowMenu
                label={t("processes.menu", { name: p.name, pid: p.pid })}
                items={[{ label: t("processes.end"), danger: true, onSelect: () => setEnding(processKey(p)) }]}
              />
            )
          }
          rowDetail={(p) =>
            ending === processKey(p) && (
              <InlineConfirm
                title={t("processes.end.title", { name: p.name, pid: p.pid })}
                trigger={t("processes.end")}
                consequence={server.os_family === "windows" ? t("processes.end.windows") : t("processes.end.linux")}
                confirmLabel={t("processes.end.confirm", { name: p.name })}
                describeError={explain}
                onClose={() => setEnding(null)}
                onConfirm={async () => {
                  setDone(null);
                  const ended = await api.endProcess(server.id, p.pid, p.started_at_ms);
                  setDone(
                    ended.count > 1
                      ? t("processes.ended.tree", { name: p.name, pid: p.pid, count: ended.count - 1 })
                      : t("processes.ended", { name: p.name, pid: p.pid }),
                  );
                }}
              />
            )
          }
        />
      )}
    </div>
  );
}
