"use client";

import Link from "next/link";
import { useCallback, useEffect, useId, useState } from "react";

import {
  type AiSettings,
  type ApprovalDecision,
  ApiError,
  type PendingApproval,
  type RiskTier,
  api,
  describeError,
  isUnauthorized,
} from "@/lib/api";
import { t } from "@/i18n";
import { acceptance, aiCommands } from "@/lib/commandKinds";
import { rollbackText, ruleReason, tierDot, tierName, tierTag, timeLeft } from "@/lib/remediation";
import { administersEverything, useMe, useMultiCustomer } from "@/lib/me";
import { AI_COMMANDS_HREF, AI_SETTINGS_PATH, AUDIT_PATH, auditHref, incidentHref, incidentsHref, serverHref } from "@/lib/routes";
import { type Scope, scopedHref, useScope } from "@/lib/scope";
import { seriesTitle } from "@/lib/sensors";
import { usePolledData } from "@/lib/usePolledData";
import { useUrlParams } from "@/lib/urlState";
import { Button, ButtonLink } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { NoMatches } from "@/components/ui/FilterBar";
import { Markdown } from "@/components/ui/Markdown";
import { Page } from "@/components/ui/Page";
import { Banner, ErrorState, LoadingBlock, PageHeader, RefreshLine, StaleBanner } from "@/components/ui/PageState";
import { SegmentedControl } from "@/components/ui/SegmentedControl";
import { formatAgo, formatExact } from "@/components/ui/time";

import styles from "./Remediation.module.css";
import { Card, Checklist, type ChecklistItem, Dot, Tag } from "./RemediationUi";
import { ScriptApprovals } from "./ScriptApprovals";

/** A clock that moves every second, for deadlines counting down between refreshes. */
function useNow(): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = setInterval(() => setNow(new Date()), 1000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

const TIERS: RiskTier[] = ["high_impact", "low_impact"];

const loadScriptRuns = (signal: AbortSignal) => api.scriptRuns({ state: "awaiting_approval" }, signal);

/**
 * The approval queue (ADR-0045): commands the risk rules parked for a
 * person, one card each, then script runs waiting for a decision
 * (ADR-0189). Empty, it says what has to be true for one to arrive.
 */
export function ApprovalQueue() {
  const scope = useScope();
  const [params, setParams] = useUrlParams();
  const tier = TIERS.find((t) => t === params.get("tier")) ?? null;
  const now = useNow();
  const [notice, setNotice] = useState<Notice | null>(null);

  const fetcher = useCallback((signal: AbortSignal) => api.approvals(signal), []);
  const { data, error, stale, failures, updatedAt, refresh } = usePolledData(fetcher);
  const aiFetcher = useCallback((signal: AbortSignal) => api.aiSettings(signal), []);
  const ai = usePolledData(aiFetcher);
  // Hidden while there is none, or when they cannot be read.
  const scripts = usePolledData(loadScriptRuns);

  const inScope = (p: PendingApproval) =>
    (!scope.customerId || p.customer_id === scope.customerId) && (!scope.siteId || p.site_id === scope.siteId);
  const shown = (data?.approvals ?? []).filter((p) => inScope(p) && (!tier || p.tier === tier));
  const runs = (scripts.data?.runs ?? []).filter((r) => !tier || r.tier === tier);
  const count = shown.length + runs.length;

  function done(next: Notice) {
    setNotice(next);
    refresh();
  }

  return (
    <div className={styles.narrow}>
      <Page>
        <PageHeader
          title={
            <>
              {t("remediation.queue.title")}
              {count > 0 && <span className={styles.count}> {count}</span>}
            </>
          }
          meta={<RefreshLine updatedAt={updatedAt} stale={stale} />}
          actions={
            (count > 0 || tier) && (
              <SegmentedControl
                label={t("remediation.queue.tier")}
                options={[
                  { value: "all", label: t("remediation.queue.all") },
                  { value: "high_impact", label: t("remediation.queue.high") },
                  { value: "low_impact", label: t("remediation.queue.low") },
                ]}
                value={tier ?? "all"}
                onChange={(value) => setParams({ tier: value === "all" ? null : value })}
              />
            )
          }
          sub={<p className={styles.intro}>{count > 0 ? t("remediation.queue.someIntro") : t("remediation.queue.noneIntro")}</p>}
        />
        {ai.data && !ai.data.enabled && count > 0 && <AiOff />}
        {notice && (
          <Banner tone={notice.tone} role="status">
            {notice.text}
          </Banner>
        )}
        {stale && updatedAt && (
          <StaleBanner error={describeError(error)} updatedAt={updatedAt} failures={failures} onRetry={refresh} />
        )}
        {!data && error !== null && !isUnauthorized(error) ? (
          <ErrorState what={t("remediation.queue.what")} error={describeError(error)} onRetry={refresh} />
        ) : !data ? (
          <LoadingBlock label={t("remediation.queue.label")} />
        ) : count === 0 ? (
          tier ? (
            <NoMatches names={["tier"]} title={t("remediation.queue.nothing")}>
              {t("remediation.queue.noneOfTier")}
            </NoMatches>
          ) : (
            <Empty ai={ai.data ?? null} scope={scope} />
          )
        ) : (
          shown.length > 0 && (
            <ul className={styles.cards} aria-label={t("remediation.queue.label")}>
              {shown.map((p) => (
                <li key={p.id}>
                  <ApprovalCard item={p} now={now} onDone={done} />
                </li>
              ))}
            </ul>
          )
        )}
        {data && <ScriptApprovals runs={runs} now={now} onDone={() => scripts.refresh()} />}
      </Page>
    </div>
  );
}

/**
 * Nothing waits: a quiet check mark, then what has to be true for the AI
 * to propose a command, so an empty page is not read as broken.
 */
function Empty({ ai, scope }: { ai: AiSettings | null; scope: Scope }) {
  return (
    <>
      <Card className={styles.nothing}>
        <span className={styles.bigCheck} aria-hidden="true">
          ✓
        </span>
        <strong className={styles.nothingTitle}>{t("remediation.queue.nothing")}</strong>
        <span className={styles.muted}>{t("remediation.queue.nothingText")}</span>
      </Card>
      <Readiness ai={ai} scope={scope} />
      <div className={styles.actions}>
        <ButtonLink href={AUDIT_PATH}>{t("remediation.queue.seeAudit")}</ButtonLink>
        <ButtonLink href={scopedHref(incidentsHref(), scope)}>{t("remediation.queue.openIncidents")}</ButtonLink>
      </div>
    </>
  );
}

const loadServers = (signal: AbortSignal) => api.servers(signal);

/** AI on, servers accepting its commands, high impact held: one line each. */
function Readiness({ ai, scope }: { ai: AiSettings | null; scope: Scope }) {
  const me = useMe();
  const everything = administersEverything(me);
  const servers = usePolledData(loadServers, { intervalMs: 60_000 });
  const fleet = (servers.data?.servers ?? []).filter(
    (s) => s.revoked_at === null && (!scope.customerId || s.customer_id === scope.customerId) && (!scope.siteId || s.site_id === scope.siteId),
  );
  const accepted = fleet.filter((s) => aiCommands(s) === "accepted").length;
  const items: ChecklistItem[] = [];
  if (ai) {
    items.push({
      key: "ai",
      state: ai.enabled ? "done" : "todo",
      label: ai.enabled ? t("remediation.ready.aiOn") : t("remediation.ready.aiOff"),
      action: ai.enabled ? undefined : everything ? (
        <ButtonLink size="small" href={AI_SETTINGS_PATH}>
          {t("remediation.aiOff.turnOn")}
        </ButtonLink>
      ) : (
        <span className={styles.muted}>{t("remediation.aiOff.askAdmin")}</span>
      ),
    });
  }
  if (fleet.length > 0) {
    const all = accepted === fleet.length;
    items.push({
      key: "servers",
      state: all ? "done" : accepted > 0 ? "partial" : "todo",
      label: all
        ? t("remediation.ready.serversAll")
        : t("remediation.ready.servers", { count: accepted, total: fleet.length }),
      action: all ? undefined : everything ? (
        <ButtonLink size="small" href={AI_COMMANDS_HREF}>
          {accepted > 0 ? t("remediation.ready.allowOthers") : t("remediation.ready.allow")}
        </ButtonLink>
      ) : (
        <span className={styles.muted}>{t("remediation.ready.allowHint")}</span>
      ),
    });
  }
  items.push({ key: "high", state: "done", label: t("remediation.ready.high") });
  return (
    <Card title={t("remediation.ready.title")} className={styles.ready}>
      <Checklist items={items} />
    </Card>
  );
}

/** Says that nothing new will arrive here, and who can change that. */
function AiOff() {
  const me = useMe();
  return (
    <Banner tone="warn">
      <strong>{t("remediation.aiOff.title")}</strong> {t("remediation.aiOff.body")}{" "}
      {administersEverything(me) ? (
        <Link href={AI_SETTINGS_PATH}>{t("remediation.aiOff.turnOn")}</Link>
      ) : (
        t("remediation.aiOff.askAdmin")
      )}
    </Banner>
  );
}

/** The outcome of the last decision, shown above the cards once its card is gone. */
interface Notice {
  text: string;
  tone: "ok" | "warn";
}

type Mode = "view" | "edit" | "reject";

/**
 * One waiting command: what it is about, the command, the AI's diagnosis
 * and the decision; its reasoning, rule, rollback and deadline fold under
 * Details.
 */
function ApprovalCard({
  item,
  now,
  onDone,
}: {
  item: PendingApproval;
  now: Date;
  /** After a decision, or a conflict that means the card is out of date. */
  onDone: (notice: Notice) => void;
}) {
  const multiCustomer = useMultiCustomer();
  const [mode, setMode] = useState<Mode>("view");
  const [details, setDetails] = useState(false);
  const [command, setCommand] = useState(item.command);
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const commandId = useId();
  const reasonId = useId();
  const detailsId = useId();
  const left = timeLeft(item.deadline, now);
  const rollbackLimited = item.tier !== "read_only" && !item.snapshots.available;
  const rollback = rollbackText(item.snapshots);
  const scope = useScope();
  const shell = acceptance(item.shell_acceptance);
  const refused = shell === "off" || shell === "unsupported";
  const title = seriesTitle(undefined, item.metric, item.instance);

  async function decide(action: () => Promise<ApprovalDecision>, message: (d: ApprovalDecision) => string) {
    setBusy(true);
    setError(null);
    try {
      const decision = await action();
      onDone({ text: message(decision), tone: "ok" });
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        onDone({ text: t("remediation.detail.notRecorded", { hostname: item.hostname, message: e.message }), tone: "warn" });
      } else {
        setError(describeError(e));
        setBusy(false);
      }
    }
  }

  const approved = (d: ApprovalDecision) =>
    d.edited
      ? t("remediation.detail.approvedEdited", { command: d.command, hostname: item.hostname })
      : t("remediation.detail.approved", { command: d.command, hostname: item.hostname });

  return (
    <article className={styles.card} aria-label={t("remediation.queue.on", { title, hostname: item.hostname })}>
      <div className={styles.cardHead}>
        <Dot tone={tierDot(item.tier)} />
        <strong className={styles.cardTitle}>{title}</strong>
        <span className={styles.muted}>
          ·{" "}
          <Link href={scopedHref(serverHref(item.server_id), scope)} className={styles.quietLink}>
            {item.hostname}
          </Link>{" "}
          ·{" "}
          <time dateTime={item.proposed_at} title={formatExact(new Date(item.proposed_at))}>
            {formatAgo(new Date(item.proposed_at), now)}
          </time>
        </span>
        <span className={styles.spacer} />
        {rollbackLimited && <Tag tone="warn">{t("remediation.detail.rollbackLimited")}</Tag>}
        <Tag tone={tierTag(item.tier)}>{tierName(item.tier)}</Tag>
      </div>

      {mode === "edit" && left ? (
        <form
          className={styles.form}
          onSubmit={(e) => {
            e.preventDefault();
            void decide(() => api.approve(item.id, command), approved);
          }}
        >
          <label htmlFor={commandId}>{t("remediation.detail.editedCommand")}</label>
          <textarea
            id={commandId}
            className={cx(styles.textarea, styles.mono)}
            value={command}
            onChange={(e) => setCommand(e.target.value)}
            disabled={busy}
            spellCheck={false}
          />
          <p className={styles.muted}>{t("remediation.detail.editNote")}</p>
          <div className={styles.actions}>
            <Button type="submit" variant="k" disabled={busy || command.trim() === ""}>
              {busy ? t("remediation.detail.approving") : t("remediation.detail.approveEdited")}
            </Button>
            <Button variant="ghost" onClick={() => setMode("view")} disabled={busy}>
              {t("remediation.detail.cancel")}
            </Button>
          </div>
        </form>
      ) : (
        <code className={styles.code}>{item.command}</code>
      )}

      <div className={styles.ai}>
        <span>{t("remediation.card.ai")}</span>
        <Markdown text={item.diagnosis} variant="ai" className={styles.aiText} />
      </div>

      {details && (
        <dl id={detailsId} className={styles.facts}>
          <dt>{t("remediation.detail.reasoning")}</dt>
          <dd>
            <Markdown text={item.reasoning} variant="ai" className={styles.aiText} />
            <span className={styles.dim}>{t("remediation.detail.untrusted")}</span>
          </dd>
          <dt>{t("remediation.detail.command")}</dt>
          <dd>{item.shell === "powershell" ? t("remediation.detail.powershell") : t("remediation.detail.sh")}</dd>
          <dt>{t("remediation.detail.rule")}</dt>
          <dd>
            {item.rule.id} · {ruleReason(item.rule, item.reason)} <span className={styles.dim}>{t("remediation.detail.byRules")}</span>
          </dd>
          <dt>{t("remediation.detail.rollback")}</dt>
          <dd>
            {rollback.text}
            {rollback.note && <span className={styles.dim}> {rollback.note}</span>}
          </dd>
          <dt>{t("remediation.detail.deadline")}</dt>
          <dd>
            {left
              ? t("remediation.detail.leftAt", { left, at: formatExact(new Date(item.deadline)) })
              : t("remediation.detail.passed")}
          </dd>
          <dt>{t("remediation.card.progress")}</dt>
          <dd>
            {[t("remediation.queue.step", { step: item.commands_run + 1, max: item.max_commands }), item.site_name, multiCustomer && item.customer_name]
              .filter(Boolean)
              .join(" · ")}
          </dd>
          <dt>{t("remediation.detail.history")}</dt>
          <dd>
            <Link href={auditHref({ incident: item.incident_id })}>{t("remediation.detail.incidentAudit")}</Link>
          </dd>
        </dl>
      )}

      {mode === "reject" && left && (
        <form
          className={styles.form}
          onSubmit={(e) => {
            e.preventDefault();
            void decide(
              () => api.reject(item.id, reason.trim()),
              () => t("remediation.detail.rejected", { command: item.command, hostname: item.hostname }),
            );
          }}
        >
          <label htmlFor={reasonId}>{t("remediation.detail.reason")}</label>
          <textarea
            id={reasonId}
            className={styles.textarea}
            value={reason}
            maxLength={1000}
            onChange={(e) => setReason(e.target.value)}
            disabled={busy}
          />
          <p className={styles.muted}>{t("remediation.detail.reasonNote")}</p>
          <div className={styles.actions}>
            <Button type="submit" variant="danger" disabled={busy || reason.trim() === ""}>
              {busy ? t("remediation.detail.rejecting") : t("remediation.detail.reject")}
            </Button>
            <Button variant="ghost" onClick={() => setMode("view")} disabled={busy}>
              {t("remediation.detail.cancel")}
            </Button>
          </div>
        </form>
      )}

      {left && mode === "view" && refused && (
        <p className={styles.muted}>
          {shell === "off" ? (
            <>
              {t("remediation.detail.commandsOff", { hostname: item.hostname })}{" "}
              <Link href={scopedHref(serverHref(item.server_id, "commands"), scope)}>{t("remediation.detail.howToTurnOn")}</Link>
            </>
          ) : item.shell === "powershell" ? (
            t("remediation.detail.refusesWindows", { hostname: item.hostname })
          ) : (
            t("remediation.detail.refusesSystem", { hostname: item.hostname })
          )}
        </p>
      )}
      {left && mode === "view" && !item.can_approve && (
        <p className={styles.muted}>{item.can_reject ? t("remediation.detail.adminOnly") : t("remediation.detail.readOnly")}</p>
      )}

      <div className={styles.actions}>
        {left && mode === "view" && (
          <>
            {item.can_approve && !refused && (
              <>
                <Button variant="k" disabled={busy} onClick={() => void decide(() => api.approve(item.id), approved)}>
                  {busy ? t("remediation.detail.approving") : t("remediation.detail.approve")}
                </Button>
                <Button disabled={busy} onClick={() => setMode("edit")}>
                  {t("remediation.detail.edit")}
                </Button>
              </>
            )}
            {item.can_reject && (
              <Button disabled={busy} onClick={() => setMode("reject")}>
                {t("remediation.detail.rejectOpen")}
              </Button>
            )}
          </>
        )}
        <span className={styles.spacer} />
        <time dateTime={item.deadline} title={formatExact(new Date(item.deadline))} className={cx(styles.muted, !left && styles.expired)}>
          {left ?? t("remediation.queue.passed")}
        </time>
        <Button variant="ghost" aria-expanded={details} aria-controls={details ? detailsId : undefined} onClick={() => setDetails(!details)}>
          {details ? t("remediation.card.hideDetails") : t("remediation.card.details")}
        </Button>
        {item.alert_incident_id && (
          <ButtonLink href={scopedHref(incidentHref(item.alert_incident_id), scope)}>{t("remediation.card.viewIncident")}</ButtonLink>
        )}
      </div>
      {error && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
    </article>
  );
}
