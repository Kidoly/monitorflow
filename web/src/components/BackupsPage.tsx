"use client";

import { useCallback, useState } from "react";

import { rich, t } from "@/i18n";
import { ApiError, type BackupFile, type BackupKind, type BackupsView, api, describeError } from "@/lib/api";
import { formatBytes } from "@/lib/format";
import { administersEverything, multiCustomer, useMe } from "@/lib/me";
import { backupDownloadHref } from "@/lib/routes";
import { restoreCommand } from "@/lib/serverUpdate";
import { usePolledData } from "@/lib/usePolledData";

import own from "./Backups.module.css";
import sys from "./settings/System.module.css";
import { Button, buttonClass } from "./ui/Button";
import { cx } from "./ui/cx";
import { Banner, EmptyState, NoPermission, PageHeader, RefreshLine } from "./ui/PageState";
import { RelativeTime } from "./ui/RelativeTime";
import { CopyButton } from "./ui/SecretField";
import { formatClock, formatShortDate } from "./ui/time";
import type { Tone } from "./ui/tone";
import { LoadState, isForbidden } from "./LoadState";

/** Polling while a backup runs or waits. */
const ACTIVE_MS = 3_000;
/** Older than this, the last good backup is worth a warning even without a failure. */
const LATE_MS = 2 * 24 * 60 * 60 * 1000;

const kindWord = (kind: BackupKind) => t(`backups.kind.${kind}`);

/** The round mark of where backups stand. */
const MARKS: Record<Tone, string> = { ok: "✓", warn: "!", bad: "!", info: "…", neutral: "○" };

/** `/settings/backups/`: global administrators only, like the API (ADR-0058). */
export function BackupsPage() {
  const me = useMe();
  if (!administersEverything(me)) {
    return (
      <NoPermission title={t("backups.noPermission")}>
        {multiCustomer(me) ? t("backups.noPermissionNote") : t("backups.noPermissionNoteOne")}
      </NoPermission>
    );
  }
  return <Backups />;
}

/** One line for where backups stand, and its tint. */
export function backupSummary(view: BackupsView, now: Date): [string, Tone] {
  const last = view.last;
  if (view.requested || last?.state === "running") return [t("backups.summary.running"), "info"];
  if (last?.state === "failed") {
    return [t("backups.summary.failed", { error: last.error ?? t("backups.summary.unknownError") }), "bad"];
  }
  if (!view.last_success_at) return [t("backups.summary.none"), "neutral"];
  if (now.getTime() - new Date(view.last_success_at).getTime() > LATE_MS) {
    return [t("backups.summary.late"), "warn"];
  }
  return [t("backups.summary.ok"), "ok"];
}

/** "17 Dec 16:48": the moment of a file, with the day. */
function moment(iso: string): string {
  const date = new Date(iso);
  return `${formatShortDate(date)} ${formatClock(date).slice(0, 5)}`;
}

function Backups() {
  const me = useMe();
  const [active, setActive] = useState(false);
  const fetcher = useCallback(async (signal: AbortSignal) => {
    const view = await api.backups(signal);
    setActive(view.requested || view.last?.state === "running");
    return view;
  }, []);
  const intervalMs = active ? ACTIVE_MS : undefined;
  const { data, error, stale, updatedAt, refresh } = usePolledData(fetcher, { intervalMs });
  const [starting, setStarting] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);

  async function backUpNow() {
    setStarting(true);
    setFailure(null);
    try {
      await api.startBackup();
      setActive(true);
      refresh();
    } catch (e) {
      setFailure(e instanceof ApiError && e.status < 500 ? t("backups.cannot", { message: e.message }) : describeError(e));
    } finally {
      setStarting(false);
    }
  }

  const meta = updatedAt !== null || error !== null ? <RefreshLine updatedAt={updatedAt} stale={stale} intervalMs={intervalMs} /> : undefined;
  if (!data || isForbidden(error)) {
    return (
      <div className={sys.page}>
        <PageHeader title={t("backups.title")} meta={meta} />
        <LoadState what={t("backups.what")} error={error} onRetry={refresh} forbidden={t("backups.noPermission")} />
      </div>
    );
  }

  const now = updatedAt ?? new Date();
  const busy = data.requested || data.last?.state === "running";
  const backUpButton = (
    <Button variant="k" onClick={() => void backUpNow()} disabled={starting || busy || !data.updater_alive}>
      {busy ? t("backups.backingUp") : t("backups.backUpNow")}
    </Button>
  );
  return (
    <div className={sys.page}>
      <PageHeader
        title={t("backups.title")}
        meta={meta}
        actions={data.enabled && backUpButton}
        sub={<p className={sys.lede}>{t("backups.sub", { count: data.keep })}</p>}
      />
      {!data.enabled ? (
        <Banner tone="warn">{t("backups.disabled")}</Banner>
      ) : (
        !data.updater_alive && (
          <Banner tone="bad">
            {rich("backups.updaterDown", {
              command: <code>docker compose -f deploy/docker-compose.yml up -d updater</code>,
            })}
          </Banner>
        )
      )}
      <Status view={data} now={now} />
      {failure && <Banner tone="bad">{failure}</Banner>}
      {data.last?.state === "succeeded" && data.last.warning && <Banner tone="warn">{data.last.warning}</Banner>}
      <Files
        view={data}
        now={now}
        action={data.enabled ? backUpButton : null}
        secret={multiCustomer(me) ? t("backups.secret") : t("backups.secretOne")}
      />
      <Restore file={data.files[0]?.name ?? null} />
    </div>
  );
}

/** Where backups stand: the last one, or what is wrong, then the next one. */
function Status({ view, now }: { view: BackupsView; now: Date }) {
  const [summary, tone] = backupSummary(view, now);
  const next = view.next_at ? new Date(view.next_at) : null;
  return (
    <section className={cx(sys.card, sys.status)} aria-labelledby="backup-status">
      <span className={cx(sys.mark, sys[tone])} aria-hidden="true">
        {MARKS[tone]}
      </span>
      <div className={own.statusText}>
        <h2 id="backup-status" className={sys.statusTitle}>
          {tone === "ok" && view.last_success_at
            ? rich("backups.status.last", { ago: <RelativeTime value={view.last_success_at} now={now} /> })
            : summary}
        </h2>
        <p className={cx(sys.lede, own.small)}>
          {next
            ? rich("backups.status.next", {
                in: <RelativeTime value={next} now={now} />,
                day: formatShortDate(next),
                clock: formatClock(next).slice(0, 5),
              })
            : t("backups.status.notScheduled")}
        </p>
      </div>
    </section>
  );
}

function Files({ view, now, action, secret }: { view: BackupsView; now: Date; action: React.ReactNode; secret: string }) {
  // The file is a secret: Download says so first, then offers the file.
  const [confirming, setConfirming] = useState<string | null>(null);
  if (view.files.length === 0) {
    return (
      <EmptyState title={t("backups.empty.title")} actions={action}>
        {t("backups.empty.note")}
      </EmptyState>
    );
  }
  return (
    <ul className={cx(sys.card, sys.rows, own.list)} aria-label={t("backups.title")}>
      {view.files.map((f) => (
        <li key={f.name} className={cx(sys.row, own.file)}>
          <div className={own.when}>
            <div className={sys.rowLabel}>{moment(f.created_at)}</div>
            <div className={cx(sys.dim, own.small)}>
              <RelativeTime value={f.created_at} now={now} />
            </div>
          </div>
          <div className={own.kind}>
            <span className={cx(sys.tag, f.kind === "update" && sys.info)}>{kindWord(f.kind)}</span>
          </div>
          <div className={own.size}>{formatBytes(f.size)}</div>
          <FileAction view={view} file={f} confirming={confirming === f.name} onToggle={(on) => setConfirming(on ? f.name : null)} />
          {confirming === f.name && (
            <div className={own.confirm} role="group" aria-label={t("backups.download")}>
              <Banner tone="warn">{secret}</Banner>
              <div className={sys.actions}>
                <a
                  className={buttonClass({ size: "small", variant: "k" })}
                  href={backupDownloadHref(f.name)}
                  download={f.name}
                  onClick={() => setConfirming(null)}
                >
                  {t("backups.downloadFile", { name: f.name })}
                </a>
                <Button size="small" onClick={() => setConfirming(null)}>
                  {t("backups.cancel")}
                </Button>
              </div>
            </div>
          )}
        </li>
      ))}
    </ul>
  );
}

/** Download, or where the file is when this page cannot hand it over. */
function FileAction({
  view,
  file,
  confirming,
  onToggle,
}: {
  view: BackupsView;
  file: BackupFile;
  confirming: boolean;
  onToggle: (on: boolean) => void;
}) {
  if (view.downloads) {
    return (
      <Button size="small" aria-expanded={confirming} title={file.name} onClick={() => onToggle(!confirming)}>
        {t("backups.download")}
      </Button>
    );
  }
  return <span className={cx(sys.dim, own.small)}>{view.host_dir ? t("backups.inHostDir") : t("backups.needsCompose")}</span>;
}

/** How to restore: on this server or a fresh install, with the command of the newest file. */
function Restore({ file }: { file: string | null }) {
  const command = restoreCommand(file ?? t("backups.restore.file"));
  return (
    <section className={sys.card} aria-labelledby="restore-title">
      <div>
        <h2 id="restore-title" className={sys.title}>
          {t("backups.restore.title")}
        </h2>
        <p className={sys.note}>{t("backups.restore.note")}</p>
      </div>
      <ol className={sys.steps}>
        <li>
          <span className={sys.num} aria-hidden="true">
            1
          </span>
          <div>{t("backups.restore.step1")}</div>
        </li>
        <li>
          <span className={sys.num} aria-hidden="true">
            2
          </span>
          <div>
            {t("backups.restore.step2")}
            <div className={sys.code}>
              <code>{command}</code>
              <CopyButton text={command} name={t("backups.restore.copy")} size="small" />
            </div>
          </div>
        </li>
      </ol>
      <p className={cx(sys.lede, own.small)}>{t("backups.restore.after")}</p>
    </section>
  );
}
