import { t } from "@/i18n";

import {
  type AiOption,
  type AiProposalPayload,
  MAX_MESSAGE_LENGTH,
  type RemediationIncidentEvent,
  type RemediationState,
  type RiskTier,
} from "./api";

/**
 * An attempt's events as the chat on an incident's page shows them (ADR-0223): people's messages,
 * and the AI's steps grouped into blocks. Everything the AI wrote is untrusted text.
 */

/** What became of a command: ran with exit 0, failed, refused, still to run, waiting for a person, or never run. */
export type CommandMark = "ok" | "failed" | "refused" | "pending" | "waiting" | "not_run";

export interface CommandRow {
  /** The proposal's event. */
  seq: number;
  /** As it ran: the approver's edit when there was one. */
  command: string;
  tier: RiskTier | null;
  mark: CommandMark;
  exitCode: number | null;
  /** What the AI's next step said this command showed or changed. */
  result: string | null;
  /** What it printed, stdout then stderr. */
  output: string;
}

/** The AI's consecutive steps that ran commands, or one step that waits for approval, or its stop. */
export interface AiBlock {
  kind: "ai";
  seq: number;
  /** When its first step came. */
  at: string;
  /** What it said to people: the block's latest reply; without one, its latest step's diagnosis and what it said to do next. */
  reply: string | null;
  diagnosis: string;
  advice: string;
  commands: CommandRow[];
  /** The block's one command waiting for a person's approval, with what it will do. */
  waiting: { row: CommandRow; effect: string | null } | null;
  stop: "resolved" | "escalate" | null;
  options: AiOption[];
}

export interface PersonEntry {
  kind: "person";
  seq: number;
  at: string;
  author: string | null;
  text: string;
}

export type ChatEntry = AiBlock | PersonEntry;

interface Step {
  seq: number;
  at: string;
  payload: AiProposalPayload;
  row: CommandRow | null;
  outcome: boolean;
}

const TIERS: readonly string[] = ["read_only", "low_impact", "high_impact", "forbidden"];
const str = (value: unknown) => (typeof value === "string" ? value : "");
const optional = (value: unknown) => (typeof value === "string" && value.trim() ? value.trim() : null);

/** Up to 3 well-formed options of a stop; anything else the AI sent is left out. */
export function aiOptions(value: unknown): AiOption[] {
  if (!Array.isArray(value)) return [];
  return value
    .filter((o): o is Record<string, unknown> => typeof o === "object" && o !== null)
    .map((o) => ({ title: str(o.title).trim(), detail: str(o.detail).trim(), action: str(o.action).trim(), request: str(o.request).trim() }))
    .filter((o) => o.title && o.action && o.request)
    .map((o) => ({ ...o, request: o.request.slice(0, MAX_MESSAGE_LENGTH) }))
    .slice(0, 3);
}

/**
 * The chat of an attempt in `state`, oldest first. Consecutive steps that ran commands make one
 * block, worded by the latest of them; a step waiting for approval and a stop each make their own.
 */
export function aiChat(events: readonly RemediationIncidentEvent[], state: RemediationState): ChatEntry[] {
  const steps: Step[] = [];
  const order: (Step | PersonEntry)[] = [];
  for (const e of [...events].sort((a, b) => a.seq - b.seq)) {
    const p = e.payload;
    const step = steps.at(-1);
    if (e.kind === "message") {
      order.push({ kind: "person", seq: e.seq, at: e.created_at, author: optional(p.username), text: str(p.text) });
    } else if (e.kind === "ai_proposal") {
      const command = optional(p.command);
      const next: Step = {
        seq: e.seq,
        at: e.created_at,
        payload: p as AiProposalPayload,
        row: command ? { seq: e.seq, command, tier: null, mark: "not_run", exitCode: null, result: null, output: "" } : null,
        outcome: false,
      };
      steps.push(next);
      order.push(next);
    } else if (step?.row && !step.outcome) {
      const row = step.row;
      if (e.kind === "classification" && TIERS.includes(str(p.tier))) row.tier = p.tier as RiskTier;
      else if (e.kind === "edit" && optional(p.edited)) row.command = str(p.edited).trim();
      else if (e.kind === "rejection") [row.mark, step.outcome] = ["refused", true];
      else if (e.kind === "command_result") {
        row.exitCode = typeof p.exit_code === "number" ? p.exit_code : null;
        row.mark = row.exitCode === 0 ? "ok" : "failed";
        row.output = [str(p.stdout), str(p.stderr)].filter(Boolean).join("\n");
        step.outcome = true;
      }
    }
  }
  const latest = steps.at(-1);
  if (latest?.row && !latest.outcome) {
    if (state === "awaiting_approval") latest.row.mark = "waiting";
    else if (state === "open" || state === "running") latest.row.mark = "pending";
  }
  steps.forEach((step, i) => {
    if (step.row) step.row.result = optional(steps[i + 1]?.payload.previous_result);
  });

  const entries: ChatEntry[] = [];
  let open: AiBlock | null = null;
  for (const item of order) {
    if ("kind" in item) {
      entries.push(item);
      open = null;
      continue;
    }
    const { payload: p, row } = item;
    const words = {
      reply: optional(p.reply),
      diagnosis: str(p.diagnosis),
      advice: str(p.reason) || str(p.reasoning),
    };
    if (row && row.mark !== "waiting" && open) {
      // The latest words for people, else the latest step's own.
      Object.assign(open, words, { reply: words.reply ?? open.reply });
      open.commands.push(row);
      continue;
    }
    const block: AiBlock = {
      kind: "ai",
      seq: item.seq,
      at: item.at,
      ...words,
      commands: row && row.mark !== "waiting" ? [row] : [],
      waiting: row?.mark === "waiting" ? { row, effect: optional(p.effect) } : null,
      stop: row ? null : p.stop === "resolved" ? "resolved" : "escalate",
      options: row ? [] : aiOptions(p.options),
    };
    entries.push(block);
    open = row && !block.waiting ? block : null;
  }
  return entries;
}

/**
 * A block's commands as shown: when it changed something, its changes, with its read-only checks
 * folded apart; when it only read, every command.
 */
export function foldReads(rows: readonly CommandRow[]): { shown: CommandRow[]; folded: CommandRow[] } {
  const reads = rows.filter((r) => r.tier === "read_only");
  if (reads.length === rows.length || reads.length === 0) return { shown: [...rows], folded: [] };
  return { shown: rows.filter((r) => r.tier !== "read_only"), folded: reads };
}

const ROOT_ACTION = /^monitorflow-root\s+(clean-package-cache|vacuum-journal|prune-docker|restart-service)(?:\s+(\S+))?\s*$/;

/**
 * A root action (ADR-0181) in plain words, "Shrink the journal to 500 MB"; null for any other
 * command, which shows as written.
 */
export function rootActionLabel(command: string): string | null {
  const match = ROOT_ACTION.exec(command.trim());
  if (!match) return null;
  const [, action, arg] = match;
  switch (action) {
    case "clean-package-cache":
      return arg ? null : t("incidents.chat.root.cleanPackageCache");
    case "prune-docker":
      return arg ? null : t("incidents.chat.root.pruneDocker");
    case "vacuum-journal": {
      const size = /^(\d+)([MG])$/i.exec(arg ?? "");
      if (!size) return null;
      const unit = size[2]!.toUpperCase() === "G" ? t("incidents.chat.root.gigabytes") : t("incidents.chat.root.megabytes");
      return t("incidents.chat.root.vacuumJournal", { size: `${size[1]}\u00a0${unit}` });
    }
    default:
      return arg ? t("incidents.chat.root.restart", { unit: arg }) : null;
  }
}

/** The model that answered last in an attempt, as `provider/model` (the actor of its proposals). */
export function aiModel(events: readonly RemediationIncidentEvent[]): string | null {
  const proposals = events.filter((e) => e.kind === "ai_proposal" && e.actor_id).sort((a, b) => a.seq - b.seq);
  return proposals.at(-1)?.actor_id ?? null;
}

/** A model's name for people: its name on the AI settings page, else its ID without the provider. */
export function modelName(actorId: string, models: readonly { id: string; name: string }[]): string {
  const id = actorId.includes("/") ? actorId.slice(actorId.indexOf("/") + 1) : actorId;
  return models.find((m) => m.id === id)?.name ?? id;
}

/** How an attempt started: a person (their user ID), the loop once the server accepted AI commands, or the alert opening. */
export type AttemptStart = { by: "person"; userId: string } | { by: "accepted" } | { by: "alert" };

export function attemptStart(events: readonly RemediationIncidentEvent[]): AttemptStart {
  const note = events.find((e) => e.kind === "note" && e.payload.code === "attempt");
  if (note?.payload.trigger === "person" && note.actor_kind === "user") return { by: "person", userId: note.actor_id };
  if (note?.payload.trigger === "commands_accepted") return { by: "accepted" };
  return { by: "alert" };
}

/** The first paragraph of the AI's text, for a block without its reply. */
export function firstParagraph(text: string): string {
  return text.trim().split(/\n\s*\n/)[0]!.trim();
}
