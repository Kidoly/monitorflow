"use client";

import { useCallback } from "react";

import { t } from "@/i18n";
import { type NetworkScan, api, describeError } from "@/lib/api";
import { active, everyLabel, probeWords } from "@/lib/discovery";
import { multiSite, useMe } from "@/lib/me";
import { NEW_SCAN_PATH, discoveryHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { usePolledData } from "@/lib/usePolledData";
import { ButtonLink } from "@/components/ui/Button";
import { type Column, DataTable, PrimaryCell } from "@/components/ui/DataTable";
import { Missing } from "@/components/ui/Missing";
import { cx } from "@/components/ui/cx";
import { EmptyState, ErrorState, LoadingBlock, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { RelativeTime } from "@/components/ui/RelativeTime";

import o from "./Onboarding.module.css";
import { useScannableSites } from "./NetworkScanForm";

/** Fleet › Network scans (ADR-0154). */
export function NetworkScansPage() {
  const me = useMe();
  const scope = useScope();
  const sites = useScannableSites();
  const fetcher = useCallback((signal: AbortSignal) => api.networkScans(signal), []);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher);
  const scans = (data?.scans ?? []).filter((s) => !scope.siteId || s.site_id === scope.siteId);
  const canScan = (sites?.length ?? 0) > 0;
  const now = new Date();

  const columns: Column<NetworkScan>[] = [
    {
      key: "name",
      header: t("discovery.column.name"),
      sortValue: (s) => s.name,
      cell: (s) => (
        <PrimaryCell
          title={s.name}
          href={scopedHref(discoveryHref(s.id), scope)}
          sub={multiSite(me) ? `${s.site_name} · ${probeWords(s)}` : probeWords(s)}
        />
      ),
    },
    { key: "targets", header: t("discovery.column.targets"), cell: (s) => s.targets.join(", ") },
    { key: "every", header: t("discovery.column.every"), cell: (s) => everyLabel(s.every) },
    {
      key: "last",
      header: t("discovery.column.last"),
      cell: (s) =>
        active(s.last_run) ? (
          t(s.last_run?.state === "running" ? "discovery.list.running" : "discovery.view.queued")
        ) : s.last_run?.finished_at ? (
          <RelativeTime value={s.last_run.finished_at} now={now} />
        ) : (
          <Missing word="never" />
        ),
    },
    {
      key: "found",
      header: t("discovery.column.found"),
      cell: (s) => (s.last_run?.state === "done" ? s.last_run.answered : <Missing word="notYet" />),
    },
  ];

  return (
    <div className={cx(o.column, o.wide)}>
      <div className={o.head}>
        <PageHeader
          title={t("discovery.title")}
          meta={<RefreshLine updatedAt={updatedAt} stale={stale} />}
          actions={
            canScan && (
              <ButtonLink variant="k" href={scopedHref(NEW_SCAN_PATH, scope)}>
                {t("discovery.list.new")}
              </ButtonLink>
            )
          }
        />
        <p className={o.lead}>{t("discovery.list.note")}</p>
      </div>
      {stale && updatedAt && (
        <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />
      )}
      {error !== undefined && error !== null && !data ? (
        <ErrorState what={t("discovery.list.label")} error={describeError(error)} onRetry={refresh} />
      ) : !data ? (
        <LoadingBlock />
      ) : scans.length === 0 ? (
        <EmptyState
          title={t("discovery.list.emptyTitle")}
          actions={
            canScan && (
              <ButtonLink variant="k" href={scopedHref(NEW_SCAN_PATH, scope)}>
                {t("discovery.list.new")}
              </ButtonLink>
            )
          }
        >
          {t("discovery.list.empty")}
        </EmptyState>
      ) : (
        <div className={o.phoneList}>
          <DataTable label={t("discovery.list.label")} columns={columns} rows={scans} rowKey={(s) => s.id} />
        </div>
      )}
    </div>
  );
}
