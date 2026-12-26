import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { customerAdmin } from "@/test/admin";
import { CAMPAIGN_ID, WEB1, WEB2, detail, server } from "@/test/campaigns";
import { stubFetch } from "@/test/fetch";

import type { CampaignServerStatus } from "@/lib/api";
import { draftFromCampaign } from "@/lib/campaigns";

import { CampaignForm } from "./CampaignForm";

const push = vi.fn();
vi.mock("next/navigation", () => ({ useRouter: () => ({ push }) }));

const inventory = {
  "GET /api/customers": {
    status: 200,
    body: {
      customers: [
        { id: "c1", name: "acme", site_count: 1 },
        { id: "c9", name: "other", site_count: 1 },
      ],
    },
  },
  "GET /api/sites": {
    status: 200,
    body: {
      sites: [{ id: "site-1", name: "paris", server_count: 2, relay_count: 0, customer_id: "c1", customer_name: "acme" }],
    },
  },
  "GET /api/servers": {
    status: 200,
    body: { servers: [server(), server({ id: WEB2, peer_id: "web-2", hostname: "web-2" })], next_cursor: null },
  },
};

describe("CampaignForm", () => {
  it("speaks French when that is the language", async () => {
    setActiveLocale("fr");
    const user = userEvent.setup();
    stubFetch({
      ...inventory,
      "GET /api/servers": {
        status: 200,
        body: { servers: [server(), server({ id: WEB2, peer_id: "web-2", hostname: "web-2", package_updates: false })], next_cursor: null },
      },
    });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "Nouvelle campagne" });
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    expect(screen.getByRole("status")).toHaveTextContent("1 serveur · 1 Debian");
    expect(screen.getByText(/^1 laissé de côté/)).toHaveTextContent("les mises à jour de paquets n’y sont pas disponibles.");
    expect(within(form).getByLabelText("Abandonner un serveur qui n’a pas démarré après")).toHaveTextContent("1 heure");
  });

  it("leaves out hosts that take no package updates, and says so", async () => {
    const user = userEvent.setup();
    stubFetch({
      ...inventory,
      "GET /api/servers": {
        status: 200,
        body: { servers: [server(), server({ id: WEB2, peer_id: "web-2", hostname: "web-2", package_updates: false })], next_cursor: null },
      },
    });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    expect(screen.getByRole("status")).toHaveTextContent("1 server · 1 Debian");
    expect(screen.getByText("1 left out: package updates aren't available on it.")).toBeInTheDocument();
    await user.click(within(form).getByRole("radio", { name: "Chosen servers" }));
    expect(within(form).getByRole("checkbox", { name: /web-2/ })).toBeDisabled();
    expect(within(form).getByRole("checkbox", { name: /web-2/ })).not.toBeChecked();
  });

  it("names the servers' site only when there are several", async () => {
    stubFetch({
      ...inventory,
      "GET /api/servers": {
        status: 200,
        body: { servers: [server(), server({ id: WEB2, peer_id: "web-2", hostname: "web-2", package_updates: false })], next_cursor: null },
      },
    });
    const user = userEvent.setup();
    const { unmount } = render(<CampaignForm me={customerAdmin} />);
    await user.click(await screen.findByRole("radio", { name: "Chosen servers" }));
    const list = screen.getByRole("list", { name: "Servers" });
    expect(list).toHaveTextContent(/web-1 paris · Debian 12web-2 paris · Debian 12 · .+/);
    unmount();
    render(<CampaignForm me={{ ...customerAdmin, multi_site: false }} />);
    await user.click(await screen.findByRole("radio", { name: "Chosen servers" }));
    const alone = screen.getByRole("list", { name: "Servers" });
    expect(alone).not.toHaveTextContent("paris");
    expect(alone).toHaveTextContent(/^web-1 Debian 12web-2 Debian 12 · .+$/);
  });

  it("creates a campaign with a pilot wave and a window, then opens it", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({ ...inventory, "POST /api/campaigns": { status: 201, body: detail() } });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    // Only administered customers are offered.
    expect(within(form).getByLabelText("Customer")).toHaveTextContent("acme");
    expect(within(form).getByLabelText("Customer")).not.toHaveTextContent("other");

    await user.type(within(form).getByLabelText("Name"), "October updates");
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    expect(screen.getByRole("status")).toHaveTextContent("2 servers · 2 Debian");
    expect(screen.getByText(/Everything goes in one batch of 2 servers/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Split into batches" }));
    expect(screen.getByText(/Servers per batch: batch 1: 1, batch 2: 1/)).toBeInTheDocument();
    await user.click(screen.getByRole("radio", { name: "Security only" }));
    await user.click(screen.getByRole("button", { name: "Add window" }));
    const window = screen.getByRole("group", { name: "Window 1" });
    await user.clear(within(window).getByLabelText("Time zone"));
    await user.type(within(window).getByLabelText("Time zone"), "Europe/Paris");
    await user.clear(screen.getByLabelText("Stop a batch when more than"));
    await user.type(screen.getByLabelText("Stop a batch when more than"), "1");
    await user.click(screen.getByRole("button", { name: "Save as draft" }));

    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(call?.[1]?.body as string)).toEqual({
      customer_id: "c1",
      name: "October updates",
      site_id: "site-1",
      server_ids: [],
      waves: [{ size: 1 }],
      packages: [],
      security_only: true,
      allow_reboot: false,
      command_ttl_s: 3600,
      failure_threshold: { value: 1, unit: "count" },
      windows: [{ kind: "weekly", weekdays: [6, 7], start: "22:00", end: "04:00", timezone: "Europe/Paris" }],
      retry_offline: true,
    });
    expect(push).toHaveBeenCalledWith(expect.stringContaining(`id=${CAMPAIGN_ID}`));
  });

  it("plans from the servers with a tag, and adds others besides (ADR-0240)", async () => {
    const user = userEvent.setup();
    const databases = { id: "t1", name: "databases", color: "teal" as const, by_hand: true, by_rule: false };
    const fetchMock = stubFetch({
      ...inventory,
      "GET /api/servers": {
        status: 200,
        body: { servers: [server({ tags: [databases] }), server({ id: WEB2, peer_id: "web-2", hostname: "web-2" })], next_cursor: null },
      },
      "POST /api/campaigns": { status: 201, body: detail() },
    });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    await user.type(within(form).getByLabelText("Name"), "Database updates");
    await user.click(within(form).getByRole("radio", { name: "Servers with a tag" }));
    expect(within(form).getByLabelText("Tag")).toHaveValue("t1");
    expect(screen.getByRole("status")).toHaveTextContent("1 server · 1 Debian");
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(call?.[1]?.body as string)).toMatchObject({ tag_id: "t1", server_ids: [] });
    expect(JSON.parse(call?.[1]?.body as string)).not.toHaveProperty("site_id");
  });

  it("saves and starts, and says so when the start is refused", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      ...inventory,
      "POST /api/campaigns": { status: 201, body: detail({ state: "draft", current_wave: null }) },
      [`POST /api/campaigns/${CAMPAIGN_ID}/start`]: [
        { status: 200, body: detail({ state: "scheduled", current_wave: null }) },
        { status: 409, body: { error: "cannot start a campaign that is scheduled" } },
      ],
    });
    const { unmount } = render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    await user.type(within(form).getByLabelText("Name"), "Tonight");
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    const summary = screen.getByRole("complementary", { name: "What will happen" });
    expect(summary).toHaveTextContent("Target2 servers of site paris, in 1 batch");
    expect(summary).toHaveTextContent("InstallsAll upgrades");
    expect(summary).toHaveTextContent("WhenOnceAny time");
    expect(summary).toHaveTextContent("StopsAt the first failed server");
    await user.click(within(summary).getByRole("button", { name: "Save and start" }));
    await vi.waitFor(() => expect(push).toHaveBeenCalledWith(expect.stringContaining(`id=${CAMPAIGN_ID}`)));
    const urls = fetchMock.mock.calls.map(([url, init]) => `${init?.method ?? "GET"} ${String(url)}`);
    expect(urls).toContain("POST /api/campaigns");
    expect(urls).toContain(`POST /api/campaigns/${CAMPAIGN_ID}/start`);
    unmount();

    push.mockClear();
    render(<CampaignForm me={customerAdmin} />);
    const again = await screen.findByRole("form", { name: "New campaign" });
    await user.type(within(again).getByLabelText("Name"), "Tonight");
    await user.selectOptions(within(again).getByLabelText("Site"), "site-1");
    await user.click(screen.getByRole("button", { name: "Save and start" }));
    expect(await screen.findByText(/Saved as a draft, but it did not start/)).toBeInTheDocument();
    // Saved once: the way on is the campaign's page, not a second save.
    expect(screen.getByRole("link", { name: "Open the campaign" })).toHaveAttribute("href", expect.stringContaining(`id=${CAMPAIGN_ID}`));
    expect(screen.queryByRole("button", { name: "Save as draft" })).not.toBeInTheDocument();
    expect(push).not.toHaveBeenCalled();
  });

  it("does not count offline servers as failures unless unticked", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({ ...inventory, "POST /api/campaigns": { status: 201, body: detail() } });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    const option = within(form).getByRole("switch", { name: /^Do not count offline servers as failures/ });
    expect(option).toBeChecked();
    const summary = screen.getByRole("complementary", { name: "What will happen" });
    expect(summary).toHaveTextContent("Offline servers are set aside, not failed");
    await user.type(within(form).getByLabelText("Name"), "Strict");
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    await user.click(option);
    expect(summary).not.toHaveTextContent("set aside");
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(call?.[1]?.body as string)).not.toHaveProperty("retry_offline");
  });

  it("says when the windows typed next open, as the server works it out", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      ...inventory,
      "POST /api/campaigns/next-window": {
        status: 200,
        body: { next_window: { starts_at: "2099-01-03T21:00:00Z", ends_at: "2099-01-04T03:00:00Z" } },
      },
    });
    render(<CampaignForm me={customerAdmin} />);
    const summary = await screen.findByRole("complementary", { name: "What will happen" });
    expect(summary).not.toHaveTextContent("Next window");
    await user.click(screen.getByRole("button", { name: "Add window" }));
    expect(await within(summary).findByText(/^Next window: .*Jan 3/)).toBeInTheDocument();
    const call = fetchMock.mock.calls.find(([url]) => String(url).endsWith("/next-window"));
    expect(JSON.parse(call?.[1]?.body as string).windows).toHaveLength(1);
  });

  it("runs a campaign again at each window when asked, which needs a recurring window", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({ ...inventory, "POST /api/campaigns": { status: 201, body: detail() } });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    await user.type(within(form).getByLabelText("Name"), "Nightly");
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    await user.click(within(form).getByRole("switch", { name: /^Run again at each window/ }));
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    expect(screen.getByText("A campaign that runs again at each window needs a weekly, monthly or yearly window.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Add window" }));
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(call?.[1]?.body as string)).toMatchObject({ recurring: true });
  });

  it("shows client-side errors without sending, then API errors", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      ...inventory,
      "POST /api/campaigns": { status: 400, body: { error: "unknown time zone `Mars/Base`" } },
    });
    render(<CampaignForm me={customerAdmin} />);
    await user.click(await screen.findByRole("button", { name: "Save as draft" }));
    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("The name must be 1 to 64 characters");
    expect(alert).toHaveTextContent("Choose a site or servers to update.");
    expect(fetchMock.mock.calls.some(([, init]) => init?.method === "POST")).toBe(false);

    await user.type(screen.getByLabelText("Name"), "October");
    await user.click(screen.getByRole("radio", { name: "Chosen servers" }));
    await user.click(screen.getByRole("checkbox", { name: /web-1/ }));
    await user.click(screen.getByRole("button", { name: "Add window" }));
    await user.clear(screen.getByLabelText("Time zone"));
    await user.type(screen.getByLabelText("Time zone"), "Mars/Base");
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("unknown time zone `Mars/Base`");
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(call?.[1]?.body as string)).toMatchObject({ server_ids: [WEB1] });
  });

  it("creates an agent update campaign when the server holds releases", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      ...inventory,
      "GET /api/agent-releases": { status: 200, body: { versions: ["0.3.0", "0.2.0"], latest: "0.3.0" } },
      "POST /api/campaigns": { status: 201, body: detail() },
    });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    await user.type(within(form).getByLabelText("Name"), "Agents 0.3.0");
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    await user.click(await screen.findByRole("radio", { name: /^MonitorFlow agent/ }));
    expect(screen.getByLabelText("Agent version")).toHaveValue("0.3.0");
    expect(screen.queryByRole("switch", { name: /^Allow reboot/ })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(call?.[1]?.body as string)).toMatchObject({
      packages: [],
      security_only: false,
      allow_reboot: false,
      agent_version: "0.3.0",
    });
  });

  it("updates third-party apps alone when asked, with the managers chosen", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({ ...inventory, "POST /api/campaigns": { status: 201, body: detail() } });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    await user.type(within(form).getByLabelText("Name"), "Apps");
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    expect(screen.getByRole("radio", { name: /^OS updates/ })).toBeChecked();
    expect(screen.queryByRole("group", { name: "App managers" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("radio", { name: "Security only" }));
    // OS updates and apps together, then apps alone.
    await user.click(screen.getByRole("switch", { name: "And third-party apps" }));
    expect(screen.getByRole("group", { name: "App managers" })).toBeInTheDocument();
    await user.click(screen.getByRole("radio", { name: /^Third-party apps/ }));
    expect(screen.queryByRole("radio", { name: "Security only" })).not.toBeInTheDocument();
    expect(screen.queryByRole("switch", { name: /^Allow a major upgrade/ })).not.toBeInTheDocument();
    expect(screen.getByText(/no security classification/)).toBeInTheDocument();
    const managers = screen.getByRole("group", { name: "App managers" });
    await user.click(within(managers).getByRole("checkbox", { name: "winget" }));
    await user.click(within(managers).getByRole("checkbox", { name: "Snap" }));
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(call?.[1]?.body as string)).toMatchObject({
      packages: [],
      security_only: false,
      include_os: false,
      third_party: [{ manager: "flatpak", packages: [] }],
    });
  });

  it("leaves out the Linux packages and apps typed in the Linux settings", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({ ...inventory, "POST /api/campaigns": { status: 201, body: detail() } });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    await user.type(within(form).getByLabelText("Name"), "Kernel later");
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    const linux = within(form).getByText("Linux settings").closest("details")!;
    expect(linux).toHaveTextContent("Linux settings · 2 servers concerned");
    expect(within(linux).queryByLabelText(/^Excluded snaps/)).not.toBeInTheDocument();
    await user.type(within(linux).getByLabelText(/^Excluded packages/), "linux-image-* postgresql-16");
    expect(linux).toHaveTextContent("2 exclusions");
    await user.click(screen.getByRole("switch", { name: "And third-party apps" }));
    await user.type(within(linux).getByLabelText(/^Excluded snaps/), "lxd");
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(call?.[1]?.body as string).exclude).toEqual([
      { manager: "os", pattern: "linux-image-*" },
      { manager: "os", pattern: "postgresql-16" },
      { manager: "snap", pattern: "lxd" },
    ]);
  });

  it("folds the Windows settings and makes a major upgrade an option of OS updates", async () => {
    const user = userEvent.setup();
    stubFetch({
      ...inventory,
      "GET /api/servers": {
        status: 200,
        body: { servers: [server(), server({ id: WEB2, peer_id: "win-1", hostname: "win-1", os_family: "windows" })], next_cursor: null },
      },
      "GET /api/major-upgrades?customer_id=c1": { status: 200, body: { servers: [] } },
    });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    const windows = within(form).getByText("Windows settings").closest("details")!;
    expect(windows).not.toHaveAttribute("open");
    expect(windows).toHaveTextContent("Windows settings · 1 server concerned · every classification but Upgrades");
    await user.click(within(windows).getByRole("checkbox", { name: "Security updates" }));
    expect(windows).toHaveTextContent("1 classification approved");

    await user.click(within(form).getByRole("switch", { name: /^Allow a major upgrade/ }));
    expect(within(form).queryByRole("radio", { name: "Security only" })).not.toBeInTheDocument();
    expect(within(form).getByLabelText("Upgrade")).toBeInTheDocument();
    expect(within(form).queryByText("Windows settings")).not.toBeInTheDocument();
    await user.click(within(form).getByRole("switch", { name: /^Allow a major upgrade/ }));
    expect(within(form).getByRole("radio", { name: "All" })).toBeChecked();
  });

  it("offers no agent update without releases", async () => {
    stubFetch({ ...inventory, "GET /api/agent-releases": { status: 200, body: { versions: [], latest: null } } });
    render(<CampaignForm me={customerAdmin} />);
    await screen.findByRole("form", { name: "New campaign" });
    expect(screen.queryByRole("radio", { name: /^MonitorFlow agent/ })).not.toBeInTheDocument();
  });

  it("saves an edited campaign as a whole, with its batches as they were written", async () => {
    const user = userEvent.setup();
    const source = detail({
      state: "draft",
      current_wave: null,
      site_id: "site-1",
      server_ids: [],
      wave_specs: [{ percent: 50 }],
      windows: [{ kind: "weekly", weekdays: [6], start: "22:00", end: "04:00", timezone: "Europe/Paris" }],
    });
    const fetchMock = stubFetch({ ...inventory, [`PUT /api/campaigns/${CAMPAIGN_ID}`]: { status: 200, body: source } });
    render(<CampaignForm me={customerAdmin} initial={draftFromCampaign(source)} source={source} edit />);
    const form = await screen.findByRole("form", { name: "Edit October updates" });
    // The heading leaves the name to the way back above it.
    expect(screen.getByRole("heading", { level: 1, name: "Edit the campaign" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "October updates" })).toHaveAttribute("href", expect.stringContaining(CAMPAIGN_ID));
    // Its only window has its hours on one line, "+ Other window" at their end.
    expect(within(form).getByRole("button", { name: "+ Other window" })).toBeInTheDocument();
    await user.clear(within(form).getByLabelText("Name"));
    await user.type(within(form).getByLabelText("Name"), "November updates");
    // A draft stays one until started.
    expect(screen.getByRole("button", { name: "Save and start" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "PUT");
    expect(JSON.parse(call?.[1]?.body as string)).toMatchObject({
      name: "November updates",
      site_id: "site-1",
      waves: [{ percent: 50 }],
      security_only: true,
      windows: [{ kind: "weekly", weekdays: [6], start: "22:00", end: "04:00", timezone: "Europe/Paris" }],
    });
    expect(push).toHaveBeenCalledWith(expect.stringContaining(`id=${CAMPAIGN_ID}`));
  });

  it("locks what a run under way holds and sends it as the campaign has it", async () => {
    const user = userEvent.setup();
    const source = detail({
      site_id: "site-1",
      server_ids: [],
      wave_specs: [{ size: 1 }],
      spec: { packages: ["openssl"], security_only: false, allow_reboot: true, include_os: true, third_party: [] },
    });
    const fetchMock = stubFetch({ ...inventory, [`PUT /api/campaigns/${CAMPAIGN_ID}`]: { status: 200, body: source } });
    render(<CampaignForm me={customerAdmin} initial={draftFromCampaign(source)} source={source} edit />);
    const form = await screen.findByRole("form", { name: "Edit October updates" });
    expect(screen.getByText(/A run is under way/)).toBeInTheDocument();
    expect(within(form).getAllByText("Fixed while the campaign runs.")).toHaveLength(3);
    expect(within(form).getByLabelText("Site")).toBeDisabled();
    // A run under way is only saved: it neither starts nor becomes a draft.
    expect(screen.queryByRole("button", { name: "Save and start" })).not.toBeInTheDocument();
    expect(within(form).getByRole("switch", { name: /^Allow reboot/ })).toBeDisabled();
    expect(within(form).getByLabelText("Give up a server that has not started after")).toBeDisabled();
    // The failure threshold changes during a run.
    expect(within(form).getByLabelText("Stop a batch when more than")).toBeEnabled();
    await user.clear(within(form).getByLabelText("Name"));
    await user.type(within(form).getByLabelText("Name"), "Renamed");
    await user.click(screen.getByRole("button", { name: "Save changes" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "PUT");
    expect(JSON.parse(call?.[1]?.body as string)).toEqual({
      customer_id: "c1",
      name: "Renamed",
      site_id: "site-1",
      server_ids: [],
      waves: [{ size: 1 }],
      packages: ["openssl"],
      security_only: false,
      allow_reboot: true,
      command_ttl_s: 3600,
      failure_threshold: { value: 0, unit: "count" },
      windows: source.windows,
    });
  });

  it("says a finished campaign is saved for its next run", async () => {
    const idle = { ...detail().progress, in_progress: 0 };
    const source = detail({ state: "failed", finished_at: "2026-10-23T10:00:00Z", progress: idle });
    stubFetch(inventory);
    render(<CampaignForm me={customerAdmin} initial={draftFromCampaign(source)} source={source} edit />);
    expect(await screen.findByText(/is over\. Saving keeps its last run/)).toBeInTheDocument();
    expect(screen.queryByText("Fixed while the campaign runs.")).not.toBeInTheDocument();
    // Saving makes it a draft, which can start at once.
    expect(screen.getByRole("button", { name: "Save and start" })).toBeInTheDocument();

  });

  it("names the servers the last run gave up, under when to give up", async () => {
    const waves = detail().waves.map((w) => ({
      ...w,
      servers: w.servers.map((s) => ({ ...s, status: "expired" as CampaignServerStatus, finished_at: "2026-11-17T04:00:00Z" })),
    }));
    const idle = { total: 2, pending: 0, in_progress: 0, succeeded: 0, failed: 2, cancelled: 0 };
    const source = detail({ state: "completed", finished_at: "2026-11-17T04:00:00Z", progress: idle, waves });
    stubFetch(inventory);
    render(<CampaignForm me={customerAdmin} initial={draftFromCampaign(source)} source={source} edit />);
    expect(await screen.findByText(/That is what happened to web-1, web-2 on 17 Nov/)).toBeInTheDocument();
    expect(screen.getByText(/With 0, the batch stops at the first failure/)).toBeInTheDocument();
  });

  it("searches servers, pages through them, chooses all results and removes one", async () => {
    const user = userEvent.setup();
    const many = Array.from({ length: 120 }, (_, i) => {
      const n = String(i).padStart(3, "0");
      const windows = i % 2 === 1;
      return server({
        id: `s-${n}`,
        peer_id: `host-${n}`,
        hostname: `host-${n}`,
        ...(windows && { os_family: "windows", os_version: "Windows Server 2022" }),
      });
    });
    stubFetch({ ...inventory, "GET /api/servers": { status: 200, body: { servers: many, next_cursor: null } } });
    render(<CampaignForm me={customerAdmin} />);
    await user.click(await screen.findByRole("radio", { name: "Chosen servers" }));
    const list = screen.getByRole("list", { name: "Servers" });
    expect(within(list).getAllByRole("checkbox")).toHaveLength(10);
    expect(screen.getByText("1–10 of 120")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Next" }));
    expect(screen.getByText("11–20 of 120")).toBeInTheDocument();
    expect(within(list).getByText("host-010")).toBeInTheDocument();

    await user.type(screen.getByLabelText("Search servers"), "windows 2022");
    expect(screen.getByText("1–10 of 60")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Choose the 60 results" }));
    expect(screen.getByRole("status")).toHaveTextContent(/^60 servers · 60 Windows/);
    const chosen = screen.getByRole("group", { name: "60 servers chosen" });
    await user.click(within(chosen).getByRole("button", { name: "Remove host-001" }));
    expect(screen.getByRole("status")).toHaveTextContent(/^59 servers/);
    expect(screen.getByRole("button", { name: "Choose the 1 result" })).toBeEnabled();

    await user.clear(screen.getByLabelText("Search servers"));
    await user.type(screen.getByLabelText("Search servers"), "nothing-like-this");
    expect(screen.getByText("No server matches.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Remove all" }));
    expect(screen.getByRole("status")).toHaveTextContent(/^0 servers$/);
  });

  it("asks for the dates of a window switched to once, instead of showing broken ones", async () => {
    const user = userEvent.setup();
    stubFetch(inventory);
    const { container } = render(<CampaignForm me={customerAdmin} />);
    await screen.findByLabelText("Name");
    await user.click(screen.getByRole("button", { name: "Add window" }));
    await user.selectOptions(screen.getByLabelText("Repeats"), "once");
    expect(screen.getByText("Once, dates not chosen yet")).toBeInTheDocument();
    expect(container.textContent).not.toMatch(/NaN|Invalid/);
  });

  it("makes a window a card that repeats every week, month or year", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({ ...inventory, "POST /api/campaigns": { status: 201, body: detail() } });
    render(<CampaignForm me={customerAdmin} />);
    await user.type(await screen.findByLabelText("Name"), "Patch Tuesday");
    await user.selectOptions(screen.getByLabelText("Site"), "site-1");
    await user.click(screen.getByRole("button", { name: "Add window" }));
    await user.click(screen.getByRole("button", { name: "+ Other window" }));
    const first = screen.getByRole("group", { name: "Window 1" });
    const days = within(first).getByRole("group", { name: "Days" });
    expect(within(days).getByRole("button", { name: "Sat" })).toHaveAttribute("aria-pressed", "true");
    await user.click(within(days).getByRole("button", { name: "Sun" }));
    await user.click(within(days).getByRole("button", { name: "Fri" }));
    expect(within(first).getByText(/^Fri, Sat 22:00–04:00/)).toBeInTheDocument();

    const second = screen.getByRole("group", { name: "Window 2" });
    await user.selectOptions(within(second).getByLabelText("Repeats"), "monthly");
    await user.selectOptions(within(second).getByLabelText("On"), "weekday");
    await user.selectOptions(within(second).getByLabelText("Week"), "2");
    await user.selectOptions(within(second).getByLabelText("Weekday"), "2");
    expect(within(second).getByText(/^Second Tuesday of each month 22:00–04:00/)).toBeInTheDocument();
    await user.click(within(within(second).getByRole("group", { name: "Months" })).getByRole("button", { name: "Feb" }));
    expect(within(second).getByText(/^Second Tuesday of Jan, Mar,/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "+ Other window" }));
    const third = screen.getByRole("group", { name: "Window 3" });
    await user.selectOptions(within(third).getByLabelText("Repeats"), "yearly");
    await user.selectOptions(within(third).getByLabelText("Month"), "12");
    await user.clear(within(third).getByLabelText("Day"));
    await user.type(within(third).getByLabelText("Day"), "31");
    expect(within(third).getByText("A month without day 31 has no window.")).toBeInTheDocument();
    expect(within(third).getByText(/^Every year on December 31 22:00–04:00/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    const zone = expect.any(String);
    expect(JSON.parse(call?.[1]?.body as string).windows).toEqual([
      { kind: "weekly", weekdays: [5, 6], start: "22:00", end: "04:00", timezone: zone },
      {
        kind: "monthly",
        month_week: 2,
        weekday: 2,
        months: [1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
        start: "22:00",
        end: "04:00",
        timezone: zone,
      },
      { kind: "monthly", month_day: 31, months: [12], start: "22:00", end: "04:00", timezone: zone },
    ]);
  });

  it("installs software of the catalogue on the servers of its manager (ADR-0188)", async () => {
    const user = userEvent.setup();
    const SEVEN = "1b7c5d6e-1f2a-4b3c-8d4e-5f6a7b8c9d01";
    const fetchMock = stubFetch({
      ...inventory,
      "GET /api/servers": {
        status: 200,
        body: { servers: [server(), server({ id: WEB2, peer_id: "win-1", hostname: "win-1", os_family: "windows" })], next_cursor: null },
      },
      "GET /api/software?customer_id=c1": {
        status: 200,
        body: {
          software: [
            { id: SEVEN, customer_id: null, name: "7-Zip", manager: "winget", package_id: "7zip.7zip", source: "winget", description: "", created_by: null, created_at: "", updated_at: "" },
          ],
        },
      },
      "POST /api/campaigns": { status: 201, body: detail() },
    });
    render(<CampaignForm me={customerAdmin} />);
    const form = await screen.findByRole("form", { name: "New campaign" });
    await user.type(within(form).getByLabelText("Name"), "Tools");
    await user.selectOptions(within(form).getByLabelText("Site"), "site-1");
    // Windows Update approvals show for OS updates.
    expect(within(form).getByRole("group", { name: "Windows Update" })).toBeInTheDocument();
    expect(within(form).getByText("None ticked: every classification but Upgrades.")).toBeInTheDocument();
    await user.click(within(form).getByRole("radio", { name: /^Install or remove/ }));
    expect(within(form).queryByRole("group", { name: "Windows Update" })).not.toBeInTheDocument();
    expect(within(form).queryByRole("group", { name: "Updates from" })).not.toBeInTheDocument();
    // Nothing chosen yet: every system can take some software.
    expect(screen.getByRole("status")).toHaveTextContent("2 servers · 1 Debian · 1 Windows");
    await user.click(await within(form).findByRole("checkbox", { name: /7-Zip/ }));
    expect(screen.getByRole("status")).toHaveTextContent("1 server · 1 Windows");
    expect(screen.getByText("1 left out: none of the software chosen is for its system.")).toBeInTheDocument();
    await user.click(within(form).getByRole("radio", { name: "Remove" }));
    await user.click(screen.getByRole("button", { name: "Save as draft" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(call?.[1]?.body as string)).toMatchObject({
      server_ids: [],
      packages: [],
      software: { action: "remove", catalog_ids: [SEVEN] },
    });
  });
});
