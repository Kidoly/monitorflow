import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { CheckRecommendation, DiscoveryState } from "@/lib/api";
import { stubFetch } from "@/test/fetch";

import { CheckRecommendations } from "./CheckRecommendations";
import { WAITING_POLL_MS } from "./ScanNow";

vi.mock("next/navigation", () => import("@/test/navigation"));

const RECOMMENDATIONS = "GET /api/servers/srv-1/recommendations";
const DISCOVERY = "GET /api/servers/srv-1/discovery";
const SCAN = "POST /api/servers/srv-1/discovery/scan";

const redis: CheckRecommendation = {
  key: "redis",
  title: "Redis is running",
  evidence: ["redis-server.service is running"],
  checks: [{ kind: "systemd", params: { units: "redis-server.service" }, interval_ms: null, alerts: [], asks: [] }],
  note: null,
  dismissed_by: null,
  dismissed_at: null,
};
const requested = "2026-12-21T10:00:00Z";
const idle: DiscoveryState = { interval_s: 3_600, takes_settings: true, scan: null };
const waiting: DiscoveryState = { ...idle, scan: { requested_at: requested, answered_at: null, waiting: true } };
const answered: DiscoveryState = { ...idle, scan: { requested_at: requested, answered_at: "2026-12-21T10:00:04Z", waiting: false } };
const ok = (body: unknown) => ({ status: 200, body });
const seen = (recommendations: CheckRecommendation[]) => ok({ reported_at: new Date().toISOString(), recommendations });

const props = { serverId: "srv-1", osFamily: "debian", intervalMs: 60_000, onAdded: vi.fn() };

describe("Scan now", () => {
  beforeEach(() => vi.useFakeTimers({ shouldAdvanceTime: true }));
  afterEach(() => vi.useRealTimers());

  it("asks the agent to look now, then shows what it found", async () => {
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    const fetchMock = stubFetch({
      [RECOMMENDATIONS]: seen([]),
      [DISCOVERY]: [ok(idle), ok(waiting)],
      [SCAN]: { status: 202, body: waiting },
    });
    render(<CheckRecommendations {...props} canEdit />);

    const box = await screen.findByRole("region", { name: "Recommended checks" });
    expect(await within(box).findByText(/It looks again every 1 h\./)).toBeInTheDocument();
    await user.click(within(box).getByRole("button", { name: "Scan now" }));
    expect(await within(box).findByRole("button", { name: "Scanning…" })).toBeDisabled();
    expect(fetchMock.mock.calls.filter(([input, init]) => `${init?.method} ${String(input)}` === SCAN)).toHaveLength(1);

    // The agent answers: the recommendations are fetched again at once.
    stubFetch({ [RECOMMENDATIONS]: seen([redis]), [DISCOVERY]: ok(answered) });
    await vi.advanceTimersByTimeAsync(WAITING_POLL_MS);
    expect(await within(box).findByText("Redis is running")).toBeInTheDocument();
    expect(within(box).getByRole("button", { name: "Scan now" })).toBeEnabled();
  });

  it("says what the server refused", async () => {
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    stubFetch({
      [RECOMMENDATIONS]: seen([]),
      [DISCOVERY]: ok(idle),
      [SCAN]: { status: 409, body: { error: "This server's agent is not connected. Scan now works while it is." } },
    });
    render(<CheckRecommendations {...props} canEdit />);

    await user.click(await screen.findByRole("button", { name: "Scan now" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("This server's agent is not connected.");
    expect(screen.getByRole("button", { name: "Scan now" })).toBeEnabled();
  });

  it("asks to update an older agent, which keeps looking every 5 minutes", async () => {
    const old: DiscoveryState = { interval_s: 3_600, takes_settings: false, scan: null };
    stubFetch({ [RECOMMENDATIONS]: seen([]), [DISCOVERY]: ok(old) });
    const { unmount } = render(<CheckRecommendations {...props} canEdit />);
    expect(await screen.findByText("Update the agent to use Scan now.")).toBeInTheDocument();
    expect(screen.getByText(/It looks again every 5 min\./)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Scan now" })).not.toBeInTheDocument();
    unmount();

    // An older Windows agent, which updates by itself: the box already says so.
    stubFetch({ [RECOMMENDATIONS]: ok({ reported_at: null, recommendations: [] }), [DISCOVERY]: ok(old) });
    render(<CheckRecommendations {...props} osFamily="windows" canEdit />);
    expect(
      await screen.findByText("This Windows agent has not reported what runs on its server yet. Older agents do not, and update by themselves."),
    ).toBeInTheDocument();
    expect(screen.queryByText("Update the agent to use Scan now.")).not.toBeInTheDocument();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    stubFetch({ [RECOMMENDATIONS]: seen([]), [DISCOVERY]: ok({ ...idle, interval_s: 900 }) });
    render(<CheckRecommendations {...props} canEdit />);
    expect(await screen.findByRole("button", { name: "Analyser maintenant" })).toBeInTheDocument();
    expect(screen.getByText(/Il regarde de nouveau toutes les 15 min\./)).toBeInTheDocument();
  });
});
