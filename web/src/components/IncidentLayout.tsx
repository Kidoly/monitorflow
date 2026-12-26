"use client";

import Link from "next/link";
import { type ReactNode, useState } from "react";

import { rich, t } from "@/i18n";
import {
  ApiError,
  type IncidentDetail,
  type IncidentEvent,
  type RemediationIncident,
  type RemediationIncidentDetail,
  type RemediationRunStatus,
  type Incident,
  type ThresholdSnapshot,
  api,
  describeError,
  isAbortError,
} from "@/lib/api";
import { formatSeconds } from "@/lib/format";
import { followUpLine, listNames, minutesText } from "@/lib/followUp";
import { OFFLINE_AFTER_S, OFFLINE_CHECK_S, breaches, isOffline, isValueThreshold, resolveLevel, ruleInForce, thresholdsChanged } from "@/lib/incidents";
import { modifiesSite, useMe, useMultiSite } from "@/lib/me";
import { conversation } from "@/lib/remediation";
import { incidentHref, incidentLogsHref, incidentPeerHref, incidentsHref } from "@/lib/routes";
import { scopedHref, useScope } from "@/lib/scope";
import { formatSensorValue, isState, stateWords } from "@/lib/sensors";
import { describeRule, incidentValue, linesInMetricUnit } from "@/lib/rules";
import { shapeOf } from "@/lib/alerts";
import { SEVERITY_LABELS } from "@/lib/thresholds";
import { ButtonLink } from "@/components/ui/Button";
import { Card } from "@/components/ui/Card";
import { FactsBox } from "@/components/ui/FactsBox";
import { InlineConfirm } from "@/components/ui/InlineConfirm";
import { Banner } from "@/components/ui/PageState";
import { RowMenu, type RowMenuItem } from "@/components/ui/RowMenu";
import { Label, StatusLabel } from "@/components/ui/StatusLabel";
import { type StatTile, StatTiles } from "@/components/ui/StatTiles";
import type { Band, Marker, Threshold } from "@/components/ui/TimeChart";
import { cx } from "@/components/ui/cx";
import { durationParts, formatClock, formatDay, formatDuration, formatExact, formatShortDate, formatSince } from "@/components/ui/time";
import type { Tone } from "@/components/ui/tone";

import { AcknowledgeButton } from "./AcknowledgeButton";
import { IncidentDependencies } from "./Dependencies";
import styles from "./DetailPages.module.css";
import own from "./IncidentPage.module.css";
import { RemediationPanel, showsRemediation } from "./RemediationPanel";

/** An attempt; the latest comes with its events, for the conversation, when they are readable. */
export type Attempt = RemediationIncident | RemediationIncidentDetail;

/** How often a page refreshes while the AI has a person's message to answer. */
export const CHAT_REFRESH_MS = 3_000;

/**
 * What the AI remediation loop did about an incident, one remediation per
 * attempt, newest first (empty when nothing, or not readable), and whether the
 * user may run AI again on it (ADR-0165; null when not readable).
 */
export async function loadAttempts(id: string, signal: AbortSignal): Promise<{ attempts: Attempt[]; run: RemediationRunStatus | null }> {
  const optional = (e: unknown) => {
    if (isAbortError(e)) throw e;
    return null;
  };
  const [attempts, run] = await Promise.all([
    api.remediationIncidents(id, signal).then(
      async ({ incidents: [latest, ...earlier] }) =>
        latest ? [(await api.remediationIncident(latest.id, signal).catch(optional)) ?? latest, ...earlier] : [],
      (e: unknown) => optional(e) ?? [],
    ),
    api.remediationRunStatus(id, signal).catch(optional),
  ]);
  return { attempts, run };
}

/** Whether the AI has yet to answer a person's message in the latest attempt. */
export function awaitsAnswer(attempt: Attempt | undefined): boolean {
  if (!attempt || !("events" in attempt) || (attempt.state !== "open" && attempt.state !== "running")) return false;
  return conversation(attempt.events).at(-1)?.kind === "message";
}

const minutes = (iso: string) => formatClock(new Date(iso)).slice(0, 5);
const sameDay = (a: Date, b: Date) => a.toDateString() === b.toDateString();

/**
 * What a chart of the incident's metric draws of it: the rule in force that
 * judges it, where it resolves, changed levels, when it opened and resolved
 * (or now, at `end`, while open).
 */
export function incidentMarks(
  incident: IncidentDetail,
  end: number,
  format: (value: number) => string,
): { thresholds: Threshold[]; note?: string; below: string | null; markers: Marker[]; band: Band } {
  // The engine judges the series by the rule in force, whose levels may have changed since it opened.
  const rule = ruleInForce(incident);
  const level = isValueThreshold({ ...incident, threshold: rule }) ? resolveLevel(rule) : null;
  const lines = linesInMetricUnit(rule);
  const opened = Date.parse(incident.opened_at) / 1000;
  const resolved = incident.resolved_at ? Date.parse(incident.resolved_at) / 1000 : null;
  return {
    thresholds: lines ? snapshotLines(rule) : [],
    note: level && !isState(incident.metric) && rule.hysteresis > 0 ? t(`incidents.chart.resolvesAt.${rule.comparison}`, { limit: format(level.limit) }) : undefined,
    below: lines ? changedText(incident.threshold, rule, format) : null,
    markers: [
      { t: opened, label: t("incidents.chart.opened", { time: minutes(incident.opened_at) }), kind: "opened" },
      resolved !== null
        ? { t: resolved, label: t("incidents.chart.resolved", { time: minutes(incident.resolved_at!) }), kind: "resolved" }
        : { t: end, label: nowLabel(incident, format), kind: "now" },
    ],
    band: { start: opened, end: resolved ?? undefined, severity: incident.severity },
  };
}

/** "Now · 82%": the last value, or "Now" when the rule judged another number than the chart's (ADR-0153). */
const nowLabel = (incident: IncidentDetail, format: (value: number) => string) =>
  (incident.kind ?? incident.threshold.kind ?? "value") === "value"
    ? t("incidents.chart.now", { value: format(incident.last_value) })
    : t("incidents.chart.nowOnly");

/**
 * An incident as one page shows it, on its sensor's page or alone for an
 * offline one: the header and its actions, then the incident beside the chat
 * with the AI, then `after`, the whole width.
 */
export function IncidentLayout({
  incident,
  attempts,
  run,
  title,
  back,
  actions,
  now,
  refreshLine,
  stale,
  chart,
  after,
  refresh,
  onMessage,
}: {
  incident: IncidentDetail;
  attempts: Attempt[];
  run: RemediationRunStatus | null;
  /** "Disk used on web-01", "web-01 is offline". */
  title: ReactNode;
  /** Above the title: the way back to the incidents, when no breadcrumb is. */
  back?: ReactNode;
  /** More buttons, before Acknowledge. */
  actions?: ReactNode;
  now: Date;
  /** The grey "Updated 3 min ago" of an open incident. */
  refreshLine: ReactNode;
  /** The banner of a refresh that failed. */
  stale: ReactNode;
  /** The incident's charts, none for an offline one. */
  chart: ReactNode;
  after?: ReactNode;
  refresh: () => void;
  /** After a person wrote to the AI. */
  onMessage: () => void;
}) {
  // Resolving by hand, chosen from the menu: its confirmation, then what the server said.
  const [resolving, setResolving] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [runError, setRunError] = useState<string | null>(null);
  const open = incident.state === "open";
  const offline = isOffline(incident);
  const format = (v: number) => formatSensorValue(incident.metric, v);
  // Richer rules judge another number than the chart's (ADR-0153).
  const judged = (v: number) => incidentValue(incident, v);
  const opened = Date.parse(incident.opened_at) / 1000;
  const resolved = incident.resolved_at ? Date.parse(incident.resolved_at) / 1000 : null;
  const rule = ruleInForce(incident);
  const plain = isValueThreshold({ ...incident, threshold: rule });
  const level = plain ? resolveLevel(rule) : null;
  const ai = showsRemediation(attempts, open ? run : null);
  // Before the AI has done anything there is no panel, as in the mock-up: it starts from the menu.
  const startAi =
    open && !ai && run?.can_run
      ? () => {
          setRunError(null);
          api.runRemediation(incident.id).then(refresh, (e: unknown) => setRunError(describeError(e)));
        }
      : undefined;

  return (
    <>
      <IncidentHeader
        incident={incident}
        title={title}
        back={back}
        actions={actions}
        now={now}
        refresh={open ? refreshLine : null}
        onAcknowledged={refresh}
        onResolve={() => {
          setNotice(null);
          setResolving(true);
        }}
        onRunAi={startAi}
      />
      {resolving && open && (
        <InlineConfirm
          trigger={t("incidents.resolve.button")}
          title={t("incidents.resolve.title")}
          consequence={resolveConsequence(incident)}
          confirmLabel={t("incidents.resolve.button")}
          pendingLabel={t("incidents.resolve.busy")}
          confirmVariant="k"
          describeError={describeError}
          onClose={() => setResolving(false)}
          onConfirm={async () => {
            try {
              await api.resolveIncident(incident.id);
            } catch (e) {
              if (!(e instanceof ApiError && e.code === "already_resolved")) throw e;
              setNotice(t("incidents.resolve.already"));
            }
            refresh();
          }}
        />
      )}
      {notice && (
        <Banner tone="plain" role="status">
          {notice}
        </Banner>
      )}
      {runError && <Banner tone="bad">{runError}</Banner>}
      {stale}
      <div className={own.body}>
        <div className={cx(own.columns, ai && own.withAi)} data-columns={ai ? 2 : 1}>
          <div className={own.main}>
            {/* What it speaks for and what is behind it; who speaks for it is in the header. */}
            <IncidentDependencies incident={{ ...incident, hidden_by: null }} />
            {open && level && <StillPast incident={incident} rule={rule} limit={level.limit} format={format} />}
            <div className={own.tiles}>
              <StatTiles
                compact
                maxWidth="none"
                label={t("incidents.tile.summary")}
                tiles={[
                  ...(offline
                    ? []
                    : [
                        { label: t("incidents.tile.last"), value: judged(incident.last_value) },
                        { label: t("incidents.tile.peak"), value: judged(incident.peak_value) },
                        ...(incident.expected_at
                          ? [{ label: t("rules.incident.tileExpected"), value: formatExact(new Date(incident.expected_at)).slice(0, 16) }]
                          : []),
                      ]),
                  openedTile(new Date(incident.opened_at), now),
                  durationTile(open, (resolved ?? now.getTime() / 1000) - opened),
                ]}
              />
            </div>
            {chart}
            {/* A value threshold is said by the chart's legend; the others only here. */}
            {offline ? <OfflineRule incident={incident} /> : !plain && <FactsBox title={t("incidents.threshold.title")} facts={richFacts(incident)} />}
            {/* An offline incident's value says nothing. */}
            <Timeline events={incident.events} format={offline ? null : format} />
          </div>
          {ai && (
            <div className={own.side}>
              {/* The chat with the AI, when it ran on this alert or can run now (ADR-0175, ADR-0223). */}
              <RemediationPanel incident={incident} attempts={attempts} run={open ? run : null} onChange={refresh} onMessage={onMessage} />
            </div>
          )}
        </div>
      </div>
      {after}
    </>
  );
}

/** When an offline incident opens and resolves, and where to stop it. */
function OfflineRule({ incident }: { incident: IncidentDetail }) {
  const scope = useScope();
  const host = (
    <Link href={scopedHref(incidentPeerHref(incident), scope)} className={own.underline}>
      {incident.hostname}
    </Link>
  );
  return (
    <FactsBox
      title={t("incidents.rule.title")}
      facts={[
        { label: t("incidents.rule.opens"), value: t("incidents.rule.opensValue", { duration: formatSeconds(OFFLINE_AFTER_S) }) },
        { label: t("incidents.rule.resolvesWhen"), value: t("incidents.rule.resolvesValue") },
        { label: t("incidents.rule.turnOff"), value: rich("incidents.rule.turnOffValue", { host }) },
      ]}
    />
  );
}

/** "Opened" with its day, "4 Nov" or "Today", and the time under it. */
function openedTile(at: Date, now: Date): StatTile {
  return {
    label: t("incidents.tile.opened"),
    value: (
      <time dateTime={at.toISOString()} className={own.fit}>
        {sameDay(at, now) ? t("incidents.tile.today") : formatShortDate(at)}
      </time>
    ),
    sub: formatClock(at).slice(0, 5),
  };
}

/** "Duration" in its largest unit, "46 d", and the next one under it, "14 h". */
function durationTile(open: boolean, seconds: number): StatTile {
  const [value, sub] = durationParts(seconds);
  return { label: open ? t("incidents.tile.duration") : t("incidents.tile.lasted"), value, sub };
}

/**
 * The title with its severity, one grey line of who and where, and the
 * page's actions: Acknowledge while nobody did, the logs, and ⋯ for the rest.
 */
function IncidentHeader({
  incident,
  title,
  back,
  actions,
  now,
  refresh,
  onAcknowledged,
  onResolve,
  onRunAi,
}: {
  incident: IncidentDetail;
  title: ReactNode;
  back?: ReactNode;
  actions?: ReactNode;
  now: Date;
  /** The grey "Updated 3 min ago" of an open incident. */
  refresh: ReactNode;
  onAcknowledged: () => void;
  /** Opens the confirmation of resolving it by hand. */
  onResolve: () => void;
  /** When AI may start on an incident it has not worked on yet. */
  onRunAi?: () => void;
}) {
  const scope = useScope();
  const severalSites = useMultiSite();
  const me = useMe();
  const open = incident.state === "open";
  // Whoever may acknowledge it, even once someone did.
  const mayResolve = open && (incident.can_acknowledge || modifiesSite(me, incident.customer_id ?? "", incident.site_id));
  const followUp = followUpLine(incident, incident.follow_up, (iso) => formatDay(new Date(iso), now));
  const acknowledged = incident.acknowledged_at ? new Date(incident.acknowledged_at) : null;
  const name = incident.acknowledged_by ?? t("incidents.someone");
  const facts = [
    !open && t("incidents.was", { severity: SEVERITY_LABELS[incident.severity] }),
    severalSites && t("incidents.line.site", { site: incident.site_name }),
    acknowledged &&
      (sameDay(acknowledged, now)
        ? t("incidents.line.acknowledgedAt", { name, time: formatClock(acknowledged).slice(0, 5) })
        : t("incidents.line.acknowledgedOn", { name, day: formatShortDate(acknowledged) })),
    open && incident.silenced_until
      ? t(incident.in_maintenance ? "incidents.line.inMaintenance" : "incidents.line.silenced", {
          when: formatSince(new Date(incident.silenced_until), now),
        })
      : !open && incident.silenced && t("incidents.line.wasSilenced"),
    // Who is told next if nobody acknowledges; else what acknowledging says.
    followUp ?? (incident.can_acknowledge && t("incidents.ack.says")),
  ].filter((fact): fact is string => typeof fact === "string");

  // What the page used to show at length: the notification that sent it with
  // others (ADR-0080), the incident that speaks for it (ADR-0152).
  const group = incident.notification_groups?.at(-1);
  const menu: RowMenuItem[] = [
    // The count is of the incidents the user sees: the others may all be out of sight.
    ...(group && group.incidents > 1
      ? [{ label: t("incidents.menu.sentTogether", { count: group.incidents }), href: scopedHref(incidentsHref({ groupId: group.id }), scope) }]
      : []),
    ...(incident.hidden_by ? [{ label: t("dependencies.incident.hiddenByLink"), href: incidentHref(incident.hidden_by) }] : []),
    ...(mayResolve ? [{ label: t("incidents.resolve.button"), onSelect: onResolve }] : []),
    ...(onRunAi ? [{ label: t("incidents.ai.run"), onSelect: onRunAi }] : []),
  ];

  async function acknowledge(note: string) {
    await api.acknowledgeIncidents([incident.id], note);
    onAcknowledged();
  }

  return (
    <div className={own.head}>
      <div className={own.headText}>
        {back}
        <div className={own.titleRow}>
          <h1 className={own.title}>{title}</h1>
          <StatusLabel kind="severity" value={open ? incident.severity : "resolved"} />
          {refresh && (
            <span className={styles.muted} aria-live="polite">
              {refresh}
            </span>
          )}
        </div>
        {facts.length > 0 && (
          <p className={own.line}>
            {facts.map((fact, i) => (
              <span key={fact}>
                {i > 0 && (
                  <span className={own.dot} aria-hidden="true">
                    {" · "}
                  </span>
                )}
                {fact}
              </span>
            ))}
          </p>
        )}
        {incident.hidden_by && <p className={own.note}>{t("dependencies.incident.hiddenBy")}</p>}
      </div>
      <div className={own.headActions}>
        {actions}
        {incident.can_acknowledge && <AcknowledgeButton variant="k" onAcknowledge={acknowledge} describeError={describeError} />}
        {incident.server_id && (
          <ButtonLink href={scopedHref(incidentLogsHref(incident.server_id, incident.opened_at, incident.resolved_at), scope)}>
            {t("incidents.logs")}
          </ButtonLink>
        )}
        {menu.length > 0 && <RowMenu label={t("incidents.more")} items={menu} />}
      </div>
    </div>
  );
}

/**
 * On an open incident of a value threshold whose latest value still breaches
 * the level of its severity under the rule in force, one plain line: "Still at
 * Warning · 82.4% · above the 80% threshold · resolves at 78% or less"; for a
 * state, a sentence: "Still at Critical: the state is “closed”. …".
 */
function StillPast({
  incident,
  rule,
  limit,
  format,
}: {
  incident: IncidentDetail;
  rule: ThresholdSnapshot;
  /** Where it resolves, past the lowest level by the recovery margin. */
  limit: number;
  format: (value: number) => string;
}) {
  const level = rule[incident.severity];
  if (level === null || !breaches(rule.comparison, level, incident.last_value)) return null;
  const still = t(incident.severity === "critical" ? "incidents.still.critical" : "incidents.still.warning");
  const words = stateWords(incident.metric);
  if (words) {
    const bad = incident.last_value === 1 ? 1 : 0;
    return <p className={own.still}>{t("incidents.still.state", { still, now: words[bad], good: words[bad ? 0 : 1] })}</p>;
  }
  const above = rule.comparison === ">" || rule.comparison === ">=";
  return (
    <p className={own.still}>
      {[
        still,
        format(incident.last_value),
        t(above ? "incidents.still.above" : "incidents.still.below", { level: format(level) }),
        t(`incidents.still.resolves.${rule.comparison}`, { limit: format(limit) }),
      ].join(" · ")}
    </p>
  );
}

/**
 * What resolving by hand leads to, said before anyone confirms: a new incident
 * soon while the value is still past the rule in force (its lowest level), or
 * while the server is still silent. Null when nothing follows.
 */
function resolveConsequence(incident: IncidentDetail): string | null {
  if (isOffline(incident)) return t("incidents.resolve.offline", { after: formatDuration(OFFLINE_CHECK_S) });
  // Without a rule judging it any more, nothing opens again.
  if (incident.threshold_now === null) return null;
  const rule = ruleInForce(incident);
  const level = isValueThreshold({ ...incident, threshold: rule }) ? resolveLevel(rule) : null;
  if (!level || !breaches(rule.comparison, level.starts, incident.last_value)) return null;
  return rule.duration_s > 0
    ? t("incidents.resolve.reopens", { after: formatDuration(rule.duration_s) })
    : t("incidents.resolve.reopensNow");
}

/**
 * "Thresholds changed since it opened (85% and 95% then)", with the levels it
 * opened under that exist, when the comparison or a level changed since.
 */
function changedText(opened: ThresholdSnapshot, now: ThresholdSnapshot, format: (value: number) => string): string | null {
  if (!thresholdsChanged(opened, now)) return null;
  const [warning, critical] = [opened.warning, opened.critical].map((v) => (v === null ? null : format(v)));
  const levels = warning && critical ? t("incidents.chart.levels", { warning, critical }) : (warning ?? critical);
  return levels ? t("incidents.chart.changed", { levels }) : null;
}

/** Warning and critical lines of a rule: on an incident's chart, the one in force. */
export function snapshotLines(threshold: ThresholdSnapshot): Threshold[] {
  return (["warning", "critical"] as const).flatMap((severity) => {
    const value = threshold[severity];
    return value === null ? [] : [{ severity, value, label: SEVERITY_LABELS[severity] }];
  });
}

/** The rule of an incident a richer rule opened (ADR-0153), in its own words. */
function richFacts(incident: Incident) {
  const { threshold } = incident;
  const rule = { ...threshold, origin: "default" as const, threshold_id: null, enabled: true, kind: incident.kind ?? threshold.kind };
  const facts = [
    { label: t("rules.incident.alertsOn"), value: describeRule(shapeOf([], incident.metric, incident.instance || null), rule) },
  ];
  if (incident.expected_at) {
    facts.push({ label: t("rules.incident.tileExpected"), value: t("rules.incident.expected", { when: formatExact(new Date(incident.expected_at)).slice(0, 16) }) });
  }
  return facts;
}

const EVENT_TONES: Record<IncidentEvent["kind"], (e: IncidentEvent) => Tone> = {
  opened: (e) => (e.severity === "critical" ? "bad" : "warn"),
  escalated: (e) => (e.severity === "critical" ? "bad" : "warn"),
  deescalated: (e) => (e.severity === "critical" ? "bad" : "warn"),
  resolved: () => "neutral",
  silenced: () => "neutral",
  silence_ended: () => "neutral",
  acknowledged: () => "info",
  followed_up: () => "warn",
};

/** Who resolved it by hand, from `{"reason": "manual", "by": "alice"}`. */
function resolvedBy(event: IncidentEvent): string | null {
  return event.kind === "resolved" && event.details.reason === "manual" && typeof event.details.by === "string" ? event.details.by : null;
}

/** "Opened as Warning", "Escalated to Critical", "Resolved by alice". */
function eventWords(event: IncidentEvent): string {
  const severity = event.severity ? SEVERITY_LABELS[event.severity] : "";
  switch (event.kind) {
    case "opened":
      return t("incidents.event.opened", { severity });
    case "escalated":
      return t("incidents.event.escalated", { severity });
    case "deescalated":
      return t("incidents.event.deescalated", { severity });
    case "resolved": {
      const by = resolvedBy(event);
      return by ? t("incidents.event.resolvedBy", { name: by }) : t("incidents.event.resolved");
    }
    case "silenced":
      return t("incidents.event.silenced");
    case "silence_ended":
      return event.details.notified ? t("incidents.event.silenceSent") : t("incidents.event.silenceQuiet");
    case "acknowledged":
      return typeof event.details.username === "string"
        ? t("incidents.event.acknowledgedBy", { name: event.details.username })
        : t("incidents.event.acknowledged");
    case "followed_up": {
      const names = Array.isArray(event.details.told) ? event.details.told.filter((n) => typeof n === "string") : [];
      const told = names.length ? t("incidents.event.told", { names: listNames(names) }) : t("incidents.event.nobody");
      return typeof event.details.minutes === "number"
        ? t("incidents.event.notAcknowledgedAfter", { minutes: minutesText(event.details.minutes), told })
        : t("incidents.event.notAcknowledged", { told });
    }
  }
}

/** Grey words after the event's label: the note of an acknowledgement, why it resolved. */
function eventMore(event: IncidentEvent): string | null {
  if (event.kind === "acknowledged") return typeof event.details.note === "string" && event.details.note ? event.details.note : null;
  if (resolvedBy(event)) return null;
  if (event.details.reason === "no_longer_watched") return t("wazuh.incident.noLongerWatched");
  return typeof event.details.reason === "string" ? event.details.reason.replaceAll("_", " ") : null;
}

/** The events in the API's order, which is the order the engine made them: when, what, the value. */
function Timeline({ events, format }: { events: IncidentEvent[]; format: ((v: number) => string) | null }) {
  return (
    <Card title={t("incidents.timeline")} className={own.timelineCard}>
      {events.length === 0 ? (
        <p className={styles.muted}>{t("incidents.timeline.empty")}</p>
      ) : (
        <table className={own.timeline}>
          <thead className="visually-hidden">
            <tr>
              <th scope="col">{t("incidents.timeline.time")}</th>
              <th scope="col">{t("incidents.timeline.event")}</th>
              <th scope="col">{t("incidents.timeline.value")}</th>
            </tr>
          </thead>
          <tbody>
            {events.map((e) => {
              const at = new Date(e.occurred_at);
              const more = eventMore(e);
              return (
                <tr key={e.id}>
                  <td className={own.when}>
                    <time dateTime={e.occurred_at} title={formatExact(at)}>
                      {`${formatShortDate(at)} ${formatClock(at).slice(0, 5)}`}
                    </time>
                  </td>
                  <td>
                    <Label tone={EVENT_TONES[e.kind](e)}>{eventWords(e)}</Label>
                    {more && <span className={styles.muted}> · {more}</span>}
                  </td>
                  <td className={own.value}>{e.value === null || !format ? null : format(e.value)}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </Card>
  );
}
