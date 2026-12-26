"use client";

import { useCallback, useState } from "react";

import { t } from "@/i18n";
import { type ServerDetail, type ServiceAction, type ServiceEntry, api, describeError } from "@/lib/api";
import { errorCode } from "@/lib/files";
import { formatNumber } from "@/lib/format";
import { type Asked, type StateFilter, actionsFor, asks, failedFirst, isSupporting, matchesService } from "@/lib/services";
import { usePolledData } from "@/lib/usePolledData";
import { Button } from "@/components/ui/Button";
import { type Column, DataTable } from "@/components/ui/DataTable";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Banner, EmptyState, ErrorState, SkeletonLines, StaleBanner } from "@/components/ui/PageState";
import { RowMenu } from "@/components/ui/RowMenu";
import { SearchField } from "@/components/ui/SearchField";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { Label } from "@/components/ui/StatusLabel";
import type { Tone } from "@/components/ui/tone";

import styles from "./ServerServicesTab.module.css";
import pageStyles from "./ServerPage.module.css";

/** Why a request failed, in the reader's words; the server's own sentence otherwise. */
function explain(error: unknown): string {
  switch (errorCode(error)) {
    case "agent_busy":
      return t("services.busy");
    // systemctl's or Windows' own sentence says why: "Job for nginx.service failed".
    case "tool_failed":
      return t("services.toolFailed", { message: (error as Error).message });
    default:
      return describeError(error);
  }
}

const TONES: Record<ServiceEntry["state"], Tone> = {
  running: "ok",
  failed: "bad",
  paused: "warn",
  starting: "info",
  stopping: "info",
  stopped: "neutral",
  other: "neutral",
};

/** The Services tab (ADR-0241): a server's services, and starting, stopping or changing one. */
export function ServerServicesTab({ server }: { server: ServerDetail }) {
  const [text, setText] = useState("");
  const [state, setState] = useState<StateFilter>("all");
  const [everything, setEverything] = useState(false);
  const [asking, setAsking] = useState<{ name: string; action: Asked } | null>(null);
  const [working, setWorking] = useState<string | null>(null);
  const [notice, setNotice] = useState<{ tone: "ok" | "bad"; text: string } | null>(null);
  const windows = server.os_family === "windows";
  const fetcher = useCallback((signal: AbortSignal) => api.services(server.id, signal), [server.id]);
  // Paused while a row asks or acts: a refresh would move the row away from the pointer.
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher, {
    enabled: asking === null && working === null,
  });

  if (!data) {
    return error ? <ErrorState what={t("services.what")} error={explain(error)} onRetry={refresh} /> : <SkeletonLines />;
  }

  /** Runs `action` on `s`, says what it did, and reads the list again. */
  async function run(s: ServiceEntry, action: ServiceAction) {
    setNotice(null);
    await api.serviceAction(server.id, s.name, action);
    setNotice({ tone: "ok", text: t(`services.done.${action}`, { name: s.name }) });
    refresh();
  }

  /** An action that does not stop the service runs at once; its failure goes in the banner. */
  async function runNow(s: ServiceEntry, action: ServiceAction) {
    setWorking(s.name);
    try {
      await run(s, action);
    } catch (e) {
      setNotice({ tone: "bad", text: t("services.failed", { name: s.name, error: explain(e) }) });
    } finally {
      setWorking(null);
    }
  }

  const supporting = data.services.filter(isSupporting).length;
  // What the filters choose from, and what their counts count.
  const listed = everything ? data.services : data.services.filter((s) => !isSupporting(s));
  const rows = listed.filter((s) => matchesService(s, text, state));
  const count = (wanted: ServiceEntry["state"]) => formatNumber(listed.filter((s) => s.state === wanted).length);
  const muted = (words: string) => <span className={styles.muted}>{words}</span>;

  const columns: Column<ServiceEntry>[] = [
    {
      key: "name",
      header: t("services.col.name"),
      sortValue: (s) => s.name.toLowerCase(),
      cell: (s) => (
        <span className={styles.stack}>
          <span className={styles.name}>{s.name}</span>
          {s.description && s.description !== s.name && <span className={styles.description}>{s.description}</span>}
          {s.protected && muted(t("services.protected"))}
        </span>
      ),
    },
    {
      key: "state",
      header: t("services.col.state"),
      sortValue: (s) => s.state,
      cell: (s) => (
        <span className={styles.stack}>
          <Label tone={TONES[s.state]}>{t(`services.state.${s.state}`)}</Label>
          {s.detail && muted(s.detail)}
        </span>
      ),
    },
    {
      key: "start",
      header: t("services.col.start"),
      sortValue: (s) => s.start,
      cell: (s) => (
        <span className={styles.stack}>
          {s.start ? t(`services.start.${s.start}`) : muted(t("services.notVisible"))}
          {s.start_detail && muted(s.start_detail)}
        </span>
      ),
    },
  ];
  // Only Windows says which account a service runs as.
  if (windows) {
    columns.push({
      key: "account",
      header: t("services.col.account"),
      sortValue: (s) => s.account?.toLowerCase() ?? null,
      cell: (s) => s.account ?? muted(t("services.notVisible")),
    });
  }

  return (
    <div className={pageStyles.tab}>
      <p className={styles.intro}>
        {t("services.intro", { account: data.account })}{" "}
        {data.can_change ? t("services.intro.canChange") : t("services.intro.cannotChange")}
      </p>
      {stale && updatedAt && <StaleBanner error={explain(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {data.truncated && <Banner tone="info">{t("services.truncated", { shown: formatNumber(data.services.length) })}</Banner>}
      {notice && (
        <Banner tone={notice.tone} role="status">
          {notice.text}
        </Banner>
      )}
      <div className={styles.bar}>
        <SearchField
          label={t("services.filter")}
          placeholder={t("services.filter.placeholder")}
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
        <SegmentedControl<StateFilter>
          label={t("services.stateFilter")}
          value={state}
          onChange={setState}
          options={[
            { value: "all", label: t("services.filter.all") },
            { value: "running", label: t("services.filter.running", { count: count("running") }) },
            { value: "stopped", label: t("services.filter.stopped", { count: count("stopped") }) },
            { value: "failed", label: t("services.filter.failed", { count: count("failed") }) },
          ]}
        />
        <Button onClick={refresh}>{t("services.refresh")}</Button>
      </div>
      {supporting > 0 && (
        <div className={styles.supporting}>
          <span>{t(everything ? "services.supporting.shown" : "services.supporting.hidden", { count: supporting })}</span>
          <Button size="small" onClick={() => setEverything(!everything)}>
            {everything ? t("services.supporting.hide") : t("services.supporting.show")}
          </Button>
        </div>
      )}
      {rows.length === 0 ? (
        <EmptyState title={data.services.length === 0 ? t("services.empty") : t("services.noMatch")} />
      ) : (
        <DataTable
          label={t("services.table.label", { server: server.hostname })}
          columns={columns}
          rows={rows}
          rowKey={(s) => s.name}
          defaultOrder={failedFirst}
          summary={(shown, total) => t("services.summary", { count: shown, total })}
          rowMuted={(s) => working === s.name}
          rowActions={(s) => {
            const actions = data.can_change ? actionsFor(s, windows) : [];
            return (
              actions.length > 0 && (
                <RowMenu
                  label={t("services.menu", { name: s.name })}
                  disabled={working !== null}
                  items={actions.map((action) => ({
                    label: t(`services.action.${action}`),
                    danger: asks(action),
                    onSelect: () => (asks(action) ? setAsking({ name: s.name, action }) : void runNow(s, action)),
                  }))}
                />
              )
            );
          }}
          rowDetail={(s) =>
            asking?.name === s.name && (
              <InlineConfirm
                title={t(`services.ask.${asking.action}.title`, { name: s.name })}
                trigger={t(`services.action.${asking.action}`)}
                consequence={t(`services.ask.${asking.action}.consequence`)}
                confirmLabel={t(`services.ask.${asking.action}.confirm`, { name: s.name })}
                describeError={explain}
                onClose={() => setAsking(null)}
                onConfirm={() => run(s, asking.action)}
              />
            )
          }
        />
      )}
    </div>
  );
}
