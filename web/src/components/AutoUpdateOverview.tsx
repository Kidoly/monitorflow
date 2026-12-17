"use client";

import { rich, t } from "@/i18n";
import type { AutoUpdateKind, AutoUpdatePeerState, AutoUpdateSettings, AutoUpdateStatus } from "@/lib/api";

import styles from "./AutoUpdate.module.css";
import { externalHref } from "./externalHref";
import { Button, buttonClass } from "./ui/Button";
import { RelativeTime } from "./ui/RelativeTime";
import { formatAgo } from "./ui/time";

/** The states in the bar's order, up to date first. */
const SEGMENTS = ["up_to_date", "pending", "waiting", "failed"] as const;
/** The states of those not up to date, most behind first. */
export const BEHIND: readonly AutoUpdatePeerState[] = ["failed", "waiting", "pending"];

const total = (kind: AutoUpdateKind) => SEGMENTS.reduce((sum, s) => sum + kind.totals[s], 0);
export const behindCount = (kind: AutoUpdateKind) => BEHIND.reduce((sum, s) => sum + kind.totals[s], 0);

/** "Automatic: on" and the button that pauses or resumes every rollout, in one pill for the title line. */
export function AutomaticState({
  settings,
  busy,
  onPause,
}: {
  settings: AutoUpdateSettings;
  busy: boolean;
  onPause: (paused: boolean) => void;
}) {
  const [word, tone]: [string, keyof typeof DOTS] = settings.paused
    ? [t("autoUpdate.state.paused"), "warn"]
    : settings.enabled
      ? [t("autoUpdate.state.on"), "ok"]
      : [t("autoUpdate.state.off"), "neutral"];
  return (
    <span className={styles.state} role="group" aria-label={word}>
      <span className={`${styles.dot} ${styles[DOTS[tone]]}`} aria-hidden="true" />
      <span>{word}</span>
      <Button size="small" className={styles.pillButton} disabled={busy} onClick={() => onPause(!settings.paused)}>
        {settings.paused ? t("autoUpdate.resumeShort") : t("autoUpdate.pause")}
      </Button>
    </span>
  );
}

/** The dot of the automatic state, in the bar's colours; grey when off. */
const DOTS = { ok: "up_to_date", warn: "waiting", neutral: "neutralDot" } as const;

/** The bar of one kind's totals, a segment per state. */
export function ProgressBar({ kind, small }: { kind: AutoUpdateKind["totals"]; small?: boolean }) {
  const all = SEGMENTS.reduce((sum, s) => sum + kind[s], 0);
  return (
    <div className={`${styles.bar} ${small ? styles.small : ""}`} aria-hidden="true">
      {all > 0 &&
        SEGMENTS.map((s) => kind[s] > 0 && <span key={s} className={styles[s]} style={{ width: `${(kind[s] / all) * 100}%` }} />)}
    </div>
  );
}

const LEGEND = {
  up_to_date: "autoUpdate.count.upToDate",
  pending: "autoUpdate.count.inProgress",
  waiting: "autoUpdate.count.waiting",
  failed: "autoUpdate.count.failed",
} as const;

/** The counts of one kind, each opening the list of those peers; those at zero together in grey. */
function Legend({
  kind,
  label,
  open,
  controls,
  onToggle,
}: {
  kind: AutoUpdateKind;
  label: string;
  open: AutoUpdatePeerState | null;
  controls: string;
  onToggle: (state: AutoUpdatePeerState) => void;
}) {
  // A zero has nothing to list, unless the URL opened it.
  const opens = (s: AutoUpdatePeerState) => kind.totals[s] > 0 || open === s;
  const zeros = SEGMENTS.filter((s) => !opens(s));
  return (
    <ul className={styles.legend} aria-label={label}>
      {SEGMENTS.filter(opens).map((s) => (
        <li key={s}>
          <span className={`${styles.dot} ${styles[s]}`} aria-hidden="true" />
          <button
            type="button"
            className={styles.count}
            aria-expanded={open === s}
            aria-controls={open === s ? controls : undefined}
            onClick={() => onToggle(s)}
          >
            {t(LEGEND[s], { count: kind.totals[s] })}
          </button>
        </li>
      ))}
      {zeros.length > 0 && <li className={styles.zero}>{zeros.map((s) => t(LEGEND[s], { count: 0 })).join(" · ")}</li>}
    </ul>
  );
}

/** The release agents and relays move to, and its notes. */
function TargetLine({ status }: { status: AutoUpdateStatus }) {
  const { target } = status.agents;
  const notes = externalHref(status.agents.release_notes_url);
  if (!target) return null;
  const version = <strong>{target}</strong>;
  return (
    <p className={styles.target}>
      {target === status.server_version
        ? rich("autoUpdate.target.same", { version })
        : rich("autoUpdate.target.older", { version, server: status.server_version })}
      {notes && (
        <a
          href={notes}
          target="_blank"
          rel="noopener noreferrer"
          className={buttonClass({ size: "small" }, `${styles.quiet} ${styles.tiny}`)}
        >
          {t("autoUpdate.releaseNotes")}
        </a>
      )}
    </p>
  );
}

/** When the next batch goes, or what it waits for. */
export function nextBatchText(status: AutoUpdateStatus, now: Date): string {
  const { agents, relays } = status;
  if (status.settings.paused) return t("autoUpdate.next.paused");
  if ([agents, relays].some((k) => k.rollout?.state === "halted")) return t("autoUpdate.next.halted");
  const at = [relays.next_batch_at, agents.next_batch_at].filter((v) => v !== null).sort()[0];
  if (at) return new Date(at) > now ? formatAgo(new Date(at), now) : t("autoUpdate.next.soon");
  if (agents.totals.pending + relays.totals.pending > 0) return t("autoUpdate.next.afterRunning");
  if (agents.totals.waiting + relays.totals.waiting === 0) return t("autoUpdate.next.nothing");
  const offline = agents.totals.waiting_offline;
  if (relays.totals.waiting === 0 && offline === agents.totals.waiting) return t("autoUpdate.next.offline", { count: offline });
  return t("autoUpdate.next.held");
}

/** The newest batch of either kind. */
function lastBatch(status: AutoUpdateStatus): string | null {
  return [status.agents.last_batch_at, status.relays.last_batch_at].filter((v) => v !== null).sort().at(-1) ?? null;
}

export interface OpenLists {
  agents: AutoUpdatePeerState | null;
  relays: AutoUpdatePeerState | null;
  /** The ID of the open list of relays or agents. */
  controls: (relays: boolean) => string;
  onToggle: (relays: boolean, state: AutoUpdatePeerState) => void;
}

/** How many agents are on the target, the relays, and when batches go. */
export function Summary({ status, now, lists }: { status: AutoUpdateStatus; now: Date; lists: OpenLists }) {
  const { agents, relays } = status;
  const all = total(agents);
  const last = lastBatch(status);
  return (
    <section className={`${styles.card} ${styles.summary}`} aria-label={t("autoUpdate.summaryLabel")}>
      <div className={styles.progress}>
        <TargetLine status={status} />
        {all === 0 ? (
          <p className={styles.sideFigure}>{t("autoUpdate.noAgents")}</p>
        ) : (
          <>
            <p className={styles.figure}>
              <span className={styles.big}>
                {agents.totals.up_to_date}
                <span className={styles.of}> / {all}</span>
              </span>
              <span>{t("autoUpdate.upToDate.agents", { count: all })}</span>
            </p>
            <ProgressBar kind={agents.totals} />
            <Legend
              kind={agents}
              label={t("autoUpdate.agents")}
              open={lists.agents}
              controls={lists.controls(false)}
              onToggle={(s) => lists.onToggle(false, s)}
            />
          </>
        )}
      </div>
      <div className={styles.side}>
        <p className={styles.muted}>{t("autoUpdate.relays")}</p>
        {total(relays) === 0 ? (
          <p className={styles.sideFigure}>{t("autoUpdate.noRelays")}</p>
        ) : (
          <>
            <p className={styles.sideFigure}>
              {t("autoUpdate.relaysUpToDate", { count: total(relays), up: relays.totals.up_to_date })}
            </p>
            {behindCount(relays) > 0 && (
              <Legend
                kind={relays}
                label={t("autoUpdate.relays")}
                open={lists.relays}
                controls={lists.controls(true)}
                onToggle={(s) => lists.onToggle(true, s)}
              />
            )}
          </>
        )}
        <p className={styles.muted}>
          {t("autoUpdate.lastBatch")} {last ? <RelativeTime value={last} now={now} /> : t("autoUpdate.never")}
          {" · "}
          {t("autoUpdate.nextBatch", { when: nextBatchText(status, now) })}
        </p>
      </div>
    </section>
  );
}
