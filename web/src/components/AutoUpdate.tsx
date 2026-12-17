"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { Fragment, type ReactNode, useCallback, useId, useState } from "react";

import { t } from "@/i18n";
import {
  ApiError,
  type AutoUpdateChange,
  type AutoUpdateKind,
  type AutoUpdatePeer,
  type AutoUpdatePeerState,
  type AutoUpdateSite,
  type AutoUpdateStatus,
  type AutoUpdateVersionCount,
  type AutoUpdateVersionPeer,
  api,
  describeError,
} from "@/lib/api";
import { administersEverything, useMe, useMultiCustomer } from "@/lib/me";
import { relayHref, serverHref } from "@/lib/routes";
import { type ParamChanges, useUrlParams } from "@/lib/urlState";
import { usePolledData } from "@/lib/usePolledData";

import styles from "./AdminPages.module.css";
import local from "./AutoUpdate.module.css";
import { BehindList } from "./AutoUpdateBehind";
import { AutomaticState, type OpenLists, Summary } from "./AutoUpdateOverview";
import { SettingsSection, SiteTable } from "./AutoUpdateSites";
import { Button } from "./ui/Button";
import { type Column, DataTable } from "./ui/DataTable";
import { Banner, ErrorState, LoadingBlock, NoPermission, PageHeader, RefreshLine, StaleBanner } from "./ui/PageState";
import { RelativeTime } from "./ui/RelativeTime";
import { Label } from "./ui/StatusLabel";
import type { Tone } from "./ui/tone";

/** `/admin/updates/`: global administrators only, like the API (ADR-0055). */
export function AutoUpdatePage() {
  const me = useMe();
  if (!administersEverything(me)) {
    return (
      <NoPermission title={t("autoUpdate.role.title")}>{t("autoUpdate.role.text")}</NoPermission>
    );
  }
  return <AutoUpdate />;
}

/** What holds the rollout of `kind` back for everyone, as a banner; `null` when nothing does. */
export function blocker(status: AutoUpdateStatus, kind: AutoUpdateKind): [string, Tone] | null {
  if (kind.rollout?.state === "halted") {
    // The server's reason stays in its words (ADR-0136).
    return [t("autoUpdate.summary.halted", { reason: kind.rollout.reason ?? t("autoUpdate.summary.tooManyFailed") }), "bad"];
  }
  if (kind.target) return null;
  return kind.latest
    ? [t("autoUpdate.summary.serverOlder", { server: status.server_version, latest: kind.latest }), "warn"]
    : [t("autoUpdate.summary.noRelease"), "neutral"];
}

function AutoUpdate() {
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(api.autoUpdate);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  async function act(action: () => Promise<unknown>, what: string) {
    setBusy(true);
    setActionError(null);
    try {
      await action();
      refresh();
    } catch (e) {
      setActionError(
        e instanceof ApiError && e.status === 409
          ? t("autoUpdate.refused", { what, reason: e.message })
          : t("autoUpdate.failed", { what, error: describeError(e) }),
      );
    } finally {
      setBusy(false);
    }
  }
  const change = (body: AutoUpdateChange, what: string) => act(() => api.setAutoUpdate(body), what);
  const pause = (paused: boolean) => change({ paused }, paused ? t("autoUpdate.pausing") : t("autoUpdate.resumingAll"));
  const agentList = useOpenList(false);
  const relayList = useOpenList(true);
  const agentListId = useId();
  const relayListId = useId();

  const [explained, setExplained] = useState(false);
  const explainId = useId();

  const header = (
    <>
      <PageHeader
        title={t("autoUpdate.title")}
        meta={updatedAt !== null || error !== null ? <RefreshLine updatedAt={updatedAt} stale={stale} /> : undefined}
        actions={
          <div className={local.headActions}>
            {data && <AutomaticState settings={data.settings} busy={busy} onPause={pause} />}
            <Button
              size="small"
              className={local.quiet}
              aria-expanded={explained}
              aria-controls={explainId}
              onClick={() => setExplained((open) => !open)}
            >
              {t("autoUpdate.howItWorks")}
            </Button>
          </div>
        }
        sub={<p className={local.intro}>{t("autoUpdate.intro")}</p>}
      />
      <p id={explainId} className={local.explain} hidden={!explained}>
        {t("autoUpdate.explainMore")}
      </p>
    </>
  );
  if (error instanceof ApiError && error.status === 403) {
    return (
      <div className={local.page}>
        {header}
        <NoPermission title={t("autoUpdate.role.title")} />
      </div>
    );
  }
  if (!data || !updatedAt) {
    return (
      <div className={local.page}>
        {header}
        {error ? <ErrorState what={t("autoUpdate.what")} error={describeError(error)} onRetry={refresh} /> : <LoadingBlock />}
      </div>
    );
  }

  const blocked = blocker(data, data.relays) ?? blocker(data, data.agents);
  const halted = [data.relays.rollout, data.agents.rollout].find((r) => r?.state === "halted") ?? null;
  /** Opens the list of `state` on one site, under the summary. */
  const openSite = (relays: boolean, state: AutoUpdatePeerState, site: string) => {
    (relays ? relayList : agentList).open(state, site);
    const id = relays ? relayListId : agentListId;
    requestAnimationFrame(() => document.getElementById(id)?.scrollIntoView?.({ block: "nearest" }));
  };
  const lists: OpenLists = {
    agents: agentList.state,
    relays: relayList.state,
    controls: (relays) => (relays ? relayListId : agentListId),
    onToggle: (relays, state) => (relays ? relayList : agentList).toggle(state),
  };
  return (
    <div className={local.page}>
      {header}
      {stale && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {actionError && <Banner tone="bad">{actionError}</Banner>}
      {blocked && (
        <Banner tone={blocked[1] === "neutral" ? "plain" : blocked[1]} role={blocked[1] === "bad" ? "alert" : "status"}>
          {blocked[0]}
          {halted && (
            <>
              {" "}
              <Button
                size="small"
                disabled={busy}
                onClick={() =>
                  void act(
                    () => api.resumeRollout(halted.kind, halted.version),
                    t("autoUpdate.resuming", { version: halted.version }),
                  )
                }
              >
                {t("autoUpdate.resume", { version: halted.version })}
              </Button>
            </>
          )}
        </Banner>
      )}
      <Summary status={data} now={updatedAt} lists={lists} />
      {relayList.state && (
        <Peers
          id={relayListId}
          relays
          state={relayList.state}
          site={data.relays.sites.find((s) => s.id === relayList.site) ?? null}
          onAllSites={() => relayList.open(relayList.state!, null)}
        />
      )}
      {agentList.state && (
        <Peers
          id={agentListId}
          relays={false}
          state={agentList.state}
          site={data.agents.sites.find((s) => s.id === agentList.site) ?? null}
          onAllSites={() => agentList.open(agentList.state!, null)}
        />
      )}
      <BehindList status={data} now={updatedAt} />
      <SiteTable
        status={data}
        busy={busy}
        onSite={(site, enabled, what) => act(() => api.setAgentAutoUpdate(site.id, enabled), what)}
        href={(relays) => (relays ? relayList : agentList).href}
        onOpen={openSite}
      />
      <SettingsSection status={data} busy={busy} onChange={change} />
      <VersionsInUse status={data} agents={agentList} relays={relayList} />
    </div>
  );
}

const PEER_STATES: readonly AutoUpdatePeerState[] = ["up_to_date", "waiting", "pending", "failed"];

/** In the URL, the version of those that reported none: never a real one. */
const NO_VERSION = "none";

/**
 * The list of peers open under the tiles of `relays` or agents, from the
 * URL: `?agents=waiting&agentsSite=<id>`, or the peers on one version:
 * `?agentsVersion=0.9.1`, so it can be shared. One list at a time.
 */
function useOpenList(relays: boolean) {
  const [params, setParams] = useUrlParams();
  const pathname = usePathname();
  const key = relays ? "relays" : "agents";
  const siteKey = `${key}Site`;
  const versionKey = `${key}Version`;
  const value = params.get(key);
  const state = PEER_STATES.find((s) => s === value) ?? null;
  const site = state ? params.get(siteKey) : null;
  const versionParam = state ? null : params.get(versionKey);
  /** `undefined` when no version is open, `null` for "not reported". */
  const version = versionParam === null ? undefined : versionParam === NO_VERSION ? null : versionParam;
  const changes = (next: AutoUpdatePeerState | null, nextSite: string | null): ParamChanges => ({
    [key]: next,
    [siteKey]: next ? nextSite : null,
    [versionKey]: null,
  });
  const href = (next: AutoUpdatePeerState, nextSite: string) => {
    const query = new URLSearchParams(params);
    query.set(key, next);
    query.set(siteKey, nextSite);
    return `${pathname}?${query}`;
  };
  return {
    state,
    site,
    /** Opens `next` for every site, or closes it when it is open. */
    toggle: (next: AutoUpdatePeerState) => setParams(changes(state === next ? null : next, null)),
    open: (next: AutoUpdatePeerState, nextSite: string | null) => setParams(changes(next, nextSite)),
    href,
    version,
    /** Opens the peers on `next`, or closes them when they are open. */
    toggleVersion: (next: string | null) =>
      setParams({
        ...changes(null, null),
        [versionKey]: version === next ? null : (next ?? NO_VERSION),
      }),
    versionHref: (next: string | null) => {
      const query = new URLSearchParams(params);
      query.delete(key);
      query.delete(siteKey);
      query.set(versionKey, next ?? NO_VERSION);
      return `${pathname}?${query}`;
    },
  };
}

const LIST_TITLES = {
  agent: {
    up_to_date: "autoUpdate.list.agent.upToDate",
    waiting: "autoUpdate.list.agent.waiting",
    pending: "autoUpdate.list.agent.pending",
    failed: "autoUpdate.list.agent.failed",
  },
  relay: {
    up_to_date: "autoUpdate.list.relay.upToDate",
    waiting: "autoUpdate.list.relay.waiting",
    pending: "autoUpdate.list.relay.pending",
    failed: "autoUpdate.list.relay.failed",
  },
} as const;

/** The agents or relays behind one tile, for every site or `site`. */
function Peers({
  id,
  relays,
  state,
  site,
  onAllSites,
}: {
  id: string;
  relays: boolean;
  state: AutoUpdatePeerState;
  site: AutoUpdateSite | null;
  onAllSites: () => void;
}) {
  const kind = relays ? "relay" : "agent";
  const siteId = site?.id ?? null;
  const fetcher = useCallback(
    (signal: AbortSignal) => api.autoUpdatePeers(kind, state, siteId, signal),
    [kind, state, siteId],
  );
  const title = t(LIST_TITLES[kind][state]);
  const label = site ? t("autoUpdate.list.inSite", { list: title, site: site.name }) : title;
  return (
    <PeerList
      id={id}
      relays={relays}
      label={label}
      fetcher={fetcher}
      columns={(now) => [
        {
          key: "version",
          header: t("autoUpdate.column.version"),
          cell: (p) => p.version ?? <span className={local.dim}>{t("autoUpdate.list.noVersion")}</span>,
        },
        {
          key: "details",
          header: t("autoUpdate.column.details"),
          className: styles.wrap,
          cell: (p) => <PeerDetails peer={p} now={now} />,
        },
      ]}
      action={
        site && (
          <Button size="small" onClick={onAllSites}>
            {t("autoUpdate.list.allSites")}
          </Button>
        )
      }
    />
  );
}

/** Agents or relays from `fetcher`, by name and site, then `columns`, under the heading `label`. */
function PeerList<P extends { id: string; name: string; site_name: string; customer_name: string }>({
  id,
  relays,
  label,
  fetcher,
  columns,
  action,
  nested,
}: {
  id: string;
  relays: boolean;
  label: string;
  fetcher: (signal: AbortSignal) => Promise<{ peers: P[]; total: number }>;
  columns: (now: Date) => Column<P>[];
  action?: ReactNode;
  /** Inside the card of the versions in use, without a card of its own. */
  nested?: boolean;
}) {
  const { data, error, updatedAt, refresh } = usePolledData(fetcher);
  const multiCustomer = useMultiCustomer();
  let body;
  if (!data || !updatedAt) {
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
    const all: Column<P>[] = [
      {
        key: "name",
        header: relays ? t("autoUpdate.column.relay") : t("autoUpdate.column.server"),
        cell: (p) => <Link href={relays ? relayHref(p.id) : serverHref(p.id)}>{p.name}</Link>,
      },
      {
        key: "site",
        header: t("autoUpdate.column.site"),
        cell: (p) => (
          <>
            {p.site_name} {multiCustomer && <span className={local.dim}>· {p.customer_name}</span>}
          </>
        ),
      },
      ...columns(updatedAt),
    ];
    body = (
      <>
        <DataTable bare label={label} columns={all} rows={data.peers} rowKey={(p) => p.id} />
        {data.total > data.peers.length && (
          <p className={local.sectionNote}>
            {t("autoUpdate.list.more", { shown: data.peers.length, total: data.total })}
          </p>
        )}
      </>
    );
  }
  return (
    <div id={id} role="region" aria-label={label} className={nested ? local.nested : local.card}>
      <div className={local.cardHead}>
        <h3>{label}</h3>
        {action}
      </div>
      <div className={local.stack}>{body}</div>
    </div>
  );
}

function PeerDetails({ peer, now }: { peer: AutoUpdatePeer; now: Date }) {
  if (peer.state === "failed") {
    return (
      <>
        {/* The peer's own words (ADR-0136). */}
        {peer.error ?? t("autoUpdate.list.noError")}
        {peer.finished_at && (
          <span className={local.dim}>
            {" · "}
            <RelativeTime value={peer.finished_at} now={now} />
          </span>
        )}
      </>
    );
  }
  if (peer.waiting_for_relay) return <>{t("autoUpdate.list.forRelay")}</>;
  return null;
}

/** The versions agents and relays run, each opening the list of who runs it. */
function VersionsInUse({
  status,
  agents,
  relays,
}: {
  status: AutoUpdateStatus;
  agents: ReturnType<typeof useOpenList>;
  relays: ReturnType<typeof useOpenList>;
}) {
  const agentsId = useId();
  const relaysId = useId();
  if (status.agents.versions.length + status.relays.versions.length === 0) return null;
  return (
    <section className={local.card} aria-label={t("autoUpdate.versions.title")}>
      <h2 className={local.cardTitle}>{t("autoUpdate.versions.title")}</h2>
      {(
        [
          [false, status.agents, agents, agentsId],
          [true, status.relays, relays, relaysId],
        ] as const
      ).map(([isRelays, kind, list, id]) => (
        <Fragment key={String(isRelays)}>
          <Versions
            versions={kind.versions}
            relays={isRelays}
            open={list.version}
            controls={id}
            href={list.versionHref}
            onToggle={list.toggleVersion}
          />
          {list.version !== undefined && <VersionPeers id={id} relays={isRelays} version={list.version} />}
        </Fragment>
      ))}
    </section>
  );
}

/** "0.9.1", or "Not reported" for those that reported no version. */
function versionText(version: string | null) {
  return version ?? <span className={local.dim}>{t("autoUpdate.list.noVersion")}</span>;
}

/** The versions agents or relays run, each opening the list of who runs it. */
function Versions({
  versions,
  relays,
  open,
  controls,
  href,
  onToggle,
}: {
  versions: AutoUpdateVersionCount[];
  relays: boolean;
  open: string | null | undefined;
  controls: string;
  href: (version: string | null) => string;
  onToggle: (version: string | null) => void;
}) {
  if (versions.length === 0) return null;
  const label = relays ? t("autoUpdate.versions.relays") : t("autoUpdate.versions.agents");
  const columns: Column<AutoUpdateVersionCount>[] = [
    {
      key: "version",
      header: t("autoUpdate.column.version"),
      cell: (v) => <strong>{versionText(v.version)}</strong>,
    },
    {
      key: "state",
      header: t("autoUpdate.column.state"),
      cell: (v) => (v.up_to_date ? <Label tone="ok">{t("autoUpdate.tile.upToDate")}</Label> : null),
    },
    {
      key: "count",
      header: relays ? t("autoUpdate.relays") : t("autoUpdate.agents"),
      cell: (v) => (
        <a
          href={href(v.version)}
          aria-expanded={open === v.version}
          aria-controls={open === v.version ? controls : undefined}
          onClick={(e) => {
            e.preventDefault();
            onToggle(v.version);
          }}
        >
          {t(relays ? "autoUpdate.versions.relayCount" : "autoUpdate.versions.agentCount", { count: v.count })}
        </a>
      ),
    },
  ];
  return (
    <>
      <div className={local.cardHead}>
        <h3>{label}</h3>
      </div>
      <div className={local.stack}>
        <DataTable bare label={label} columns={columns} rows={versions} rowKey={(v) => v.version ?? NO_VERSION} />
      </div>
    </>
  );
}

/** The agents or relays on one version, with where each stands. */
function VersionPeers({ id, relays, version }: { id: string; relays: boolean; version: string | null }) {
  const kind = relays ? "relay" : "agent";
  const fetcher = useCallback(
    (signal: AbortSignal) => api.autoUpdateVersionPeers(kind, version, signal),
    [kind, version],
  );
  const label =
    version === null
      ? t(relays ? "autoUpdate.versions.relaysNone" : "autoUpdate.versions.agentsNone")
      : relays
        ? t("autoUpdate.versions.relaysOn", { version })
        : t("autoUpdate.versions.agentsOn", { version });
  return (
    <PeerList<AutoUpdateVersionPeer>
      nested
      id={id}
      relays={relays}
      label={label}
      fetcher={fetcher}
      columns={() => [
        {
          key: "state",
          header: t("autoUpdate.column.state"),
          cell: (p) => (p.state ? <Label tone={STATE_TONES[p.state]}>{t(STATE_WORDS[p.state])}</Label> : null),
        },
      ]}
    />
  );
}

const STATE_TONES: Record<AutoUpdatePeerState, Tone> = {
  up_to_date: "ok",
  waiting: "neutral",
  pending: "info",
  failed: "bad",
};

const STATE_WORDS = {
  up_to_date: "autoUpdate.tile.upToDate",
  waiting: "autoUpdate.tile.waiting",
  pending: "autoUpdate.tile.inProgress",
  failed: "autoUpdate.tile.failed",
} as const;
