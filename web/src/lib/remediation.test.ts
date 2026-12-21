import { describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { event } from "@/test/remediation";
import type { AuditChain } from "./api";

import {
  actorLabel,
  auditFiltersFromQuery,
  auditQuery,
  auditChainSummary,
  chainSummary,
  conversation,
  eventSummary,
  localReasonText,
  riskWord,
  rollbackText,
  snapshotReason,
  timeLeft,
} from "./remediation";

describe("eventSummary", () => {
  it("describes each kind from its payload", () => {
    const cases: [Partial<Parameters<typeof eventSummary>[0]>, string][] = [
      [
        { kind: "context_sent", payload: { model: "claude/opus", context: { redactions: { password: 2, token: 1 } } } },
        "claude/opus, 3 secrets redacted",
      ],
      [{ kind: "ai_proposal", payload: { diagnosis: "disk full", command: "df -h" } }, "df -h · disk full"],
      [
        { kind: "ai_proposal", payload: { diagnosis: "fixed", command: null, stop: "resolved", reason: "usage dropped" } },
        "Stopped (considers it fixed): usage dropped",
      ],
      [
        { kind: "classification", payload: { tier: "low_impact", rule: { source: "builtin", id: "low.systemctl" }, reason: "restarts a unit" } },
        "Low-impact by rule low.systemctl: restarts a unit",
      ],
      [
        { kind: "classification", payload: { tier: "read_only", rule: { source: "builtin", id: "readonly.free" }, reason: "`free` only reports system state" } },
        "Read-only by rule readonly.free: free only reports system state",
      ],
      [{ kind: "approval", actor_kind: "system", payload: { command: "df -h" } }, "df -h"],
      [{ kind: "approval", actor_kind: "user", payload: { command: "df -h" } }, "df -h"],
      [{ kind: "edit", payload: { original: "a", edited: "b" } }, "a → b"],
      [{ kind: "rejection", payload: { command: "reboot", reason: "not now" } }, "reboot · not now"],
      [{ kind: "rejection", payload: { command: "reboot", reason: null } }, "reboot"],
      [{ kind: "snapshot", payload: { method: "none", name: null, detail: "rollback is limited" } }, "None: rollback is limited"],
      [{ kind: "snapshot", payload: { method: "proxmox", name: "mf-1-2", detail: "" } }, "mf-1-2 (proxmox)"],
      [{ kind: "command_queued", payload: { command: "df -h" } }, "df -h"],
      [{ kind: "command_result", payload: { exit_code: 0, duration_ms: 1500 } }, "Exit code 0, 1.5 s"],
      [{ kind: "command_result", payload: { exit_code: null, error: "expired", duration_ms: 20 } }, "Did not complete: expired, 20 ms"],
      // Written before closing codes (ADR-0144): the server's sentence, without the event's name again.
      [{ kind: "escalation", payload: { reason: "limit" } }, "limit"],
      [{ kind: "state_change", payload: { from: "awaiting_approval", to: "running" } }, "awaiting approval → running"],
      [{ kind: "note", payload: { text: "the sensor returned to normal" } }, "the sensor returned to normal"],
      [
        { kind: "note", payload: { text: "the sensor returned to normal", code: "sensor_normal", from: "running", to: "resolved" } },
        "The sensor returned to normal",
      ],
      [
        { kind: "escalation", payload: { reason: "the duration limit of 2 s was reached", code: "duration_limit", limit: 2, to: "escalated" } },
        "The duration limit of 2 seconds was reached",
      ],
      [
        { kind: "escalation", payload: { reason: "the AI provider failed: timeout", code: "ai_failed", detail: "timeout", to: "failed" } },
        "Failed: The AI provider failed: timeout",
      ],
      // The result just before says why: the escalation does not quote it again.
      [
        { kind: "escalation", payload: { reason: "the command did not run to completion: refused", code: "incomplete", to: "escalated" } },
        "The command did not complete",
      ],
      // A code this page does not know yet: the server's English.
      [{ kind: "escalation", payload: { reason: "a new reason", code: "from_the_future" } }, "a new reason"],
      [
        { kind: "command_result", payload: { exit_code: null, error: "no result within 30 s", error_code: "no_result", limit: 30, duration_ms: 20 } },
        "Did not complete: no result within 30 seconds, 20 ms",
      ],
      [
        {
          kind: "command_result",
          payload: { exit_code: null, error: "shell commands are disabled on this agent (commands.shell); run the installer with MF_ALLOW_COMMANDS=1 to allow them" },
        },
        "Did not complete: AI commands are off on this agent. Run the installer with MF_ALLOW_COMMANDS=1 to allow them.",
      ],
    ];
    for (const [overrides, want] of cases) {
      expect(eventSummary(event(overrides))).toBe(want);
    }
  });

  it("words the note that starts an attempt (ADR-0165)", () => {
    const previous = { id: "r1", state: "escalated", code: "incomplete", reason: "the command did not run to completion: x" };
    expect(eventSummary(event({ kind: "note", payload: { text: "attempt 2", code: "attempt", trigger: "person", attempt: 2, previous } }))).toBe(
      "Attempt 2, started by hand. The one before: The command did not complete",
    );
    expect(
      eventSummary(event({ kind: "note", payload: { text: "attempt 3", code: "attempt", trigger: "commands_accepted", attempt: 3, previous: { ...previous, code: "commands_off" } } })),
    ).toBe(
      "Attempt 3, started because the server now accepts AI commands. The one before: AI commands are off on this server. The Commands tab of its page turns them on, or gives the line to run there.",
    );
    expect(eventSummary(event({ kind: "note", payload: { text: "attempt 1", code: "attempt", trigger: "person", attempt: 1, previous: null } }))).toBe(
      "Attempt 1, started by hand",
    );
    setActiveLocale("fr");
    try {
      expect(eventSummary(event({ kind: "note", payload: { code: "attempt", trigger: "person", attempt: 2, previous } }))).toBe(
        "Tentative 2, lancée à la main. La précédente\u00a0: La commande ne s’est pas terminée",
      );
    } finally {
      setActiveLocale("en");
    }
  });

  it("speaks French when that is the language", () => {
    setActiveLocale("fr");
    expect(eventSummary(event({ kind: "command_result", payload: { exit_code: 0, duration_ms: 1500 } }))).toBe(
      "Code de sortie 0, 1,5 s",
    );
    expect(eventSummary(event({ kind: "state_change", payload: { from: "awaiting_approval", to: "running" } }))).toBe(
      "en attente d’approbation → en cours",
    );
    // MonitorFlow's own messages are translated from their codes, the AI's words kept as they are.
    expect(eventSummary(event({ kind: "escalation", payload: { reason: "x", code: "commands_off", to: "escalated" } }))).toBe(
      "Les commandes IA sont désactivées sur ce serveur. L’onglet Commandes de sa page les active, ou donne la ligne à y lancer.",
    );
    expect(
      eventSummary(event({ kind: "escalation", payload: { reason: "x", code: "ai_escalated", detail: "grow the volume", to: "escalated" } })),
    ).toBe("L’IA passe la main\u00a0: grow the volume");
    expect(
      eventSummary(
        event({
          kind: "command_result",
          payload: { exit_code: null, error: "shell commands are disabled on this agent (commands.shell); run `monitorflow-agent.exe ai-commands on`" },
        }),
      ),
    ).toMatch(/^Inachevée\u00a0: Les commandes IA sont désactivées sur cet agent\. Lancez monitorflow-agent\.exe/);
    expect(
      eventSummary(event({ kind: "context_sent", payload: { model: "anthropic/model-1", context: { redactions: { token: 1 } } } })),
    ).toBe("anthropic/model-1, 1 secret masqué");
    expect(timeLeft("2026-10-19T12:00:00Z", new Date("2026-10-19T11:59:15Z"))).toBe("reste 45 s");
    expect(chainSummary({ valid: true, events: 1, broken_at: null, reason: null, head_hash: null })).toBe(
      "Chaîne de hachage vérifiée\u00a0: 1 événement, tête aucune.",
    );
  });

  it("labels actors", () => {
    expect(actorLabel(event({ actor_kind: "user", actor_id: "u1", actor_name: "dave" }))).toBe("dave");
    expect(actorLabel(event({ actor_kind: "user", actor_id: "u1", actor_name: null }))).toBe("deleted user");
    expect(actorLabel(event({ actor_kind: "ai", actor_id: "claude/opus" }))).toBe("AI · claude/opus");
    expect(actorLabel(event({ actor_kind: "peer", actor_id: "agent-web-1" }))).toBe("agent agent-web-1");
  });
});

describe("conversation", () => {
  const at = (seq: number) => ({ seq, actor_kind: "system" as const, actor_id: "server", created_at: `2026-10-19T11:0${seq}:00Z`, prev_hash: "", hash: "" });

  it("keeps the AI's steps with what became of their commands, and people's messages, in order", () => {
    const events = [
      { ...at(5), kind: "message" as const, actor_kind: "user" as const, payload: { text: "Keep the last week.", username: "alice" } },
      { ...at(1), kind: "context_sent" as const, payload: {} },
      { ...at(2), kind: "ai_proposal" as const, payload: { diagnosis: "Logs fill /var.", reasoning: "See which.", command: "du -sh /var/log" } },
      { ...at(3), kind: "classification" as const, payload: { tier: "read_only" } },
      { ...at(4), kind: "command_result" as const, payload: { exit_code: 0, stdout: "12G /var/log" } },
      { ...at(6), kind: "ai_proposal" as const, payload: { diagnosis: "Old logs.", command: null, stop: "escalate", reason: "Rotate them." } },
    ];
    const entries = conversation(events);
    expect(entries.map((e) => [e.kind, e.seq])).toEqual([["ai", 2], ["message", 5], ["ai", 6]]);
    expect(entries[0]).toMatchObject({ diagnosis: "Logs fill /var.", advice: "See which.", command: "du -sh /var/log" });
    expect(entries[0]!.kind === "ai" && entries[0]!.outcomes.map((e) => e.seq)).toEqual([4]);
    expect(entries[1]).toMatchObject({ author: "alice", text: "Keep the last week.", at: "2026-10-19T11:05:00Z" });
    expect(entries[2]).toMatchObject({ advice: "Rotate them.", command: null, outcomes: [] });
    expect(eventSummary({ kind: "message", actor_kind: "user", payload: { text: "Keep the last week." } })).toBe("Keep the last week.");
  });
});

describe("approval helpers", () => {
  it("counts down to the deadline", () => {
    const deadline = "2026-10-19T12:00:00Z";
    expect(timeLeft(deadline, new Date("2026-10-19T11:59:15Z"))).toBe("45 s left");
    expect(timeLeft(deadline, new Date("2026-10-19T11:39:55Z"))).toBe("20 min 5 s left");
    expect(timeLeft(deadline, new Date("2026-10-19T09:30:00Z"))).toBe("2 h 30 min left");
    expect(timeLeft(deadline, new Date("2026-10-19T12:00:00Z"))).toBeNull();
  });

  it("names tiers, snapshot reasons and chain reports", () => {
    expect(riskWord("high_impact")).toBe("high-impact");
    expect(snapshotReason("not_mapped")).toBe("the server is not mapped to a Proxmox VM.");
    expect(snapshotReason("cannot_snapshot", "lxc")).toBe("the container's storage cannot take snapshots.");
    expect(snapshotReason("cannot_snapshot", "qemu")).toBe("the VM's storage cannot take snapshots.");
    expect(rollbackText({ available: true, reason: null, method: "proxmox", kind: "lxc", left_out: "/shared" })).toEqual({
      text: "A Proxmox snapshot of the container is taken before the command runs.",
      note: "It leaves out /shared: a rollback does not restore it.",
    });
    expect(
      rollbackText({
        available: true,
        reason: "not_mapped",
        method: "lvm",
        detail: "LVM snapshot of / (the thin pool has 40.0 GiB free)",
      }).text,
    ).toBe("A local snapshot is taken before the command runs: LVM snapshot of / (the thin pool has 40.0 GiB free).");
    expect(rollbackText({ available: false, reason: "disabled", detail: "/ is on plain ext4" })).toEqual({
      text: "No snapshot before this change: / is on plain ext4.",
      note: null,
    });
    expect(
      rollbackText({ available: false, reason: "cannot_snapshot", kind: "lxc", detail: "rootfs is on storage local (dir)" }),
    ).toEqual({
      text: "No snapshot before this change: the container's storage cannot take snapshots.",
      note: "(rootfs is on storage local (dir).)",
    });
    expect(rollbackText({ available: false, reason: "disabled", detail: "x", local_reason: { code: "root_not_covered", fs_type: "xfs" } }).text).toBe(
      "No snapshot before this change: / is on plain xfs.",
    );
    expect(chainSummary({ valid: true, events: 3, broken_at: null, reason: null, head_hash: "abcdef0123456789" })).toBe(
      "Hash chain verified: 3 events, head abcdef012345.",
    );
    expect(chainSummary({ valid: false, events: 3, broken_at: 2, reason: "hash", head_hash: null })).toMatch(
      /^Hash chain broken at event 2: an event whose content does not match its hash/,
    );
  });

  it("reads audit filters and drops unknown values", () => {
    const filters = auditFiltersFromQuery(new URLSearchParams("incident=i1&kind=approval&actor=root&server=s1"));
    expect(filters).toEqual({ incident: "i1", server: "s1", kind: "approval", actor: null });
    expect(auditQuery(filters)).toEqual({ incident_id: "i1", server_id: "s1", kind: "approval", actor_kind: undefined });
  });
});

describe("localReasonText", () => {
  it("words the API's local reason in the active language, and falls back to its English detail", () => {
    expect(localReasonText({ detail: "older server words" })).toBe("older server words");
    expect(localReasonText({ detail: null })).toBeNull();
    const full = { code: "no_space" as const, group: "vg0", mount_point: "/var", free_bytes: 1024 ** 3, needed_bytes: 5 * 1024 ** 3 };
    expect(localReasonText({ local_reason: full })).toBe("volume group vg0 has 1 GiB free, and a snapshot of /var needs 5 GiB");
    setActiveLocale("fr");
    try {
      expect(localReasonText({ detail: "English", local_reason: { code: "sudo_rules" } })).toBe(
        "les règles sudo de ce serveur datent d’avant les instantanés\u202f; relancez la commande d’installation",
      );
      expect(localReasonText({ local_reason: { code: "pool_full", mount_point: "/", free_bytes: 1024, pool_bytes: 1024 ** 2 } })).toBe(
        "le stockage de / n’a que 1 Kio de libre sur 1 Mio",
      );
    } finally {
      setActiveLocale("en");
    }
  });
});

describe("auditChainSummary", () => {
  const NOW = new Date("2027-01-21T12:00:00Z");
  const chain = (reason: AuditChain["reason"], entry: AuditChain["broken_at"] = null): AuditChain => ({
    valid: reason === null,
    entries: 1840,
    anchored: 412,
    anchored_at: "2027-01-13T17:00:00Z",
    reason,
    broken_at: entry,
    head_hash: "5f1d",
    checked_at: "2027-01-21T12:00:00Z",
  });
  const entry = { id: 2257, seq: 1841, occurred_at: "2026-12-20T09:14:03Z", action: "user.grant" };

  it("says the log is intact, or where and why its chain breaks", () => {
    expect(auditChainSummary(chain(null), NOW)).toBe("Audit log intact: 2,252 entries verified.");
    expect(auditChainSummary(chain("hash", entry), NOW)).toMatch(
      /^The audit log's hash chain breaks at entry 2257 \(.*2026.*, user\.grant\): it was changed after it was written\. The log was changed outside MonitorFlow\.$/,
    );
    expect(auditChainSummary(chain("gap", entry), NOW)).toContain(": entries before it were removed.");
    expect(auditChainSummary(chain("prev_hash", entry), NOW)).toContain(": it does not follow the entry before it.");
    expect(auditChainSummary(chain("unchained", { ...entry, seq: null }), NOW)).toContain(
      ": it was written with the chain switched off.",
    );
    expect(auditChainSummary(chain("anchor"), NOW)).toBe(
      "The audit log's hash chain breaks among the entries written before it began: one of them was changed, removed or added outside MonitorFlow.",
    );
    setActiveLocale("fr");
    try {
      expect(auditChainSummary({ ...chain(null), entries: 1, anchored: 0 }, NOW)).toBe("Journal d’audit intact\u00a0: 1 entrée vérifiée.");
      expect(auditChainSummary(chain("hash", entry), NOW)).toMatch(
        /^La chaîne de hachage du journal d’audit est rompue à l’entrée 2257 \(.*, user\.grant\)\u00a0: elle a été modifiée après son écriture\./,
      );
    } finally {
      setActiveLocale("en");
    }
  });
});
