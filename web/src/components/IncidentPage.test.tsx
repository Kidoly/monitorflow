import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { IncidentDetail } from "@/lib/api";
import { setUnauthorizedHandler } from "@/lib/api";
import { setActiveLocale } from "@/i18n/locale";
import { As, me, oneSite, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { SITE_ID, incident } from "@/test/incidents";
import { setUrl } from "@/test/navigation";

import { REFRESH_MS } from "./FleetOverview";
import { CHAT_REFRESH_MS, IncidentPage, snapshotLines } from "./IncidentPage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const NOW = new Date("2026-10-19T12:00:00Z");

const resolved: IncidentDetail = {
  ...incident({ state: "resolved", severity: "warning", resolved_at: "2026-10-19T11:40:00Z" }),
  threshold_now: null,
  events: [
    { id: 1, kind: "opened", severity: "warning", value: 0.87, occurred_at: "2026-10-19T11:00:00Z", recorded_at: "2026-10-19T11:00:01Z", details: {} },
    { id: 2, kind: "escalated", severity: "critical", value: 0.96, occurred_at: "2026-10-19T11:10:00Z", recorded_at: "2026-10-19T11:10:01Z", details: {} },
    // Server clock after a restart: earlier than the event before it, still listed after it.
    { id: 3, kind: "deescalated", severity: "warning", value: 0.9, occurred_at: "2026-10-19T11:05:00Z", recorded_at: "2026-10-19T11:30:00Z", details: {} },
    { id: 4, kind: "resolved", severity: null, value: null, occurred_at: "2026-10-19T11:40:00Z", recorded_at: "2026-10-19T11:40:00Z", details: { reason: "threshold_removed" } },
  ],
};
const ID = resolved.id;

const REMEDIATION = `GET /api/remediation/incidents?alert_incident_id=${ID}&limit=20`;
const RUN_STATUS = `GET /api/remediation/alerts/${ID}`;
const RUN = `POST /api/remediation/alerts/${ID}/run`;
const none = { status: 200, body: { incidents: [], next_cursor: null } };
const noStatus = { status: 404, body: { error: "not found" } };

type Reply = { status: number; body: unknown };

function stubIncident(
  detail: IncidentDetail | Reply,
  remediation: Reply = none,
  run: Reply | Reply[] = noStatus,
  extra: Record<string, Reply | Reply[]> = {},
) {
  const fetchMock = stubFetch({
    [`GET /api/incidents/${ID}`]: "events" in detail ? { status: 200, body: detail } : detail,
    [REMEDIATION]: remediation,
    [RUN_STATUS]: run,
    ...extra,
  });
  fetchMock.mockImplementation(
    ((original) => async (input, init) => {
      if (String(input).startsWith("/api/metrics/query_range")) {
        const series = [{ labels: { instance: "/var" }, points: [[Date.parse("2026-10-19T11:30:00Z") / 1000, 0.9]] }];
        return new Response(JSON.stringify({ query: "…", series }), { status: 200 });
      }
      return original(input, init);
    })(fetchMock.getMockImplementation()!),
  );
  return fetchMock;
}

const rangeCalls = (fetchMock: ReturnType<typeof stubFetch>) =>
  fetchMock.mock.calls
    .map(([input]) => new URL(String(input), "http://localhost"))
    .filter((url) => url.pathname === "/api/metrics/query_range")
    .map((url) => Object.fromEntries(url.searchParams));

const clock = (iso: string) => new Date(iso).toTimeString().slice(0, 5);
/** "19 Oct" in the test's time zone. */
const day = (iso: string) => `${new Date(iso).getDate()} Oct`;
const moment = (iso: string) => `${day(iso)} ${clock(iso)}`;

describe("IncidentPage", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(NOW);
    setUrl(`/incidents/view/?id=${ID}`);
  });
  afterEach(() => vi.useRealTimers());

  it("shows the incident, its tiles, its chart and its timeline in API order", async () => {
    const fetchMock = stubIncident(resolved);
    render(<IncidentPage id={ID} />);
    expect(screen.getByRole("status", { name: "Loading incident" })).toBeInTheDocument();

    const heading = await screen.findByRole("heading", { level: 1 });
    expect(heading).toHaveTextContent("Disk used /var on web-1");
    expect(within(heading).getByRole("link", { name: "web-1" })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/servers\/view\/?\?id=/),
    );
    // "← Incidents" above the title, the severity beside it, one grey line under it.
    expect(screen.getByRole("link", { name: "Incidents" })).toHaveAttribute("href", expect.stringMatching(/^\/incidents\/?$/));
    expect(heading.parentElement).toHaveTextContent(/^Disk used \/var on web-1Resolved$/);
    expect(screen.getByText("was Warning").parentElement).toHaveTextContent(/^was Warning · site paris$/);
    // The host is a link in the title; no second link to it beside.
    expect(screen.getAllByRole("link", { name: /web-1/ })).toHaveLength(1);
    expect(screen.getByRole("link", { name: "View sensor" })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/servers\/sensor\/?\?id=.*&sensor=disk_used_ratio&instance=%2Fvar$/),
    );
    // From 15 minutes before it opened to 15 minutes after it resolved.
    const logs = new URL(screen.getByRole("link", { name: "Logs" }).getAttribute("href")!, "http://x");
    expect(logs.searchParams.get("tab")).toBe("logs");
    expect(logs.searchParams.get("from")).toBe("2026-10-19T10:45:00.000Z");
    expect(logs.searchParams.get("to")).not.toBeNull();
    // The day it opened, the time under it; the duration's largest unit, the next one under it.
    expect(screen.getByRole("group", { name: "Summary" })).toHaveTextContent(
      new RegExp(`^Last value96\\.2%Peak97\\.1%OpenedToday${clock("2026-10-19T11:00:00Z")}Lasted40 min$`),
    );

    // The legend says the threshold: no box to say it again.
    expect(screen.queryByRole("region", { name: "Threshold when it opened" })).toBeNull();

    const timeline = within(screen.getByRole("region", { name: "Timeline" })).getAllByRole("row").slice(1);
    expect(timeline.map((row) => row.textContent)).toEqual([
      `${moment("2026-10-19T11:00:00Z")}Opened as Warning87%`,
      `${moment("2026-10-19T11:10:00Z")}Escalated to Critical96%`,
      `${moment("2026-10-19T11:05:00Z")}De-escalated to Warning90%`,
      `${moment("2026-10-19T11:40:00Z")}Resolved · threshold removed`,
    ]);

    const chart = screen.getByRole("figure", { name: "Around the incident" });
    expect(within(chart).getAllByTestId("chart-threshold")).toHaveLength(2);
    expect(chart).toHaveTextContent(/Warning 85%.*Critical 95%.*Resolves at 83% or less/);
    expect(within(chart).getAllByTestId("chart-marker").map((m) => m.textContent)).toEqual([
      `Opened ${clock("2026-10-19T11:00:00Z")}`,
      `Resolved ${clock("2026-10-19T11:40:00Z")}`,
    ]);
    expect(rangeCalls(fetchMock)[0]).toMatchObject({
      metric: "monitorflow_disk_used_ratio",
      instance: "/var",
      start: "2026-10-19T08:00:00.000Z",
      end: "2026-10-19T12:00:00.000Z",
      step: "120",
    });
    expect(screen.queryByText("AI remediation")).not.toBeInTheDocument();
    await vi.waitFor(() => expect(document.title).toBe("Disk used /var on web-1 · MonitorFlow"));
  });

  it("shows a forecast's time left and expected date, without limits in seconds on the chart", async () => {
    const forecast: IncidentDetail = {
      ...incident({ state: "open", severity: "warning", last_value: 172_800, peak_value: 172_800 }),
      kind: "forecast",
      threshold_now: null,
      expected_at: "2026-10-21T12:00:00Z",
      threshold: {
        metric: "monitorflow_disk_used_ratio", instance: null, comparison: ">=", warning: 259_200, critical: 86_400,
        duration_s: 0, hysteresis: 3600, kind: "forecast", window_s: 86_400, target: 1,
      },
      events: [{ id: 1, kind: "opened", severity: "warning", value: 172_800, occurred_at: "2026-10-19T11:00:00Z", recorded_at: "2026-10-19T11:00:01Z", details: {} }],
    };
    stubIncident(forecast);
    render(<IncidentPage id={ID} />);
    const tiles = await screen.findByRole("group", { name: "Summary" });
    expect(within(tiles).getAllByText("2 d left").length).toBeGreaterThan(0);
    expect(tiles).toHaveTextContent(/Expected.*2026-10-21/);
    expect(screen.getByText(/Warn 3 d before .* reaches 100%/)).toBeInTheDocument();
    expect(screen.getByText(/Expected around 2026-10-21/)).toBeInTheDocument();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    stubIncident(resolved);
    render(<IncidentPage id={ID} />);
    const heading = await screen.findByRole("heading", { level: 1 });
    expect(heading).toHaveTextContent(/ sur web-1$/);
    expect(screen.getByText("était Avertissement").parentElement).toHaveTextContent(/^était Avertissement · site paris$/);
    expect(screen.getByRole("link", { name: "Voir le capteur" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Journaux" })).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Résumé" })).toHaveTextContent(/A duré40 min$/);
    expect(screen.getByRole("figure", { name: "Autour de l’incident" })).toHaveTextContent(
      "Avertissement 85 %Critique 95 %Se résout à 83 % ou moins",
    );
    const timeline = within(screen.getByRole("region", { name: "Chronologie" })).getAllByRole("row").slice(1);
    expect(timeline[0]).toHaveTextContent(/^19 oct\. \d\d:\d\dOuvert en Avertissement87 %$/);
    expect(timeline[1]).toHaveTextContent("Aggravé en Critique");
    expect(screen.getByRole("button", { name: "± 3 j" })).toBeInTheDocument();
  });

  it("says when a notification sent it together with others", async () => {
    const GROUP = "9a3e2c1b-7d4f-4e6a-8b5c-1d2e3f4a5b6c";
    stubIncident({
      ...resolved,
      notification_groups: [
        { id: "11111111-2222-4333-8444-555555555555", incidents: 2, created_at: "2026-10-19T11:00:30Z" },
        { id: GROUP, incidents: 40, created_at: "2026-10-19T11:41:00Z" },
      ],
    });
    render(<IncidentPage id={ID} />);
    // In ⋯, with the count of the last notification's incidents.
    await userEvent.click(await screen.findByRole("button", { name: "More actions for this incident" }));
    expect(screen.getByRole("menuitem", { name: "Show the 40 incidents sent together" })).toHaveAttribute(
      "href",
      expect.stringMatching(new RegExp(`^/incidents/?\\?group=${GROUP}$`)),
    );
  });

  it("says nothing of notifications sent for it alone, and has no ⋯ with nothing in it", async () => {
    stubIncident(resolved);
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText("Timeline")).toBeInTheDocument();
    expect(screen.queryByText(/sent together/)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "More actions for this incident" })).toBeNull();
  });

  it("says nothing of a notification whose other incidents the user does not see", async () => {
    stubIncident({ ...resolved, notification_groups: [{ id: "11111111-2222-4333-8444-555555555555", incidents: 1, created_at: "2026-10-19T11:00:30Z" }] });
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText("Timeline")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "More actions for this incident" })).toBeNull();
  });

  it("widens the window through the URL", async () => {
    const fetchMock = stubIncident(resolved);
    render(<IncidentPage id={ID} />);
    await screen.findByRole("figure", { name: "Around the incident" });
    await userEvent.click(screen.getByRole("button", { name: "± 12 h" }));
    expect(window.location.search).toBe(`?id=${ID}&window=12h`);
    await vi.waitFor(() => expect(rangeCalls(fetchMock)).toHaveLength(2));
    expect(rangeCalls(fetchMock)[1]).toMatchObject({ start: "2026-10-18T23:00:00.000Z" });
  });

  it("shows what the AI remediation loop did, when it did something", async () => {
    stubIncident(resolved, {
      status: 200,
      body: {
        incidents: [{ id: "r1", server_id: "s", hostname: "web-1", alert_incident_id: ID, metric: "m", instance: "", state: "awaiting_approval", opened_at: "2026-10-19T11:00:20Z", closed_at: null, max_commands: 3, max_duration_s: 3600, event_count: 4 }],
        next_cursor: null,
      },
    });
    render(<IncidentPage id={ID} />);
    const line = (await screen.findByText("AI remediation")).parentElement!;
    expect(line).toHaveTextContent(new RegExp(`AI remediation\\s*Awaiting approval\\s*4 events · opened ${clock("2026-10-19T11:00:20Z")}`));
    // Beside the rest, in a column of its own.
    expect(screen.getByRole("region", { name: "AI remediation" }).closest("[data-columns]")).toHaveAttribute("data-columns", "2");
  });

  describe("running AI again (ADR-0165)", () => {
    const open = () => ({ ...resolved, ...incident(), events: resolved.events.slice(0, 1) });
    const attempt = (id: string, state: string, opened: string) => ({
      id, server_id: "s", hostname: "web-1", alert_incident_id: ID, metric: "m", instance: "", state,
      opened_at: opened, closed_at: state === "escalated" ? opened : null, max_commands: 3, max_duration_s: 3600, event_count: 4,
    });
    const escalated = { status: 200, body: { incidents: [attempt("r1", "escalated", "2026-10-19T11:00:20Z")], next_cursor: null } };
    const status = (fields: object) => ({
      status: 200,
      body: { alert_incident_id: ID, attempts: 1, latest_id: "r1", latest_state: "escalated", can_run: true, blocked: null, reason: null, refusal: null, ...fields },
    });

    it("offers it on an open alert whose last attempt ended, and starts one", async () => {
      const started = status({ attempts: 2, latest_id: "r2", latest_state: "open", can_run: false, blocked: "in_progress" });
      const after = { status: 200, body: { incidents: [attempt("r2", "open", "2026-10-19T11:59:00Z"), attempt("r1", "escalated", "2026-10-19T11:00:20Z")], next_cursor: null } };
      const fetchMock = stubIncident(open(), escalated, [status({}), started], {
        [RUN]: { status: 201, body: { id: "r2", alert_incident_id: ID, attempt: 2, previous_id: "r1", state: "open" } },
      });
      fetchMock.mockImplementation(
        ((original) => async (input, init) => {
          // The list once the new attempt exists.
          if (String(input) === REMEDIATION.slice(4) && fetchMock.mock.calls.some(([, i]) => i?.method === "POST")) {
            return new Response(JSON.stringify(after.body), { status: 200 });
          }
          return original(input, init);
        })(fetchMock.getMockImplementation()!),
      );
      render(<IncidentPage id={ID} />);
      const button = await screen.findByRole("button", { name: "Run AI again" });
      expect(button).toBeEnabled();
      await userEvent.click(button);
      expect(fetchMock.mock.calls.some(([input, init]) => `${init?.method} ${String(input)}` === RUN)).toBe(true);
      // The new attempt shows, numbered, with the earlier one under it, and no button while it runs.
      const line = (await screen.findByText(/^Attempt 2 · /)).parentElement!;
      expect(line).toHaveTextContent(/AI remediation\s*Open\s*Attempt 2 · 4 events/);
      const earlier = screen.getByRole("list", { name: "Earlier attempts" });
      expect(within(earlier).getByRole("link")).toHaveTextContent(/^Attempt 1: escalated, opened /);
      expect(within(earlier).getByRole("link")).toHaveAttribute("href", expect.stringMatching(/^\/remediation\/audit\/?\?incident=r1$/));
      expect(screen.queryByRole("button", { name: "Run AI again" })).not.toBeInTheDocument();
    });

    it("says why it cannot run before anyone clicks", async () => {
      stubIncident(open(), escalated, status({ can_run: false, blocked: "commands_refused", refusal: "commands_off", reason: "AI commands are off" }));
      render(<IncidentPage id={ID} />);
      expect(await screen.findByRole("button", { name: "Run AI again" })).toBeDisabled();
      expect(
        screen.getByText("Not now: AI commands are off on this server. The Commands tab of its page turns them on, or gives the line to run there."),
      ).toBeInTheDocument();
    });

    it("says AI is off", async () => {
      stubIncident(open(), escalated, status({ can_run: false, blocked: "ai_off" }));
      render(<IncidentPage id={ID} />);
      expect(await screen.findByRole("button", { name: "Run AI again" })).toBeDisabled();
      expect(screen.getByText(/^AI is off\./)).toBeInTheDocument();
    });

    it("offers nothing while an attempt runs, to someone who may not, or once resolved", async () => {
      for (const [detail, run] of [
        [open(), status({ can_run: false, blocked: "in_progress" })],
        [open(), status({ can_run: false, blocked: "role" })],
        [resolved, status({})],
      ] as const) {
        stubIncident(detail, escalated, run);
        const { unmount } = render(<IncidentPage id={ID} />);
        await screen.findByText("AI remediation");
        expect(screen.queryByRole("button", { name: /Run AI/ })).not.toBeInTheDocument();
        unmount();
      }
    });

    it("offers the first run on an open alert that never had one", async () => {
      stubIncident(open(), none, status({ attempts: 0, latest_id: null, latest_state: null }));
      render(<IncidentPage id={ID} />);
      expect(await screen.findByRole("button", { name: "Run AI" })).toBeEnabled();
    });

    it("shows the server's refusal when starting fails", async () => {
      stubIncident(open(), escalated, status({}), {
        [RUN]: { status: 409, body: { error: "an AI remediation of this alert is already running or waiting for approval" } },
      });
      render(<IncidentPage id={ID} />);
      await userEvent.click(await screen.findByRole("button", { name: "Run AI again" }));
      expect(await screen.findByRole("alert")).toHaveTextContent("already running or waiting for approval");
    });

    it("shows the AI's diagnosis where no command could run, with why and the way to change it (ADR-0175)", async () => {
      const diagnosed = {
        ...attempt("r1", "escalated", "2026-10-19T11:00:20Z"),
        event_count: 4,
        diagnosis: "/var grew 20% in an hour; journald writes most of it.",
        diagnosed_at: "2026-10-19T11:00:25Z",
        ai_advice: "Vacuum the journal and cap its size.",
        ai_command: "journalctl --vacuum-size=500M",
        diagnosis_only: "commands_off",
        close_code: "commands_off",
      };
      stubIncident(open(), { status: 200, body: { incidents: [diagnosed], next_cursor: null } }, status({ diagnosis_only: "commands_off", refusal: "commands_off" }));
      render(<IncidentPage id={ID} />);
      const region = await screen.findByRole("region", { name: "AI remediation" });
      expect(within(region).getByText("Diagnosed")).toBeInTheDocument();
      expect(within(region).getByText("AI diagnosis")).toBeInTheDocument();
      expect(within(region).getByText(diagnosed.diagnosis)).toBeInTheDocument();
      expect(region).toHaveTextContent("Next: Vacuum the journal and cap its size.");
      expect(region).toHaveTextContent("Command to run by hand, not run by AI: journalctl --vacuum-size=500M");
      expect(region).toHaveTextContent("nothing ran on the machine");
      expect(region).toHaveTextContent("The AI could not run checks or fixes: AI commands are off on web-1.");
      expect(within(region).getByRole("link", { name: "Turn them on" })).toHaveAttribute(
        "href",
        expect.stringMatching(/^\/servers\/view\/?\?id=.+&tab=commands$/),
      );
      expect(region).toHaveTextContent("The AI will diagnose only: no command can run there.");
      expect(within(region).getByRole("button", { name: "Run AI again" })).toBeEnabled();
    });

    it("says why AI did nothing, and leaves the whole width to the incident without AI", async () => {
      stubIncident(open(), none, status({ attempts: 0, latest_id: null, latest_state: null, can_run: false, blocked: "ai_off", no_attempt: "ai_off" }));
      const { unmount } = render(<IncidentPage id={ID} />);
      const tiles = await screen.findByRole("group", { name: "Summary" });
      expect(screen.queryByRole("region", { name: "AI remediation" })).toBeNull();
      expect(tiles.closest("[data-columns]")).toHaveAttribute("data-columns", "1");
      unmount();

      stubIncident(open(), none, status({ attempts: 0, latest_id: null, latest_state: null, no_attempt: "too_old" }));
      render(<IncidentPage id={ID} />);
      expect(await screen.findByText(/AI did not look at this alert: it opened more than an hour before AI was on/)).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Run AI" })).toBeEnabled();
    });

    it("says why an attempt ended, with where to fix it", async () => {
      const failed = {
        ...attempt("r1", "failed", "2026-10-19T11:00:20Z"),
        closed_at: "2026-10-19T11:00:30Z",
        close_code: "ai_failed",
        close_detail: "401 Unauthorized",
        close_reason: "the AI provider failed: 401 Unauthorized",
      };
      stubIncident(open(), { status: 200, body: { incidents: [failed], next_cursor: null } }, status({ latest_state: "failed" }));
      render(<IncidentPage id={ID} />);
      const region = await screen.findByRole("region", { name: "AI remediation" });
      expect(region).toHaveTextContent("The AI provider failed: 401 Unauthorized.");
      expect(within(region).getByRole("link", { name: "Check Settings › AI" })).toHaveAttribute("href", expect.stringMatching(/^\/settings\/ai\/?$/));
    });

    it("does not repeat the AI's words when it handed over", async () => {
      const handed = {
        ...attempt("r1", "escalated", "2026-10-19T11:00:20Z"),
        diagnosis: "Logs fill /var.",
        ai_advice: "Rotate the logs.",
        close_code: "ai_escalated",
        close_detail: "Rotate the logs.",
        close_reason: "the AI escalated: Rotate the logs.",
      };
      stubIncident(open(), { status: 200, body: { incidents: [handed], next_cursor: null } }, status({}));
      render(<IncidentPage id={ID} />);
      const region = await screen.findByRole("region", { name: "AI remediation" });
      expect(region).toHaveTextContent("The AI handed the incident to a person.");
      expect(within(region).getAllByText(/Rotate the logs/)).toHaveLength(1);
      expect(within(region).getAllByRole("link", { name: "See what the AI did" })).toHaveLength(1);
    });

    it("draws the AI's Markdown as bold, code and lists, never as HTML (ADR-0181)", async () => {
      const handed = {
        ...attempt("r1", "escalated", "2026-10-19T11:00:20Z"),
        diagnosis: "The root disk is at **91 %**: 4.6 GB of `.deb` files in `/var/cache/apt/archives`.",
        ai_advice: "- Run `monitorflow-root clean-package-cache`\n- Then <b>check</b> /var/log/*.gz",
        close_code: "ai_escalated",
        close_detail: "x",
        close_reason: "the AI escalated: x",
      };
      stubIncident(open(), { status: 200, body: { incidents: [handed], next_cursor: null } }, status({}));
      render(<IncidentPage id={ID} />);
      const region = await screen.findByRole("region", { name: "AI remediation" });
      expect((await within(region).findByText("91 %")).tagName).toBe("STRONG");
      expect(within(region).getByText("/var/cache/apt/archives").tagName).toBe("CODE");
      expect(within(region).getByText("monitorflow-root clean-package-cache").closest("li")).not.toBeNull();
      expect(region).toHaveTextContent("Next:");
      expect(region).not.toHaveTextContent("**");
      expect(region).toHaveTextContent("Then <b>check</b> /var/log/*.gz");
      expect(region.querySelector("b")).toBeNull();
    });

    it("words it in French", async () => {
      setActiveLocale("fr");
      try {
        stubIncident(open(), escalated, status({}));
        render(<IncidentPage id={ID} />);
        expect(await screen.findByRole("button", { name: "Relancer l’IA" })).toBeEnabled();
      } finally {
        setActiveLocale("en");
      }
    });
  });

  describe("the conversation with the AI", () => {
    const open = () => ({ ...resolved, ...incident(), events: resolved.events.slice(0, 1) });
    const list = { status: 200, body: { incidents: [{ id: "r1", state: "open" }], next_cursor: null } };
    const approver = me({ role: "approver", customer_id: null, site_id: SITE_ID });
    const ev = (seq: number, kind: string, payload: object, minute: string) => ({
      seq, kind, actor_kind: kind === "message" ? "user" : "ai", actor_id: "u1", payload, created_at: `2026-10-19T11:${minute}:00Z`, prev_hash: "", hash: "",
    });
    const asked = ev(5, "message", { text: "Vacuum it to 500M.\nKeep the rest.", username: "alice" }, "10");
    const answer = ev(6, "ai_proposal", { diagnosis: "Vacuuming frees 28 GB.", reasoning: "As asked.", command: "journalctl --vacuum-size=500M" }, "11");
    const talk = [
      ev(1, "context_sent", {}, "00"),
      ev(2, "ai_proposal", { diagnosis: "journald fills /var.", reasoning: "See how much.", command: "journalctl --disk-usage" }, "01"),
      ev(3, "command_result", { exit_code: 0, duration_ms: 20, stdout: "Journals take up 29G.", stderr: "" }, "02"),
      ev(4, "ai_proposal", { diagnosis: "The journal holds 29 GB.", command: null, stop: "escalate", reason: "Vacuum it." }, "03"),
    ];
    const detail = (state: string, events: object[], latest: object) => ({
      id: "r1", server_id: "s", hostname: "web-1", alert_incident_id: ID, metric: "m", instance: "", state,
      opened_at: "2026-10-19T11:00:00Z", closed_at: null, max_commands: 3, max_duration_s: 3600, event_count: events.length,
      site_name: "paris", customer_name: "acme", events, chain: { valid: true, events: events.length, broken_at: null, reason: null, head_hash: null }, ...latest,
    });
    const stop = { diagnosis: "The journal holds 29 GB.", diagnosed_at: "2026-10-19T11:03:00Z", ai_advice: "Vacuum it." };
    const answered = { diagnosis: "Vacuuming frees 28 GB.", diagnosed_at: "2026-10-19T11:11:00Z", ai_advice: "As asked.", ai_command: "journalctl --vacuum-size=500M" };
    const topItems = () => [...screen.getByRole("list", { name: "Conversation with the AI" }).querySelectorAll(":scope > li")];

    it("shows the AI's steps, what became of their commands and people's messages, oldest first", async () => {
      stubIncident(open(), list, noStatus, {
        "GET /api/remediation/incidents/r1": { status: 200, body: detail("awaiting_approval", [...talk, asked, answer], answered) },
      });
      render(<IncidentPage id={ID} />);
      await screen.findByRole("list", { name: "Conversation with the AI" });
      const items = topItems();
      expect(items.map((li) => li.textContent)).toEqual([
        expect.stringMatching(/^AI · .*journald fills \/var\.Next: See how much\.Command proposed: journalctl --disk-usage Command result · Exit code 0, 20 msOutput/),
        expect.stringMatching(/^AI · .*The journal holds 29 GB\.Next: Vacuum it\.$/),
        `alice · ${clock("2026-10-19T11:10:00Z")}Vacuum it to 500M.\nKeep the rest.`,
        expect.stringMatching(/^AI diagnosis · .*Vacuuming frees 28 GB\.Next: As asked\.Command proposed: journalctl --vacuum-size=500M Waiting for approvalWritten by the AI/),
      ]);
      const output = within(items[0]! as HTMLElement).getByText("Journals take up 29G.").closest("details")!;
      expect(output).not.toHaveAttribute("open");
      expect(within(output).getByText("Output")).toBeInTheDocument();
      expect(screen.getAllByRole("link", { name: "See what the AI did" })).toHaveLength(1);
    });

    it("sends a message, shows it, and refreshes every few seconds until the AI answers", async () => {
      let now = detail("escalated", talk, stop);
      const fetchMock = stubIncident(open(), list, noStatus, {
        "POST /api/remediation/incidents/r1/messages": { status: 201, body: asked },
      });
      fetchMock.mockImplementation(
        ((original) => async (input, init) =>
          String(input) === "/api/remediation/incidents/r1" ? new Response(JSON.stringify(now), { status: 200 }) : original(input, init))(
          fetchMock.getMockImplementation()!,
        ),
      );
      render(
        <As user={approver}>
          <IncidentPage id={ID} />
        </As>,
      );
      const box = await screen.findByRole("textbox", { name: "Message the AI" });
      expect(topItems()).toHaveLength(2);
      await userEvent.type(box, "Vacuum it to 500M.{Shift>}{Enter}{/Shift}Keep the rest.{Enter}");
      const post = fetchMock.mock.calls.find(([, init]) => init?.method === "POST")!;
      expect(JSON.parse(String(post[1]?.body))).toEqual({ text: "Vacuum it to 500M.\nKeep the rest." });
      // Shown at once, before the incident's events bring it.
      await vi.waitFor(() => expect(topItems()).toHaveLength(3));
      expect(topItems()[2]).toHaveTextContent("alice");

      now = detail("open", [...talk, asked], stop);
      await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
      expect(await screen.findByText("The AI is looking into it.")).toBeInTheDocument();
      expect(topItems()).toHaveLength(3);

      now = detail("awaiting_approval", [...talk, asked, answer], answered);
      await act(() => vi.advanceTimersByTimeAsync(CHAT_REFRESH_MS));
      await vi.waitFor(() => expect(topItems()).toHaveLength(4));
      expect(topItems()[3]).toHaveTextContent("Vacuuming frees 28 GB.");
      // Answered: back to the page's usual pace.
      await act(() => vi.advanceTimersByTimeAsync(100));
      const calls = fetchMock.mock.calls.length;
      await act(() => vi.advanceTimersByTimeAsync(CHAT_REFRESH_MS * 2));
      expect(fetchMock.mock.calls.length).toBe(calls);
    });

    it("offers no box once the attempt is resolved, nor to someone who cannot approve there", async () => {
      for (const [state, user] of [["resolved", approver], ["escalated", viewer]] as const) {
        stubIncident(open(), list, noStatus, { "GET /api/remediation/incidents/r1": { status: 200, body: detail(state, talk, stop) } });
        const { unmount } = render(
          <As user={user}>
            <IncidentPage id={ID} />
          </As>,
        );
        await screen.findByRole("list", { name: "Conversation with the AI" });
        expect(screen.queryByRole("textbox", { name: "Message the AI" })).not.toBeInTheDocument();
        unmount();
      }
    });
  });

  it("refreshes an open incident and stops once it is resolved", async () => {
    const open = { ...resolved, ...incident(), events: resolved.events.slice(0, 1) };
    const fetchMock = stubIncident(open);
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText("site paris")).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Summary" })).toHaveTextContent(/OpenedToday\d\d:\d\dDuration1 h$/);
    // Its opening alone has its line too.
    expect(within(screen.getByRole("region", { name: "Timeline" })).getAllByRole("row")).toHaveLength(2);
    expect(screen.getAllByTestId("chart-marker").map((m) => m.textContent)).toEqual([`Opened ${clock("2026-10-19T11:00:00Z")}`, "Now · open"]);

    fetchMock.mockClear();
    stubIncident(resolved);
    await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
    expect(await screen.findByText(/was Warning/)).toBeInTheDocument();
    const calls = vi.mocked(fetch).mock.calls.length;
    await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS * 2));
    expect(vi.mocked(fetch).mock.calls.length).toBe(calls);
  });

  it("says when the incident does not exist", async () => {
    stubIncident({ status: 404, body: { error: "not found" } });
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText("Incident not found")).toBeInTheDocument();
  });

  it("does not call the API without a valid ID", () => {
    const fetchMock = stubFetch({});
    render(<IncidentPage id="../servers" />);
    expect(screen.getByText("Incident not found")).toBeInTheDocument();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("shows backend errors and leaves a 401 to the login redirect", async () => {
    stubIncident({ status: 500, body: { error: "internal error" } });
    const { unmount } = render(<IncidentPage id={ID} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("could not handle the request");
    unmount();

    stubIncident({ status: 401, body: { error: "authentication required" } });
    const toLogin = vi.fn();
    const restore = setUnauthorizedHandler(toLogin);
    render(<IncidentPage id={ID} />);
    await vi.waitFor(() => expect(toLogin).toHaveBeenCalledOnce());
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    restore();
  });
});

describe("snapshotLines", () => {
  it("draws the values the snapshot has", () => {
    expect(snapshotLines({ ...incident().threshold, warning: null })).toEqual([
      { severity: "critical", value: 0.95, label: "Critical" },
    ]);
  });
});

describe("IncidentPage acknowledgement", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(NOW);
    setUrl(`/incidents/view/?id=${ID}`);
  });
  afterEach(() => vi.useRealTimers());

  const opened: IncidentDetail = { ...incident(), threshold_now: incident().threshold, events: resolved.events.slice(0, 1) };

  it("acknowledges, and says who will be told next until then", async () => {
    const waiting: IncidentDetail = {
      ...opened,
      can_acknowledge: true,
      follow_up: {
        state: "waiting",
        stop_reason: null,
        step: 0,
        steps: 2,
        started_at: "2026-10-19T11:58:00Z",
        next_at: "2026-10-19T12:13:00Z",
        next: ["bob", "Slack #ops"],
        policy: "default",
      },
    };
    const acknowledged: IncidentDetail = {
      ...opened,
      acknowledged_by: "alice",
      acknowledged_at: "2026-10-19T12:01:00Z",
      acknowledged_via: "link",
      events: [
        ...opened.events,
        { id: 9, kind: "acknowledged", severity: "critical", value: null, occurred_at: "2026-10-19T12:01:00Z", recorded_at: "2026-10-19T12:01:00Z", details: { username: "alice", via: "link" } },
        { id: 8, kind: "followed_up", severity: "critical", value: null, occurred_at: "2026-10-19T11:59:00Z", recorded_at: "2026-10-19T11:59:00Z", details: { minutes: 15, told: ["bob", "Slack #ops"] } },
      ],
    };
    const fetchMock = stubFetch({
      [`GET /api/incidents/${ID}`]: [
        { status: 200, body: waiting },
        { status: 200, body: acknowledged },
      ],
      [REMEDIATION]: none,
      "POST /api/incidents/acknowledge": { status: 200, body: { acknowledged: [ID] } },
    });
    fetchMock.mockImplementation(
      ((original) => async (input, init) => {
        if (String(input).startsWith("/api/metrics/query_range")) {
          return new Response(JSON.stringify({ query: "…", series: [] }), { status: 200 });
        }
        return original(input, init);
      })(fetchMock.getMockImplementation()!),
    );
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText(/^bob and Slack #ops will be told at .* if nobody acknowledges\.$/)).toBeInTheDocument();
    // The follow-up line says what acknowledging stops: no second explanation.
    expect(screen.queryByText("Says you are on it: nobody else is told next.")).toBeNull();
    await user.click(screen.getByRole("button", { name: "Acknowledge" }));
    // A note, in place and optional (ADR-0177).
    const field = () => screen.getByRole("textbox", { name: "What are you doing about it? (optional)" });
    expect(field()).toHaveFocus();
    expect(field()).not.toBeRequired();
    const confirm = within(screen.getByRole("form", { name: "Acknowledge" })).getByRole("button", { name: "Acknowledge" });
    expect(confirm).toBeEnabled();
    await user.type(field(), "  Replacing the disk ");
    await user.click(confirm);
    // The grey line says who and when, the timeline the same with the rest.
    expect(await screen.findByText(`acknowledged by alice at ${clock("2026-10-19T12:01:00Z")}`)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Acknowledge" })).not.toBeInTheDocument();
    expect(screen.getByText("Acknowledged by alice")).toBeInTheDocument();
    expect(screen.getByText("Not acknowledged after 15 minutes: told bob and Slack #ops")).toBeInTheDocument();
    const call = fetchMock.mock.calls.find(([url]) => url === "/api/incidents/acknowledge");
    expect(JSON.parse(String(call?.[1]?.body))).toEqual({ incident_ids: [ID], note: "Replacing the disk" });
  });

  it("names no site while there is only one", async () => {
    stubIncident(resolved);
    render(
      <As user={oneSite(viewer)}>
        <IncidentPage id={ID} />
      </As>,
    );
    expect(await screen.findByText(/^was Warning$/)).toBeInTheDocument();
    expect(screen.queryByText(/site paris/)).toBeNull();
  });

  it("says when warnings are not followed up and when everyone was told", async () => {
    stubIncident({ ...opened, severity: "warning" });
    const { unmount } = render(<IncidentPage id={ID} />);
    expect(await screen.findByText("Warnings are not followed up.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Acknowledge" })).not.toBeInTheDocument();
    unmount();
    stubIncident({
      ...opened,
      follow_up: { state: "stopped", stop_reason: "finished", step: 1, steps: 1, started_at: "2026-10-19T11:00:00Z", next_at: null, next: [], policy: "default" },
    });
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText("Everyone in the follow-up was told; nobody acknowledged.")).toBeInTheDocument();
  });
});

describe("IncidentPage header, the rule in force, tiles and timeline", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(NOW);
    setUrl(`/incidents/view/?id=${ID}`);
  });
  afterEach(() => vi.useRealTimers());

  const at = (iso: string) => Date.parse(iso) / 1000;
  const opened = (overrides: Partial<IncidentDetail> = {}): IncidentDetail => {
    const detail = {
      ...incident({ severity: "warning", last_value: 0.82, last_value_at: "2026-10-19T11:58:00Z" }),
      events: resolved.events.slice(0, 1),
      ...overrides,
    };
    // Judged by the rule it opened under, unless a test changes it.
    return { threshold_now: detail.threshold, ...detail };
  };
  /** The incident, and `points` for its chart. */
  function stub(detail: IncidentDetail, points: [number, number | null][], extra: Record<string, Reply | Reply[]> = {}) {
    const fetchMock = stubFetch({ [`GET /api/incidents/${ID}`]: { status: 200, body: detail }, [REMEDIATION]: none, [RUN_STATUS]: noStatus, ...extra });
    fetchMock.mockImplementation(
      ((original) => async (input, init) => {
        if (String(input).startsWith("/api/metrics/query_range")) {
          return new Response(JSON.stringify({ query: "…", series: [{ labels: { instance: "/var" }, points }] }), { status: 200 });
        }
        return original(input, init);
      })(fetchMock.getMockImplementation()!),
    );
    return fetchMock;
  }
  const back: [number, number | null][] = [
    [at("2026-10-19T11:20:00Z"), 0.9],
    [at("2026-10-19T11:30:00Z"), 0.83],
    [at("2026-10-19T11:40:00Z"), 0.82],
    [at("2026-10-19T11:50:00Z"), null],
  ];
  const lowered = { ...incident().threshold, warning: 0.8, critical: 0.9 };
  const RESOLVE = `POST /api/incidents/${ID}/resolve`;
  const still = () => screen.queryByText(/^Still at /);
  async function chooseResolve() {
    await userEvent.click(await screen.findByRole("button", { name: "More actions for this incident" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Resolve" }));
    return screen.getByRole("form", { name: "Resolve this incident?" });
  }

  it("says the value is still past the threshold of its severity, and where it resolves", async () => {
    stub(opened({ last_value: 0.86 }), back);
    const { unmount } = render(<IncidentPage id={ID} />);
    expect(await screen.findByText("Still at Warning · 86% · above the 85% threshold · resolves at 83% or less")).toBeInTheDocument();
    unmount();

    stub(opened({ severity: "critical", last_value: 0.96 }), back);
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText("Still at Critical · 96% · above the 95% threshold · resolves at 83% or less")).toBeInTheDocument();
  });

  it("says it below the threshold for one on low values", async () => {
    const memory = { metric: "monitorflow_memory_available_ratio", instance: null, comparison: "<" as const, warning: 0.1, critical: 0.05, duration_s: 600, hysteresis: 0.02 };
    stub(opened({ metric: memory.metric, instance: "", last_value: 0.08, threshold: memory }), back);
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText("Still at Warning · 8% · below the 10% threshold · resolves at 12% or more")).toBeInTheDocument();
    expect(screen.getByRole("figure", { name: "Around the incident" })).toHaveTextContent("Resolves at 12% or more");
  });

  it("judges by the rule in force, and says the thresholds changed since it opened", async () => {
    stub(opened({ threshold_now: lowered }), back);
    render(<IncidentPage id={ID} />);
    // 82% is under the 85% it opened at, still over the 80% in force.
    expect(await screen.findByText("Still at Warning · 82% · above the 80% threshold · resolves at 78% or less")).toBeInTheDocument();
    const chart = screen.getByRole("figure", { name: "Around the incident" });
    expect(chart).toHaveTextContent("Warning 80%Critical 90%Resolves at 78% or less");
    expect(within(chart).getByText("Thresholds changed since it opened (85% and 95% then)")).toBeInTheDocument();
  });

  it("names only the levels it opened with", async () => {
    stub(opened({ threshold: { ...incident().threshold, critical: null }, threshold_now: lowered }), back);
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText("Thresholds changed since it opened (85% then)")).toBeInTheDocument();
  });

  it("says nothing more once back under the threshold, for a richer rule, or once resolved", async () => {
    const forecast = opened({ kind: "forecast", threshold: { ...incident().threshold, kind: "forecast", window_s: 86_400, target: 1 } });
    const done = { ...opened({ last_value: 0.9 }), state: "resolved" as const, resolved_at: "2026-10-19T11:59:00Z" };
    for (const detail of [opened(), forecast, done]) {
      stub(detail, back);
      const { unmount } = render(<IncidentPage id={ID} />);
      await screen.findByRole("group", { name: "Summary" });
      expect(still()).toBeNull();
      expect(screen.queryByText(/^Thresholds changed/)).toBeNull();
      unmount();
    }
  });

  it("resolves from the menu, saying a new incident opens while the value is still past the threshold", async () => {
    const now = opened({ can_acknowledge: true, last_value: 0.86 });
    const done: IncidentDetail = {
      ...now,
      state: "resolved",
      resolved_at: "2026-10-19T12:00:00Z",
      events: [
        ...now.events,
        { id: 5, kind: "resolved", severity: null, value: null, occurred_at: "2026-10-19T12:00:00Z", recorded_at: "2026-10-19T12:00:00Z", details: { reason: "manual", by: "alice" } },
      ],
    };
    const fetchMock = stub(now, back, {
      [`GET /api/incidents/${ID}`]: [
        { status: 200, body: now },
        { status: 200, body: done },
      ],
      [RESOLVE]: { status: 200, body: done },
    });
    render(<IncidentPage id={ID} />);
    const box = await chooseResolve();
    expect(box).toHaveTextContent("Resolve this incident? The value is still past the threshold: a new incident will open in 5 min.");
    await userEvent.click(within(box).getByRole("button", { name: "Resolve" }));
    const call = fetchMock.mock.calls.find(([url, init]) => url === `/api/incidents/${ID}/resolve` && init?.method === "POST");
    expect(JSON.parse(String(call?.[1]?.body))).toEqual({});
    // Refreshed: resolved, by whom, and nothing left to resolve.
    expect(await screen.findByText("Resolved by alice")).toBeInTheDocument();
    expect(screen.queryByRole("form", { name: "Resolve this incident?" })).toBeNull();
    expect(still()).toBeNull();
  });

  it("says when a new incident opens: by the rule in force, at once, for an offline server, or not at all", async () => {
    const cases: [IncidentDetail, string][] = [
      // Back under the 85% it opened at, still over the 80% in force, which waits 10 min.
      [opened({ can_acknowledge: true, threshold_now: { ...lowered, duration_s: 600 } }), "a new incident will open in 10 min."],
      [opened({ can_acknowledge: true, last_value: 0.9, threshold_now: { ...incident().threshold, duration_s: 0 } }), "a new incident will open at the next measurement."],
      [
        opened({ can_acknowledge: true, metric: "offline", instance: "", threshold: { ...incident().threshold, metric: "offline" } }),
        "The server is offline: a new incident will open in 30 s if it still does not answer.",
      ],
    ];
    for (const [detail, words] of cases) {
      stub(detail, back);
      const { unmount } = render(<IncidentPage id={ID} />);
      expect(await chooseResolve()).toHaveTextContent(words);
      unmount();
    }
    // Back under the threshold, or no rule judging it any more: only the question.
    for (const detail of [opened({ can_acknowledge: true }), opened({ can_acknowledge: true, last_value: 0.9, threshold_now: null })]) {
      stub(detail, back);
      const { unmount } = render(<IncidentPage id={ID} />);
      expect(await chooseResolve()).toHaveTextContent(/^Resolve this incident\?\s*CancelResolve$/);
      unmount();
    }
  });

  it("says when it was already resolved, and refreshes", async () => {
    const fetchMock = stub(opened({ can_acknowledge: true }), back, {
      [RESOLVE]: { status: 409, body: { error: "already_resolved", code: "already_resolved" } },
    });
    render(<IncidentPage id={ID} />);
    const reads = () => fetchMock.mock.calls.filter(([url, init]) => url === `/api/incidents/${ID}` && (init?.method ?? "GET") === "GET").length;
    const before = reads();
    await userEvent.click(within(await chooseResolve()).getByRole("button", { name: "Resolve" }));
    expect(await screen.findByRole("status")).toHaveTextContent("This incident is already resolved.");
    expect(screen.queryByRole("form", { name: "Resolve this incident?" })).toBeNull();
    await vi.waitFor(() => expect(reads()).toBeGreaterThan(before));
  });

  it("keeps the confirmation open with the server's refusal", async () => {
    stub(opened({ can_acknowledge: true }), back, { [RESOLVE]: { status: 400, body: { error: "Not allowed here." } } });
    render(<IncidentPage id={ID} />);
    const box = await chooseResolve();
    await userEvent.click(within(box).getByRole("button", { name: "Resolve" }));
    expect(await within(box).findByRole("alert")).toHaveTextContent("Not allowed here.");
  });

  it("offers Resolve to whoever may acknowledge, even once acknowledged, and to nobody else", async () => {
    const taken = opened({ acknowledged_by: "bob", acknowledged_at: "2026-10-18T09:00:00Z", can_acknowledge: false });
    stub(taken, back);
    const { unmount } = render(
      <As user={me({ role: "operator", customer_id: null, site_id: SITE_ID })}>
        <IncidentPage id={ID} />
      </As>,
    );
    await chooseResolve();
    unmount();

    stub(taken, back);
    render(
      <As user={viewer}>
        <IncidentPage id={ID} />
      </As>,
    );
    await screen.findByRole("group", { name: "Summary" });
    expect(screen.queryByRole("button", { name: "More actions for this incident" })).toBeNull();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    try {
      stub(opened({ can_acknowledge: true, threshold_now: lowered }), back);
      render(<IncidentPage id={ID} />);
      expect(await screen.findByText("Toujours en avertissement · 82 % · au-dessus du seuil de 80 % · se résout à 78 % ou moins")).toBeInTheDocument();
      expect(screen.getByText("Seuils modifiés depuis l’ouverture (85 % et 95 % à l’ouverture)")).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Autres actions pour cet incident" }));
      await userEvent.click(screen.getByRole("menuitem", { name: "Résoudre" }));
      expect(screen.getByRole("form", { name: "Résoudre cet incident\u202f?" }).textContent).toContain(
        "La valeur dépasse toujours le seuil\u00a0: un nouvel incident s’ouvrira dans 5 min.",
      );
    } finally {
      setActiveLocale("en");
    }
  });

  it("puts the day it opened over its time, and days over hours", async () => {
    stub(opened({ opened_at: "2026-09-04T00:08:00Z" }), back);
    render(<IncidentPage id={ID} />);
    const tiles = await screen.findByRole("group", { name: "Summary" });
    const start = new Date("2026-09-04T00:08:00Z");
    expect(tiles).toHaveTextContent(`Opened${start.getDate()} Sep${clock("2026-09-04T00:08:00Z")}Duration45 d11 h`);
  });

  it("says who acknowledged and the silence in the grey line, and keeps the note in the timeline", async () => {
    stub(
      opened({
        last_value: 0.9,
        acknowledged_by: "alice",
        acknowledged_at: "2026-10-18T09:00:00Z",
        silenced_until: "2026-10-19T14:00:00Z",
        events: [
          ...resolved.events.slice(0, 1),
          { id: 7, kind: "acknowledged", severity: "warning", value: null, occurred_at: "2026-10-18T09:00:00Z", recorded_at: "2026-10-18T09:00:00Z", details: { username: "alice", note: "Replacing the disk" } },
        ],
      }),
      back,
    );
    render(<IncidentPage id={ID} />);
    const line = (await screen.findByText("site paris")).parentElement!;
    expect(line).toHaveTextContent(`site paris · acknowledged by alice on 18 Oct · silenced until ${clock("2026-10-19T14:00:00Z")}`);
    const rows = within(screen.getByRole("region", { name: "Timeline" })).getAllByRole("row").slice(1);
    expect(rows[1]).toHaveTextContent(/^18 Oct \d\d:\d\dAcknowledged by alice · Replacing the disk$/);
    expect(within(rows[1]!).getByText("Acknowledged by alice")).toBeInTheDocument();
  });

  it("names the incident that speaks for it under the title, and leads to it from ⋯", async () => {
    const PARENT = "2e7b9c1d-4f5a-4b6c-8d7e-9f0a1b2c3d4e";
    stub(opened({ hidden_by: PARENT }), back);
    render(<IncidentPage id={ID} />);
    expect(await screen.findByText(/^Nobody was told of this incident/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "More actions for this incident" }));
    expect(screen.getByRole("menuitem", { name: "See the incident that speaks for it" })).toHaveAttribute(
      "href",
      expect.stringMatching(new RegExp(`^/incidents/view/?\\?id=${PARENT}$`)),
    );
  });
});
