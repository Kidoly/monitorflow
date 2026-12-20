"use client";

import Link from "next/link";
import { useCallback, useEffect, useState } from "react";

import { t } from "@/i18n";
import { type AiBlock, type CommandRow, aiChat, aiModel, attemptStart, firstParagraph, foldReads, modelName, rootActionLabel } from "@/lib/aiChat";
import {
  type AiOption,
  type IncidentDetail,
  type PendingApproval,
  type RemediationIncident,
  type RemediationIncidentDetail,
  type RemediationIncidentEvent,
  type RemediationRunStatus,
  api,
  describeError,
} from "@/lib/api";
import { approvesSite, useMe } from "@/lib/me";
import { closeReason, tierName, tierTag } from "@/lib/remediation";
import { AI_SETTINGS_PATH, APPROVALS_PATH, auditHref, serverHref } from "@/lib/routes";
import { Button, ButtonLink } from "@/components/ui/Button";
import { cx } from "@/components/ui/cx";
import { Markdown, inline } from "@/components/ui/Markdown";
import { Label, statusWord } from "@/components/ui/StatusLabel";
import { formatClock, formatSince, formatShortDate } from "@/components/ui/time";

import { AiMessageBox, type AiSender, useAiMessage } from "./AiMessageBox";
import s from "./RemediationPanel.module.css";

/** An attempt; the latest comes with its events when they are readable. */
export type RemediationAttempt = RemediationIncident | RemediationIncidentDetail;

/** Whether an incident shows the panel: AI remediation ran on it, or is about to. Before that, it starts from the page's menu. */
export function showsRemediation(attempts: readonly RemediationAttempt[], run: RemediationRunStatus | null): boolean {
  return attempts.length > 0 || run?.no_attempt === "soon";
}

type Incident = Pick<IncidentDetail, "id" | "server_id" | "hostname" | "customer_id" | "site_id">;

/**
 * The chat with the AI on an incident (ADR-0223): what it did and said in the latest attempt,
 * people's messages, a command waiting for approval and the ways forward it offers, with a box
 * to write to it. Earlier attempts are one line each. Its decisions are made elsewhere.
 */
export function RemediationPanel({
  incident,
  attempts,
  run,
  onChange,
  onMessage,
}: {
  incident: Incident;
  /** Newest first. */
  attempts: readonly RemediationAttempt[];
  /** Null on a resolved alert, or when not readable. */
  run: RemediationRunStatus | null;
  /** After AI was run again or a command decided. */
  onChange: () => void;
  /** After a message was sent: the page refreshes until the AI answers. */
  onMessage: () => void;
}) {
  const [latest, ...earlier] = attempts;
  const me = useMe();
  // Messages sent from here, shown until a refresh brings them.
  const [sent, setSent] = useState<{ attempt: string; event: RemediationIncidentEvent }[]>([]);
  const latestId = latest?.id ?? "";
  const onSent = useCallback(
    (event: RemediationIncidentEvent) => {
      setSent((list) => [...list, { attempt: latestId, event }]);
      onMessage();
    },
    [latestId, onMessage],
  );
  const sender = useAiMessage(latestId, onSent);
  const loaded = latest && "events" in latest ? latest.events : null;
  const events = loaded && [...loaded, ...sent.filter((m) => m.attempt === latestId && !loaded.some((e) => e.seq === m.event.seq)).map((m) => m.event)];
  const model = useModelName(events ? aiModel(events) : null);
  const starter = useStarter(latest && events ? events : null, latestId);
  const approval = useApproval(latest);
  // Without role information the box shows, and a refusal explains.
  const mayWrite = me === null || approvesSite(me, incident.customer_id, incident.site_id);
  const canWrite = Boolean(latest && events && latest.state !== "resolved" && mayWrite);

  const entries = latest && events ? aiChat(events, latest.state) : [];
  const fallback = latest && !events ? attemptBlock(latest) : null;
  const total = Math.max(run?.attempts ?? 0, attempts.length);
  const diagnosisOnly = Boolean(latest?.diagnosis_only);
  const why = latest ? attemptWhy(latest, incident, entries) : noAttemptWhy(run);
  // The options of the AI's stop are answered with a click while nothing came after it.
  const lastBlock = entries.at(-1);
  const answerable = canWrite && (latest?.state === "escalated" || latest?.state === "failed") && lastBlock?.kind === "ai" ? lastBlock.seq : null;

  const [startedAt, fallbackAt, ...entryAt] = times([latest?.opened_at, fallback?.at, ...entries.map((e) => e.at)], new Date());

  return (
    <section className={s.panel} role="region" aria-label={t("incidents.chat.title")}>
      <header className={s.head}>
        <span className={s.badge} aria-hidden="true">
          {t("incidents.chat.ai")}
        </span>
        <div className={s.headText}>
          <h2 className={s.title}>{t("incidents.chat.title")}</h2>
          <p className={s.sub}>{[model, t("incidents.chat.on", { host: incident.hostname })].filter(Boolean).join(" · ")}</p>
        </div>
        {latest && (
          <ButtonLink size="small" href={auditHref({ incident: latest.id })}>
            {t("incidents.chat.journal")}
          </ButtonLink>
        )}
      </header>
      <div className={s.body}>
        <div className={s.thread}>
          <ol className={s.items} aria-label={t("incidents.chat.label")}>
            {[...earlier].reverse().map((attempt, i) => (
              <li key={attempt.id} className={s.sys}>
                {t("incidents.chat.earlier", {
                  when: `${formatShortDate(new Date(attempt.opened_at))} ${formatClock(new Date(attempt.opened_at)).slice(0, 5)}`,
                  number: total - earlier.length + i,
                  state: attempt.diagnosis_only && attempt.state === "escalated" ? t("incidents.ai.diagnosed") : statusWord("remediation", attempt.state)[0],
                })}
              </li>
            ))}
            {latest && (
              <li className={s.sys}>{startLine(starter, attemptStart(events ?? []), startedAt!)}</li>
            )}
            {fallback && <Block block={fallback} when={fallbackAt!} diagnosisOnly={diagnosisOnly} />}
            {entries.map((entry, i) =>
              entry.kind === "person" ? (
                <li key={entry.seq} className={s.me}>
                  <p className={s.bubble}>{entry.text}</p>
                  <p className={s.who}>
                    {entry.author ?? t("incidents.someone")} · {entryAt[i]}
                  </p>
                </li>
              ) : (
                <Block
                  key={entry.seq}
                  block={entry}
                  when={entryAt[i]!}
                  diagnosisOnly={diagnosisOnly}
                  approval={approval}
                  onDecided={onChange}
                  sender={answerable === entry.seq ? sender : null}
                />
              ),
            )}
            {diagnosisOnly && latest?.diagnosis && <li className={s.sys}>{t("incidents.ai.fromDataOnly")}</li>}
            {why && (
              <li className={s.sys}>
                {why.text}
                {why.link && (
                  <>
                    {" "}
                    <Link href={why.link.href}>{why.link.label}</Link>
                  </>
                )}
              </li>
            )}
            {run && <RunAgain run={run} alertId={incident.id} onStarted={onChange} />}
          </ol>
        </div>
        <div className={s.fade} aria-hidden="true" />
      </div>
      {canWrite && <AiMessageBox sender={sender} runsAlone={run?.runs_alone} diagnosisOnly={Boolean(run?.diagnosis_only)} />}
    </section>
  );
}

/** The display name of the model that answered last, from the AI settings when they are readable. */
function useModelName(actorId: string | null): string | null {
  const [models, setModels] = useState<{ id: string; name: string }[]>([]);
  useEffect(() => {
    if (!actorId) return;
    const controller = new AbortController();
    api.aiSettings(controller.signal).then(
      (settings) => setModels(settings.models ?? []),
      () => {},
    );
    return () => controller.abort();
  }, [actorId]);
  return actorId ? modelName(actorId, models) : null;
}

/** Who started the latest attempt by hand: the person signed in, or a name from the audit log. */
function useStarter(events: readonly RemediationIncidentEvent[] | null, attemptId: string): string | null {
  const me = useMe();
  const start = events ? attemptStart(events) : null;
  const userId = start?.by === "person" ? start.userId : null;
  const [name, setName] = useState<{ attempt: string; name: string } | null>(null);
  const mine = userId !== null && me?.id === userId;
  useEffect(() => {
    if (!userId || mine) return;
    const controller = new AbortController();
    api.remediationEvents({ incident_id: attemptId, kind: "note", actor_kind: "user", limit: 10 }, controller.signal).then(
      ({ events: notes }) => {
        const found = notes.find((e) => e.actor_id === userId && e.actor_name)?.actor_name;
        if (found) setName({ attempt: attemptId, name: found });
      },
      () => {},
    );
    return () => controller.abort();
  }, [attemptId, userId, mine]);
  if (mine) return me!.username;
  return name?.attempt === attemptId ? name.name : null;
}

/** The latest attempt's command waiting for approval, as the approval queue has it, with what the user may decide. */
function useApproval(latest: RemediationAttempt | undefined): PendingApproval | null {
  const [approval, setApproval] = useState<PendingApproval | null>(null);
  const waiting = latest?.state === "awaiting_approval" ? latest.id : null;
  const version = latest?.event_count ?? 0;
  useEffect(() => {
    if (!waiting) return;
    const controller = new AbortController();
    api.approvals(controller.signal).then(
      ({ approvals }) => setApproval(approvals.find((a) => a.incident_id === waiting) ?? null),
      () => setApproval(null),
    );
    return () => controller.abort();
  }, [waiting, version]);
  return waiting && approval?.incident_id === waiting ? approval : null;
}

/**
 * When each line of the thread was said, oldest first: its time, and its day too when that is
 * not the day of the line before ("Yesterday 19:38", then "19:39").
 */
function times(isos: readonly (string | undefined)[], now: Date): (string | null)[] {
  let day: string | null = null;
  return isos.map((iso) => {
    if (!iso) return null;
    const date = new Date(iso);
    const same = day === date.toDateString();
    day = date.toDateString();
    return same ? formatClock(date).slice(0, 5) : formatSince(date, now);
  });
}

/** "Yesterday 19:38 · alice ran AI again", or how else the attempt started. */
function startLine(name: string | null, start: ReturnType<typeof attemptStart>, when: string): string {
  if (start.by === "person") return t("incidents.chat.startedBy", { when, name: name ?? t("incidents.someone") });
  if (start.by === "accepted") return t("incidents.chat.startedAccepted", { when });
  return t("incidents.chat.startedAlert", { when });
}

/** The latest attempt's diagnosis as a block, for an older server that does not give its events. */
function attemptBlock(attempt: RemediationIncident): AiBlock | null {
  if (!attempt.diagnosis) return null;
  const command = attempt.ai_command;
  // Without the events, only a command that never ran, or still waits, can say what became of it.
  const mark = attempt.diagnosis_only ? "not_run" : attempt.state === "awaiting_approval" ? "waiting" : null;
  return {
    kind: "ai",
    seq: 0,
    at: attempt.diagnosed_at ?? attempt.opened_at,
    reply: null,
    diagnosis: attempt.diagnosis,
    advice: attempt.ai_advice ?? "",
    commands: command && mark ? [{ seq: 0, command, tier: null, mark, exitCode: null, result: null, output: "" }] : [],
    waiting: null,
    stop: null,
    options: [],
  };
}

/**
 * A block of the AI: when, its words, then its commands, the one waiting for approval or the
 * ways forward of its stop. Its words are untrusted text, of which bold, inline code, lists and
 * paragraphs are drawn, from React elements (ADR-0181).
 */
function Block({
  block,
  when,
  diagnosisOnly,
  approval = null,
  onDecided = () => {},
  sender = null,
}: {
  block: AiBlock;
  when: string;
  diagnosisOnly: boolean;
  approval?: PendingApproval | null;
  onDecided?: () => void;
  /** Given when its options can be answered now. */
  sender?: AiSender | null;
}) {
  const diagnosis = block.diagnosis.trim();
  const advice = block.advice.trim();
  const lead = firstParagraph(diagnosis) || firstParagraph(advice);
  const words = block.reply ?? lead;
  // Without its reply, the full diagnosis and what it said to do next stay one click away.
  const more = !block.reply && ((diagnosis !== "" && diagnosis !== lead) || (advice !== "" && advice !== lead));
  return (
    <li className={s.ai}>
      <p className={s.who}>
        {t("incidents.chat.ai")} · {when}
      </p>
      {words && <Markdown text={words} variant="ai" className={s.msg} />}
      {more && (
        <details className={s.full}>
          <summary>{t("incidents.chat.full")}</summary>
          {diagnosis && <Markdown text={diagnosis} variant="ai" className={s.fullText} />}
          {advice && <Markdown text={advice} variant="ai" lead={<strong>{t("incidents.ai.advice")}</strong>} className={s.fullText} />}
        </details>
      )}
      {block.commands.length > 0 && <Steps rows={block.commands} diagnosisOnly={diagnosisOnly} />}
      {block.waiting && <ApprovalCard row={block.waiting.row} effect={block.waiting.effect} approval={approval} onDecided={onDecided} />}
      {block.options.length > 0 && <Options options={block.options} sender={sender} />}
    </li>
  );
}

/** A block's commands: its changes, then its read-only checks folded into one line; all of them when it only read. */
function Steps({ rows, diagnosisOnly }: { rows: CommandRow[]; diagnosisOnly: boolean }) {
  const [open, setOpen] = useState(false);
  const { shown, folded } = foldReads(rows);
  return (
    <div className={s.steps}>
      {shown.map((row) => (
        <Row key={row.seq} row={row} diagnosisOnly={diagnosisOnly} />
      ))}
      {folded.length > 0 && (
        <button type="button" className={s.more} aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? "▾" : "▸"} {t("incidents.chat.reads", { count: folded.length })}
        </button>
      )}
      {open && folded.map((row) => <Row key={row.seq} row={row} diagnosisOnly={diagnosisOnly} />)}
    </div>
  );
}

const MARKS: Record<CommandRow["mark"], string> = { ok: "✓", failed: "✕", refused: "✕", pending: "…", waiting: "…", not_run: "·" };

/** A command: what became of it, the command or a root action's plain words, and what it showed; its output unfolds on click. */
function Row({ row, diagnosisOnly }: { row: CommandRow; diagnosisOnly: boolean }) {
  const label = rootActionLabel(row.command);
  const bad = row.mark === "failed" || row.mark === "refused";
  const note =
    row.mark === "failed"
      ? row.exitCode !== null
        ? t("incidents.chat.exitCode", { code: String(row.exitCode) })
        : t("incidents.chat.notCompleted")
      : row.mark === "refused"
        ? t("incidents.chat.rejected")
        : row.mark === "not_run"
          ? diagnosisOnly
            ? t("incidents.chat.byHand")
            : t("incidents.chat.notRun")
          : row.result;
  const line = (
    <>
      <span role="img" aria-label={t(`incidents.chat.mark.${row.mark}`)} className={cx(s.mark, row.mark === "ok" && s.markOk, bad && s.markBad)}>
        {MARKS[row.mark]}
      </span>
      <span className={s.what} title={row.command}>
        {label ?? <code>{row.command}</code>}
      </span>
      {note && <span className={cx(s.note, bad && s.noteBad)}>{note}</span>}
    </>
  );
  if (!row.output) return <div className={s.line}>{line}</div>;
  return (
    <details>
      <summary className={s.line}>{line}</summary>
      <pre className={s.output}>{row.output}</pre>
    </details>
  );
}

/**
 * A command waiting for approval: the command, its tier and what it will do, with Approve and
 * Reject for whoever may decide on it (the approval queue's rules, ADR-0045); a rejection says
 * why, which goes back to the AI.
 */
function ApprovalCard({ row, effect, approval, onDecided }: { row: CommandRow; effect: string | null; approval: PendingApproval | null; onDecided: () => void }) {
  const [rejecting, setRejecting] = useState(false);
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const shell = approval?.shell_acceptance;
  const mayApprove = Boolean(approval?.can_approve) && shell !== "off" && shell !== "unsupported";
  const mayReject = Boolean(approval?.can_reject);

  async function decide(action: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await action();
      setRejecting(false);
      onDecided();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className={s.approve}>
      <div className={s.approveHead}>
        <code>{row.command}</code>
        {row.tier && <Label tone={tierTag(row.tier)}>{tierName(row.tier)}</Label>}
      </div>
      {effect && <p className={s.effect}>{inline(effect, "effect", "ai")}</p>}
      {approval && rejecting ? (
        <form
          className={s.reject}
          onSubmit={(e) => {
            e.preventDefault();
            void decide(() => api.reject(approval.id, reason.trim()));
          }}
        >
          <textarea
            aria-label={t("remediation.detail.reason")}
            className={s.reason}
            value={reason}
            maxLength={1000}
            rows={2}
            disabled={busy}
            onChange={(e) => setReason(e.target.value)}
          />
          <p className={s.effect}>{t("remediation.detail.reasonNote")}</p>
          <div className={s.buttons}>
            <Button type="submit" size="small" variant="danger" disabled={busy || !reason.trim()}>
              {busy ? t("remediation.detail.rejecting") : t("incidents.chat.reject")}
            </Button>
            <Button size="small" variant="ghost" disabled={busy} onClick={() => setRejecting(false)}>
              {t("remediation.detail.cancel")}
            </Button>
          </div>
        </form>
      ) : approval && (mayApprove || mayReject) ? (
        <div className={s.buttons}>
          {mayApprove && (
            <Button size="small" variant="k" disabled={busy} onClick={() => void decide(() => api.approve(approval.id))}>
              {busy ? t("remediation.detail.approving") : t("remediation.detail.approve")}
            </Button>
          )}
          {mayReject && (
            <Button size="small" disabled={busy} onClick={() => setRejecting(true)}>
              {t("incidents.chat.reject")}
            </Button>
          )}
          {!mayApprove && <span className={s.effect}>{t("incidents.chat.waiting")}</span>}
        </div>
      ) : (
        <p className={s.effect}>{t("incidents.chat.waiting")}</p>
      )}
      {error && (
        <p role="alert" className={s.error}>
          {error}
        </p>
      )}
    </div>
  );
}

/** The ways forward of a stop; a click sends the option's request as the person's message. */
function Options({ options, sender }: { options: AiOption[]; sender: AiSender | null }) {
  return (
    <ul className={s.options}>
      {options.map((option, i) => (
        <li key={i} className={s.option}>
          <div className={s.optionText}>
            <strong>{option.title}</strong>
            {option.detail && <span>{option.detail}</span>}
          </div>
          {sender && (
            <Button size="small" aria-label={`${option.action}: ${option.title}`} disabled={sender.busy} onClick={() => void sender.send(option.request)}>
              {option.action}
            </Button>
          )}
        </li>
      ))}
    </ul>
  );
}

/** One sentence on why the AI did not do more, and where to change that. */
type Why = { text: string; link?: { href: string; label: string } };

const REFUSALS = ["commands_off", "commands_off_windows"];

/** Why the latest attempt ended where it did, or what it does now, when the chat does not show it already. */
function attemptWhy(attempt: RemediationAttempt, incident: Incident, entries: ReturnType<typeof aiChat>): Why | null {
  const commands = incident.server_id ? { href: serverHref(incident.server_id, "commands"), label: t("incidents.ai.why.turnOn") } : undefined;
  switch (attempt.state) {
    case "open":
    case "running":
      return { text: attempt.diagnosis_only ? t("incidents.ai.why.diagnosing") : t("incidents.ai.why.working") };
    case "awaiting_approval":
      // The approval card says it.
      return entries.some((e) => e.kind === "ai" && e.waiting)
        ? null
        : { text: t("incidents.ai.why.awaiting"), link: { href: APPROVALS_PATH, label: t("incidents.ai.why.review") } };
    default:
      break;
  }
  const only = attempt.diagnosis_only;
  if (only) {
    if (REFUSALS.includes(only)) return { text: t("incidents.ai.why.commandsOff", { hostname: incident.hostname }), link: commands };
    if (only === "device") return { text: t("incidents.ai.why.device") };
    if (only === "offline") return { text: t("incidents.ai.why.offline") };
    if (only === "agent_too_old") return { text: t("incidents.ai.why.agentTooOld") };
    return { text: t("incidents.ai.why.unsupported") };
  }
  const code = attempt.close_code;
  if (!code) return null;
  // Its words are in the chat already.
  if (code === "ai_escalated") return entries.some((e) => e.kind === "ai" && e.stop) ? null : { text: t("incidents.ai.why.handedOver") };
  const reason = closeReason({ code, detail: attempt.close_detail ?? undefined, limit: attempt.close_limit ?? undefined }, attempt.close_reason ?? "");
  const text = t("incidents.ai.why.ended", { reason: reason.replace(/[.\s]+$/, "") });
  if (code === "ai_failed") return { text, link: { href: AI_SETTINGS_PATH, label: t("incidents.ai.why.checkAi") } };
  if (REFUSALS.includes(code)) return { text, link: commands };
  return { text };
}

/** Why an open alert has no AI remediation yet. */
function noAttemptWhy(run: RemediationRunStatus | null): Why | null {
  switch (run?.no_attempt) {
    case "too_old":
      return { text: t("incidents.ai.why.tooOld") };
    case "soon":
      return { text: t("incidents.ai.why.soon") };
    default:
      return null;
  }
}

/** Why AI cannot run again now, for the reasons a person can act on; null for the others. */
function runBlockedText(run: RemediationRunStatus): string | null {
  switch (run.blocked) {
    case "ai_off":
      return t("incidents.ai.blocked.aiOff");
    case "no_agent":
      return t("incidents.ai.blocked.noAgent");
    case "commands_refused":
      return t("incidents.ai.blocked.refused", { reason: closeReason({ code: run.refusal }, run.reason ?? "") });
    default:
      return null;
  }
}

/** "Run AI again", or why it cannot run, said before anyone clicks (ADR-0165). */
function RunAgain({ run, alertId, onStarted }: { run: RemediationRunStatus; alertId: string; onStarted: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const why = runBlockedText(run);
  // In progress, or not the user's to start: the chat says enough.
  if (!run.can_run && !why) return null;
  const only = run.can_run && run.diagnosis_only ? t("incidents.ai.diagnosisOnly") : null;

  async function start() {
    setBusy(true);
    setError(null);
    try {
      await api.runRemediation(alertId);
      onStarted();
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <li className={s.run}>
      <Button size="small" disabled={!run.can_run || busy} onClick={() => void start()}>
        {busy ? t("incidents.ai.starting") : run.attempts > 0 ? t("incidents.ai.runAgain") : t("incidents.ai.run")}
      </Button>
      {why && <span>{why}</span>}
      {only && <span>{only}</span>}
      {error && (
        <span role="alert" className={s.error}>
          {error}
        </span>
      )}
    </li>
  );
}
