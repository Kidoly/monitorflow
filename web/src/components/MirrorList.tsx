"use client";

import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { useCallback, useState } from "react";

import { rich, t } from "@/i18n";
import { ApiError, type Mirror, type MirrorCache as Cache, type MirrorRunSummary, api, describeError } from "@/lib/api";
import { formatBytes } from "@/lib/format";
import { administersEverything, multiCustomer, useMe } from "@/lib/me";
import {
  type MirrorGroup,
  describeGroup,
  intervalText,
  mirrorRole,
  nextSync,
  groupMirrors,
  shortTime,
  snapshotTime,
  syncHint,
  upstreamText,
} from "@/lib/mirrors";
import { REPOSITORIES_PATH, mirrorHref } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";

import { AddMirror } from "./AddMirror";
import { MirrorCache } from "./MirrorCache";
import styles from "./Mirrors.module.css";
import { Button, ButtonLink } from "./ui/Button";
import { type Column, DataTable, useUrlSort } from "./ui/DataTable";
import { FilterBar, NoMatches } from "./ui/FilterBar";
import { Banner, EmptyState, NoPermission, PageHeader, RefreshLine, StaleBanner } from "./ui/PageState";
import { RelativeTime } from "./ui/RelativeTime";
import { Label, statusWord } from "./ui/StatusLabel";
import { formatAgo } from "./ui/time";
import type { Tone } from "./ui/tone";
import { LoadState, isForbidden } from "./LoadState";

type RunFilter = MirrorRunSummary["state"] | "never";

const runOf = (m: Mirror): RunFilter => m.last_run?.state ?? "never";

/** Failed, running, never run, then succeeded. */
const RANK: Record<RunFilter, number> = { failed: 0, running: 1, never: 2, succeeded: 3 };

const RUN_TONES: Record<MirrorRunSummary["state"], Tone> = { succeeded: "ok", running: "info", failed: "bad" };

/** The catalog only names the groups: it changes when a release comes out, not between two polls. */
const CATALOG_MS = 10 * 60_000;

/** A mirror being removed, in the place of its last run. */
export function RemovalLabel({ mirror }: { mirror: Mirror }) {
  return mirror.delete_error ? (
    <Label tone="bad">{t("mirrors.removalFailed")}</Label>
  ) : (
    <Label tone="info">{t("mirrors.beingRemoved")}</Label>
  );
}

/** The last run as a dot and a word, and when under it; or "Never run". */
function LastRun({ run, now }: { run: MirrorRunSummary | null; now: Date }) {
  if (!run) return <span className={styles.dim}>{t("mirrors.neverRun")}</span>;
  const [word] = statusWord("run", run.state);
  return (
    <>
      <span className={`${styles.state} ${styles[`text-${RUN_TONES[run.state]}`]}`}>
        <span className={`${styles.dot} ${styles[`dot-${RUN_TONES[run.state]}`]}`} aria-hidden="true" />
        {word}
      </span>
      <span className={styles.sub}>
        {run.state === "running" ? (
          t("mirrors.since", { time: shortTime(new Date(run.started_at), now) })
        ) : (
          <RelativeTime value={run.finished_at ?? run.started_at} now={now} />
        )}
      </span>
    </>
  );
}

/** "20:30", "due", "manual", "after this one" during a sync, or "every 12 h" when the last sync is not known. */
export function nextSyncText(
  mirror: Mirror,
  lastSync: MirrorRunSummary | null | undefined,
  now: Date,
): string {
  if (mirror.sync_interval_s === null) return t("mirrors.manual");
  const running = mirror.last_run?.state === "running";
  if (running) return t("mirrors.afterThisOne");
  const next = nextSync(mirror, lastSync, running);
  if (!next) return intervalText(mirror.sync_interval_s);
  return next <= now ? t("mirrors.due") : shortTime(next, now);
}

/** "in 21 h" over "18 Dec 17:39", or the words of `nextSyncText` when there is no time to give. */
function NextSync({ mirror, now }: { mirror: Mirror; now: Date }) {
  const lastSync = lastSyncOf(mirror);
  const running = mirror.last_run?.state === "running";
  const next = nextSync(mirror, lastSync, running);
  if (!next || next <= now) return <span className={styles.dim}>{nextSyncText(mirror, lastSync, now)}</span>;
  return (
    <>
      {formatAgo(next, now)}
      <span className={styles.sub}>{shortTime(next, now)}</span>
    </>
  );
}

/** The snapshot servers get: when it was made, over its name. */
function Served({ mirror, now }: { mirror: Mirror; now: Date }) {
  const name = mirror.current_snapshot;
  if (!name) return <span className={styles.dim}>{t("mirrors.none")}</span>;
  const at = snapshotTime(name);
  return (
    <>
      {at && shortTime(at, now)}
      <span className={styles.mono}>{name}</span>
    </>
  );
}

/** In a list, only a last run that is a sync tells when the last sync started. */
const lastSyncOf = (m: Mirror) => (m.last_run === null ? null : m.last_run.kind === "sync" ? m.last_run : undefined);

/** Whether Sync can start on `mirror` now. */
const canSync = (mirror: Mirror) => mirror.last_run?.state !== "running" && mirror.deleting_at === null;

/**
 * Starting syncs and snapshots: one request at a time from a page, the
 * error of the last one, and a refresh on success. `startAll` syncs
 * several mirrors one after the other.
 */
export function useMirrorJobs(refresh: () => void) {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const failure = (mirror: Mirror, kind: "sync" | "snapshot", e: unknown) => {
    const name = mirror.name;
    return e instanceof ApiError && e.status === 409
      ? t(kind === "sync" ? "mirrors.start.sync" : "mirrors.start.snapshot", { name, reason: e.message })
      : t(kind === "sync" ? "mirrors.start.syncFailed" : "mirrors.start.snapshotFailed", { name, error: describeError(e) });
  };
  const start = useCallback(
    async (mirror: Mirror, kind: "sync" | "snapshot") => {
      setBusy(mirror.id);
      setError(null);
      try {
        await (kind === "sync" ? api.syncMirror(mirror.id) : api.snapshotMirror(mirror.id));
        refresh();
      } catch (e) {
        setError(failure(mirror, kind, e));
      } finally {
        setBusy(null);
      }
    },
    [refresh],
  );
  const startAll = useCallback(
    async (mirrors: readonly Mirror[], key: string) => {
      setBusy(key);
      setError(null);
      const errors: string[] = [];
      for (const mirror of mirrors.filter(canSync)) {
        try {
          await api.syncMirror(mirror.id);
        } catch (e) {
          errors.push(failure(mirror, "sync", e));
        }
      }
      setError(errors.length > 0 ? errors.join(" ") : null);
      setBusy(null);
      refresh();
    },
    [refresh],
  );
  return { busy, error, start, startAll };
}

/** `/admin/mirrors/`: global administrators only, like the API. */
export function MirrorListPage() {
  const me = useMe();
  if (!administersEverything(me)) {
    return (
      <NoPermission title={t("mirrors.role.title")}>
        {multiCustomer(me) ? t("mirrors.role.everyCustomer") : t("mirrors.role.allSites")}
      </NoPermission>
    );
  }
  return <MirrorList />;
}

function MirrorList() {
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(api.mirrors);
  const cache = usePolledData(api.mirrorCache);
  const catalog = usePolledData(api.mirrorCatalog, { intervalMs: CATALOG_MS });
  const jobs = useMirrorJobs(refresh);
  const params = useSearchParams();
  const [sort, setSort] = useUrlSort();
  const [adding, setAdding] = useState(false);
  const [added, setAdded] = useState<string | null>(null);

  const meta = (updatedAt !== null || error !== null) && <RefreshLine updatedAt={updatedAt} stale={stale} />;
  const openAdd = () => {
    setAdded(null);
    setAdding(true);
  };
  const addButton = (
    <Button variant="k" onClick={openAdd}>
      <span aria-hidden="true">+</span> {t("mirrors.add")}
    </Button>
  );
  const syncable = data?.mirrors.filter(canSync) ?? [];
  const actions = (
    <>
      <ButtonLink href={REPOSITORIES_PATH}>{t("mirrors.otherRepositories")}</ButtonLink>
      {syncable.length > 0 && (
        <Button disabled={jobs.busy !== null} onClick={() => void jobs.startAll(syncable, "all")}>
          {t("mirrors.syncAll")}
        </Button>
      )}
      {!adding && addButton}
    </>
  );
  const header = (
    <PageHeader
      title={t("mirrors.title")}
      meta={meta}
      actions={actions}
      sub={<p className={styles.intro}>{t("mirrors.intro")}</p>}
    />
  );
  if (!data || !updatedAt || isForbidden(error)) {
    return (
      <div className={styles.page}>
        {header}
        <LoadState what={t("mirrors.what")} error={error} onRetry={refresh} forbidden={t("mirrors.role.title")} />
      </div>
    );
  }

  const now = updatedAt;
  const run = params.get("run") as RunFilter | null;
  const family = params.get("family");
  const search = (params.get("q") ?? "").trim().toLowerCase();
  const rows = data.mirrors.filter(
    (m) =>
      (!run || runOf(m) === run) && (!family || m.family === family) && (!search || m.name.includes(search)),
  );
  // Problems first, then by name; each group lists all its mirrors that pass the filters.
  const worst = (g: MirrorGroup) => Math.min(...g.mirrors.map((m) => RANK[runOf(m)]));
  const groups = groupMirrors(rows, catalog.data?.distributions).sort(
    (a, b) => worst(a) - worst(b) || a.title.localeCompare(b.title),
  );

  return (
    <div className={styles.page}>
      {header}
      {stale && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {jobs.error && <Banner tone="bad">{jobs.error}</Banner>}
      {added && (
        <Banner tone="ok" role="status">
          {t("mirrors.added", { name: added })}
        </Banner>
      )}
      {adding && (
        <AddMirror
          onClose={() => setAdding(false)}
          onAdded={(name) => {
            setAdded(name);
            setAdding(false);
            refresh();
          }}
        />
      )}
      {data.mirrors.length > 0 && <Summary mirrors={data.mirrors} cache={cache.data} now={now} />}
      {data.mirrors.length > 0 && (
        <FilterBar
          label={t("mirrors.filters")}
          filters={[
            {
              name: "run",
              label: t("mirrors.column.lastRun"),
              options: [
                { value: "succeeded", label: t("mirrors.run.succeeded") },
                { value: "running", label: t("mirrors.run.running") },
                { value: "failed", label: t("mirrors.run.failed") },
                { value: "never", label: t("mirrors.neverRun") },
              ],
            },
            {
              name: "family",
              label: t("mirrors.family"),
              options: [
                { value: "apt", label: "apt" },
                { value: "dnf", label: "dnf" },
              ],
            },
          ]}
          search={{ name: "q", label: t("mirrors.search"), placeholder: t("mirrors.searchPlaceholder"), width: 200 }}
        />
      )}
      {data.mirrors.length === 0 ? (
        <EmptyState title={t("mirrors.empty.title")} actions={!adding && addButton}>
          {t("mirrors.empty.text")}
        </EmptyState>
      ) : rows.length === 0 ? (
        <NoMatches names={["family", "run", "q"]}>{t("mirrors.noMatch")}</NoMatches>
      ) : (
        groups.map((group) => (
          <Group key={group.id} group={group} jobs={jobs} now={now} sort={sort} onSort={setSort} />
        ))
      )}
      {cache.data && <MirrorCache data={cache.data} refresh={cache.refresh} />}
    </div>
  );
}

/** The state of every mirror in a sentence, the last sync, and the storage against its cap. */
function Summary({ mirrors, cache, now }: { mirrors: Mirror[]; cache: Cache | null | undefined; now: Date }) {
  const count = (state: RunFilter) => mirrors.filter((m) => runOf(m) === state).length;
  const [failed, running, never] = [count("failed"), count("running"), count("never")];
  const [title, tone]: [string, Tone] =
    failed > 0
      ? [t("mirrors.summary.failed", { count: failed }), "bad"]
      : running > 0
        ? [t("mirrors.summary.running", { count: running }), "info"]
        : never > 0
          ? [t("mirrors.summary.notYet", { count: never }), "neutral"]
          : [t("mirrors.summary.upToDate", { count: mirrors.length }), "ok"];
  const lastSync = mirrors
    .flatMap((m) => (m.last_run?.kind === "sync" && m.last_run.state === "succeeded" ? [m.last_run.finished_at ?? m.last_run.started_at] : []))
    .sort()
    .at(-1);
  return (
    <section className={`${styles.card} ${styles.overview}`} aria-label={t("mirrors.summary")}>
      <div className={styles.summaryState}>
        <span className={`${styles.badge} ${styles[`badge-${tone}`]}`} aria-hidden="true">
          <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round">
            {tone === "ok" ? <path d="m5 12 5 5L20 7" /> : tone === "bad" ? <path d="M12 7v6M12 17h.01" /> : <path d="M12 6v6l4 2" />}
          </svg>
        </span>
        <div>
          <p className={styles.summaryTitle}>{title}</p>
          <p className={styles.help}>
            {lastSync ? t("mirrors.summary.lastSync", { ago: formatAgo(new Date(lastSync), now) }) : t("mirrors.neverRun")}
            {failed === 0 && ` · ${t("mirrors.summary.noError")}`}
          </p>
        </div>
      </div>
      {cache && (
        <div className={styles.storage}>
          <div className={styles.storageLine}>
            <span>{rich("mirrors.summary.storage", { used: <strong>{formatBytes(cache.used_bytes)}</strong>, cap: formatBytes(cache.cap_bytes) })}</span>
            <span className={styles.dim}>{t("mirrors.summary.packages", { count: cache.packages })}</span>
          </div>
          <div className={styles.meter} aria-hidden="true">
            <span
              className={cache.over_cap ? styles.meterOver : undefined}
              style={{ width: `${Math.min(100, (cache.used_bytes / Math.max(1, cache.cap_bytes)) * 100)}%` }}
            />
          </div>
        </div>
      )}
    </section>
  );
}

/** One distribution: its repositories, each with its last sync, the snapshot served and the next sync. */
function Group({
  group,
  jobs,
  now,
  sort,
  onSort,
}: {
  group: MirrorGroup;
  jobs: ReturnType<typeof useMirrorJobs>;
  now: Date;
  sort: ReturnType<typeof useUrlSort>[0];
  onSort: ReturnType<typeof useUrlSort>[1];
}) {
  const syncable = group.mirrors.filter(canSync);
  const columns: Column<Mirror>[] = [
    {
      key: "name",
      header: t("mirrors.column.repository"),
      className: styles.wrap,
      sortValue: (m) => m.name,
      cell: (m) => (
        <>
          <Link className={styles.repo} href={mirrorHref(m.id)}>
            {t(`mirrors.role.${mirrorRole(m.name).role}`)}
            <span className="visually-hidden"> ({m.name})</span>
          </Link>
          <span className={styles.mono}>{[upstreamText(m.upstream_url), m.distribution].filter(Boolean).join(" · ")}</span>
        </>
      ),
    },
    {
      key: "run",
      header: t("mirrors.column.lastRun"),
      sortValue: (m) => RANK[runOf(m)],
      cell: (m) => (m.deleting_at ? <RemovalLabel mirror={m} /> : <LastRun run={m.last_run} now={now} />),
    },
    {
      key: "snapshot",
      header: t("mirrors.column.snapshot"),
      sortValue: (m) => m.current_snapshot,
      cell: (m) => <Served mirror={m} now={now} />,
    },
    {
      key: "next",
      header: t("mirrors.column.nextSync"),
      cell: (m) => <NextSync mirror={m} now={now} />,
    },
  ];
  const letter = group.title.charAt(0).toUpperCase();
  return (
    <section className={styles.card} aria-label={group.title}>
      <div className={styles.groupHead}>
        <div className={styles.groupName}>
          <span className={`${styles.avatar} ${styles[`avatar-${group.mirrors[0]!.family}`]}`} aria-hidden="true">
            {letter}
          </span>
          <div>
            <h2 className={styles.cardTitle}>
              {group.title}
              {group.codename && <span className={styles.codename}> · {group.codename}</span>}
            </h2>
            <p className={styles.help}>
              {describeGroup(group.mirrors)} · {t("mirrors.repositories", { count: group.mirrors.length })}
            </p>
          </div>
        </div>
        {syncable.length > 0 && (
          <Button disabled={jobs.busy !== null} onClick={() => void jobs.startAll(syncable, group.id)}>
            {t("mirrors.syncGroup", { name: group.title })}
          </Button>
        )}
      </div>
      <div className={styles.stack}>
        <DataTable
          bare
          label={group.title}
          columns={columns}
          rows={group.mirrors}
          rowKey={(m) => m.id}
          sort={sort}
          onSortChange={onSort}
          rowActions={(m) => <MirrorButtons mirror={m} jobs={jobs} />}
        />
      </div>
    </section>
  );
}

/**
 * Sync of a row, disabled while a run of the mirror is going. A sync
 * publishes a snapshot by itself, so a snapshot alone is only offered on the
 * mirror's page, for mirrors that do not.
 */
function MirrorButtons({ mirror, jobs }: { mirror: Mirror; jobs: ReturnType<typeof useMirrorJobs> }) {
  return (
    <Button
      size="small"
      disabled={jobs.busy !== null || !canSync(mirror)}
      title={syncHint(mirror)}
      aria-label={t("mirrors.syncRepo", { name: mirror.name })}
      onClick={() => void jobs.start(mirror, "sync")}
    >
      {t("mirrors.syncRow")}
    </Button>
  );
}
