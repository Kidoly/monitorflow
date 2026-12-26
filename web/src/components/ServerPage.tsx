"use client";

import { useSearchParams } from "next/navigation";
import { Fragment, type ReactNode, useCallback, useEffect, useRef, useState } from "react";

import { t } from "@/i18n";
import {
  ApiError,
  type Command,
  type EffectiveSensor,
  type EffectiveSensors,
  type Incident,
  type ServerDetail,
  type SoftwareOffChange,
  api,
  describeError,
  isUnauthorized,
  isAbortError,
} from "@/lib/api";
import { updateAvailable } from "@/lib/agentVersion";
import { certificateProblem, certificateState } from "@/lib/certificates";
import { metricsError } from "@/lib/charts";
import { acceptance, aiCommands, aiSwitch, unsupportedReason } from "@/lib/commandKinds";
import { isActive } from "@/lib/commands";
import { formatOs, formatSeconds } from "@/lib/format";
import { OFFLINE_AFTER_S } from "@/lib/incidents";
import { administersCustomer, administersSite, modifiesSite, multiCustomer, useMe } from "@/lib/me";
import { hasFilesTab } from "@/lib/files";
import { hasProcessesTab } from "@/lib/processes";
import { hasRegistryTab } from "@/lib/registry";
import { hasServicesTab } from "@/lib/services";
import { hasDesktopTab } from "@/lib/remote";
import { serverHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { type SensorValues, sensorRows, valuesBySensor } from "@/lib/sensors";
import { usePolledData } from "@/lib/usePolledData";
import { useUrlParams } from "@/lib/urlState";
import { UUID } from "@/lib/uuid";
import { Breadcrumb, SiblingMenu } from "@/components/ui/Breadcrumb";
import { Button, ButtonLink } from "@/components/ui/Button";
import { Hint } from "@/components/ui/Hint";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Page } from "@/components/ui/Page";
import { WaitingForAgent } from "@/components/imports/WaitingForAgent";
import { Banner, ErrorState, LoadingBlock, NotFound, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { RowMenu } from "@/components/ui/RowMenu";
import { Switch } from "@/components/ui/Switch";
import { cx } from "@/components/ui/cx";
import { Label, StatusLabel, statusWord } from "@/components/ui/StatusLabel";
import { TabPanel, Tabs } from "@/components/ui/Tabs";
import { FlowsTab } from "@/components/FlowsTab";
import { formatAgo, formatClock, formatDate, formatDay, formatShortDate } from "@/components/ui/time";

import { AllowCommandsLine } from "./AllowCommands";
import { DependenciesTab, UnreachableBanner } from "./Dependencies";
import { DeviceFacts, EditDevice } from "./DeviceDetails";
import { EditServerTags, ServerTagBadges } from "./ServerTags";
import { VirtualizationSection } from "./Virtualization";
import { serverSiblings } from "./breadcrumbSiblings";
import { WholeSiteOff, useOfflineAlerts } from "./OfflineAlerts";
import { useProxmox } from "./ProxmoxRollback";
import { RemovedPanel, RemovePeer } from "./RemovePeer";
import { InventoryTab } from "./InventoryTab";
import { ServerCommandsTab } from "./ServerCommandsTab";
import { RollbackBadge, RollbackFact, rollbackLimitedText, useRollback } from "./ServerRollback";
import { ServerLogsTab } from "./ServerLogsTab";
import { type SensorRules, ServerSensorsTab } from "./ServerSensorsTab";
import { ServerDesktopTab } from "./ServerDesktopTab";
import { ServerFilesTab } from "./ServerFilesTab";
import { ServerProcessesTab } from "./ServerProcessesTab";
import { ServerRegistryTab } from "./ServerRegistryTab";
import { ServerServicesTab } from "./ServerServicesTab";
import { ServerTerminalTab } from "./ServerTerminalTab";
import { ServerUpdatesTab } from "./ServerUpdatesTab";
import { ServerWazuhTab } from "./ServerWazuhTab";
import styles from "./ServerPage.module.css";
import { type SilenceBarParts, useSilenceBar } from "./Silences";

/** Commands loaded at first; "Load more" adds pages of this size. */
export const COMMANDS_PAGE = 50;
/** The API's largest page, which caps what a refresh reloads. */
const MAX_LIMIT = 500;

const TABS = ["sensors", "dependencies", "flows", "logs", "updates", "commands", "terminal", "files", "processes", "services", "registry", "desktop", "inventory", "wazuh"] as const;
type ServerTab = (typeof TABS)[number];

/** The server page for the `id` query parameter. */
export function ServerView() {
  const id = useSearchParams().get("id");
  // A new ID starts from a clean state instead of showing the old server.
  return <ServerPage key={id} id={id} />;
}

/** Everything the server page shows, loaded in one cycle every 15 s. */
interface ServerData {
  server: ServerDetail;
  /** The effective sensor configuration, or why it is missing. */
  sensors: EffectiveSensors | { error: string };
  /** The recent values of each sensor's primary metric. */
  values: Map<EffectiveSensor, SensorValues>;
  /** What the sparklines cover, in Unix seconds; null when unreadable. */
  window: { start: number; end: number } | null;
  /** Null when the incidents could not be read. */
  incidents: Incident[] | null;
  commands: { commands: Command[]; nextCursor: string | null } | { error: string };
  /** The newest agent release the server holds (ADR-0053); null when none or unreadable. */
  latestAgent: string | null;
  /** Each sensor's rule and where it comes from, for the Sensors tab. */
  rules: SensorRules;
}

/** `promise`, or `fallback(error)` when it fails for another reason than an abort. */
function settle<T, F>(promise: Promise<T>, fallback: (error: unknown) => F): Promise<T | F> {
  return promise.catch((e: unknown) => {
    if (isAbortError(e)) throw e;
    return fallback(e);
  });
}

async function loadServer(id: string, commandLimit: number, signal: AbortSignal): Promise<ServerData> {
  const sensors = settle(api.serverSensors(id, signal), (e) => ({ error: describeError(e) }));
  // Every sensor's recent values in one request (sparklines, last value, late data).
  const recent = settle(api.sensorValues(id, signal), (e) => ({ error: metricsError(e) }));
  const values = Promise.all([sensors, recent]).then(([config, list]) => {
    const all = "sensors" in config ? config.sensors : [];
    if ("error" in list) return new Map<EffectiveSensor, SensorValues>(all.map((s) => [s, { error: list.error }]));
    return valuesBySensor(all, list);
  });
  const window = recent.then((list) => ("error" in list ? null : { start: list.start, end: list.end }));
  const orNull = <T,>(promise: Promise<T>) => settle(promise, () => null);
  const siteSensors = sensors.then((config) =>
    "site_id" in config ? orNull(api.siteSensors(config.site_id, signal).then((s) => s.sensors)) : null,
  );
  const [server, config, latest, sparkWindow, incidents, commands, releases, thresholds, ownRows, site] = await Promise.all([
    api.server(id, signal),
    sensors,
    values,
    window,
    settle(
      api.incidents({ state: "open", server_id: id, limit: MAX_LIMIT }, signal).then((p) => p.incidents),
      () => null,
    ),
    settle(
      api
        .serverCommands(id, { limit: commandLimit }, signal)
        .then((p) => ({ commands: p.commands, nextCursor: p.next_cursor })),
      (e) => ({ error: describeError(e) }),
    ),
    settle(api.agentReleases(signal), () => null),
    orNull(api.serverThresholds(id, signal).then((t) => t.thresholds)),
    orNull(api.sensorRows({ kind: "servers", id }, signal).then((r) => r.entries)),
    siteSensors,
  ]);
  return {
    server,
    sensors: config,
    values: latest,
    window: sparkWindow,
    incidents,
    commands,
    latestAgent: releases?.latest ?? null,
    rules: { thresholds, ownRows, siteSensors: site },
  };
}

export function ServerPage({ id }: { id: string | null }) {
  const me = useMe();
  const valid = id !== null && UUID.test(id);
  const [params, setParams] = useUrlParams();
  const tab: ServerTab = TABS.find((t) => t === params.get("tab")) ?? "sensors";
  // Alerts and checks became part of Sensors: old links land there.
  const oldTab = params.get("tab") === "alerts";
  useEffect(() => {
    if (oldTab) setParams({ tab: null });
  }, [oldTab, setParams]);
  // Commands shown, so a refresh reloads all of them rather than the first page.
  const [commandLimit, setCommandLimit] = useState(COMMANDS_PAGE);
  // The Details panel under the header; the Commands tab opens it to turn AI commands on.
  const [details, setDetails] = useState(false);
  const fetcher = useCallback((signal: AbortSignal) => loadServer(id ?? "", commandLimit, signal), [id, commandLimit]);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher, { enabled: valid });
  const loaded = data?.server;
  const silences = useSilenceBar(
    loaded
      ? { scope: "server", id: loaded.id, name: loaded.hostname, customerId: loaded.customer_id, siteId: loaded.site_id }
      : null,
    "default",
  );

  useEffect(() => {
    if (data) document.title = `${data.server.hostname} · MonitorFlow`;
  }, [data]);

  if (!valid || (error instanceof ApiError && error.status === 404)) {
    return (
      <NotFound
        title={t("server.notFound")}
        actions={<ButtonLink href="/">{t("server.back")}</ButtonLink>}
      />
    );
  }
  if (!data || !updatedAt) {
    return error !== null && !isUnauthorized(error) ? (
      <ErrorState what={t("server.what")} error={describeError(error)} onRetry={refresh} />
    ) : (
      <LoadingBlock label={t("server.loading")} />
    );
  }

  const { server, sensors, values, incidents, commands, latestAgent } = data;
  const device = server.kind === "device";
  const rows = "sensors" in sensors ? sensorRows(sensors.sensors, values, incidents ?? []) : [];
  const checkNames = "sensors" in sensors ? [...new Set(sensors.sensors.map((s) => s.name))].sort() : [];
  // A device has no agent: only its checks, dependencies and traffic flows
  // (ADR-0148, ADR-0184); a server has no flows tab. Remote terminals
  // (ADR-0190): for those who may open them or see their sessions.
  const terminal = !device && !!server.remote_terminal && (server.remote_terminal.can_open || server.remote_terminal.can_review);
  // Remote desktops: Windows servers only, the same people.
  const desktop = hasDesktopTab(server);
  // Files (ADR-0198): only where the agent accepts them and the role may use them.
  const files = !device && hasFilesTab(server);
  // Processes (ADR-0241): the same people, where the host allowed the tab.
  const processes = !device && hasProcessesTab(server);
  const services = !device && hasServicesTab(server);
  // Registry (ADR-0241): Windows servers only.
  const registry = !device && hasRegistryTab(server);
  // Wazuh (ADR-0247): once one is connected, for a server that is not removed.
  const wazuh = !device && !server.revoked_at && (me?.wazuh ?? false);
  const shown: ServerTab = device
    ? tab === "dependencies" || tab === "flows"
      ? tab
      : "sensors"
    : tab === "flows" || (tab === "terminal" && !terminal) || (tab === "desktop" && !desktop) || (tab === "files" && !files) || (tab === "processes" && !processes) ||
      (tab === "services" && !services) ||
      (tab === "registry" && !registry) ||
      (tab === "wazuh" && !wazuh)
      ? "sensors"
      : tab;
  const active = "commands" in commands ? commands.commands.filter(isActive).length : 0;

  return (
    <Page>
      <ServerHeader
        server={server}
        latestAgent={latestAgent}
        commands={commands}
        now={updatedAt}
        stale={stale}
        onChanged={refresh}
        details={details}
        onDetails={setDetails}
        silences={silences}
      />
      {stale && <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />}
      {server.awaiting_agent && !server.revoked_at && <WaitingForAgent server={server} />}
      {server.unreachable && !server.revoked_at && <UnreachableBanner name={server.hostname} note={server.unreachable} />}
      {server.revoked_at && (
        <RemovedPanel
          kind="agent"
          name={server.hostname}
          osFamily={server.os_family}
          removedAt={server.revoked_at}
          canAdminister={!device && administersCustomer(me, server.customer_id)}
        />
      )}
      {!server.revoked_at && (
        <VirtualizationSection
          server={server}
          hypervWatched={"sensors" in sensors && sensors.sensors.some((sensor) => sensor.kind === "hyperv")}
        />
      )}
      <Tabs
        label={t("server.sections")}
        idBase="server"
        selected={shown}
        // The logs' filters and time, and the folder of Files, belong to their tab.
        onSelect={(next) =>
          setParams({
            tab: next === "sensors" ? null : next,
            level: null,
            unit: null,
            q: null,
            from: null,
            to: null,
            period: null,
            by: null,
            address: null,
            path: null,
          })
        }
        tabs={[
          {
            id: "sensors",
            label: t("server.tab.sensors"),
            extra: "sensors" in sensors ? t("server.tab.count", { count: rows.length }) : undefined,
          },
          { id: "dependencies" as const, label: t("dependencies.tab") },
          // A device has no agent: no logs, updates or commands (ADR-0148).
          ...(device
            ? [{ id: "flows" as const, label: t("flows.tab") }]
            : [
                { id: "logs" as const, label: t("server.tab.logs") },
                { id: "updates" as const, label: t("server.tab.updates") },
                {
                  id: "commands" as const,
                  label: t("server.tab.commands"),
                  extra: active > 0 ? t("server.tab.running", { count: active }) : undefined,
                },
                ...(terminal ? [{ id: "terminal" as const, label: t("remote.tab") }] : []),
                ...(files ? [{ id: "files" as const, label: t("files.tab") }] : []),
                ...(processes ? [{ id: "processes" as const, label: t("processes.tab") }] : []),
                ...(services ? [{ id: "services" as const, label: t("services.tab") }] : []),
                ...(registry ? [{ id: "registry" as const, label: t("registry.tab") }] : []),
                ...(desktop ? [{ id: "desktop" as const, label: t("remote.desktop.tab") }] : []),
                { id: "inventory" as const, label: t("inventory.tab") },
                ...(wazuh ? [{ id: "wazuh" as const, label: t("wazuh.tab.name") }] : []),
              ]),
        ]}
      />
      <TabPanel idBase="server" id={shown}>
        {shown === "dependencies" && <DependenciesTab server={server} checks={checkNames} />}
        {shown === "flows" && <FlowsTab server={server} />}
        {shown === "sensors" && (
          <ServerSensorsTab
            server={server}
            sensors={sensors}
            rows={rows}
            window={data.window}
            rules={data.rules}
            incidentsFailed={incidents === null}
            onChanged={refresh}
            checkSilences={silences.checkSilences}
            onSilenceCheck={silences.silenceCheck}
            onPauseCheck={silences.pauseCheck}
            onPaused={silences.refreshSilences}
          />
        )}
        {!device && tab === "logs" && <ServerLogsTab server={server} />}
        {!device && tab === "updates" && <ServerUpdatesTab server={server} />}
        {!device && tab === "inventory" && <InventoryTab server={server} />}
        {!device && tab === "commands" && !server.revoked_at && aiCommands(server) === "off" && <AllowOnThisServer server={server} onOpenDetails={() => {
          setDetails(true);
          window.scrollTo({ top: 0 });
        }} />}
        {!device && tab === "commands" && (
          <ServerCommandsTab
            serverId={server.id}
            commands={commands}
            now={updatedAt}
            onLoadMore={() => setCommandLimit((n) => Math.min(MAX_LIMIT, n + COMMANDS_PAGE))}
            canLoadMore={commandLimit < MAX_LIMIT}
          />
        )}
        {shown === "terminal" && <ServerTerminalTab server={server} />}
        {shown === "files" && <ServerFilesTab server={server} />}
        {shown === "processes" && <ServerProcessesTab server={server} />}
        {shown === "services" && <ServerServicesTab server={server} />}
        {shown === "registry" && <ServerRegistryTab server={server} />}
        {shown === "wazuh" && <ServerWazuhTab server={server} />}
        {shown === "desktop" && <ServerDesktopTab server={server} />}
      </TabPanel>
    </Page>
  );
}

/**
 * "Fleet › site" over the title, its ▾ to the other servers of the site and
 * one label for the state and the last contact; Details, Silence ▾ and ⋯ on
 * the right; one line of facts under it with a badge only for what is not
 * in its default, healthy state: AI commands on, offline alerts off,
 * rollback limited, a certificate problem, no package updates.
 */
function ServerHeader({
  server,
  latestAgent,
  commands,
  now,
  stale,
  onChanged,
  details,
  onDetails: setDetails,
  silences,
}: {
  server: ServerDetail;
  latestAgent: string | null;
  commands: ServerData["commands"];
  now: Date;
  stale: boolean;
  onChanged: () => void;
  details: boolean;
  onDetails: (open: boolean) => void;
  silences: SilenceBarParts;
}) {
  const me = useMe();
  const scope = useScope();
  const [removing, setRemoving] = useState(false);
  const live = !server.revoked_at;
  const canRemove = live && administersCustomer(me, server.customer_id);
  const device = server.kind === "device";
  const canEditDevice = device && live && modifiesSite(me, server.customer_id, server.site_id);
  const [editing, setEditing] = useState(false);
  // Operators and above of its site put tags on it by hand (ADR-0240).
  const canTag = live && modifiesSite(me, server.customer_id, server.site_id);
  const [tagging, setTagging] = useState(false);
  const facts = device
    ? [server.address, t("server.line.site", { site: server.site_name })]
    : [
        formatOs(server.os_family, server.os_version),
        t("server.line.agent", { version: server.agent_version ?? t("server.fact.unknown") }),
        t("server.line.site", { site: server.site_name }),
      ];
  return (
    <>
      <div className={styles.head}>
        <Breadcrumb
          parents={[
            { label: t("server.fleet"), href: scopedHref("/", scope) },
            // The fleet filtered to the site.
            { label: server.site_name, href: scopedHref(`/?site=${server.site_id}`, scope) },
          ]}
        />
        <div className={styles.titleRow}>
          <h1 className={styles.title}>{server.hostname}</h1>
          <SiblingMenu siblings={serverSiblings(server, scope)} boxed />
          <ServerStatus server={server} now={now} />
          <span className={styles.muted} aria-live="polite">
            <RefreshLine updatedAt={now} stale={stale} />
          </span>
        </div>
        <div className={styles.headActions}>
          <UpdateAgent server={server} latest={latestAgent} commands={commands} onQueued={onChanged} />
          <Button aria-expanded={details} onClick={() => setDetails(!details)}>
            {details ? t("server.details.hide") : t("ui.details")}
          </Button>
          {live && silences.menu}
          {(canRemove || canEditDevice || canTag) && (
            <RowMenu
              label={t("server.more", { name: server.hostname })}
              items={[
                ...(canTag ? [{ label: t("tags.server.edit"), onSelect: () => setTagging(true) }] : []),
                ...(canEditDevice ? [{ label: t("devices.edit.trigger"), onSelect: () => setEditing(true) }] : []),
                ...(canRemove
                  ? [{ label: t("server.remove.trigger", { name: server.hostname }), onSelect: () => setRemoving(true), danger: true }]
                  : []),
              ]}
            />
          )}
        </div>
        <div className={styles.infoLine}>
          <span>{facts.join(" · ")}</span>
          {live && !server.awaiting_agent && !device && <ServerBadges server={server} now={now} />}
          <ServerTagBadges tags={server.tags ?? []} />
        </div>
      </div>
      {removing && canRemove && (
        <RemovePeer kind="servers" id={server.id} name={server.hostname} device={device} onRemoved={onChanged} onClose={() => setRemoving(false)} />
      )}
      {tagging && canTag && (
        <EditServerTags
          server={server}
          onClose={() => setTagging(false)}
          onSaved={() => {
            setTagging(false);
            onChanged();
          }}
        />
      )}
      {editing && canEditDevice && (
        <EditDevice
          server={server}
          onClose={() => setEditing(false)}
          onSaved={() => {
            setEditing(false);
            onChanged();
          }}
        />
      )}
      {/* Right under the button that opens it. */}
      {details &&
        (device ? (
          <DeviceFacts server={server} onChanged={onChanged} />
        ) : (
          <ServerFacts server={server} latestAgent={latestAgent} now={now} onChanged={onChanged} />
        ))}
      {live && silences.notices}
      {live && silences.form}
    </>
  );
}

/**
 * "● Online · seen 6 s ago": the state and the last contact in one label,
 * the exact time on hover. `now` is the time of the data, so it does not
 * count on by itself.
 */
function ServerStatus({ server, now }: { server: ServerDetail; now: Date }) {
  const value = server.revoked_at ? "revoked" : server.awaiting_agent ? "waiting" : server.unreachable ? "unreachable" : server.status;
  const [word, tone] = statusWord("server", value);
  const seen = server.last_heartbeat ? new Date(server.last_heartbeat) : null;
  const known = seen !== null && !Number.isNaN(seen.getTime());
  // A device or a removed server that never reported has no "never seen" to say.
  const contact = known
    ? `${t("server.line.seen")} ${formatAgo(seen, now)}`
    : server.kind === "device" || server.revoked_at
      ? null
      : t("server.line.neverSeen");
  return (
    <span className={styles.status} title={known ? `${formatDate(seen)} ${formatClock(seen)}` : undefined}>
      <Label tone={tone}>
        <span className={styles.dot} aria-hidden="true" />
        {contact ? `${word} · ${contact}` : word}
      </Label>
    </span>
  );
}

/** Badges for the states that are not the default; nothing when all is as usual. */
function ServerBadges({ server, now }: { server: ServerDetail; now: Date }) {
  const { certificate } = server;
  const problem = !certificate
    ? null
    : certificate.revoked
      ? statusWord("certificate", "revoked")[0]
      : certificateProblem(certificate.not_after, now);
  return (
    <>
      {aiCommands(server) === "accepted" && (
        <Hint tone="info" label={t("server.badge.aiOn")}>
          {t("server.ai.runs")}
        </Hint>
      )}
      {(server.offline_alerts === false || server.site_offline_alerts === false) && (
        <Hint tone="neutral" label={t("server.badge.offlineOff")}>
          {t("server.offline.none")}
        </Hint>
      )}
      <RollbackBadge serverId={server.id} />
      {problem && (
        <Hint
          tone={certificate!.revoked || certificateState(certificate!.not_after, now) === "failed" ? "bad" : "warn"}
          label={t("server.fact.certificate")}
        >
          {problem}
        </Hint>
      )}
      {server.package_updates === false && (
        <Hint tone="neutral" label={t("server.badge.noPackageUpdates")}>
          {t("server.fact.noPackageUpdates")}
        </Hint>
      )}
    </>
  );
}

/**
 * "Update agent to 0.3.0…", for administrators of the server's customer
 * when the server holds a newer release (ADR-0053). Hidden while an
 * update is queued or running; the Commands tab follows it.
 */
function UpdateAgent({
  server,
  latest,
  commands,
  onQueued,
}: {
  server: ServerDetail;
  latest: string | null;
  commands: ServerData["commands"];
  onQueued: () => void;
}) {
  const me = useMe();
  const pending = "commands" in commands && commands.commands.some((c) => c.kind === "self_update" && isActive(c));
  if (
    server.revoked_at ||
    pending ||
    !latest ||
    !updateAvailable(server.agent_version, latest) ||
    !administersCustomer(me, server.customer_id)
  ) {
    return null;
  }
  return (
    <InlineConfirm
      trigger={t("server.update.trigger", { version: latest })}
      triggerVariant="default"
      title={t("server.update.title", { server: server.hostname, version: latest })}
      consequence={t("server.update.consequence", {
        version: latest,
        current: server.agent_version ?? t("server.update.current"),
      })}
      confirmLabel={t("server.update.confirm", { server: server.hostname })}
      pendingLabel={t("server.update.queuing")}
      onConfirm={async () => {
        await api.updateAgent(server.id, latest);
        onQueued();
      }}
      describeError={(e) => t("server.update.failed", { error: describeError(e) })}
    />
  );
}

/** How to turn on AI commands on this server, or who can. */
function AllowOnThisServer({ server, onOpenDetails }: { server: ServerDetail; onOpenDetails: () => void }) {
  const me = useMe();
  const where = server.os_family === "windows" ? t("server.allow.windows") : "";
  if (aiSwitch(server) === "both") {
    return (
      <Banner tone="warn">
        <strong>{t("server.allow.off", { server: server.hostname })}</strong> {t("server.allow.refused")}{" "}
        {administersSite(me, server.customer_id, server.site_id) ? (
          <Button variant="ghost" size="small" onClick={onOpenDetails}>
            {t("server.allow.openDetails")}
          </Button>
        ) : (
          t("server.allow.askSite")
        )}
      </Banner>
    );
  }
  return (
    <Banner tone="warn">
      <strong>{t("server.allow.off", { server: server.hostname })}</strong>{" "}
      {administersSite(me, server.customer_id, server.site_id) ? (
        <>
          {t("server.allow.onlyOnServer", { where })}
          <AllowCommandsLine osFamily={server.os_family} fromWeb />
          {t("server.allow.forGood")}
          <AllowCommandsLine osFamily={server.os_family} />
        </>
      ) : (
        t("server.allow.askAdmin")
      )}
    </Banner>
  );
}

/** Whether the server runs AI's commands, with a switch where the web interface may change it (ADR-0098). */
function AiCommandsFact({ server, now, onChanged }: { server: ServerDetail; now: Date; onChanged: () => void }) {
  const me = useMe();
  const scope = useScope();
  const label = t("server.fact.aiCommands");
  const state = aiCommands(server);
  if (state === "unsupported") {
    return <DetailCell label={label} value={t("server.ai.notAvailable")} note={unsupportedReason(server.os_family)} />;
  }
  if (state === "unknown") {
    const note = server.via_relay ? t("server.ai.relayWillSay") : t("server.ai.agentWillSay");
    return <DetailCell label={label} value={t("server.ai.notKnown")} note={note} />;
  }
  const on = state === "accepted";
  const change = server.ai_commands_change;
  // A later change on the server itself makes the request history, not who turned them on.
  const who = change?.state === "succeeded" && change.on === on ? change.requested_by : null;
  // Always off; on only where the server allowed it.
  const fromWeb = on ? aiSwitch(server) !== "none" : aiSwitch(server) === "both";
  const ask: Ask | null =
    fromWeb && administersSite(me, server.customer_id, server.site_id)
      ? {
          title: t(on ? "server.switch.offTitle" : "server.switch.onTitle", { server: server.hostname }),
          consequence: t(on ? "server.switch.offConsequence" : "server.switch.onConsequence"),
          confirmLabel: t(on ? "server.switch.offConfirm" : "server.switch.onConfirm"),
          confirmVariant: on ? "danger" : "k",
          send: () => api.switchAiCommands(server.id, !on).then(onChanged),
        }
      : null;
  const how = !on && !fromWeb && (
    <>
      {t("server.ai.onlyOnServer")}{" "}
      <ButtonLink size="small" href={scopedHref(serverHref(server.id, "commands"), scope)}>
        {t("server.ai.how")}
      </ButtonLink>
    </>
  );
  return (
    <SwitchCell
      label={label}
      value={who ? t(on ? "server.change.turnedOn" : "server.change.turnedOff", { who }) : t(on ? "server.ai.on" : "server.ai.off")}
      note={sentences(change && changeNote(change, change.on, server, now), server.status === "offline" && t("server.ai.lastContact"), how)}
      on={on}
      busy={!!change && isActive(change)}
      ask={ask}
    />
  );
}

/**
 * "Turning off… asked by alice, today 14:02.", or why the last request from the web interface
 * did not apply (ADR-0098, ADR-0188). Once done, the value names who asked instead.
 */
function changeNote(change: SoftwareOffChange, on: boolean, server: ServerDetail, now: Date): string | null {
  const who = change.requested_by ?? t("server.change.removedUser");
  const at = moment(change.issued_at, now);
  if (isActive(change)) {
    const later = server.status === "offline" ? ` ${t("server.change.whenBack")}` : "";
    return t(on ? "server.change.turningOn" : "server.change.turningOff", { who, at }) + later;
  }
  if (change.state === "failed") {
    const error = change.error ?? t("server.change.unknownError");
    return t(on ? "server.change.failedOn" : "server.change.failedOff", { who, at, error });
  }
  if (change.state === "expired") return t(on ? "server.change.expiredOn" : "server.change.expiredOff", { who, at });
  return null;
}

/** What a switch asks before anything is sent. */
interface Ask {
  title: string;
  consequence: string;
  confirmLabel: string;
  confirmVariant: "danger" | "k";
  send: () => Promise<void>;
}

/**
 * A cell whose switch asks first: flipping it opens the confirmation under the value, and Cancel,
 * or flipping it back, puts it back. No switch without `ask`; a disabled one while a change is under way.
 */
function SwitchCell({ label, value, note, on, busy, ask }: { label: string; value: string; note: ReactNode; on: boolean; busy: boolean; ask: Ask | null }) {
  const [asking, setAsking] = useState(false);
  const switchRef = useRef<HTMLButtonElement>(null);
  const control = ask && (
    <Switch ref={switchRef} aria-label={label} checked={asking ? !on : on} disabled={busy} onChange={() => setAsking(!asking)} />
  );
  const below = ask && asking && (
    <InlineConfirm
      trigger={label}
      title={ask.title}
      consequence={ask.consequence}
      confirmLabel={ask.confirmLabel}
      confirmVariant={ask.confirmVariant}
      pendingLabel={t("server.switch.sending")}
      onConfirm={ask.send}
      describeError={(e) => t("server.switch.failed", { error: describeError(e) })}
      onClose={() => {
        setAsking(false);
        switchRef.current?.focus();
      }}
    />
  );
  return <DetailCell label={label} value={value} note={note} control={control} below={below} />;
}

/** The line that turns software installs on, run on the server itself (ADR-0188). */
const softwareOnLine = (osFamily: string) =>
  osFamily === "windows" ? "monitorflow-agent.exe software on" : "sudo monitorflow-agent software on";

/**
 * Whether the central server may install software here (ADR-0188), with a switch that turns them
 * off for administrators of the site. Turning them on again is the server's administrator's alone.
 */
function SoftwareFact({ server, now, onChanged }: { server: ServerDetail; now: Date; onChanged: () => void }) {
  const me = useMe();
  const kinds = server.command_kinds ?? {};
  const state = acceptance(kinds.software);
  const label = t("server.fact.software");
  // Only once the agent says: an older one updates by itself first.
  if (state === "unknown") return null;
  if (state === "unsupported") {
    const note = server.os_family === "windows" ? t("server.software.notYet") : t("server.software.oldSudo");
    return <DetailCell label={label} value={t("server.software.notAvailable")} note={note} />;
  }
  const on = state === "accepted";
  const change = server.software_off_change ?? null;
  const who = change?.state === "succeeded" && !on ? change.requested_by : null;
  const ask: Ask | null =
    on && kinds.software_off === "accepted" && administersSite(me, server.customer_id, server.site_id)
      ? {
          title: t("server.software.offTitle", { server: server.hostname }),
          consequence: t("server.software.offConsequence"),
          confirmLabel: t("server.software.offConfirm"),
          confirmVariant: "danger",
          send: () => api.turnSoftwareOff(server.id).then(onChanged),
        }
      : null;
  const onServer = !on && (
    <>
      {t("server.software.onlyOnServer")} <code>{softwareOnLine(server.os_family)}</code>
    </>
  );
  return (
    <SwitchCell
      label={label}
      value={on ? t("server.software.allowed") : who ? t("server.change.turnedOff", { who }) : t("server.software.off")}
      note={sentences(change && changeNote(change, false, server, now), onServer)}
      on={on}
      busy={!!change && isActive(change)}
      ask={ask}
    />
  );
}

/** Whether the server opens an incident when it stops reporting (ADR-0072), switched at once by operators of its site. */
function OfflineAlertFact({ server, onChanged }: { server: ServerDetail; onChanged: () => void }) {
  const { on, busy, error, change, canChange } = useOfflineAlerts("servers", server, onChanged);
  const label = t("server.fact.offlineAlert");
  if (server.site_offline_alerts === false) {
    return <DetailCell label={label} value={t("server.offline.alertOff")} note={<WholeSiteOff />} />;
  }
  return (
    <DetailCell
      label={label}
      value={on ? t("server.offline.after", { duration: formatSeconds(OFFLINE_AFTER_S) }) : t("server.offline.alertOff")}
      control={canChange && <Switch aria-label={label} checked={on} disabled={busy} onChange={() => void change()} />}
      below={error && <span role="alert">{error}</span>}
    />
  );
}

/** "aujourd’hui 19:21", "hier 23:10", "20 oct. 08:00", or "30 déc. 2025" in another year. */
const moment = (iso: string, now: Date) =>
  new Date(iso).getFullYear() === now.getFullYear() ? formatDay(new Date(iso), now) : formatDate(new Date(iso));

/** "23 déc.", or "23 déc. 2027" in another year. */
const day = (iso: string, now: Date) =>
  new Date(iso).getFullYear() === now.getFullYear() ? formatShortDate(new Date(iso)) : formatDate(new Date(iso));

/**
 * The Details panel: when the server was added, connected and certified; AI commands, software
 * installs and offline alerts with their switches; the facts that apply only sometimes; and,
 * across the panel, why rollback is limited, or the Proxmox mapping for administrators of the customer.
 */
function ServerFacts({
  server,
  latestAgent,
  now,
  onChanged,
}: {
  server: ServerDetail;
  latestAgent: string | null;
  now: Date;
  onChanged: () => void;
}) {
  const { certificate } = server;
  const me = useMe();
  const live = !server.revoked_at;
  const canMap = administersCustomer(me, server.customer_id);
  const rollback = useRollback(server.id, live);
  const limited = rollback.data?.snapshots.available === false;
  const mappable = (useProxmox(server.id, live && canMap).data?.clusters.length ?? 0) > 0;
  // The header says the system, the agent's version, the site and when it was last seen.
  const agentNews = [
    updateAvailable(server.agent_version, latestAgent) && t("server.fact.available", { version: latestAgent ?? "" }),
    server.via_relay && t("server.fact.via", { relay: server.via_relay }),
  ].filter(Boolean);
  return (
    <div className={styles.details}>
      <dl className={styles.detailsGrid}>
        <DetailCell label={t("server.fact.added")} value={formatDate(new Date(server.created_at))} />
        <DetailCell
          label={server.connected_at ? t("server.fact.connectedSince") : t("server.fact.connected")}
          value={server.connected_at ? moment(server.connected_at, now) : t("server.fact.notNow")}
        />
        <DetailCell
          label={t("server.fact.certificate")}
          value={certificate ? <CertificateFact certificate={certificate} now={now} /> : t("server.fact.noCertificate")}
        />
        {live && <AiCommandsFact server={server} now={now} onChanged={onChanged} />}
        {live && <SoftwareFact server={server} now={now} onChanged={onChanged} />}
        {live && <OfflineAlertFact server={server} onChanged={onChanged} />}
        {multiCustomer(me) && <DetailCell label={t("server.fact.customer")} value={server.customer_name} />}
        {agentNews.length > 0 && <DetailCell label={t("server.fact.agent")} value={agentNews.join(" · ")} />}
        {server.package_updates === false && <DetailCell label={t("server.fact.packageUpdates")} value={t("server.fact.noPackageUpdates")} />}
        {/* Usually the host name, then said already. */}
        {server.peer_id !== server.hostname && <DetailCell label={t("server.fact.certificateId")} value={server.peer_id} mono />}
        {live && (limited || mappable) && (
          <DetailCell
            wide
            label={limited ? t("serverUpdate.rollback.limited") : t("server.fact.rollback")}
            value={mappable ? <RollbackFact server={server} canMap /> : rollbackLimitedText(rollback.data!)}
          />
        )}
      </dl>
    </div>
  );
}

/** The sentences of a note that apply, one after the other. */
function sentences(...parts: ReactNode[]): ReactNode {
  const shown = parts.filter(Boolean);
  return shown.length === 0 ? null : shown.map((part, i) => <Fragment key={i}>{i > 0 && " "}{part}</Fragment>);
}

/**
 * One cell of the Details panel: a small grey label over the value and its muted note, a switch at
 * the right of that line, and under it, across the cell, what the switch opens.
 */
function DetailCell(props: { label: string; value: ReactNode; note?: ReactNode; control?: ReactNode; below?: ReactNode; wide?: boolean; mono?: boolean }) {
  const { label, value, note, control, below, wide, mono } = props;
  return (
    <div className={cx(styles.cell, wide && styles.wide)}>
      <dt>{label}</dt>
      <dd>
        <div className={cx(styles.cellText, mono && styles.mono)}>
          {note ? (
            <>
              <span>{value}</span> <span className={styles.muted}>{note}</span>
            </>
          ) : (
            value
          )}
        </div>
        {control}
        {below && <div className={styles.cellBelow}>{below}</div>}
      </dd>
    </div>
  );
}

function CertificateFact({ certificate, now }: { certificate: NonNullable<ServerDetail["certificate"]>; now: Date }) {
  const date = day(certificate.not_after, now);
  if (certificate.revoked) {
    return (
      <>
        <StatusLabel kind="certificate" value="revoked" />{" "}
        {certificate.revoked_at && moment(certificate.revoked_at, now)}
        {certificate.revocation_reason && ` (${certificate.revocation_reason.replaceAll("_", " ")})`}
      </>
    );
  }
  const problem = certificateProblem(certificate.not_after, now);
  if (!problem) return <>{t("server.fact.certificateValid", { date })}</>;
  return (
    <>
      <Label tone={certificateState(certificate.not_after, now) === "failed" ? "bad" : "warn"}>{problem}</Label> {date}
    </>
  );
}
