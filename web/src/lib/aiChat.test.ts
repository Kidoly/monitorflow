import { afterEach, describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import { type AiBlock, aiChat, aiModel, aiOptions, attemptStart, firstParagraph, foldReads, modelName, rootActionLabel } from "./aiChat";
import type { RemediationIncidentEvent } from "./api";

let seq = 0;
const ev = (kind: RemediationIncidentEvent["kind"], payload: Record<string, unknown>, actor = "claude/claude-opus-5-5"): RemediationIncidentEvent => {
  seq += 1;
  return {
    seq,
    kind,
    actor_kind: kind === "ai_proposal" ? "ai" : kind === "message" ? "user" : "system",
    actor_id: actor,
    payload,
    created_at: `2026-10-19T11:${String(seq).padStart(2, "0")}:00Z`,
    prev_hash: "",
    hash: "",
  };
};

/** A proposal of `command` classified `tier`, and its result. */
const ran = (command: string, tier: string, extra: Record<string, unknown> = {}, exit = 0) => [
  ev("ai_proposal", { diagnosis: `About ${command}.`, command, ...extra }),
  ev("classification", { tier }),
  ev("approval", { command }),
  ev("command_queued", { command }),
  ev("command_result", { exit_code: exit, stdout: `${command} said`, stderr: "" }),
];

afterEach(() => {
  seq = 0;
  setActiveLocale("en");
});

describe("aiChat", () => {
  it("groups the AI's steps that ran commands into one block, worded by the latest", () => {
    const events = [
      ev("context_sent", {}),
      ...ran("df -h /", "read_only", { reply: "I look first." }),
      ...ran("monitorflow-root clean-package-cache", "low_impact", { reply: "Cleaning.", previous_result: "/ at 95%" }),
      ...ran("monitorflow-root vacuum-journal 500M", "low_impact", { reply: "I freed 1.3 GB.", previous_result: "-800 MB" }),
      ev("ai_proposal", {
        diagnosis: "It will fill again.",
        stop: "escalate",
        reason: "Pick one.",
        reply: "Three ways forward:",
        previous_result: "-506 MB",
        options: [{ title: "Docker", detail: "About 2.5 GB I cannot read.", action: "Analyse", request: "Analyse Docker" }],
      }),
    ];
    const chat = aiChat(events, "escalated");
    expect(chat.map((e) => e.kind)).toEqual(["ai", "ai"]);
    const [work, stop] = chat as AiBlock[];
    expect(work).toMatchObject({ seq: 2, at: "2026-10-19T11:02:00Z", reply: "I freed 1.3 GB.", stop: null, waiting: null });
    expect(work!.commands.map((r) => [r.command, r.tier, r.mark, r.result])).toEqual([
      ["df -h /", "read_only", "ok", "/ at 95%"],
      ["monitorflow-root clean-package-cache", "low_impact", "ok", "-800 MB"],
      ["monitorflow-root vacuum-journal 500M", "low_impact", "ok", "-506 MB"],
    ]);
    expect(work!.commands[0]!.output).toBe("df -h / said");
    expect(stop).toMatchObject({ stop: "escalate", reply: "Three ways forward:", advice: "Pick one.", commands: [] });
    expect(stop!.options).toEqual([{ title: "Docker", detail: "About 2.5 GB I cannot read.", action: "Analyse", request: "Analyse Docker" }]);
  });

  it("starts a block after a person's message, and gives a command waiting for approval its own", () => {
    const events = [
      ev("ai_proposal", { diagnosis: "d", command: null, stop: "escalate", reason: "r" }),
      ev("message", { text: "Analyse Docker", username: "alice" }, "u1"),
      ...ran("docker system df", "read_only", { reply: "I look, changing nothing." }),
      ...ran("docker ps -a", "read_only", { previous_result: "images 2.3 GB" }),
      ev("ai_proposal", { diagnosis: "Unused images.", command: "monitorflow-root prune-docker", previous_result: "4 containers", effect: "Removes unused images." }),
      ev("classification", { tier: "high_impact" }),
      ev("state_change", { from: "running", to: "awaiting_approval" }),
    ];
    const chat = aiChat(events, "awaiting_approval");
    expect(chat.map((e) => e.kind)).toEqual(["ai", "person", "ai", "ai"]);
    expect(chat[1]).toEqual({ kind: "person", seq: 2, at: "2026-10-19T11:02:00Z", author: "alice", text: "Analyse Docker" });
    const [, , checks, waiting] = chat as AiBlock[];
    // The latest step said nothing to people: the block keeps the words of the one before.
    expect(checks).toMatchObject({ reply: "I look, changing nothing.", diagnosis: "About docker ps -a." });
    expect(checks!.commands.map((r) => [r.command, r.result])).toEqual([
      ["docker system df", "images 2.3 GB"],
      ["docker ps -a", "4 containers"],
    ]);
    expect(waiting!.commands).toEqual([]);
    expect(waiting!.waiting).toMatchObject({ effect: "Removes unused images.", row: { command: "monitorflow-root prune-docker", tier: "high_impact", mark: "waiting" } });
  });

  it("marks failed, refused, edited and pending commands", () => {
    const events = [
      ...ran("false", "read_only", {}, 2),
      ev("ai_proposal", { diagnosis: "d", command: "rm -rf /tmp/x" }),
      ev("classification", { tier: "low_impact" }),
      ev("rejection", { command: "rm -rf /tmp/x", reason: "no" }),
      ev("ai_proposal", { diagnosis: "d", command: "systemctl restart nginx" }),
      ev("classification", { tier: "low_impact" }),
      ev("edit", { original: "systemctl restart nginx", edited: "systemctl reload nginx" }),
      ev("command_result", { exit_code: null, error: "timed out" }),
      ev("ai_proposal", { diagnosis: "d", command: "uptime" }),
    ];
    const rows = (aiChat(events, "running")[0] as AiBlock).commands;
    expect(rows.map((r) => [r.command, r.mark, r.exitCode])).toEqual([
      ["false", "failed", 2],
      ["rm -rf /tmp/x", "refused", null],
      ["systemctl reload nginx", "failed", null],
      ["uptime", "pending", null],
    ]);
    // Once the attempt ended, a command that never ran says so.
    expect((aiChat(events, "escalated")[0] as AiBlock).commands.at(-1)!.mark).toBe("not_run");
  });

  it("reads events without the chat fields, as older servers write them", () => {
    const events = [...ran("du -sh /var/log", "read_only"), ev("ai_proposal", { diagnosis: "Logs.\n\nOld ones.", command: null, stop: "resolved", reason: "Fixed." })];
    const [work, stop] = aiChat(events, "resolved") as AiBlock[];
    expect(work!.commands[0]!.result).toBeNull();
    expect(stop).toMatchObject({ reply: null, diagnosis: "Logs.\n\nOld ones.", advice: "Fixed.", stop: "resolved", options: [] });
  });
});

describe("aiOptions", () => {
  it("keeps up to 3 well-formed options, trimmed", () => {
    const good = (n: number) => ({ title: ` T${n} `, detail: "d", action: "Go", request: "do it" });
    expect(aiOptions([good(1), { title: "No request", action: "Go" }, "text", null, good(2), good(3), good(4)]).map((o) => o.title)).toEqual(["T1", "T2", "T3"]);
    expect(aiOptions("Docker")).toEqual([]);
    expect(aiOptions([{ title: "T", action: "Go", request: "x".repeat(3000) }])[0]!.request).toHaveLength(2000);
  });
});

describe("foldReads", () => {
  const row = (tier: string | null) => ({ seq: 1, command: "c", tier, mark: "ok", exitCode: 0, result: null, output: "" }) as never;
  it("folds read-only checks apart from changes, and lists them when there are only checks", () => {
    const rows = [row("read_only"), row("low_impact"), row("read_only"), row("high_impact")];
    expect(foldReads(rows)).toEqual({ shown: [rows[1], rows[3]], folded: [rows[0], rows[2]] });
    const reads = [rows[0]!, rows[2]!];
    expect(foldReads(reads)).toEqual({ shown: reads, folded: [] });
  });
});

describe("rootActionLabel", () => {
  it("names root actions in plain words, in both languages", () => {
    expect(rootActionLabel("monitorflow-root clean-package-cache")).toBe("Clear the package cache");
    expect(rootActionLabel("monitorflow-root vacuum-journal 500M")).toBe("Shrink the journal to 500\u00a0MB");
    expect(rootActionLabel("monitorflow-root prune-docker")).toBe("Remove unused Docker images");
    expect(rootActionLabel("monitorflow-root restart-service nginx")).toBe("Restart nginx");
    setActiveLocale("fr");
    expect(rootActionLabel("monitorflow-root clean-package-cache")).toBe("Vider le cache des paquets");
    expect(rootActionLabel("monitorflow-root vacuum-journal 2G")).toBe("Réduire le journal à 2\u00a0Go");
    expect(rootActionLabel("monitorflow-root prune-docker")).toBe("Supprimer les images Docker inutilisées");
    expect(rootActionLabel("monitorflow-root restart-service php8.2-fpm.service")).toBe("Redémarrer php8.2-fpm.service");
  });

  it("leaves any other command as written", () => {
    for (const command of ["df -h /", "monitorflow-root vacuum-journal", "monitorflow-root vacuum-journal 500", "monitorflow-root prune-docker --all", "monitorflow-root restart-service", "sudo monitorflow-root prune-docker", "monitorflow-root reboot"]) {
      expect(rootActionLabel(command)).toBeNull();
    }
  });
});

describe("the attempt's model and start", () => {
  it("names the model of the latest proposal, from the AI settings when it can", () => {
    const events = [ev("ai_proposal", { command: null }, "claude/claude-sonnet-5-5"), ev("ai_proposal", { command: null }, "claude-subscription/claude-opus-5-5")];
    expect(aiModel(events)).toBe("claude-subscription/claude-opus-5-5");
    expect(aiModel([ev("context_sent", {})])).toBeNull();
    expect(modelName("claude-subscription/claude-opus-5-5", [{ id: "claude-opus-5-5", name: "Claude Opus 5.5" }])).toBe("Claude Opus 5.5");
    expect(modelName("openai-compatible/llama3.1:8b", [])).toBe("llama3.1:8b");
  });

  it("says who started an attempt", () => {
    const note = (trigger: string, actor_kind: "user" | "system") => ({ ...ev("note", { code: "attempt", trigger, attempt: 2 }, "u7"), actor_kind });
    expect(attemptStart([note("person", "user")])).toEqual({ by: "person", userId: "u7" });
    expect(attemptStart([note("commands_accepted", "system")])).toEqual({ by: "accepted" });
    expect(attemptStart([ev("context_sent", {})])).toEqual({ by: "alert" });
  });

  it("takes the first paragraph of the AI's text", () => {
    expect(firstParagraph("  One line.\nSame paragraph.\n\nAnother.")).toBe("One line.\nSame paragraph.");
  });
});
