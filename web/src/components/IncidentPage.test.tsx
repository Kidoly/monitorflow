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

    // The banner and the legend say the threshold: no box to say it again.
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

  describe("the chat with the AI", () => {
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

    it("shows when AI ran, in a column beside the rest, and leaves the whole width without it", async () => {
      stubIncident(resolved, escalated);
      const { unmount } = render(<IncidentPage id={ID} />);
      const panel = await screen.findByRole("region", { name: "Remediation" });
      expect(panel).toHaveTextContent("on web-1");
      expect(panel.closest("[data-columns]")).toHaveAttribute("data-columns", "2");
      unmount();

      stubIncident(open(), none, status({ attempts: 0, latest_id: null, latest_state: null, can_run: false, blocked: "ai_off", no_attempt: "ai_off" }));
      render(<IncidentPage id={ID} />);
      const tiles = await screen.findByRole("group", { name: "Summary" });
      await act(() => vi.advanceTimersByTimeAsync(10));
      expect(screen.queryByRole("region", { name: "Remediation" })).not.toBeInTheDocument();
      expect(tiles.closest("[data-columns]")).toHaveAttribute("data-columns", "1");
    });

    it("starts AI from the menu before it has run, with no empty panel", async () => {
      const fetchMock = stubIncident(open(), none, status({ attempts: 0, latest_id: null, latest_state: null, can_run: true, no_attempt: "too_old" }), {
        [RUN]: { status: 201, body: { id: "r1", alert_incident_id: ID, attempt: 1, previous_id: null, state: "open" } },
      });
      render(<IncidentPage id={ID} />);
      const tiles = await screen.findByRole("group", { name: "Summary" });
      expect(tiles.closest("[data-columns]")).toHaveAttribute("data-columns", "1");
      expect(screen.queryByRole("region", { name: "Remediation" })).not.toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "More actions for this incident" }));
      await userEvent.click(screen.getByRole("menuitem", { name: "Run AI" }));
      expect(fetchMock.mock.calls.some(([input, init]) => `${init?.method} ${String(input)}` === RUN)).toBe(true);
    });

    it("runs AI again on an open alert whose last attempt ended, and shows the new one", async () => {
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
      // The earlier attempt is one line, the new one is looking, and no button while it runs.
      expect(await screen.findByText(/· Attempt 1 · Escalated$/)).toBeInTheDocument();
      expect(screen.getByText("The AI is looking into it.")).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Run AI again" })).not.toBeInTheDocument();
    });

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
    const detail = (state: string, events: object[]) => ({
      id: "r1", server_id: "s", hostname: "web-1", alert_incident_id: ID, metric: "m", instance: "", state,
      opened_at: "2026-10-19T11:00:00Z", closed_at: null, max_commands: 3, max_duration_s: 3600, event_count: events.length,
      site_name: "paris", customer_name: "acme", events, chain: { valid: true, events: events.length, broken_at: null, reason: null, head_hash: null },
    });
    const topItems = () => [...screen.getByRole("list", { name: "Conversation with the AI" }).querySelectorAll(":scope > li:not(:first-child)")];

    it("sends a message, shows it, and refreshes every few seconds until the AI answers", async () => {
      let now = detail("escalated", talk);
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

      now = detail("open", [...talk, asked]);
      await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
      expect(await screen.findByText("The AI is looking into it.")).toBeInTheDocument();

      now = detail("awaiting_approval", [...talk, asked, answer]);
      await act(() => vi.advanceTimersByTimeAsync(CHAT_REFRESH_MS));
      await vi.waitFor(() => expect(topItems()[3]).toHaveTextContent("Vacuuming frees 28 GB."));
      // Answered: back to the page's usual pace.
      await act(() => vi.advanceTimersByTimeAsync(100));
      const calls = fetchMock.mock.calls.length;
      await act(() => vi.advanceTimersByTimeAsync(CHAT_REFRESH_MS * 2));
      expect(fetchMock.mock.calls.length).toBe(calls);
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

  const opened: IncidentDetail = { ...incident(), events: resolved.events.slice(0, 1) };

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

describe("IncidentPage header, banner, tiles and timeline", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(NOW);
    setUrl(`/incidents/view/?id=${ID}`);
  });
  afterEach(() => vi.useRealTimers());

  const at = (iso: string) => Date.parse(iso) / 1000;
  const opened = (overrides: Partial<IncidentDetail> = {}): IncidentDetail => ({
    ...incident({ severity: "warning", last_value: 0.82, last_value_at: "2026-10-19T11:58:00Z" }),
    events: resolved.events.slice(0, 1),
    ...overrides,
  });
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
  const banner = () => screen.findByRole("region", { name: /resolve threshold since/ });

  it("says since when the value is back past where it resolves, and resolves it", async () => {
    const done: IncidentDetail = {
      ...opened(),
      state: "resolved",
      resolved_at: "2026-10-19T12:00:00Z",
      events: [
        ...opened().events,
        { id: 5, kind: "resolved", severity: null, value: 0.82, occurred_at: "2026-10-19T12:00:00Z", recorded_at: "2026-10-19T12:00:00Z", details: { reason: "manual", by: "alice" } },
      ],
    };
    const fetchMock = stub(opened({ can_acknowledge: true }), back, {
      [`GET /api/incidents/${ID}`]: [
        { status: 200, body: opened({ can_acknowledge: true }) },
        { status: 200, body: done },
      ],
      [`POST /api/incidents/${ID}/resolve`]: { status: 200, body: done },
    });
    render(<IncidentPage id={ID} />);
    // From the first point of the latest run at or under 83%, the gap of the newest step skipped.
    const region = await banner();
    expect(region).toHaveTextContent(
      `Below the resolve threshold since ${clock("2026-10-19T11:30:00Z")} today82% · warning starts at 85%, resolves at 83% or less.`,
    );
    await userEvent.click(within(region).getByRole("button", { name: "Resolve" }));
    const call = fetchMock.mock.calls.find(([url, init]) => url === `/api/incidents/${ID}/resolve` && init?.method === "POST");
    expect(JSON.parse(String(call?.[1]?.body))).toEqual({});
    // Refreshed: resolved, by whom, and no banner.
    expect(await screen.findByText("Resolved by alice")).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: /resolve threshold since/ })).toBeNull();
  });

  it("shows the server's refusal when resolving fails", async () => {
    stub(opened({ can_acknowledge: true }), back, {
      [`POST /api/incidents/${ID}/resolve`]: { status: 409, body: { error: "already_resolved" } },
    });
    render(<IncidentPage id={ID} />);
    await userEvent.click(within(await banner()).getByRole("button", { name: "Resolve" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("already_resolved");
  });

  it("offers Resolve to whoever may acknowledge, even once acknowledged, and to nobody else", async () => {
    const taken = opened({ acknowledged_by: "bob", acknowledged_at: "2026-10-18T09:00:00Z", can_acknowledge: false });
    stub(taken, back);
    const { unmount } = render(
      <As user={me({ role: "operator", customer_id: null, site_id: SITE_ID })}>
        <IncidentPage id={ID} />
      </As>,
    );
    expect(within(await banner()).getByRole("button", { name: "Resolve" })).toBeEnabled();
    unmount();

    stub(taken, back);
    render(
      <As user={viewer}>
        <IncidentPage id={ID} />
      </As>,
    );
    expect(within(await banner()).queryByRole("button")).toBeNull();
  });

  it("dates the run from yesterday, and above the level for a threshold on low values", async () => {
    const low = opened({
      metric: "monitorflow_memory_available_ratio",
      instance: "",
      last_value: 0.15,
      threshold: { metric: "monitorflow_memory_available_ratio", instance: null, comparison: "<", warning: 0.1, critical: 0.05, duration_s: 600, hysteresis: 0.02 },
    });
    stub(low, [
      [at("2026-10-18T19:00:00Z"), 0.11],
      [at("2026-10-18T19:39:00Z"), 0.14],
      [at("2026-10-19T11:00:00Z"), 0.15],
    ]);
    render(<IncidentPage id={ID} />);
    expect(await screen.findByRole("region", { name: /resolve threshold since/ })).toHaveTextContent(
      `Above the resolve threshold since Yesterday ${clock("2026-10-18T19:39:00Z")}15% · warning starts at 10%, resolves at 12% or more.`,
    );
    expect(screen.getByRole("figure", { name: "Around the incident" })).toHaveTextContent("Resolves at 12% or more");
  });

  it("shows no banner while the value is past the threshold, for a richer rule, or once resolved", async () => {
    const forecast = opened({ kind: "forecast", threshold: { ...incident().threshold, kind: "forecast", window_s: 86_400, target: 1 } });
    for (const detail of [opened({ last_value: 0.84 }), forecast, { ...opened(), state: "resolved" as const, resolved_at: "2026-10-19T11:59:00Z" }]) {
      stub(detail, back);
      const { unmount } = render(<IncidentPage id={ID} />);
      await screen.findByRole("group", { name: "Summary" });
      expect(screen.queryByRole("region", { name: /resolve threshold/ })).toBeNull();
      unmount();
    }
  });

  it("speaks French in the banner", async () => {
    setActiveLocale("fr");
    try {
      stub(opened({ can_acknowledge: true }), back);
      render(<IncidentPage id={ID} />);
      const region = await screen.findByRole("region", { name: /^Sous le seuil de résolution depuis aujourd’hui \d\d:\d\d$/ });
      expect(region).toHaveTextContent("82 % · l’avertissement commence à 85 %, la résolution à 83 % ou moins.");
      expect(within(region).getByRole("button", { name: "Résoudre" })).toBeInTheDocument();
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
