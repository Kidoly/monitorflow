import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { RemediationIncidentDetail, RemediationIncidentEvent, RemediationRunStatus } from "@/lib/api";
import { setActiveLocale } from "@/i18n/locale";
import { As, me, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { SERVER_ID, SITE_ID } from "@/test/incidents";
import { pending } from "@/test/remediation";

import { RemediationPanel, showsRemediation } from "./RemediationPanel";

vi.mock("next/navigation", () => import("@/test/navigation"));

/** Local times, whatever the machine's time zone: 17:00 today, and `h:m` today or yesterday. */
const NOW = new Date(2026, 9, 19, 17, 0);
const today = (h: number, m: number) => new Date(2026, 9, 19, h, m).toISOString();
const yesterday = (h: number, m: number) => new Date(2026, 9, 18, h, m).toISOString();

const MODEL = "claude/claude-opus-5-5";
const INCIDENT = { id: "a1", server_id: SERVER_ID, hostname: "web-01", customer_id: "c1", site_id: SITE_ID };
const approver = me({ role: "approver", customer_id: null, site_id: SITE_ID });

let seq = 0;
function ev(kind: RemediationIncidentEvent["kind"], payload: Record<string, unknown>, at: string, actor: Partial<RemediationIncidentEvent> = {}): RemediationIncidentEvent {
  seq += 1;
  return { seq, kind, actor_kind: kind === "ai_proposal" ? "ai" : "system", actor_id: kind === "ai_proposal" ? MODEL : "engine", payload, created_at: at, prev_hash: "", hash: "", ...actor };
}

/** A command the AI ran at `at`, classified `tier`. */
function ran(command: string, tier: string, at: string, payload: Record<string, unknown> = {}, result: Record<string, unknown> = { exit_code: 0 }) {
  return [
    ev("ai_proposal", { diagnosis: `About ${command}.`, command, ...payload }, at),
    ev("classification", { tier }, at),
    ev("command_queued", { command }, at),
    ev("command_result", { stdout: "", stderr: "", ...result }, at),
  ];
}

function attempt(state: RemediationIncidentDetail["state"], events: RemediationIncidentEvent[], extra: Partial<RemediationIncidentDetail> = {}): RemediationIncidentDetail {
  return {
    id: "r2", server_id: SERVER_ID, hostname: "web-01", alert_incident_id: "a1", metric: "monitorflow_disk_used_ratio", instance: "/", state,
    opened_at: events[0]?.created_at ?? yesterday(19, 38), closed_at: null, max_commands: 10, max_duration_s: 3600, event_count: events.length,
    site_name: "paris", customer_name: "acme", events, chain: { valid: true, events: events.length, broken_at: null, reason: null, head_hash: null },
    ...extra,
  };
}

const earlier = { ...attempt("escalated", []), id: "r1", opened_at: new Date(2026, 9, 4, 2, 10).toISOString(), diagnosis_only: "commands_off" };

/** The first state of the mock-up: the AI cleaned what it could, then stopped with three ways forward. */
function cleaned() {
  return [
    ev("note", { code: "attempt", trigger: "person", attempt: 2 }, yesterday(19, 38), { actor_kind: "user", actor_id: "u2" }),
    ev("context_sent", { model: MODEL }, yesterday(19, 38)),
    ...ran("df -h /", "read_only", yesterday(19, 39), { reply: "I look first." }),
    ...ran("du -xsh /var/*", "read_only", yesterday(19, 39), { previous_result: "/ at 95%" }),
    ...ran("monitorflow-root clean-package-cache", "low_impact", yesterday(19, 40), { previous_result: "/var takes 31 GB" }),
    ...ran("monitorflow-root vacuum-journal 500M", "low_impact", yesterday(19, 41), { previous_result: "-800 MB" }),
    ...ran("docker system df", "read_only", yesterday(19, 42), { reply: "I freed 1.3 GB: / went from 95% to 82%.", previous_result: "-506 MB" }, { exit_code: 1, stderr: "permission denied" }),
    ev(
      "ai_proposal",
      {
        diagnosis: "It grows.",
        stop: "escalate",
        reason: "Choose.",
        reply: "It will fill again. Three ways forward:",
        previous_result: "not allowed",
        options: [
          { title: "Docker", detail: "About 2.5 GB I cannot read.", action: "Analyse", request: "Analyse Docker" },
          { title: "Journal", detail: "A service logs an error every 10 s.", action: "Fix", request: "Fix the noisy service" },
          { title: "Restart", detail: "The system is waiting for one.", action: "Plan", request: "Plan a restart tonight" },
        ],
      },
      yesterday(19, 44),
    ),
  ];
}

const items = () => [...screen.getByRole("list", { name: "Conversation with the AI" }).querySelectorAll(":scope > li")].map((li) => li as HTMLElement);

function show(props: Partial<Parameters<typeof RemediationPanel>[0]> = {}, user = approver) {
  const onChange = vi.fn();
  const onMessage = vi.fn();
  const { unmount } = render(
    <As user={user}>
      <RemediationPanel incident={INCIDENT} attempts={[attempt("escalated", cleaned(), { close_code: "ai_escalated" })]} run={null} onChange={onChange} onMessage={onMessage} {...props} />
    </As>,
  );
  return { onChange, onMessage, unmount };
}

const SETTINGS = { "GET /api/settings/ai": { status: 200, body: { models: [{ id: "claude-opus-5-5", name: "Claude Opus 5.5", note: "" }] } } };
const NOTES = "GET /api/remediation/events?incident_id=r2&kind=note&actor_kind=user&limit=10";

describe("RemediationPanel", () => {
  beforeEach(() => {
    seq = 0;
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(NOW);
  });
  afterEach(() => {
    vi.useRealTimers();
    setActiveLocale("en");
  });

  it("shows the model, who started the attempt, and the AI's work as blocks", async () => {
    stubFetch({ ...SETTINGS, [NOTES]: { status: 200, body: { events: [{ actor_id: "u2", actor_name: "bob" }], next_cursor: null } } });
    show({ attempts: [attempt("escalated", cleaned(), { close_code: "ai_escalated" }), earlier], run: null });
    const region = screen.getByRole("region", { name: "Remediation" });
    expect(await within(region).findByText("Claude Opus 5.5 · on web-01")).toBeInTheDocument();
    expect(within(region).getByRole("link", { name: "Audit log" })).toHaveAttribute("href", expect.stringMatching(/\/remediation\/audit\/?\?incident=r2$/));

    const [old, start, work, stop] = items();
    expect(old).toHaveTextContent("4 Oct 02:10 · Attempt 1 · Diagnosed");
    await vi.waitFor(() => expect(start).toHaveTextContent("Yesterday 19:38 · bob ran AI again"));
    // The block's day is the line's above: its time alone.
    expect(within(work!).getByText("AI · 19:39")).toBeInTheDocument();
    expect(work).toHaveTextContent("I freed 1.3 GB: / went from 95% to 82%.");
    const rows = within(work!).getAllByRole("img").map((mark) => mark.parentElement!.textContent);
    expect(rows).toEqual(["✓Clear the package cache-800 MB", "✓Shrink the journal to 500\u00a0MB-506 MB"]);
    expect(within(work!).getByText("Clear the package cache")).toHaveAttribute("title", "monitorflow-root clean-package-cache");

    // Its read-only checks, folded, unfold on a click, with what each showed.
    const fold = within(work!).getByRole("button", { name: "▸ 3 read-only checks" });
    expect(within(work!).queryByText("df -h /")).not.toBeInTheDocument();
    await userEvent.click(fold);
    expect(fold).toHaveAttribute("aria-expanded", "true");
    expect(within(work!).getByText("df -h /").tagName).toBe("CODE");
    const failed = within(work!).getByText("docker system df").closest("summary")!;
    expect(within(failed).getByRole("img", { name: "Failed" })).toBeInTheDocument();
    expect(failed).toHaveTextContent("code 1");
    // A row with output opens on it.
    expect(failed.closest("details")).toHaveTextContent("permission denied");

    expect(stop).toHaveTextContent("AI · 19:44It will fill again. Three ways forward:");
    // The stop says it: no line on the AI handing over.
    expect(screen.queryByText("The AI handed the incident to a person.")).not.toBeInTheDocument();
  });

  it("lists every command of a block that only read", () => {
    stubFetch({});
    const events = [
      ...ran("docker system df", "read_only", today(16, 41), { reply: "I look, without changing anything." }),
      ev("ai_proposal", { diagnosis: "Containers.", command: "docker ps -a", previous_result: "images 2.3 GB" }, today(16, 41)),
      ev("classification", { tier: "read_only" }, today(16, 41)),
    ];
    show({ attempts: [attempt("running", events)] });
    const block = items()[1]!;
    expect(block).toHaveTextContent("AI · 16:41I look, without changing anything.");
    expect(within(block).getByText("docker system df").closest("div")).toHaveTextContent("images 2.3 GB");
    expect(within(within(block).getByText("docker ps -a").closest("div")!).getByRole("img", { name: "Running" })).toHaveTextContent("…");
    expect(within(block).queryByRole("button")).not.toBeInTheDocument();
    expect(screen.getByText("The AI is looking into it.")).toBeInTheDocument();
  });

  describe("a command waiting for approval", () => {
    const waiting = () => [
      ev("message", { text: "Analyse Docker", username: "alice" }, today(16, 41), { actor_kind: "user", actor_id: "u1" }),
      ...ran("docker system df", "read_only", today(16, 41), { reply: "I look." }),
      ev("ai_proposal", { diagnosis: "Unused images.", command: "monitorflow-root prune-docker", reply: "1.6 GB of images serve no container. I can remove them:", effect: "Removes unused images; running containers are not touched." }, today(16, 42)),
      ev("classification", { tier: "high_impact" }, today(16, 42)),
    ];
    const APPROVALS = "GET /api/remediation/approvals";
    const item = pending({ id: "p1", incident_id: "r2", command: "monitorflow-root prune-docker", tier: "high_impact" });

    it("shows the command, its tier and effect, and approves it", async () => {
      const fetchMock = stubFetch({ [APPROVALS]: { status: 200, body: { approvals: [item] } }, "POST /api/remediation/approvals/p1/approve": { status: 200, body: { id: "p1", incident_id: "r2", state: "approved", command: item.command, edited: false } } });
      const { onChange } = show({ attempts: [attempt("awaiting_approval", waiting())] });
      const [, person, , card] = items();
      expect(person).toHaveTextContent(`Analyse Dockeralice · 16:41`);
      expect(card).toHaveTextContent("AI · 16:421.6 GB of images serve no container. I can remove them:monitorflow-root prune-dockerHigh-impactRemoves unused images; running containers are not touched.");
      await userEvent.click(await within(card!).findByRole("button", { name: "Approve" }));
      expect(fetchMock.mock.calls.some(([input, init]) => init?.method === "POST" && String(input) === "/api/remediation/approvals/p1/approve")).toBe(true);
      expect(onChange).toHaveBeenCalled();
      // The card replaces the line that pointed to the approval queue.
      expect(screen.queryByText(/waits for an approver/)).not.toBeInTheDocument();
    });

    it("rejects it with a reason, which goes back to the AI", async () => {
      const fetchMock = stubFetch({
        [APPROVALS]: { status: 200, body: { approvals: [item] } },
        "POST /api/remediation/approvals/p1/reject": { status: 200, body: { id: "p1", incident_id: "r2", state: "rejected", command: item.command, edited: false } },
      });
      const { onChange } = show({ attempts: [attempt("awaiting_approval", waiting())] });
      await userEvent.click(await screen.findByRole("button", { name: "Reject" }));
      const submit = screen.getByRole("button", { name: "Reject" });
      expect(submit).toBeDisabled();
      await userEvent.type(screen.getByRole("textbox", { name: "Reason" }), "A deployment needs them tonight");
      await userEvent.click(submit);
      const post = fetchMock.mock.calls.find(([, init]) => init?.method === "POST")!;
      expect(String(post[0])).toBe("/api/remediation/approvals/p1/reject");
      expect(JSON.parse(String(post[1]?.body))).toEqual({ reason: "A deployment needs them tonight" });
      expect(onChange).toHaveBeenCalled();
    });

    it("only says it waits to someone who may not decide, or when the queue cannot be read", async () => {
      for (const reply of [{ status: 200, body: { approvals: [{ ...item, can_approve: false, can_reject: false }] } }, { status: 403, body: { error: "forbidden" } }]) {
        const fetchMock = stubFetch({ [APPROVALS]: reply });
        const { unmount } = show({ attempts: [attempt("awaiting_approval", waiting())] });
        await vi.waitFor(() => expect(fetchMock).toHaveBeenCalled());
        await act(() => Promise.resolve());
        const card = items()[3]!;
        expect(card).toHaveTextContent("Waiting for approval");
        expect(within(card).queryByRole("button")).not.toBeInTheDocument();
        unmount();
      }
    });

    it("shows a refusal of the decision", async () => {
      stubFetch({ [APPROVALS]: { status: 200, body: { approvals: [item] } }, "POST /api/remediation/approvals/p1/approve": { status: 409, body: { error: "the deadline passed" } } });
      const { onChange } = show({ attempts: [attempt("awaiting_approval", waiting())] });
      await userEvent.click(await screen.findByRole("button", { name: "Approve" }));
      expect(await screen.findByRole("alert")).toHaveTextContent("the deadline passed");
      expect(onChange).not.toHaveBeenCalled();
    });
  });

  it("offers the box to whoever may write to the AI, while the attempt is not resolved", () => {
    stubFetch({});
    for (const [state, user, box] of [["escalated", approver, true], ["escalated", viewer, false], ["resolved", approver, false]] as const) {
      const { unmount } = show({ attempts: [attempt(state, cleaned())] }, user);
      expect(Boolean(screen.queryByRole("textbox", { name: "Message the AI" }))).toBe(box);
      unmount();
    }
  });

  describe("the ways forward of a stop", () => {
    const stored = ev("message", { text: "Analyse Docker", username: "alice" }, today(16, 41), { actor_kind: "user", actor_id: "u1", seq: 99 });

    it("sends an option's request as the person's message, and shows it at once", async () => {
      const fetchMock = stubFetch({ "POST /api/remediation/incidents/r2/messages": { status: 201, body: stored } });
      const { onMessage } = show();
      const stop = items().at(-1)!;
      expect(within(stop).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
        "DockerAbout 2.5 GB I cannot read.Analyse",
        "JournalA service logs an error every 10 s.Fix",
        "RestartThe system is waiting for one.Plan",
      ]);
      await userEvent.click(within(stop).getByRole("button", { name: "Analyse: Docker" }));
      const post = fetchMock.mock.calls.find(([, init]) => init?.method === "POST")!;
      expect(JSON.parse(String(post[1]?.body))).toEqual({ text: "Analyse Docker" });
      expect(onMessage).toHaveBeenCalled();
      // Answered: shown like a typed message, and the options no longer take a click.
      const person = items().find((li) => li.textContent?.startsWith("Analyse Docker"))!;
      expect(person).toHaveTextContent("Analyse Dockeralice · 16:41");
      expect(within(stop).queryByRole("button")).not.toBeInTheDocument();
    });

    it("offers no button to someone who cannot write to the AI, nor once resolved", () => {
      stubFetch({});
      for (const [state, user] of [["escalated", viewer], ["resolved", approver]] as const) {
        const { unmount } = show({ attempts: [attempt(state, cleaned())] }, user);
        expect(within(items().at(-1)!).getByText("Docker")).toBeInTheDocument();
        expect(within(items().at(-1)!).queryByRole("button")).not.toBeInTheDocument();
        expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
        unmount();
      }
    });
  });

  it("says under the box what the AI changes alone on this server, as the run status says", () => {
    stubFetch({});
    const run: RemediationRunStatus = {
      alert_incident_id: "a1", attempts: 1, latest_id: "r2", latest_state: "escalated", can_run: false, blocked: "in_progress", reason: null, refusal: null,
      runs_alone: "low_impact",
    };
    show({ run });
    expect(screen.getByRole("textbox", { name: "Message the AI" })).toHaveAccessibleDescription(
      "It checks and applies low-impact fixes on its own; the rest waits for your approval.",
    );
  });

  it("reads events written before the chat fields: the diagnosis's first paragraph, the rest one click away", async () => {
    stubFetch({});
    const events = [
      ...ran("du -sh /var/log", "read_only", today(11, 1)),
      ev("ai_proposal", { diagnosis: "The root disk is at **91 %**: `.deb` files.\n\n- Then <b>check</b> /var/log/*.gz", command: null, stop: "escalate", reason: "Rotate the logs." }, today(11, 3)),
    ];
    show({ attempts: [attempt("escalated", events, { close_code: "ai_escalated" })] });
    const [, work, stop] = items();
    expect(work).toHaveTextContent("AI · 11:01About du -sh /var/log.");
    expect(within(stop!).getAllByText("91 %")[0]!.tagName).toBe("STRONG");
    expect(within(stop!).getAllByText(".deb")[0]!.tagName).toBe("CODE");
    const full = within(stop!).getByText("Full diagnosis").closest("details")!;
    expect(full).not.toHaveAttribute("open");
    expect(full).toHaveTextContent("Then <b>check</b> /var/log/*.gz");
    expect(full).toHaveTextContent("Next: Rotate the logs.");
    expect(stop!.querySelector("b")).toBeNull();
  });

  describe("without the attempt's events (an older server)", () => {
    const status = (fields: Partial<RemediationRunStatus> = {}): RemediationRunStatus => ({
      alert_incident_id: "a1", attempts: 1, latest_id: "r2", latest_state: "escalated", can_run: true, blocked: null, reason: null, refusal: null, ...fields,
    });

    it("shows the diagnosis where no command could run, why, and Run AI again (ADR-0175)", async () => {
      stubFetch({ "POST /api/remediation/alerts/a1/run": { status: 409, body: { error: "an AI remediation of this alert is already running" } } });
      // eslint-disable-next-line @typescript-eslint/no-unused-vars
      const { events, chain, site_name, customer_name, ...row } = attempt("escalated", [], {
        diagnosis: "/var grew 20% in an hour; journald writes most of it.",
        diagnosed_at: today(11, 0),
        ai_advice: "Vacuum the journal.",
        ai_command: "journalctl --vacuum-size=500M",
        diagnosis_only: "commands_off",
        close_code: "commands_off",
        opened_at: today(11, 0),
      });
      const { onChange } = show({ attempts: [row], run: status({ diagnosis_only: "commands_off", refusal: "commands_off" }) });
      expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
      const region = screen.getByRole("region", { name: "Remediation" });
      expect(region).toHaveTextContent("/var grew 20% in an hour; journald writes most of it.");
      expect(within(region).getByText("journalctl --vacuum-size=500M").closest("div")).toHaveTextContent("to run by hand");
      expect(region).toHaveTextContent("nothing ran on the machine");
      expect(region).toHaveTextContent("The AI could not run checks or fixes: AI commands are off on web-01.");
      expect(within(region).getByRole("link", { name: "Turn them on" })).toHaveAttribute("href", expect.stringMatching(/tab=commands$/));
      expect(region).toHaveTextContent("The AI will diagnose only: no command can run there.");
      await userEvent.click(within(region).getByRole("button", { name: "Run AI again" }));
      expect(await screen.findByRole("alert")).toHaveTextContent("already running");
      expect(onChange).not.toHaveBeenCalled();
    });

    it("says why AI cannot run again before anyone clicks", () => {
      stubFetch({});
      show({ run: status({ can_run: false, blocked: "commands_refused", refusal: "commands_off" }) });
      expect(screen.getByRole("button", { name: "Run AI again" })).toBeDisabled();
      expect(screen.getByText(/^Not now: AI commands are off on this server\./)).toBeInTheDocument();
    });

    it("offers the first run on an open alert that never had one", () => {
      stubFetch({});
      show({ attempts: [], run: status({ attempts: 0, latest_id: null, latest_state: null, no_attempt: "too_old" }) });
      expect(screen.getByText(/AI did not look at this alert: it opened more than an hour before AI was on/)).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Run AI" })).toBeEnabled();
      expect(screen.queryByRole("link", { name: "Audit log" })).not.toBeInTheDocument();
    });
  });

  it("shows only once AI ran, or is about to", () => {
    const run = (fields: Partial<RemediationRunStatus>) => ({ alert_incident_id: "a1", attempts: 0, latest_id: null, latest_state: null, can_run: false, blocked: null, reason: null, refusal: null, ...fields });
    expect(showsRemediation([], null)).toBe(false);
    expect(showsRemediation([], run({ blocked: "ai_off", no_attempt: "ai_off" }))).toBe(false);
    expect(showsRemediation([], run({ can_run: true, no_attempt: "too_old" }))).toBe(false);
    expect(showsRemediation([], run({ no_attempt: "soon" }))).toBe(true);
    expect(showsRemediation([earlier], null)).toBe(true);
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    stubFetch({ ...SETTINGS });
    show({}, me({ role: "approver", customer_id: null, site_id: SITE_ID }));
    const region = screen.getByRole("region", { name: "Remédiation" });
    expect(await within(region).findByText("Claude Opus 5.5 · sur web-01")).toBeInTheDocument();
    expect(within(region).getByRole("link", { name: "Journal" })).toBeInTheDocument();
    const thread = screen.getByRole("list", { name: "Conversation avec l’IA" });
    expect(thread.firstElementChild).toHaveTextContent("hier 19:38 · quelqu’un a relancé l’IA");
    expect(region).toHaveTextContent("Vider le cache des paquets");
    expect(within(region).getByText("Réduire le journal à 500\u00a0Mo", { normalizer: (text) => text })).toBeInTheDocument();
    expect(within(region).getByRole("button", { name: "▸ 3 vérifications en lecture" })).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Écrire à l’IA" })).toHaveAttribute("placeholder", "Ex. «\u00a0limite le journal à 500\u00a0Mo\u00a0»");
    expect(screen.getByRole("textbox")).toHaveAccessibleDescription(
      "Elle vérifie seule\u202f; tout ce qui modifie le serveur attend votre accord, sauf vider le cache des paquets et réduire le journal.",
    );
  });
});
