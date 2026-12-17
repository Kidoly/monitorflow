import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { As, customerAdmin, me } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { connection, psaListStubs } from "@/test/psa";

import { sentBody } from "./sentBodies";
import { HaloPsaPage, sameAddress } from "./HaloPsa";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });
const CONNECTION = "/api/psa/connection";
const none = { status: 200, body: { connection: null } };
const linkStubs = {
  "GET /api/psa/site-links": { status: 200, body: { sites: [] } },
  "GET /api/psa/tickets": { status: 200, body: { tickets: [] } },
  "GET /api/psa/customer-links": { status: 200, body: { customers: [] } },
  "GET /api/psa/asset-settings": { status: 200, body: { asset_sync: false, asset_inactive_on_removal: false, types: [] } },
  "GET /api/psa/asset-types": { status: 200, body: { records: [] } },
  ...psaListStubs,
};

const page = (user = globalAdmin) =>
  render(
    <As user={user}>
      <HaloPsaPage />
    </As>,
  );

describe("sameAddress", () => {
  it("ignores slashes and /api as the server does", () => {
    expect(sameAddress("https://halo.example.com/api/", "https://halo.example.com")).toBe(true);
    expect(sameAddress("https://other.example.com", "https://halo.example.com")).toBe(false);
  });
});

describe("HaloPsaPage", () => {
  beforeEach(() => {
    vi.unstubAllGlobals();
    setActiveLocale("en");
  });

  it("is for global administrators", () => {
    page(customerAdmin);
    expect(screen.getByText("HaloPSA needs a global administrator")).toBeInTheDocument();
  });

  it("says where to create the application, tests, then saves", async () => {
    const fetchMock = stubFetch({
      [`GET ${CONNECTION}`]: [none, { status: 200, body: { connection: connection() } }],
      [`POST ${CONNECTION}/test`]: { status: 200, body: { ok: true, agent_name: "MonitorFlow", error: null } },
      [`PUT ${CONNECTION}`]: { status: 200, body: connection() },
      ...linkStubs,
    });
    const user = userEvent.setup();
    page();
    expect(await screen.findByText(/Client ID and Secret \(Client Credentials\)/)).toBeInTheDocument();
    expect(screen.getByText("Under Permissions, tick all.")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: /Integrations/ })).toHaveAttribute("href", "/settings/integrations");
    const form = screen.getByRole("form", { name: "1. Connect to HaloPSA" });
    const button = within(form).getByRole("button", { name: "Test and save" });
    expect(button).toBeDisabled();
    await user.type(screen.getByLabelText(/^Address/), "https://halo.example.com");
    await user.type(screen.getByLabelText(/^Client ID/), "id-1");
    await user.type(screen.getByLabelText(/^Client Secret/), "s3cret");
    await user.click(button);
    // Saved once the test passes: the form comes back with the saved connection.
    expect(await screen.findByRole("button", { name: "Remove the connection" })).toBeInTheDocument();
    expect(sentBody(fetchMock, `POST ${CONNECTION}/test`)).toEqual({
      base_url: "https://halo.example.com",
      tenant: null,
      client_id: "id-1",
      client_secret: "s3cret",
      enabled: true,
    });
    expect(sentBody(fetchMock, `PUT ${CONNECTION}`).client_secret).toBe("s3cret");
  });

  it("saves nothing when the test fails, unless told to", async () => {
    const fetchMock = stubFetch({
      [`GET ${CONNECTION}`]: [none, { status: 200, body: { connection: connection({ enabled: false }) } }],
      [`POST ${CONNECTION}/test`]: { status: 200, body: { ok: false, agent_name: null, error: "Unreachable" } },
      [`PUT ${CONNECTION}`]: { status: 200, body: connection({ enabled: false }) },
      ...linkStubs,
    });
    const user = userEvent.setup();
    page();
    await user.type(await screen.findByLabelText(/^Address/), "https://halo.example.com");
    await user.type(screen.getByLabelText(/^Client ID/), "id-1");
    await user.type(screen.getByLabelText(/^Client Secret/), "s3cret");
    // Off and the tenant are in the Advanced fold.
    await user.click(screen.getByText("Advanced"));
    await user.click(screen.getByRole("switch", { name: /Open and close tickets/ }));
    await user.click(screen.getByRole("button", { name: "Test and save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Unreachable");
    expect(fetchMock.mock.calls.some(([, init]) => init?.method === "PUT")).toBe(false);
    await user.click(screen.getByRole("button", { name: "Save anyway" }));
    expect(sentBody(fetchMock, `PUT ${CONNECTION}`).enabled).toBe(false);
  });

  it("keeps the saved secret for the same address only, and shows Halo's error", async () => {
    const fetchMock = stubFetch({
      [`GET ${CONNECTION}`]: { status: 200, body: { connection: connection() } },
      ...linkStubs,
      [`POST ${CONNECTION}/test`]: {
        status: 200,
        body: { ok: false, agent_name: null, error: "halo.example.com answered 401 Unauthorized to the sign-in: invalid_client" },
      },
    });
    const user = userEvent.setup();
    page();
    const secret = await screen.findByLabelText(/^Client Secret/);
    expect(secret).toHaveAttribute("placeholder", "Saved; leave empty to keep it");
    expect(secret).toHaveValue("");
    await user.click(screen.getByRole("button", { name: "Test and save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("invalid_client");
    expect(fetchMock.mock.calls.some(([, init]) => init?.method === "PUT")).toBe(false);
    const address = screen.getByLabelText(/^Address/);
    await user.clear(address);
    await user.type(address, "https://other.example.com");
    expect(screen.getByText("Enter it again: the address changed.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Test and save" })).toBeDisabled();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    stubFetch({ [`GET ${CONNECTION}`]: none });
    page();
    expect(await screen.findByRole("button", { name: "Tester et enregistrer" })).toBeInTheDocument();
    expect(screen.getByText("Où les trouver dans HaloPSA")).toBeInTheDocument();
  });
});
