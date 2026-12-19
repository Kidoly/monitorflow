import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { ServerDetail } from "@/lib/api";
import { As, customerAdmin, single, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";

import { COMMANDS_PAGE, ServerPage } from "./ServerPage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ID = "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a01";
const NOW = new Date("2026-12-19T19:30:00");

const kinds = { shell: "accepted", ai_commands: "accepted", software: "accepted", software_off: "accepted" };
const web1: ServerDetail = {
  id: ID,
  peer_id: "web-1",
  hostname: "web-1",
  site_id: "site-1",
  site_name: "paris",
  customer_id: "c1",
  customer_name: "acme",
  relay_id: null,
  os_family: "debian",
  os_version: "12",
  agent_version: "0.2.0",
  created_at: "2026-11-04T09:12:00",
  revoked_at: null,
  status: "online",
  connected_at: "2026-12-19T19:21:00",
  last_heartbeat: new Date(NOW.getTime() - 6_000).toISOString(),
  via_relay: null,
  open_incidents: 0,
  cert_not_after: "2026-12-23T10:00:00",
  certificate: {
    serial: "3f2a",
    not_before: "2026-11-23T10:00:00Z",
    not_after: "2026-12-23T10:00:00",
    issued_at: "2026-11-23T10:00:00Z",
    revoked: false,
    revoked_at: null,
    revocation_reason: null,
  },
  command_kinds: kinds,
  ai_commands_change: {
    command_id: "c7",
    on: true,
    state: "succeeded",
    requested_by: "alice",
    issued_at: "2026-12-01T14:01:00Z",
    finished_at: "2026-12-01T14:02:00Z",
    error: null,
  },
};

const ok = (body: unknown) => ({ status: 200, body });
const LIMITED = { available: false, reason: "disabled", detail: "/ is on plain ext4", local_reason: { code: "root_not_covered", fs_type: "ext4" } };
const LVM = { available: true, reason: "disabled", method: "lvm", detail: "LVM snapshot of /" };

function routes(overrides: Record<string, unknown> = {}) {
  return {
    [`GET /api/servers/${ID}`]: ok(web1),
    [`GET /api/servers/${ID}/sensors`]: ok({ server_id: ID, site_id: "site-1", sensors: [], revision: 1, applied_revision: 1, in_sync: true }),
    [`GET /api/servers/${ID}/sensor-values`]: ok({ start: 0, end: 0, step: 120, sensors: [] }),
    [`GET /api/incidents?state=open&server_id=${ID}&limit=500`]: ok({ incidents: [], next_cursor: null }),
    [`GET /api/servers/${ID}/commands?limit=${COMMANDS_PAGE}`]: ok({ commands: [], next_cursor: null }),
    "GET /api/agent-releases": ok({ versions: ["0.2.0"], latest: "0.2.0" }),
    [`GET /api/servers/${ID}/thresholds/effective`]: ok({ server_id: ID, site_id: "site-1", revision: 1, thresholds: [] }),
    [`GET /api/servers/${ID}/sensor_configs`]: ok({ entries: [] }),
    "GET /api/sites/site-1/sensors": ok({ site_id: "site-1", check_interval_ms: 60_000, check_interval_origin: "default", sensors: [] }),
    [`GET /api/servers/${ID}/rollback`]: ok({ snapshots: LVM, not_covered: [], local_snapshots: [] }),
    [`GET /api/servers/${ID}/proxmox`]: ok({ clusters: [], mapping: null, snapshots: null }),
    ...overrides,
  } as Parameters<typeof stubFetch>[0];
}

const admin = single(customerAdmin);

/** Shows the page as `user` and opens Details. */
async function details(user = admin) {
  render(
    <As user={user}>
      <ServerPage id={ID} />
    </As>,
  );
  await screen.findByRole("heading", { level: 1, name: "web-1" });
  await userEvent.click(screen.getByRole("button", { name: /^(Details|Détails)$/ }));
  return document.querySelector("dl")!;
}

const cells = (dl: HTMLElement) =>
  [...dl.querySelectorAll("dt")].map((dt) => `${dt.textContent} | ${dt.nextElementSibling!.textContent}`);
const posted = (fetchMock: ReturnType<typeof stubFetch>) => fetchMock.mock.calls.filter(([, init]) => init?.method && init.method !== "GET");

describe("The server's Details panel", () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.setSystemTime(NOW);
    setUrl(`/servers/view/?id=${ID}`);
  });
  afterEach(() => vi.useRealTimers());

  it("says when it was added, connected and certified, then its switches, in short French dates, with no Commands line", async () => {
    setActiveLocale("fr");
    stubFetch(routes());
    const dl = await details();
    expect(cells(dl)).toEqual([
      "Ajouté | 4 nov. 2026",
      "Connecté depuis | aujourd’hui 19:21",
      "Certificat | valide jusqu’au 23 déc. · renouvellement auto",
      "Commandes IA | Activées par alice",
      "Installations de logiciels | Autorisées",
      "Alerte hors ligne | Après 5 min sans nouvelles",
    ]);
    expect(within(dl).getAllByRole("switch").map((s) => s.getAttribute("aria-label"))).toEqual([
      "Commandes IA",
      "Installations de logiciels",
      "Alerte hors ligne",
    ]);
  });

  it("asks before turning AI commands off, and sends nothing on Cancel", async () => {
    const fetchMock = stubFetch(routes({ [`POST /api/servers/${ID}/ai-commands`]: { status: 201, body: { id: "c8" } } }));
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    await details();
    const toggle = screen.getByRole("switch", { name: "AI commands" });
    await user.click(toggle);
    expect(toggle).not.toBeChecked();
    const confirm = screen.getByRole("form", { name: "Turn AI commands off on web-1?" });
    await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
    expect(toggle).toBeChecked();
    expect(screen.queryByRole("form", { name: /Turn AI commands off/ })).not.toBeInTheDocument();
    expect(posted(fetchMock)).toEqual([]);

    await user.click(toggle);
    await user.click(screen.getByRole("button", { name: "Turn off" }));
    await vi.waitFor(() =>
      expect(fetchMock).toHaveBeenCalledWith(
        `/api/servers/${ID}/ai-commands`,
        expect.objectContaining({ method: "POST", body: JSON.stringify({ on: false }) }),
      ),
    );
  });

  it("asks before turning software installs off", async () => {
    const fetchMock = stubFetch(routes({ [`POST /api/servers/${ID}/software`]: { status: 201, body: { id: "c9" } } }));
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    await details();
    await user.click(screen.getByRole("switch", { name: "Software installs" }));
    expect(posted(fetchMock)).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Turn off software installs" }));
    await vi.waitFor(() =>
      expect(fetchMock).toHaveBeenCalledWith(
        `/api/servers/${ID}/software`,
        expect.objectContaining({ method: "POST", body: JSON.stringify({ on: false }) }),
      ),
    );
  });

  it("turns offline alerts off at once", async () => {
    const fetchMock = stubFetch(routes({ [`PUT /api/servers/${ID}/offline-alerts`]: ok({ enabled: false }) }));
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    await details();
    await user.click(screen.getByRole("switch", { name: "Offline alert" }));
    await vi.waitFor(() =>
      expect(fetchMock).toHaveBeenCalledWith(
        `/api/servers/${ID}/offline-alerts`,
        expect.objectContaining({ method: "PUT", body: JSON.stringify({ enabled: false }) }),
      ),
    );
  });

  it("shows a viewer the same words, without switches", async () => {
    stubFetch(routes());
    const dl = await details(viewer);
    expect(dl).toHaveTextContent(/AI commands\s*Turned on by alice/);
    expect(dl).toHaveTextContent(/Offline alert\s*After 5 min without news/);
    expect(within(dl).queryAllByRole("switch")).toEqual([]);
  });

  it("says across the panel why rollback is limited, as the header's badge does, and nothing when it works", async () => {
    stubFetch(routes({ [`GET /api/servers/${ID}/rollback`]: ok({ snapshots: LIMITED, not_covered: [], local_snapshots: [] }) }));
    const { unmount } = render(
      <As user={admin}>
        <ServerPage id={ID} />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Details" }));
    const row = (await within(document.querySelector("dl")!).findByText("Rollback limited")).parentElement!;
    expect(row.querySelector("dd")).toHaveTextContent("/ is on plain ext4, so changes run without a snapshot.");
    const tips = screen.getAllByRole("tooltip", { hidden: true }).map((tip) => tip.textContent);
    expect(tips).toContain("/ is on plain ext4, so changes run without a snapshot.");
    unmount();

    stubFetch(routes());
    const dl = await details();
    expect(dl).not.toHaveTextContent(/Rollback/);
  });
});
