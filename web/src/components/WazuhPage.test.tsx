import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { WazuhServer } from "@/lib/api";
import { As, me, single, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";
import { list, row } from "@/test/wazuh";

import { sentBody } from "./sentBodies";
import { WazuhPage } from "./WazuhPage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const SERVERS = "GET /api/wazuh/servers";
const admin = me({ role: "administrator", customer_id: null, site_id: null });
const candidate = { id: "009", name: "web-02", version: "4.14.12", last_keep_alive: null };
const rows: WazuhServer[] = [
  row("web-01", { alerts: { critical: 1, high: 3 } }),
  row("web-02", { state: "to_confirm", agent: null, candidate, vulnerabilities: null, alerts: null }),
  row("app-01", { state: "missing", agent: null, vulnerabilities: null, alerts: null }),
];

const page = (user = admin) =>
  render(
    <As user={user}>
      <WazuhPage />
    </As>,
  );

const reply = (body: unknown) => ({ status: 200, body });

describe("WazuhPage", () => {
  beforeEach(() => {
    vi.unstubAllGlobals();
    setActiveLocale("en");
    setUrl("/wazuh/");
  });

  it("lists servers to look at first and filters them by state", async () => {
    stubFetch({ [SERVERS]: reply(list(rows)) });
    const user = userEvent.setup();
    page();
    const table = await screen.findByRole("table");
    const names = () => within(table).getAllByRole("link").map((a) => a.textContent);
    expect(names()).toEqual(["app-01", "web-02", "web-01"]);
    expect(table).toHaveTextContent("1 critical");
    await user.click(screen.getByRole("button", { name: /Without an agent/ }));
    expect(within(screen.getByRole("table")).getAllByRole("link")).toHaveLength(1);
    // A state nothing is in has no button.
    expect(screen.queryByRole("button", { name: /Disconnected/ })).not.toBeInTheDocument();
  });

  it("confirms the matches shown", async () => {
    const fetchMock = stubFetch({ [SERVERS]: reply(list(rows)), "POST /api/wazuh/links/confirm": reply({ confirmed: 1 }) });
    const user = userEvent.setup();
    page();
    await user.click(await screen.findByRole("button", { name: "Confirm this match" }));
    expect(await screen.findByText("1 match confirmed.")).toBeInTheDocument();
    expect(sentBody(fetchMock, "POST /api/wazuh/links/confirm")).toEqual({ server_ids: ["id-web-02"] });
  });

  it("lets a global administrator choose an agent or expect none", async () => {
    const agent = { id: "004", name: "legacy", addresses: ["192.0.2.4"], status: "active", version: null, platform: null, last_keep_alive: null, server_id: null, server_name: null };
    const link = "PUT /api/wazuh/links/id-app-01";
    const fetchMock = stubFetch({ [SERVERS]: reply(list(rows)), "GET /api/wazuh/agents": reply({ agents: [agent] }), [link]: reply(rows[2]) });
    const user = userEvent.setup();
    page();
    await user.click(await screen.findByRole("button", { name: "Wazuh agent of app-01" }));
    await user.click(screen.getByRole("menuitem", { name: "Choose its agent…" }));
    await user.type(screen.getByRole("combobox", { name: "Agent of app-01" }), "192.0.2");
    await user.click(await screen.findByRole("option", { name: /legacy/ }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(sentBody(fetchMock, link)).toEqual({ state: "linked", agent_id: "004" }));
  });

  it("shows readers the state without the actions, and customers only when there are several", async () => {
    stubFetch({ [SERVERS]: reply(list(rows)) });
    page(single(viewer));
    expect(await screen.findByRole("table")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Wazuh agent of|Confirm/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Settings" })).not.toBeInTheDocument();
    expect(screen.queryByText(/acme/)).not.toBeInTheDocument();
  });

  it("says that Wazuh is silent, or most agents lost at once", async () => {
    const at = new Date(Date.now() - 20 * 60_000).toISOString();
    stubFetch({ [SERVERS]: reply(list(rows, { failing_since: at, outage_since: at })) });
    page();
    expect(await screen.findByText(/Wazuh has not answered for 20 min/)).toBeInTheDocument();
    expect(screen.getByText(/Most agents were lost at once/)).toBeInTheDocument();
  });

  it("points to the settings when nothing is connected", async () => {
    stubFetch({ [SERVERS]: reply(list([], { enabled: false })) });
    page();
    expect(await screen.findByRole("link", { name: "Connect Wazuh" })).toHaveAttribute("href", "/settings/integrations/wazuh");
  });
});
