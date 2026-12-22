import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { CSRF_HEADER, type CampaignServerStatus } from "@/lib/api";
import { customerAdmin, me, single } from "@/test/admin";
import { CAMPAIGN_ID, WEB1, WEB2, detail, server } from "@/test/campaigns";
import { requestHeaders, stubFetch } from "@/test/fetch";

import { CampaignPage } from "./CampaignPage";
import { REFRESH_MS } from "./FleetOverview";

const PATH = `/api/campaigns/${CAMPAIGN_ID}`;

const push = vi.fn();
vi.mock("next/navigation", () => ({ useRouter: () => ({ push }), useSearchParams: () => new URLSearchParams() }));

const openMore = async () =>
  userEvent.click(await screen.findByRole("button", { name: "More actions for October updates" }));

describe("CampaignPage", () => {
  it("shows progress per batch and per server", async () => {
    const waves = detail().waves;
    waves[0]!.servers[0] = { ...waves[0]!.servers[0]!, status: "failed", exit_code: 100, error: "dpkg lock" };
    stubFetch({ [`GET ${PATH}`]: { status: 200, body: detail({ waves }) } });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    expect(await screen.findByRole("heading", { level: 1, name: "October updates" })).toBeInTheDocument();
    expect(screen.getByText("Security updates · 2 servers · Sat, Sun 22:00–04:00")).toBeInTheDocument();
    const config = screen.getByRole("region", { name: "Configuration" });
    expect(config).toHaveTextContent("WhatSecurity updatesNo reboot");
    expect(config).toHaveTextContent("WhereChosen servers2 servers, 2 batches");
    expect(config).toHaveTextContent("WhenSat, Sun 22:00–04:00Europe/Paris");
    expect(config).toHaveTextContent("SafetyStops at the first failureLater batches wait");
    const first = screen.getByRole("region", { name: "Batch 1" });
    const row = within(first).getByRole("link", { name: "web-1" }).closest("tr")!;
    expect(within(row).getByRole("link")).toHaveAttribute("href", expect.stringContaining(`id=${WEB1}`));
    expect(row).toHaveTextContent("Failed");
    expect(row).toHaveTextContent("dpkg lock");
    expect(within(screen.getByRole("region", { name: "Batch 2" })).getByText("Pending", { selector: "td span" })).toBeInTheDocument();
    expect(within(first).getByRole("progressbar", { name: "Batch 1 progress" })).toHaveAttribute("value", "0");
    const progress = screen.getByRole("region", { name: "Progress" });
    expect(progress).toHaveTextContent("0 / 2servers updated");
    expect(progress).toHaveTextContent("0 succeeded1 in progress1 waiting");
    expect(within(progress).getByRole("list", { name: "History" })).toHaveTextContent("Batch 1 started");
    expect(screen.getByText("Customer")).toBeInTheDocument();
    // Numbers are the counters'; a batch line has its bar, and a server row no "Not yet".
    expect(first).not.toHaveTextContent(/succeeded of|not started/);
    expect(first).not.toHaveTextContent("Not yet");
  });

  it("tells the servers that did not get the update from those that failed", async () => {
    const waves = detail().waves.map((w) => ({
      ...w,
      state: "done" as const,
      finished_at: "2026-10-23T03:00:00Z",
      servers: w.servers.map((s) => ({ ...s, status: "expired" as CampaignServerStatus, finished_at: "2026-10-23T03:00:00Z" })),
    }));
    const ended = { total: 2, pending: 0, in_progress: 0, succeeded: 0, failed: 2, cancelled: 0 };
    waves[1]!.servers[0] = { ...waves[1]!.servers[0]!, status: "succeeded", exit_code: 0 };
    const fetchMock = stubFetch({
      [`GET ${PATH}`]: {
        status: 200,
        body: detail({ state: "completed", progress: { ...ended, succeeded: 1, failed: 1 }, waves, finished_at: "2026-10-23T03:00:00Z" }),
      },
      "GET /api/servers": {
        status: 200,
        body: { servers: [server({ status: "offline", last_heartbeat: "2026-10-22T20:00:00Z" }), server({ id: WEB2, hostname: "web-2" })] },
      },
      [`POST ${PATH}/relaunch`]: { status: 200, body: detail({ state: "scheduled", current_wave: null }) },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    // The state and why it needs someone, in one tag beside the title.
    expect(await screen.findByText("Finished · 1 server to run again", { selector: "h1 ~ span" })).toBeInTheDocument();
    const again = screen.getByRole("region", { name: "1 server to run again" });
    expect(again).toHaveTextContent("The command did not reach them before the end of the window");
    const row = within(again).getByRole("link", { name: "web-1" }).closest("tr")!;
    expect(row).toHaveTextContent("Not received");
    expect(row).toHaveTextContent("expired at");
    expect(await within(row).findByText("Offline")).toBeInTheDocument();
    expect(within(row).getByRole("link", { name: "View the server web-1" })).toHaveAttribute(
      "href",
      expect.stringContaining(`id=${WEB1}`),
    );
    const ok = screen.getByRole("region", { name: "1 server succeeded" });
    expect(within(ok).getByRole("link", { name: /web-2/ })).toHaveAttribute("href", expect.stringContaining("tab=commands"));
    expect(ok).toHaveTextContent("Exit code 0 for all");
    // The failed servers run again from their block, after a confirmation.
    expect(screen.queryByRole("menuitem", { name: /failed server/ })).not.toBeInTheDocument();
    await userEvent.click(within(again).getByRole("button", { name: "Run again on this server" }));
    await userEvent.click(screen.getByRole("button", { name: "Run them again" }));
    const call = fetchMock.mock.calls.find(([url]) => String(url).endsWith("/relaunch"));
    expect(JSON.parse(call?.[1]?.body as string)).toEqual({ servers: "failed" });
  });

  it("counts what happened to every server, even before their agents are read", async () => {
    const waves = detail().waves.map((w) => ({
      ...w,
      state: "done" as const,
      finished_at: "2026-10-23T03:00:00Z",
      servers: w.servers.map((s) => ({ ...s, status: "expired" as CampaignServerStatus, finished_at: "2026-10-23T03:00:00Z" })),
    }));
    const ended = { total: 2, pending: 0, in_progress: 0, succeeded: 0, failed: 2, cancelled: 0 };
    stubFetch({
      [`GET ${PATH}`]: {
        status: 200,
        body: detail({ state: "completed", progress: ended, waves, finished_at: "2026-10-23T03:00:00Z" }),
      },
      "GET /api/servers": { status: 500, body: { error: "down" } },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    expect(await screen.findByText("Finished · 2 servers to run again", { selector: "h1 ~ span" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 2, name: "2 servers to run again" })).toBeInTheDocument();
    const progress = screen.getByRole("region", { name: "Progress" });
    expect(progress).toHaveTextContent("0 succeeded2 did not get the update0 failed");
    expect(within(progress).getByRole("list", { name: "History" })).toHaveTextContent(/Finished.*2 did not get the update/);
  });

  it("says when the next window opens, while the campaign is to run", async () => {
    stubFetch({
      [`GET ${PATH}`]: {
        status: 200,
        body: detail({ next_window: { starts_at: "2099-01-03T21:00:00Z", ends_at: "2099-01-04T03:00:00Z" } }),
      },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    const config = await screen.findByRole("region", { name: "Configuration" });
    expect(config).toHaveTextContent(/WhenSat, Sun 22:00–04:00Europe\/ParisNext window: .*Jan 3/);
  });

  it("tells the servers set aside, offline for their window (ADR-0200)", async () => {
    const waves = detail().waves;
    waves[0]!.servers[0] = { ...waves[0]!.servers[0]!, status: "set_aside", command_id: null };
    stubFetch({
      [`GET ${PATH}`]: {
        status: 200,
        body: detail({ waves, retry_offline: true, progress: { ...detail().progress, set_aside: 1 } }),
      },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    const progress = await screen.findByRole("region", { name: "Progress" });
    expect(progress).toHaveTextContent("1 set aside, tried at the next window");
    expect(screen.getByRole("region", { name: "Configuration" })).toHaveTextContent("Offline servers set aside");
    const row = within(screen.getByRole("region", { name: "Batch 1" })).getByRole("link", { name: "web-1" }).closest("tr")!;
    expect(row).toHaveTextContent("Set aside");
    // Being taken up again by itself, not a server to run again.
    expect(screen.queryByText(/to run again/)).not.toBeInTheDocument();
  });

  it("says a scheduled campaign's start was only requested", async () => {
    stubFetch({
      [`GET ${PATH}`]: {
        status: 200,
        body: detail({ state: "scheduled", current_wave: null, started_at: "2026-11-02T09:30:00Z" }),
      },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    expect(await screen.findByText("Start requested")).toBeInTheDocument();
    expect(screen.queryByText("Started")).not.toBeInTheDocument();
  });

  it("names no customer for a single company or a customer's user (ADR-0104)", async () => {
    stubFetch({ [`GET ${PATH}`]: { status: 200, body: detail() } });
    render(<CampaignPage id={CAMPAIGN_ID} me={single(customerAdmin)} />);
    expect(await screen.findByRole("heading", { level: 1, name: "October updates" })).toBeInTheDocument();
    expect(screen.queryByText("Customer")).not.toBeInTheDocument();
  });

  it("offers the actions the state allows and applies their answer", async () => {
    const fetchMock = stubFetch({
      [`GET ${PATH}`]: { status: 200, body: detail() },
      [`POST ${PATH}/pause`]: { status: 200, body: detail({ state: "paused" }) },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    const pause = await screen.findByRole("button", { name: "Pause" });
    expect(screen.queryByRole("button", { name: "Start" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Resume" })).not.toBeInTheDocument();
    await userEvent.click(pause);
    expect(await screen.findByRole("button", { name: "Resume" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Pause" })).not.toBeInTheDocument();
    const call = fetchMock.mock.calls.findIndex(([url]) => String(url).endsWith("/pause"));
    expect(requestHeaders(fetchMock, call)[CSRF_HEADER]).toBe("1");
  });

  it("stops only after confirmation and shows API errors", async () => {
    const fetchMock = stubFetch({
      [`GET ${PATH}`]: { status: 200, body: detail() },
      [`POST ${PATH}/stop`]: { status: 409, body: { error: "cannot stop a campaign that is completed" } },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    await openMore();
    await userEvent.click(screen.getByRole("menuitem", { name: "Stop…" }));
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(fetchMock).toHaveBeenCalledTimes(1);
    await openMore();
    await userEvent.click(screen.getByRole("menuitem", { name: "Stop…" }));
    await userEvent.click(screen.getByRole("button", { name: "Stop the campaign" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("cannot stop a campaign that is completed");
  });

  it("has no actions for readers", async () => {
    stubFetch({ [`GET ${PATH}`]: { status: 200, body: detail() } });
    render(<CampaignPage id={CAMPAIGN_ID} me={me({ role: "viewer", customer_id: "c1", site_id: null })} />);
    await screen.findByRole("heading", { level: 1 });
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  it("refreshes while running and stops once settled", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const fetchMock = stubFetch({
        [`GET ${PATH}`]: [
          { status: 200, body: detail() },
          {
            status: 200,
            body: detail({ state: "completed", progress: { ...detail().progress, in_progress: 0 } }),
          },
        ],
      });
      render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
      expect(await screen.findByText("Running", { selector: "h1 + span" })).toBeInTheDocument();
      await act(() => vi.advanceTimersByTimeAsync(REFRESH_MS));
      expect(await screen.findByText("Succeeded", { selector: "h1 + span" })).toBeInTheDocument();
      await act(() => vi.advanceTimersByTimeAsync(3 * REFRESH_MS));
      expect(fetchMock).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("says when the campaign is not found", async () => {
    stubFetch({ [`GET ${PATH}`]: { status: 404, body: { error: "not found" } } });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    expect(await screen.findByText("Campaign not found")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Back to campaigns" })).toBeInTheDocument();
  });

  it("shows the pinned snapshots", async () => {
    stubFetch({
      [`GET ${PATH}`]: {
        status: 200,
        body: detail({ sources: { mode: "replace", mirrors: [{ name: "debian-12", snapshot: "s1" }] } }),
      },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    expect(await screen.findByText("debian-12/s1 (other sources set aside)")).toBeInTheDocument();
  });

  it("lists the campaign's own exclusions", async () => {
    const spec = {
      ...detail().spec,
      exclude: [
        { manager: "os" as const, pattern: "linux-image-*" },
        { manager: "snap" as const, pattern: "lxd" },
      ],
    };
    stubFetch({ [`GET ${PATH}`]: { status: 200, body: detail({ spec }) } });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    expect(await screen.findByText("linux-image-*, lxd (Snap)")).toBeInTheDocument();
  });

  it("edits and copies a campaign that queued nothing, and deletes a draft after confirmation", async () => {
    const fetchMock = stubFetch({
      [`GET ${PATH}`]: { status: 200, body: detail({ state: "draft", current_wave: null, started_at: null }) },
      [`DELETE ${PATH}`]: { status: 204 },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    const edit = await screen.findByRole("link", { name: "Edit" });
    expect(edit).toHaveAttribute("href", expect.stringContaining(`new?edit=${CAMPAIGN_ID}`));
    await openMore();
    const copy = screen.getByRole("menuitem", { name: "Duplicate" });
    expect(copy).toHaveAttribute("href", expect.stringContaining(`new?from=${CAMPAIGN_ID}`));
    // A draft is deleted, not stopped.
    expect(screen.queryByRole("menuitem", { name: "Stop…" })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("menuitem", { name: "Delete…" }));
    expect(screen.getByText(/the audit log records who deleted it/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Delete the campaign" }));
    expect(fetchMock.mock.calls.some(([, init]) => init?.method === "DELETE")).toBe(true);
    expect(push).toHaveBeenCalledWith("/campaigns/");
  });

  it("always offers Edit; stops a running campaign, and runs again or deletes a finished one", async () => {
    stubFetch({ [`GET ${PATH}`]: { status: 200, body: detail() } });
    const { unmount } = render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    await openMore();
    expect(screen.getByRole("menuitem", { name: "Duplicate" })).toBeInTheDocument();
    expect(screen.getByRole("menuitem", { name: "Stop…" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Edit" })).toHaveAttribute("href", expect.stringContaining("edit="));
    expect(screen.queryByRole("menuitem", { name: "Delete…" })).not.toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: "Run again…" })).not.toBeInTheDocument();
    unmount();
    const idle = { ...detail().progress, in_progress: 0 };
    stubFetch({
      [`GET ${PATH}`]: { status: 200, body: detail({ state: "completed", finished_at: "2026-10-23T10:00:00Z", progress: idle }) },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    await openMore();
    expect(screen.getByRole("menuitem", { name: "Delete…" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Edit" })).toBeInTheDocument();
    expect(screen.getByRole("menuitem", { name: "Run again…" })).toBeInTheDocument();
    // Nothing failed: nothing to retry.
    expect(screen.queryByRole("menuitem", { name: /failed server/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: "Stop…" })).not.toBeInTheDocument();
  });

  it("runs the failed servers again after confirmation and lists the earlier runs", async () => {
    const ended = { total: 2, pending: 0, in_progress: 0, succeeded: 1, failed: 1, cancelled: 0 };
    const failed = detail({ state: "failed", error: "wave 0: 1 of 2 servers failed", finished_at: "2026-10-23T10:00:00Z", progress: ended });
    const scheduled = detail({ state: "scheduled", current_wave: null, previous_runs: 1, finished_at: null });
    const run = {
      number: 1,
      state: "failed",
      error: failed.error,
      started_at: failed.started_at,
      finished_at: "2026-10-23T10:00:00Z",
      settings: {
        name: "October updates",
        site_id: null,
        server_ids: [WEB1],
        wave_specs: [],
        spec: failed.spec,
        agent_version: null,
        command_ttl_s: 3600,
        failure_threshold: failed.failure_threshold,
        windows: failed.windows,
        sources: null,
      },
      progress: ended,
      waves: failed.waves,
    };
    const fetchMock = stubFetch({
      // Polled again once scheduled.
      [`GET ${PATH}`]: [{ status: 200, body: failed }, { status: 200, body: scheduled }],
      [`POST ${PATH}/relaunch`]: { status: 200, body: scheduled },
      [`GET ${PATH}/runs`]: { status: 200, body: { runs: [run] } },
      "GET /api/servers": { status: 200, body: { servers: [] } },
    });
    render(<CampaignPage id={CAMPAIGN_ID} me={customerAdmin} />);
    await userEvent.click(await screen.findByRole("button", { name: "Run again on this server" }));
    expect(screen.getByText(/Only the servers whose update failed/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Run them again" }));
    const call = fetchMock.mock.calls.find(([url]) => String(url).endsWith("/relaunch"));
    expect(JSON.parse(call?.[1]?.body as string)).toEqual({ servers: "failed" });
    const runs = await screen.findByRole("region", { name: "Earlier runs" });
    expect(await within(runs).findByText("Run 1")).toBeInTheDocument();
    expect(within(runs).getByText("1 of 2 succeeded")).toBeInTheDocument();
    expect(within(runs).getByText("wave 0: 1 of 2 servers failed")).toBeInTheDocument();
  });
});
