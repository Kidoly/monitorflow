import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { As, customerAdmin, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { side, wazuh } from "@/test/wazuh";

import { sentBodies, sentBody } from "./sentBodies";
import { WazuhSettingsPage, sameWazuhAddress } from "./WazuhSettings";

vi.mock("next/navigation", () => import("@/test/navigation"));

const CONNECTION = "/api/wazuh/connection";
const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });
const none = { status: 200, body: { connection: null } };
const saved = (overrides = {}) => ({ status: 200, body: { connection: wazuh(overrides) } });
const ok = { ok: true, reason: null, error: null, certificate: null };

const page = (user = globalAdmin) =>
  render(
    <As user={user}>
      <WazuhSettingsPage />
    </As>,
  );

/** Fills one service's fields. */
async function fill(user: ReturnType<typeof userEvent.setup>, group: string, address: string) {
  const fields = within(screen.getByRole("group", { name: group }));
  await user.type(fields.getByLabelText(/^Address/), address);
  await user.type(fields.getByLabelText(/^User/), "monitorflow");
  await user.type(fields.getByLabelText(/^Password/), "s3cret");
}

describe("sameWazuhAddress", () => {
  it("fills the scheme and the port as the server does", () => {
    expect(sameWazuhAddress("wazuh.example.com", "https://wazuh.example.com:55000", 55000)).toBe(true);
    expect(sameWazuhAddress("https://WAZUH.example.com:55000/", "https://wazuh.example.com:55000", 55000)).toBe(true);
    expect(sameWazuhAddress("https://other.example.com", "https://wazuh.example.com:55000", 55000)).toBe(false);
  });
});

describe("WazuhSettingsPage", () => {
  beforeEach(() => {
    vi.unstubAllGlobals();
    setActiveLocale("en");
  });

  it("is for global administrators", () => {
    page(customerAdmin);
    expect(screen.getByText("Wazuh needs a global administrator")).toBeInTheDocument();
  });

  it("shows a private certificate, then tests and saves once it is trusted", async () => {
    const certificate = { fingerprint: "AB:CD", subject: "wazuh.com", expires_at: 1829624610, trusted: false };
    const fetchMock = stubFetch({
      [`GET ${CONNECTION}`]: [none, saved()],
      [`POST ${CONNECTION}/test`]: [
        { status: 200, body: { api: { ok: false, reason: "certificate", error: "no", certificate }, indexer: ok, version: null, agents: null } },
        { status: 200, body: { api: ok, indexer: ok, version: "4.14.12", agents: 3 } },
      ],
      [`PUT ${CONNECTION}`]: { status: 200, body: wazuh() },
    });
    const user = userEvent.setup();
    page();
    const test = await screen.findByRole("button", { name: "Test and save" });
    expect(test).toBeDisabled();
    await fill(user, "Server API", "https://wazuh.example.com");
    expect(test).toBeDisabled();
    await fill(user, "Indexer", "https://wazuh.example.com:9200");
    await user.click(test);
    const shown = await screen.findByRole("group", { name: "Certificate presented" });
    expect(shown).toHaveTextContent("Issued to wazuh.com, expires on 24 Dec 2027.");
    expect(shown).toHaveTextContent("AB:CD");
    expect(sentBodies(fetchMock, `PUT ${CONNECTION}`)).toHaveLength(0);
    await user.click(within(shown).getByRole("button", { name: "Trust this certificate" }));
    expect(await screen.findByText(/^Saved\./)).toBeInTheDocument();
    expect(sentBody(fetchMock, `PUT ${CONNECTION}`)).toEqual({
      enabled: true,
      api: { url: "https://wazuh.example.com", user: "monitorflow", password: "s3cret", fingerprint: "AB:CD" },
      indexer: { url: "https://wazuh.example.com:9200", user: "monitorflow", password: "s3cret", fingerprint: null },
      dashboard_url: null,
    });
  });

  it("says why a test failed and offers to save anyway", async () => {
    const refused = { ok: false, reason: "login", error: "401", certificate: null };
    const fetchMock = stubFetch({
      [`GET ${CONNECTION}`]: saved({ indexer: null }),
      [`POST ${CONNECTION}/test`]: { status: 200, body: { api: refused, indexer: null, version: null, agents: null } },
      [`PUT ${CONNECTION}`]: { status: 200, body: wazuh() },
    });
    const user = userEvent.setup();
    page();
    // The saved password is kept: nothing to type.
    await user.click(await screen.findByRole("button", { name: "Test and save" }));
    expect(await screen.findByText(/It refused the user or the password/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save anyway" }));
    expect(sentBody(fetchMock, `PUT ${CONNECTION}`)).toMatchObject({ api: { password: "" }, indexer: null });
  });

  it("asks for the password again, and drops the certificate, when the address changes", async () => {
    stubFetch({ [`GET ${CONNECTION}`]: saved({ indexer: null, api: side({ fingerprint: "AB:CD" }) }) });
    const user = userEvent.setup();
    page();
    expect(await screen.findByText("AB:CD")).toBeInTheDocument();
    await user.type(screen.getAllByLabelText(/^Address/)[0]!, "1");
    expect(screen.getByText(/The address changed/)).toBeInTheDocument();
    expect(screen.queryByText("AB:CD")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Test and save" })).toBeDisabled();
  });

  it("says in French since when a service is silent", async () => {
    setActiveLocale("fr");
    const at = new Date(Date.now() - 12 * 60_000).toISOString();
    stubFetch({ [`GET ${CONNECTION}`]: saved({ indexer: side({ failing_since: at, error_reason: "timeout" }) }) });
    page();
    expect(await screen.findByText(/Indexeur\s: sans réponse depuis 12 min\. Il n’a pas répondu à temps\./)).toBeInTheDocument();
  });
});
