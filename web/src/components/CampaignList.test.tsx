import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { As, customerAdmin, me, siteAdmin } from "@/test/admin";
import { CAMPAIGN_ID, WEB1, campaign, detail } from "@/test/campaigns";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { CampaignListPage, waveText } from "./CampaignList";

vi.mock("next/navigation", () => import("@/test/navigation"));

const LIST = "GET /api/campaigns?limit=500";
const SITES = { "GET /api/sites": { status: 200, body: { sites: [{ id: "site-1", name: "paris-dc1" }] } } };

const TONIGHT = campaign({
  id: "c-6",
  name: "Tonight",
  state: "scheduled",
  current_wave: null,
  next_window: { starts_at: "2099-01-03T21:00:00Z", ends_at: "2099-01-04T03:00:00Z" },
});

function routes(campaigns = [campaign(), campaign({ id: "c-2", name: "Draft", state: "draft", current_wave: null })], more = false) {
  return {
    ...SITES,
    [LIST]: { status: 200, body: { campaigns, next_cursor: more ? "x" : null } },
    [`GET /api/campaigns/${CAMPAIGN_ID}`]: { status: 200, body: detail() },
  };
}

describe("CampaignListPage", () => {
  beforeEach(() => setUrl("/campaigns/"));

  it("lists campaigns as cards with their state, target, progress and window", async () => {
    stubFetch(routes(undefined, true));
    render(
      <As user={customerAdmin}>
        <CampaignListPage />
      </As>,
    );
    const list = await screen.findByRole("list", { name: "Campaigns" });
    const card = within(list).getByRole("link", { name: "October updates" }).closest("li")!;
    expect(within(card).getByRole("link")).toHaveAttribute("href", expect.stringContaining(`id=${CAMPAIGN_ID}`));
    expect(card).toHaveTextContent("2 batches · security only · 2 servers · Sat, Sun 22:00–04:00");
    expect(card).toHaveTextContent("0 / 2 up to date");
    expect(card).toHaveTextContent("1 in progress");
    expect(card).toHaveTextContent("RunningBatch 1 of 2");
    expect(within(list).getByRole("link", { name: "Draft" }).closest("li")).toHaveTextContent("Not started");
    expect(screen.getByRole("link", { name: "New campaign" })).toBeInTheDocument();
    expect(screen.getByText("Showing the newest 2 campaigns.")).toBeInTheDocument();

    const groups = screen.getByRole("group", { name: "Campaign filters" });
    expect(within(groups).getByRole("button", { name: "All 2" })).toHaveAttribute("aria-pressed", "true");
    expect(within(groups).getByRole("button", { name: "Running 1" })).toBeInTheDocument();
    expect(within(groups).getByRole("button", { name: "Drafts 1" })).toBeInTheDocument();
    // Nothing is scheduled: the page says so, with the way to plan one.
    expect(screen.getByText("No campaign scheduled")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Schedule a campaign" })).toBeInTheDocument();
  });

  it("says when a scheduled campaign's next window opens", async () => {
    stubFetch(routes([TONIGHT]));
    render(
      <As user={customerAdmin}>
        <CampaignListPage />
      </As>,
    );
    const list = await screen.findByRole("list", { name: "Campaigns" });
    expect(within(list).getByRole("link", { name: "Tonight" }).closest("li")).toHaveTextContent(/Next window.*Jan 3/);
    // One is scheduled: no hint to plan one.
    expect(screen.queryByText("No campaign scheduled")).not.toBeInTheDocument();
  });

  it("speaks French when that is the language", async () => {
    setActiveLocale("fr");
    stubFetch(routes());
    render(
      <As user={customerAdmin}>
        <CampaignListPage />
      </As>,
    );
    const list = await screen.findByRole("list", { name: "Campagnes" });
    const card = within(list).getByRole("link", { name: "October updates" }).closest("li")!;
    expect(card).toHaveTextContent("2 lots · sécurité uniquement · 2 serveurs · sam., dim. 22:00–04:00");
    expect(card).toHaveTextContent("0 / 2 à jour");
    expect(card).toHaveTextContent("En coursLot 1 sur 2");
    expect(screen.getByRole("button", { name: "Toutes 2" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Nouvelle campagne" })).toBeInTheDocument();
    expect(screen.getByText("Aucune campagne planifiée")).toBeInTheDocument();
  });

  it("puts the campaigns with servers to run again first, under a banner", async () => {
    const user = userEvent.setup();
    const done = campaign({
      id: "c-4",
      name: "November updates",
      state: "completed",
      current_wave: 0,
      wave_count: 1,
      site_id: "site-1",
      progress: { total: 16, pending: 0, in_progress: 0, succeeded: 14, failed: 2, cancelled: 0, expired: 2 },
      first_batch_at: new Date(2026, 10, 17, 4, 0).toISOString(),
      finished_at: new Date(2026, 10, 17, 5, 0).toISOString(),
    });
    const stopped = campaign({
      id: "c-5",
      name: "Stopped",
      state: "stopped",
      progress: { total: 2, pending: 0, in_progress: 0, succeeded: 0, failed: 0, cancelled: 2 },
    });
    stubFetch(routes([campaign(), done, stopped]));
    render(
      <As user={customerAdmin}>
        <CampaignListPage />
      </As>,
    );
    const banner = await screen.findByRole("region", { name: "1 campaign to look at" });
    // Every server left did not get the command: the banner says so.
    expect(banner).toHaveTextContent("November updates: 2 servers did not get the update");
    expect(within(banner).getByRole("link", { name: "View and run again" })).toHaveAttribute(
      "href",
      expect.stringContaining("id=c-4"),
    );
    const cards = within(screen.getByRole("list", { name: "Campaigns" })).getAllByRole("listitem");
    expect(cards[0]).toHaveTextContent("November updates");
    // Completed with servers left: the card says what is left rather than its state.
    expect(cards[0]).toHaveTextContent("November updates2 servers to run again");
    expect(cards[0]).not.toHaveTextContent("Succeeded");
    expect(cards[0]).toHaveTextContent("site paris-dc1 (16 servers)");
    expect(cards[0]).toHaveTextContent("14 / 16 up to date2 not received");
    expect(cards[0]).toHaveTextContent("Last run17 Nov 04:00–05:00");

    // A campaign stopped on purpose is not one to look at.
    await user.click(screen.getByRole("button", { name: "To look at 1" }));
    expect(screen.getByRole("button", { name: "To look at 1" })).toHaveAttribute("aria-pressed", "true");
    expect(within(screen.getByRole("list", { name: "Campaigns" })).getAllByRole("listitem")).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "Finished 2" }));
    expect(within(screen.getByRole("list", { name: "Campaigns" })).getAllByRole("listitem")).toHaveLength(2);
  });

  it("shows the servers of the running campaign", async () => {
    stubFetch(routes());
    render(
      <As user={customerAdmin}>
        <CampaignListPage />
      </As>,
    );
    const servers = await screen.findByRole("table", { name: "Servers in the running campaign" });
    expect(within(servers).getByText("Server · October updates")).toBeInTheDocument();
    const first = within(servers).getAllByRole("row")[1]!;
    expect(within(first).getByRole("link", { name: /web-1/ })).toHaveAttribute("href", expect.stringContaining(`id=${WEB1}`));
    expect(first).toHaveTextContent("paris-dc1 · Batch 1 of 2");
    expect(first).toHaveTextContent("Running");
  });

  it("filters by state from the URL and acts from the card", async () => {
    setUrl("/campaigns/?state=active");
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      ...routes(),
      [`POST /api/campaigns/${CAMPAIGN_ID}/pause`]: { status: 200, body: detail({ state: "paused" }) },
    });
    render(
      <As user={customerAdmin}>
        <CampaignListPage />
      </As>,
    );
    const list = await screen.findByRole("list", { name: "Campaigns" });
    expect(screen.getByRole("button", { name: "Running 1" })).toHaveAttribute("aria-pressed", "true");
    expect(within(list).queryByRole("link", { name: "Draft" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Pause October updates" }));
    expect(fetchMock).toHaveBeenCalledWith(`/api/campaigns/${CAMPAIGN_ID}/pause`, expect.objectContaining({ method: "POST" }));
  });

  it("starts a major upgrade from its row only after confirming it", async () => {
    const user = userEvent.setup();
    const major = campaign({
      id: "c-3",
      name: "Bookworm",
      state: "draft",
      current_wave: null,
      major_upgrade: { from: "debian-12", to: "debian-13", accept_limited_rollback: false, parallel: 1 },
    });
    const fetchMock = stubFetch({
      ...routes([major]),
      "POST /api/campaigns/c-3/start": { status: 200, body: { ...detail(), ...major, state: "scheduled" } },
    });
    render(
      <As user={customerAdmin}>
        <CampaignListPage />
      </As>,
    );
    await user.click(await screen.findByRole("button", { name: "Start Bookworm" }));
    expect(fetchMock).not.toHaveBeenCalledWith("/api/campaigns/c-3/start", expect.anything());
    expect(screen.getByText(/Upgrade 2 servers from/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Start" }));
    await vi.waitFor(() =>
      expect(fetchMock).toHaveBeenCalledWith("/api/campaigns/c-3/start", expect.objectContaining({ method: "POST" })),
    );
  });

  it("keeps to the customer of the scope", async () => {
    setUrl("/campaigns/?customer=0b8f3c4e-1a2b-4c3d-8e9f-000000000002");
    stubFetch(routes());
    render(
      <As user={customerAdmin}>
        <CampaignListPage />
      </As>,
    );
    expect(await screen.findByText("No campaigns yet")).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "New campaign" })).toHaveLength(2);
  });

  it("hides creation from readers and refuses site-only roles", async () => {
    stubFetch(routes([]));
    const { unmount } = render(
      <As user={me({ role: "viewer", customer_id: "c1", site_id: null })}>
        <CampaignListPage />
      </As>,
    );
    expect(await screen.findByText("No campaigns yet")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "New campaign" })).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Back to the fleet" })).toBeInTheDocument();
    unmount();

    render(
      <As user={siteAdmin}>
        <CampaignListPage />
      </As>,
    );
    expect(screen.getByText(/need a role on a whole customer/)).toBeInTheDocument();
  });

  it("names the current wave once queued", () => {
    expect(waveText({ current_wave: null, wave_count: 1 })).toBe("1 batch");
    expect(waveText({ current_wave: 2, wave_count: 3 })).toBe("Batch 3 of 3");
  });
});
