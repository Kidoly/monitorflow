"use client";

import Link from "next/link";
import { type ReactNode, useCallback } from "react";

import { t } from "@/i18n";
import {
  type AutoUpdatePeer,
  type AutoUpdatePeerState,
  type AutoUpdateStatus,
  type AutoUpdateWaitReason,
  type RolloutKind,
  api,
  describeError,
} from "@/lib/api";
import { useMultiCustomer } from "@/lib/me";
import { relayHref, serverHref } from "@/lib/routes";
import { usePolledData } from "@/lib/usePolledData";

import admin from "./AdminPages.module.css";
import styles from "./AutoUpdate.module.css";
import { BEHIND, behindCount } from "./AutoUpdateOverview";
import { Button, ButtonLink } from "./ui/Button";
import { type Column, DataTable } from "./ui/DataTable";
import { Banner, LoadingBlock } from "./ui/PageState";
import { RelativeTime } from "./ui/RelativeTime";
import { formatAgo, formatDuration } from "./ui/time";
import type { Tone } from "./ui/tone";

/** One machine not up to date, with its kind. */
type Behind = AutoUpdatePeer & { kind: RolloutKind };

type WhyKey = AutoUpdateWaitReason | "pending" | "failed";

const WHY_TONES: Partial<Record<WhyKey, Tone>> = {
  failed: "bad",
  halted: "bad",
  site_blocked: "bad",
  offline: "warn",
  paused: "warn",
  pending: "info",
  next_check: "info",
  next_batch: "info",
  busy: "info",
};

/** What happens next to `peer`, held back by `key`. */
function whyNote(peer: Behind, key: WhyKey, status: AutoUpdateStatus, now: Date): ReactNode {
  switch (key) {
    case "offline":
      return peer.last_contact
        ? t("autoUpdate.whyNote.offline", {
            duration: formatDuration((now.getTime() - new Date(peer.last_contact).getTime()) / 1000),
          })
        : t("autoUpdate.whyNote.offlineNever");
    case "next_check": {
      const at = status.next_check_at ? new Date(status.next_check_at) : null;
      return t("autoUpdate.whyNote.next_check", { when: at && at > now ? formatAgo(at, now) : t("autoUpdate.next.soon") });
    }
    case "failed":
      return (
        <>
          {/* The peer's own words (ADR-0136). */}
          {peer.error ?? t("autoUpdate.list.noError")}
          {peer.finished_at && (
            <>
              {" · "}
              <RelativeTime value={peer.finished_at} now={now} />
            </>
          )}
        </>
      );
    default:
      return t(`autoUpdate.whyNote.${key}`);
  }
}

/** Why `peer` is not up to date: a word, then what happens next. */
function Why({ peer, status, now }: { peer: Behind; status: AutoUpdateStatus; now: Date }) {
  const key: WhyKey = peer.state === "waiting" ? (peer.reason ?? "next_batch") : (peer.state as "pending" | "failed");
  const tone = WHY_TONES[key];
  return (
    <span className={styles.why}>
      <strong className={tone ? styles[`tone-${tone}`] : undefined}>{t(`autoUpdate.why.${key}`)}</strong>
      <span className={styles.note}>{whyNote(peer, key, status, now)}</span>
    </span>
  );
}

/** Which lists to read: the states of each kind that hold some. */
function wanted(status: AutoUpdateStatus): string {
  return (["relay", "agent"] as const)
    .flatMap((kind) => BEHIND.filter((s) => status[kind === "agent" ? "agents" : "relays"].totals[s] > 0).map((s) => `${kind}:${s}`))
    .join(",");
}

/** The agents and relays not up to date, and why: only when there are some. */
export function BehindList({ status, now }: { status: AutoUpdateStatus; now: Date }) {
  const lists = wanted(status);
  const fetcher = useCallback(
    async (signal: AbortSignal) => {
      const pairs = lists.split(",").map((pair) => pair.split(":") as [RolloutKind, AutoUpdatePeerState]);
      const pages = await Promise.all(pairs.map(([kind, state]) => api.autoUpdatePeers(kind, state, null, signal)));
      return {
        peers: pages.flatMap((page, i) => page.peers.map((p): Behind => ({ ...p, kind: pairs[i]![0] }))),
        total: pages.reduce((sum, page) => sum + page.total, 0),
      };
    },
    [lists],
  );
  const { data, error, refresh } = usePolledData(fetcher, { enabled: lists !== "" });
  const multiCustomer = useMultiCustomer();
  const agents = behindCount(status.agents);
  const relays = behindCount(status.relays);
  if (agents + relays === 0) return null;
  const title =
    relays === 0
      ? t("autoUpdate.behind.agents", { count: agents })
      : agents === 0
        ? t("autoUpdate.behind.relays", { count: relays })
        : t("autoUpdate.behind.both", { count: agents + relays });
  const target = status.agents.target ?? "";
  const columns: Column<Behind>[] = [
    {
      key: "machine",
      header: t("autoUpdate.column.machine"),
      cell: (p) => (
        <>
          <Link className={styles.machine} href={p.kind === "relay" ? relayHref(p.id) : serverHref(p.id)}>
            {p.name}
          </Link>
          {p.kind === "relay" && <span className={styles.dim}> · {t("autoUpdate.column.relay")}</span>}
        </>
      ),
    },
    {
      key: "site",
      header: t("autoUpdate.column.site"),
      cell: (p) => (
        <>
          {p.site_name} {multiCustomer && <span className={styles.dim}>· {p.customer_name}</span>}
        </>
      ),
    },
    {
      key: "version",
      header: t("autoUpdate.column.version"),
      cell: (p) => (
        <>
          <span className={styles.dim}>{p.version ?? t("autoUpdate.list.noVersion")}</span>
          <span className={styles.arrow} aria-hidden="true">
            →
          </span>
          <span className="visually-hidden">{t("autoUpdate.to")}</span>
          {target}
        </>
      ),
    },
    {
      key: "why",
      header: t("autoUpdate.column.why"),
      className: admin.wrap,
      cell: (p) => <Why peer={p} status={status} now={now} />,
    },
  ];
  let body;
  if (!data) {
    body = error ? (
      <Banner tone="bad">
        <strong>{t("ui.page.loadFailed", { what: t("autoUpdate.list.what") })}</strong> {describeError(error)}{" "}
        <Button size="small" onClick={refresh}>
          {t("ui.page.retry")}
        </Button>
      </Banner>
    ) : (
      <LoadingBlock />
    );
  } else {
    body = (
      <>
        <DataTable
          bare
          label={title}
          columns={columns}
          rows={data.peers}
          rowKey={(p) => `${p.kind}:${p.id}`}
          rowActions={(p) => (
            <ButtonLink className={styles.warnButton} href={p.kind === "relay" ? relayHref(p.id) : serverHref(p.id)}>
              {t("autoUpdate.behind.view")}
              <span className="visually-hidden"> {p.name}</span>
            </ButtonLink>
          )}
        />
        {data.total > data.peers.length && (
          <p className={styles.sectionNote}>{t("autoUpdate.list.more", { shown: data.peers.length, total: data.total })}</p>
        )}
      </>
    );
  }
  return (
    <section className={`${styles.card} ${styles.behind}`} aria-label={title}>
      <div className={styles.behindHead}>
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
          <path d="M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" />
        </svg>
        <h2 className={styles.cardTitle}>{title}</h2>
      </div>
      <div className={styles.stack}>{body}</div>
    </section>
  );
}
