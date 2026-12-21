"use client";

import { type ReactNode, useCallback } from "react";

import { t } from "@/i18n";
import {
  type Package,
  type ServerDetail,
  type ThirdPartyManager,
  type ThirdPartyPackage,
  api,
  describeError,
} from "@/lib/api";
import { MANAGER_NAMES, THIRD_PARTY_MANAGERS, managerFits } from "@/lib/campaigns";
import { usePolledData } from "@/lib/usePolledData";

import styles from "./PendingUpdates.module.css";
import { type Column, DataTable, PrimaryCell } from "./ui/DataTable";
import { ErrorState, LoadingBlock } from "./ui/PageState";
import { Label } from "./ui/StatusLabel";
import { TableBox } from "./ui/TableBox";

/** Why an update stays pending (ADR-0237): an exclusion, or a hold of the host itself. */
type Mark = "excluded" | "held";

/** One row of a source's table: what is updated, from which version to which. */
interface Row {
  key: string;
  name: string;
  sub: string;
  from: string;
  to: string;
  mark: Mark | null;
}

const columns = (): Column<Row>[] => [
  {
    key: "name",
    header: t("server.pending.column.name"),
    sortValue: (r) => r.name,
    cell: (r) => (
      <PrimaryCell
        title={
          r.mark ? (
            <>
              {r.name}{" "}
              <Label tone="neutral" small>
                {t(r.mark === "held" ? "exclusions.held" : "exclusions.excluded")}
              </Label>
            </>
          ) : (
            r.name
          )
        }
        sub={r.sub}
      />
    ),
  },
  {
    key: "version",
    header: t("server.pending.column.version"),
    sortValue: (r) => r.to,
    // A held package may have no upgrade the host offers.
    cell: (r) => (r.to ? `${r.from} → ${r.to}` : r.from),
  },
];

/** A package the host holds shows first; otherwise an excluded one says so. */
const markOf = (p: { held?: boolean; excluded: boolean }): Mark | null =>
  p.held ? "held" : p.excluded ? "excluded" : null;

/** Architectures every system shares, which say nothing about a package. */
const ANY_ARCH = new Set(["all", "noarch", ""]);

/** The architecture most packages have, which then goes without saying. */
function usualArch(packages: Pick<Package, "arch">[]): string | null {
  const counts = new Map<string, number>();
  for (const { arch } of packages) if (!ANY_ARCH.has(arch)) counts.set(arch, (counts.get(arch) ?? 0) + 1);
  return [...counts.entries()].sort((a, b) => b[1] - a[1])[0]?.[0] ?? null;
}

/** Under the name: the package's title, or its architecture when it is not the usual one. */
const osRow =
  (usual: string | null) =>
  (p: Package): Row => ({
    key: `${p.name}:${p.arch}`,
    name: p.name,
    sub: p.title ?? (ANY_ARCH.has(p.arch) || p.arch === usual ? "" : p.arch),
    from: p.version,
    to: p.upgradable_version ?? "",
    mark: markOf(p),
  });

const appRow = (p: ThirdPartyPackage): Row => ({
  key: `${p.id}:${p.scope}`,
  name: p.name ?? p.id,
  sub: [p.name ? p.id : null, p.origin].filter(Boolean).join(" · "),
  from: p.version,
  to: p.available_version ?? "",
  mark: markOf(p),
});

/** One source: its name, its count or state, and its pending updates. */
function Source({ name, status, rows }: { name: string; status: ReactNode; rows: Row[] }) {
  return (
    <section className={styles.source} aria-label={name}>
      <h3 className={styles.head}>
        {name} {status}
      </h3>
      {rows.length > 0 && (
        <DataTable dense bare label={name} columns={columns()} rows={rows} rowKey={(r) => r.key} pageSize={10} />
      )}
    </section>
  );
}

const count = (n: number) =>
  n === 0 ? <Label tone="ok">{t("server.pending.upToDate")}</Label> : <Label tone="warn">{t("server.pending.count", { count: n })}</Label>;

/** A third-party manager's line: its pending count less what is `excluded`, or why there is none. */
function managerStatus(manager: ThirdPartyManager | undefined, excluded: number): ReactNode {
  if (!manager) return <span className={styles.dim}>{t("server.pending.notReported")}</span>;
  if (manager.state === "unusable") {
    return (
      <>
        <Label tone="bad">{t("server.pending.unusable")}</Label>
        {manager.error && <span className={styles.dim}> {manager.error}</span>}
      </>
    );
  }
  return count(Math.max(0, manager.pending - excluded));
}

/**
 * Pending updates of a server, grouped by source (ADR-0138): the operating
 * system first, then each third-party manager of its platform.
 */
export function PendingUpdates({ server }: { server: ServerDetail }) {
  const osFetcher = useCallback((signal: AbortSignal) => api.serverPackages(server.id, signal), [server.id]);
  const appFetcher = useCallback((signal: AbortSignal) => api.serverThirdParty(server.id, signal), [server.id]);
  const os = usePolledData(osFetcher);
  const apps = usePolledData(appFetcher);

  if (!os.data || !apps.data) {
    const error = os.error ?? apps.error;
    return error ? (
      <ErrorState
        what={t("server.pending.what")}
        error={describeError(error)}
        onRetry={() => {
          os.refresh();
          apps.refresh();
        }}
      />
    ) : (
      <LoadingBlock label={t("server.pending.loading")} />
    );
  }

  // Held packages show even without an upgrade; neither they nor excluded ones count as to install.
  const osPending = os.data.packages.filter((p) => p.upgradable_version !== null || p.held);
  const toInstall = osPending.filter((p) => p.upgradable_version !== null && markOf(p) === null).length;
  const managers = THIRD_PARTY_MANAGERS.filter((m) => managerFits(m, server.os_family));
  return (
    <TableBox title={t("server.pending.title")}>
      <div className={styles.sources}>
        <Source
          name={t("server.pending.os")}
          status={os.data.reported_at === null ? <span className={styles.dim}>{t("server.pending.notReported")}</span> : count(toInstall)}
          rows={osPending.map(osRow(usualArch(osPending)))}
        />
        {managers.map((manager) => {
          const status = apps.data?.managers.find((m) => m.manager === manager);
          // A manager the server does not have is no source of updates.
          if (status?.state === "absent") return null;
          const rows = (apps.data?.packages ?? [])
            .filter((p) => p.manager === manager && p.available_version !== null)
            .map(appRow);
          const excluded = rows.filter((r) => r.mark === "excluded").length;
          return <Source key={manager} name={MANAGER_NAMES[manager]} status={managerStatus(status, excluded)} rows={rows} />;
        })}
        {!apps.data.reported && <p className={styles.note}>{t("server.pending.appsUnknown")}</p>}
      </div>
    </TableBox>
  );
}
