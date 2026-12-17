import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { AutoUpdatePeer, AutoUpdatePeerList, AutoUpdateStatus, AutoUpdateVersionPeerList } from "@/lib/api";
import { As, customerAdmin, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { AutoUpdatePage, blocker } from "./AutoUpdate";
import { nextBatchText } from "./AutoUpdateOverview";
import { siteState } from "./AutoUpdateSites";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });
const zero = { up_to_date: 0, waiting: 0, waiting_for_relay: 0, waiting_offline: 0, pending: 0, succeeded: 0, failed: 0 };
const notes = "https://github.com/Kidoly/monitorflow/releases/tag/v0.3.0";
const noRelays = {
  latest: "0.3.0",
  target: "0.3.0",
  release_notes_url: notes,
  rollout: null,
  last_batch_at: null,
  next_batch_at: null,
  totals: zero,
  sites: [],
  history: [],
  versions: [],
};

function status(overrides: Partial<AutoUpdateStatus> = {}): AutoUpdateStatus {
  return {
    settings: { enabled: true, enabled_locked: false, paused: false, failure_threshold: 2 },
    server_version: "0.3.0",
    next_check_at: "2026-10-27T10:20:00Z",
    agents: {
      latest: "0.3.0",
      target: "0.3.0",
      release_notes_url: notes,
      last_batch_at: "2026-10-27T10:10:00Z",
      next_batch_at: null,
      rollout: {
        kind: "agent",
        version: "0.3.0",
        state: "rolling",
        started_at: "2026-10-27T10:00:00Z",
        halted_at: null,
        reason: null,
        counted_from: "2026-10-27T10:00:00Z",
      },
      totals: { ...zero, up_to_date: 3, waiting: 4, pending: 1, succeeded: 1 },
      sites: [
        {
          id: "s1",
          name: "paris",
          customer_name: "acme",
          auto_update: null,
          enabled: true,
          phase: "rolling",
          totals: { ...zero, up_to_date: 3, waiting: 4, pending: 1, succeeded: 1 },
        },
        { id: "s2", name: "lyon", customer_name: "acme", auto_update: false, enabled: false, phase: null, totals: zero },
      ],
      history: [],
      versions: [
        { version: "0.3.0", count: 3, up_to_date: true },
        { version: "0.2.0", count: 1, up_to_date: false },
        { version: null, count: 1, up_to_date: false },
      ],
    },
    relays: noRelays,
    ...overrides,
  };
}

const halted = (): AutoUpdateStatus => {
  const s = status();
  s.agents.rollout = { ...s.agents.rollout!, state: "halted", halted_at: "2026-10-27T11:00:00Z", reason: "2 automatic updates to 0.3.0 failed (threshold 2)" };
  s.agents.history = [{ ...s.agents.rollout, outcome: "halted" }];
  s.agents.sites[0]!.phase = "blocked";
  return s;
};

describe("AutoUpdatePage", () => {
  beforeEach(() => setUrl("/admin/updates/"));

  it("speaks French when that is the language", async () => {
    setActiveLocale("fr");
    stubFetch({ "GET /api/auto-update": { status: 200, body: status() }, ...BEHIND });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    expect(await screen.findByRole("heading", { name: "Mises à jour des agents et relais" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Progression" })).toHaveTextContent(/Version cible\s:\s0\.3\.0 \(celle du serveur central\)/);
    expect(screen.getByText("Automatique : activé")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Mettre en pause" })).toBeInTheDocument();
    expect(screen.getByRole("table", { name: "Par site" })).toHaveTextContent("En cours");
    expect(screen.getByRole("button", { name: "Suspendre tous les déploiements" })).toBeInTheDocument();
    expect(screen.getByRole("form", { name: "Arrêt de sécurité" })).toHaveTextContent(/le déploiement s’arrête alors partout/);
    expect(screen.getByRole("link", { name: "Ouvrir les réglages par site" })).toHaveAttribute("href", expect.stringMatching(/^\/settings\/sites\/?$/));
    const behind = await screen.findByRole("table", { name: "5 agents ne sont pas à jour" });
    expect(within(behind).getByRole("row", { name: /db-01/ })).toHaveTextContent(/Hors ligneDepuis 4\d min · mise à jour au retour/);
    expect(blocker(halted(), halted().agents)?.[0]).toBe("Interrompu\u00a0: 2 automatic updates to 0.3.0 failed (threshold 2).");
  });

  it("is for global administrators only", () => {
    render(
      <As user={customerAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    expect(screen.getByText("Automatic updates need a global administrator")).toBeInTheDocument();
  });

  it("sums up the agents up to date, the relays and the batches", async () => {
    const s = status();
    s.agents.next_batch_at = new Date(Date.now() + 3 * 60_000 + 5_000).toISOString();
    stubFetch({ "GET /api/auto-update": { status: 200, body: s }, ...BEHIND });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const summary = await screen.findByRole("region", { name: "Progress" });
    expect(summary).toHaveTextContent("Target version: 0.3.0 (the central server's)");
    expect(within(summary).getByRole("link", { name: "Release notes" })).toHaveAttribute("href", notes);
    expect(summary).toHaveTextContent("3 / 8agents up to date");
    expect(within(summary).getByRole("list", { name: "Agents" })).toHaveTextContent("3 up to date1 in progress4 waiting0 failed");
    expect(summary).toHaveTextContent("No relay on your sites");
    expect(summary).toHaveTextContent(/Last batch: .* · Next: in 3 min/);
  });

  it("says how it works under the title on request, with the automatic state in one pill", async () => {
    const user = userEvent.setup();
    stubFetch({ "GET /api/auto-update": { status: 200, body: status() }, ...BEHIND });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const state = await screen.findByRole("group", { name: "Automatic: on" });
    expect(within(state).getByRole("button", { name: "Pause" })).toBeInTheDocument();
    const how = screen.getByRole("button", { name: "How it works" });
    expect(how).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByText(/never installs a release newer/)).not.toBeVisible();
    await user.click(how);
    expect(how).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText(/never installs a release newer/)).toBeVisible();
    // The safety stop reads as one sentence around its field.
    const safety = screen.getByRole("form", { name: "Safety stop" });
    expect(within(safety).getByRole("spinbutton", { name: "Halt a rollout after this many failed updates" })).toHaveValue(2);
    expect(safety).toHaveTextContent(/Halt a rollout after\s*failed updates\s*Save/);
  });

  it("shows the rollout's progress per site", async () => {
    stubFetch({ "GET /api/auto-update": { status: 200, body: status() }, ...BEHIND });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const sites = await screen.findByRole("table", { name: "By site" });
    // The summary carries the totals; no banner repeats them. Each site's counts open its own list.
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Agents" })).toHaveTextContent("4 waiting");
    const paris = within(sites).getByRole("row", { name: /paris/ });
    expect(paris).toHaveTextContent("In progress");
    expect(within(paris).getByRole("link", { name: "4 waiting" })).toBeInTheDocument();
    // Only the site that overrides the server-wide setting says so.
    expect(paris).not.toHaveTextContent("Set for this site");
    const lyon = within(sites).getByRole("row", { name: /lyon/ });
    expect(lyon).toHaveTextContent("OffSet for this siteNone");
    expect(within(lyon).getByRole("link", { name: "Add an agent" })).toHaveAttribute("href", expect.stringMatching(/^\/settings\/add-servers\/?$/));
    // The versions are told once for both kinds.
    expect(screen.getAllByText(/Target version/)).toHaveLength(1);
    expect(screen.queryByText(/Relays update first/)).not.toBeInTheDocument();
  });

  it("pauses automatic updates and resumes a halted rollout", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      "GET /api/auto-update": [{ status: 200, body: halted() }, { status: 200, body: status() }],
      ...BEHIND,
      "PUT /api/settings/auto-update": { status: 200, body: status().settings },
      "POST /api/auto-update/rollouts/agent/0.3.0/resume": { status: 200, body: status().agents.rollout },
    });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    expect(await screen.findByRole("alert")).toHaveTextContent("Halted: 2 automatic updates to 0.3.0 failed (threshold 2).");
    expect(within(screen.getByRole("table", { name: "By site" })).getByText("Canary failed")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Resume 0.3.0" }));
    expect(fetchMock.mock.calls.some(([url, init]) => String(url).endsWith("/resume") && init?.method === "POST")).toBe(true);
    expect(await screen.findByText("Automatic: on")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Pause" }));
    const put = fetchMock.mock.calls.find(([, init]) => init?.method === "PUT");
    expect(put?.[1]?.body).toBe(JSON.stringify({ paused: true }));
  });

  it("locks the switch the configuration sets and checks the threshold", async () => {
    const user = userEvent.setup();
    const locked = status();
    locked.settings.enabled_locked = true;
    const fetchMock = stubFetch({
      "GET /api/auto-update": { status: 200, body: locked },
      ...BEHIND,
      "PUT /api/settings/auto-update": { status: 200, body: locked.settings },
    });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    expect(await screen.findByText(/Set in the server's configuration/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Turn off automatic updates" })).toBeDisabled();
    const field = screen.getByLabelText("Halt a rollout after this many failed updates");
    await user.clear(field);
    await user.type(field, "0");
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    await user.clear(field);
    await user.type(field, "5");
    await user.click(screen.getByRole("button", { name: "Save" }));
    const put = fetchMock.mock.calls.find(([, init]) => init?.method === "PUT");
    expect(put?.[1]?.body).toBe(JSON.stringify({ failure_threshold: 5 }));
  });
});

describe("sites and settings", () => {
  beforeEach(() => setUrl("/admin/updates/"));

  it("turn automatic updates off or on for one site, or for everything", async () => {
    const user = userEvent.setup();
    const s = status();
    s.agents.sites[1]!.totals = { ...zero, up_to_date: 1 };
    const fetchMock = stubFetch({
      "GET /api/auto-update": { status: 200, body: s },
      ...BEHIND,
      "PUT /api/sites/s1/agent-auto-update": { status: 200, body: {} },
      "PUT /api/sites/s2/agent-auto-update": { status: 200, body: {} },
      "PUT /api/settings/auto-update": { status: 200, body: status().settings },
    });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    await user.click(await screen.findByRole("button", { name: "Turn off automatic updates for paris" }));
    // On again: the site follows the server-wide setting, which is on.
    await user.click(screen.getByRole("button", { name: "Turn on automatic updates for lyon" }));
    await user.click(screen.getByRole("button", { name: "Turn off automatic updates" }));
    const puts = fetchMock.mock.calls.filter(([, init]) => init?.method === "PUT").map(([url, init]) => [String(url), init?.body]);
    expect(puts).toEqual([
      ["/api/sites/s1/agent-auto-update", JSON.stringify({ enabled: false })],
      ["/api/sites/s2/agent-auto-update", JSON.stringify({ enabled: null })],
      ["/api/settings/auto-update", JSON.stringify({ enabled: false })],
    ]);
    expect(screen.getByText(/except on sites turned on for themselves/)).toBeInTheDocument();
  });

  it("say what a site waits for", () => {
    const site = status().agents.sites[0]!;
    const offline = { ...site, phase: "canary" as const, totals: { ...zero, up_to_date: 3, waiting: 1, waiting_offline: 1 } };
    expect(siteState(offline, false)).toEqual(["Waits for 1 offline agent", "warn"]);
    expect(siteState(offline, true)).toEqual(["Paused", "warn"]);
    expect(siteState({ ...offline, totals: { ...zero, up_to_date: 4 } }, false)).toEqual(["Up to date", "ok"]);
    expect(siteState({ ...offline, totals: zero }, false)).toEqual(["No agent on this site", null]);
    expect(siteState({ ...offline, enabled: false }, false)).toEqual(["Off", "neutral"]);
  });
});

describe("versions in use", () => {
  beforeEach(() => setUrl("/admin/updates/"));

  const onOld: AutoUpdateVersionPeerList = {
    version: "0.2.0",
    target: "0.3.0",
    total: 1,
    peers: [
      {
        id: "srv-1",
        name: "web-01",
        site_id: "s1",
        site_name: "paris",
        customer_id: "c1",
        customer_name: "acme",
        state: "waiting",
      },
    ],
  };

  it("counts each version and lists who runs one on a click", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      "GET /api/auto-update": { status: 200, body: status() },
      ...BEHIND,
      "GET /api/auto-update/agent/versions/peers?limit=500&version=0.2.0": {
        status: 200,
        body: onOld,
      },
    });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const versions = await screen.findByRole("table", {
      name: "Agent versions in use",
    });
    expect(within(versions).getByRole("row", { name: /0\.3\.0/ })).toHaveTextContent("Up to date3 agents");
    expect(within(versions).getByRole("row", { name: /Not reported/ })).toHaveTextContent("1 agent");
    // Rollouts of releases nobody runs any more are not listed.
    expect(screen.queryByRole("table", { name: /rollouts/ })).not.toBeInTheDocument();

    const count = within(within(versions).getByRole("row", { name: /0\.2\.0/ })).getByRole("link", { name: "1 agent" });
    expect(count).toHaveAttribute("href", "/admin/updates/?agentsVersion=0.2.0");
    await user.click(count);
    expect(window.location.search).toBe("?agentsVersion=0.2.0");
    expect(count).toHaveAttribute("aria-expanded", "true");
    const list = await screen.findByRole("table", { name: "Agents on 0.2.0" });
    expect(document.getElementById(count.getAttribute("aria-controls")!)).toContainElement(list);
    expect(within(list).getByRole("row", { name: /web-01/ })).toHaveTextContent("paris");
    expect(within(list).getByRole("row", { name: /web-01/ })).toHaveTextContent("Waiting");
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/auto-update/agent/versions/peers?limit=500&version=0.2.0",
      expect.anything(),
    );

    // A count's list replaces it.
    const agents = screen.getByRole("list", { name: "Agents" });
    await user.click(within(agents).getByRole("button", { name: "4 waiting" }));
    expect(window.location.search).toBe("?agents=waiting");
    expect(screen.queryByRole("table", { name: "Agents on 0.2.0" })).not.toBeInTheDocument();
  });

  it("lists those that reported no version, in French", async () => {
    setActiveLocale("fr");
    setUrl("/admin/updates/?agentsVersion=none");
    const fetchMock = stubFetch({
      "GET /api/auto-update": { status: 200, body: status() },
      ...BEHIND,
      "GET /api/auto-update/agent/versions/peers?limit=500": {
        status: 200,
        body: { ...onOld, version: null },
      },
    });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    expect(
      await screen.findByRole("table", {
        name: "Agents sans version signalée",
      }),
    ).toBeInTheDocument();
    expect(screen.getByRole("table", { name: "Versions des agents en service" })).toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledWith("/api/auto-update/agent/versions/peers?limit=500", expect.anything());
  });

  it("names the central server's version when the target is older", async () => {
    stubFetch({ "GET /api/auto-update": { status: 200, body: status({ server_version: "0.4.0" }) } });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    expect(await screen.findByRole("region", { name: "Progress" })).toHaveTextContent(
      "Target version: 0.3.0 (the newest release held; the central server runs 0.4.0)",
    );
  });
});

describe("relays", () => {
  beforeEach(() => setUrl("/admin/updates/"));

  it("come first", async () => {
    const s = status();
    s.agents.totals = { ...s.agents.totals, waiting_for_relay: 2 };
    s.relays = {
      ...s.relays,
      totals: { ...zero, up_to_date: 1, pending: 1 },
      sites: [{ ...s.agents.sites[0]!, phase: "canary", totals: { ...zero, pending: 1 } }],
    };
    stubFetch({ "GET /api/auto-update": { status: 200, body: s }, ...BEHIND, [RELAYS_PENDING]: { status: 200, body: { ...pending, peers: [] } } });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const summary = await screen.findByRole("region", { name: "Progress" });
    expect(summary).toHaveTextContent("1 / 2 relays up to date");
    expect(within(summary).getByRole("list", { name: "Relays" })).toHaveTextContent("1 in progress");
    const sites = screen.getByRole("table", { name: "By site" });
    expect(within(sites).getByRole("row", { name: /paris/ })).toHaveTextContent("Relays 1 in progress");
  });
});

function peer(overrides: Partial<AutoUpdatePeer> = {}): AutoUpdatePeer {
  return {
    id: "srv-1",
    name: "web-01",
    site_id: "s1",
    site_name: "paris",
    customer_id: "c1",
    customer_name: "acme",
    version: "0.2.0",
    state: "waiting",
    waiting_for_relay: false,
    error: null,
    finished_at: null,
    online: true,
    last_contact: "2026-10-27T10:00:00Z",
    reason: "next_batch",
    ...overrides,
  };
}

const waiting: AutoUpdatePeerList = {
  target: "0.3.0",
  total: 4,
  peers: [
    peer({ reason: "next_check" }),
    peer({ id: "srv-2", name: "web-02", waiting_for_relay: true, reason: "relay" }),
    peer({ id: "srv-3", name: "db-01", online: false, reason: "offline", last_contact: new Date(Date.now() - 47 * 60_000).toISOString() }),
    peer({ id: "srv-4", name: "db-02" }),
  ],
};
const pending: AutoUpdatePeerList = { target: "0.3.0", total: 1, peers: [peer({ id: "srv-5", name: "app-01", state: "pending", reason: null })] };
const AGENTS_WAITING = "GET /api/auto-update/agent/peers?state=waiting&limit=500";
const RELAYS_PENDING = "GET /api/auto-update/relay/peers?state=pending&limit=500";
/** The lists the machines not up to date read for `status()`. */
const BEHIND = {
  [AGENTS_WAITING]: { status: 200, body: waiting },
  "GET /api/auto-update/agent/peers?state=pending&limit=500": { status: 200, body: pending },
};

describe("the machines not up to date", () => {
  beforeEach(() => setUrl("/admin/updates/"));

  it("are listed with why, relays first", async () => {
    const s = status();
    s.relays = { ...noRelays, totals: { ...zero, failed: 1 } };
    const failed = peer({ id: "relay-1", name: "gateway", state: "failed", reason: null, error: "did not connect", finished_at: "2026-10-27T10:05:00Z" });
    const fetchMock = stubFetch({
      "GET /api/auto-update": { status: 200, body: s },
      ...BEHIND,
      "GET /api/auto-update/relay/peers?state=failed&limit=500": { status: 200, body: { target: "0.3.0", total: 1, peers: [failed] } },
    });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const table = await screen.findByRole("table", { name: "6 agents and relays are not up to date" });
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows.map((r) => within(r).getAllByRole("cell")[0]!.textContent)).toEqual([
      "gateway · Relay",
      "web-01",
      "web-02",
      "db-01",
      "db-02",
      "app-01",
    ]);
    expect(rows[0]).toHaveTextContent("Update faileddid not connect");
    expect(rows[0]!.querySelector("time")).toHaveAttribute("datetime", "2026-10-27T10:05:00.000Z");
    expect(rows[1]).toHaveTextContent("0.2.0→to0.3.0");
    expect(rows[1]).toHaveTextContent("Next passIts update starts soon");
    expect(rows[2]).toHaveTextContent("Waits for its relayIts relay is updated first");
    expect(rows[3]).toHaveTextContent(/OfflineFor 4\d min · updated once back/);
    expect(rows[4]).toHaveTextContent("Next batchAfter the updates in progress on its site");
    expect(rows[5]).toHaveTextContent("Updating");
    expect(within(rows[0]!).getByRole("link", { name: /^View machine/ })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/settings\/relays\/view\/?\?id=relay-1$/),
    );
    expect(within(rows[1]!).getByRole("link", { name: /^View machine/ })).toHaveAttribute("href", expect.stringMatching(/\?id=srv-1$/));
    // Only the totals that hold some are read.
    expect(fetchMock.mock.calls.some(([url]) => String(url).includes("/agent/peers?state=failed"))).toBe(false);
  });

  it("are not listed when everything is up to date", async () => {
    const s = status();
    s.agents.totals = { ...zero, up_to_date: 5 };
    const fetchMock = stubFetch({ "GET /api/auto-update": { status: 200, body: s } });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    expect(await screen.findByRole("region", { name: "Progress" })).toHaveTextContent("5 / 5agents up to date");
    expect(screen.queryByRole("table", { name: /not up to date/ })).not.toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});

describe("the list behind a count", () => {
  beforeEach(() => setUrl("/admin/updates/"));

  it("opens under the summary and closes on a second click", async () => {
    const user = userEvent.setup();
    stubFetch({ "GET /api/auto-update": { status: 200, body: status() }, ...BEHIND, [AGENTS_WAITING]: { status: 200, body: waiting } });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const agents = await screen.findByRole("list", { name: "Agents" });
    const tile = within(agents).getByRole("button", { name: "4 waiting" });
    expect(tile).toHaveAttribute("aria-expanded", "false");
    // Nothing to list behind a zero.
    expect(within(agents).queryByRole("button", { name: "0 failed" })).not.toBeInTheDocument();

    await user.click(tile);
    expect(tile).toHaveAttribute("aria-expanded", "true");
    expect(window.location.search).toBe("?agents=waiting");
    const list = await screen.findByRole("table", { name: "Agents waiting" });
    expect(document.getElementById(tile.getAttribute("aria-controls")!)).toContainElement(list);
    expect(within(list).getByRole("link", { name: "web-01" })).toHaveAttribute("href", expect.stringMatching(/^\/servers\/view\/?\?id=srv-1$/));
    expect(within(list).getByRole("row", { name: /web-02/ })).toHaveTextContent("Waits for its relay to be updated first");
    expect(within(list).getByRole("row", { name: /web-01/ })).toHaveTextContent("0.2.0");

    await user.click(tile);
    expect(tile).toHaveAttribute("aria-expanded", "false");
    expect(window.location.search).toBe("");
    expect(screen.queryByRole("table", { name: "Agents waiting" })).not.toBeInTheDocument();
  });

  it("opens from the URL, with why each update failed", async () => {
    setUrl("/admin/updates/?relays=failed");
    const s = status();
    s.relays = { ...s.relays, totals: { ...zero, failed: 1 } };
    const failed = peer({
      id: "relay-1",
      name: "gateway",
      state: "failed",
      error: "the new version did not connect",
      finished_at: "2026-10-27T10:05:00Z",
    });
    stubFetch({
      "GET /api/auto-update": { status: 200, body: s },
      ...BEHIND,
      "GET /api/auto-update/relay/peers?state=failed&limit=500": {
        status: 200,
        body: { target: "0.3.0", total: 1, peers: [failed] },
      },
    });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const list = await screen.findByRole("table", { name: "Relays whose update failed" });
    expect(within(list).getByRole("link", { name: "gateway" })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/settings\/relays\/view\/?\?id=relay-1$/),
    );
    expect(within(list).getByRole("row", { name: /gateway/ })).toHaveTextContent("the new version did not connect");
    expect(within(list).getByRole("row", { name: /gateway/ }).querySelector("time")).toHaveAttribute(
      "datetime",
      "2026-10-27T10:05:00.000Z",
    );
    const relays = screen.getByRole("list", { name: "Relays" });
    expect(within(relays).getByRole("button", { name: "1 failed" })).toHaveAttribute("aria-expanded", "true");
  });

  it("opens for one site from its count, and widens to every site", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      "GET /api/auto-update": { status: 200, body: status() },
      ...BEHIND,
      [`${AGENTS_WAITING}&site_id=s1`]: { status: 200, body: { ...waiting, total: 5, peers: waiting.peers } },
      [AGENTS_WAITING]: { status: 200, body: waiting },
    });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const sites = await screen.findByRole("table", { name: "By site" });
    const paris = within(sites).getByRole("row", { name: /paris/ });
    const link = within(paris).getByRole("link", { name: "4 waiting" });
    expect(link).toHaveAttribute("href", "/admin/updates/?agents=waiting&agentsSite=s1");
    // Zeros are not listed.
    expect(within(within(sites).getByRole("row", { name: /lyon/ })).queryByRole("link", { name: /waiting|up to date/ })).not.toBeInTheDocument();

    await user.click(link);
    expect(window.location.search).toBe("?agents=waiting&agentsSite=s1");
    expect(await screen.findByRole("table", { name: "Agents waiting in paris" })).toBeInTheDocument();
    expect(screen.getByText("The first 4 of 5.")).toBeInTheDocument();
    expect(fetchMock.mock.calls.some(([url]) => String(url).endsWith("site_id=s1"))).toBe(true);

    await user.click(screen.getByRole("button", { name: "All sites" }));
    expect(window.location.search).toBe("?agents=waiting");
    expect(await screen.findByRole("table", { name: "Agents waiting" })).toBeInTheDocument();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    setUrl("/admin/updates/?agents=waiting");
    stubFetch({ "GET /api/auto-update": { status: 200, body: status() }, ...BEHIND, [AGENTS_WAITING]: { status: 200, body: waiting } });
    render(
      <As user={globalAdmin}>
        <AutoUpdatePage />
      </As>,
    );
    const list = await screen.findByRole("table", { name: "Agents en attente" });
    expect(within(list).getByRole("row", { name: /web-02/ })).toHaveTextContent(
      "Attend d’abord la mise à jour de son relais",
    );
    expect(within(list).getByRole("columnheader", { name: "Serveur" })).toBeInTheDocument();
    const paris = within(screen.getByRole("table", { name: "Par site" })).getByRole("row", { name: /paris/ });
    expect(within(paris).getByRole("link", { name: "4 en attente" })).toBeInTheDocument();
  });
});

describe("the next batch", () => {
  const now = new Date("2026-10-27T10:15:00Z");

  it("says when it goes, or what it waits for", () => {
    const s = status();
    expect(nextBatchText(s, now)).toBe("after the updates in progress");
    s.agents.next_batch_at = "2026-10-27T10:20:00Z";
    expect(nextBatchText(s, now)).toBe("in 5 min");
    s.agents.next_batch_at = "2026-10-27T10:10:00Z";
    expect(nextBatchText(s, now)).toBe("soon");
    s.agents.next_batch_at = null;
    s.agents.totals = { ...zero, up_to_date: 7, waiting: 1, waiting_offline: 1 };
    expect(nextBatchText(s, now)).toBe("when the agent is back online");
    s.agents.totals = { ...zero, waiting: 3, waiting_offline: 1 };
    expect(nextBatchText(s, now)).toBe("none, see why below");
    s.agents.totals = { ...zero, up_to_date: 3 };
    expect(nextBatchText(s, now)).toBe("nothing to update");
    expect(nextBatchText(halted(), now)).toBe("once the rollout is resumed");
    const paused = status();
    paused.settings.paused = true;
    expect(nextBatchText(paused, now)).toBe("paused");
  });

  it("names what holds a whole rollout back", () => {
    expect(blocker(status(), status().agents)).toBeNull();
    const behind = status();
    behind.agents.target = null;
    behind.agents.latest = "0.4.0";
    expect(blocker(behind, behind.agents)?.[0]).toContain("update the server first");
  });
});
