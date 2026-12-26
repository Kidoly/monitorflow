import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { As, customerAdmin, me, single, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { MIRROR_ID, mirror } from "@/test/mirrors";
import { setUrl } from "@/test/navigation";
import { repository } from "@/test/repositories";

import { RepositoryListPage } from "./RepositoryList";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });
const DIRECT = repository();
const MIRRORED = repository({
  id: "0a1b2c3d-7d1e-4f29-8a63-c2d4e6f80a22",
  customer_id: null,
  name: "GitLab CE, Debian 13",
  delivery: "mirror",
  mirror_id: MIRROR_ID,
  credentials: true,
});

const list = (...repositories: unknown[]) => ({ "GET /api/repositories": { status: 200, body: { repositories } } });
const mirrors = (...all: unknown[]) => ({ "GET /api/mirrors": { status: 200, body: { mirrors: all, keep_snapshots: 5 } } });

const show = (user: Parameters<typeof As>[0]["user"]) =>
  render(
    <As user={user}>
      <RepositoryListPage />
    </As>,
  );

const row = async (name: RegExp) => screen.findByRole("row", { name });

describe("RepositoryListPage", () => {
  beforeEach(() => setUrl("/repositories/"));
  afterEach(() => setActiveLocale("en"));

  it("shows each repository with its source, key and the state of its mirror", async () => {
    stubFetch({ ...list(DIRECT, MIRRORED), ...mirrors(mirror({ last_run: { ...mirror().last_run!, state: "failed" } })) });
    show(single(globalAdmin));
    const direct = await row(/Docker CE/);
    expect(direct).toHaveTextContent("download.docker.com/linux/debian · trixie · stable");
    expect(direct).toHaveTextContent("9DC8 5822 9FC7 DD38 854A E2D8 8D81 803C 0EBF CD88");
    expect(within(direct).getByText("Direct")).toBeInTheDocument();
    const mirrored = await row(/GitLab CE/);
    expect(mirrored).toHaveTextContent("Through the mirror, with a login");
    expect(await within(mirrored).findByText("Last sync failed")).toBeInTheDocument();
    // One customer: nothing about customers.
    expect(screen.queryByRole("columnheader", { name: "Customer" })).not.toBeInTheDocument();
  });

  it("lets a customer's administrator change their own only", async () => {
    stubFetch({ ...list(DIRECT, MIRRORED), "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme" }] } } });
    show(customerAdmin);
    const direct = await row(/Docker CE/);
    expect(await within(direct).findByText("acme")).toBeInTheDocument();
    expect(within(direct).getByRole("button", { name: "Actions on Docker CE, Debian 13" })).toBeInTheDocument();
    const mirrored = await row(/GitLab CE/);
    expect(mirrored).toHaveTextContent("Every customer");
    // A shared one is not theirs to change, but their servers can use it.
    await userEvent.click(within(mirrored).getByRole("button"));
    expect(screen.getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Install on…"]);
  });

  it("removes one after confirmation, and says why it cannot", async () => {
    const fetchMock = stubFetch({
      ...list(DIRECT),
      ...mirrors(),
      [`DELETE /api/repositories/${DIRECT.id}`]: [
        { status: 409, body: { code: "conflict", error: "web-01 uses it" } },
        { status: 204 },
      ],
    });
    show(single(globalAdmin));
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: /Actions on/ }));
    await user.click(screen.getByRole("menuitem", { name: "Remove…" }));
    const confirm = screen.getByRole("form", { name: "Remove Docker CE, Debian 13?" });
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));
    expect(await within(confirm).findByRole("alert")).toHaveTextContent("web-01 uses it");
    await user.click(within(confirm).getByRole("button", { name: "Remove" }));
    await vi.waitFor(() => expect(screen.queryByRole("form", { name: /Remove Docker/ })).not.toBeInTheDocument());
    expect(fetchMock.mock.calls.filter(([, init]) => init?.method === "DELETE")).toHaveLength(2);
  });

  const places = {
    "GET /api/sites": { status: 200, body: { sites: [{ id: "s1", name: "paris", customer_id: "c1", customer_name: "acme" }, { id: "s2", name: "windows-only", customer_id: "c1", customer_name: "acme" }] } },
    "GET /api/servers": {
      status: 200,
      body: {
        servers: [
          { id: "v1", hostname: "web-01", site_id: "s1", site_name: "paris", customer_id: "c1", os_family: "debian" },
          { id: "v2", hostname: "rocky-01", site_id: "s1", site_name: "paris", customer_id: "c1", os_family: "rhel" },
          { id: "v3", hostname: "win-01", site_id: "s2", site_name: "windows-only", customer_id: "c1", os_family: "windows" },
          { id: "v4", hostname: "other-01", site_id: "s3", site_name: "oslo", customer_id: "c2", os_family: "debian" },
        ],
        next_cursor: null,
      },
    },
  };

  it("goes on from adding one to installing it on a server that can use it", async () => {
    setUrl(`/repositories/?added=${DIRECT.id}`);
    const fetchMock = stubFetch({
      ...list(DIRECT),
      ...mirrors(),
      ...places,
      "POST /api/servers/v1/repositories": [
        { status: 409, body: { code: "conflict", error: "16 repositories at most" } },
        { status: 201, body: { repositories: [], leaving: [] } },
      ],
    });
    show(single(globalAdmin));
    const user = userEvent.setup();
    expect(await screen.findByText(/Docker CE, Debian 13 is added\. Now choose/)).toBeInTheDocument();
    const form = screen.getByRole("form", { name: "Install Docker CE, Debian 13 on" });
    expect(within(form).getByRole("button", { name: "Install" })).toBeDisabled();
    await user.click(within(form).getByRole("combobox", { name: "Site or server" }));
    // Not Rocky, Windows, a site without a server for it, nor another customer.
    await vi.waitFor(() => expect(screen.getAllByRole("option").map((o) => o.textContent?.trim())).toEqual(["paris", "web-01 paris"]));
    await user.click(screen.getByRole("option", { name: /web-01/ }));
    await user.click(within(form).getByRole("button", { name: "Install" }));
    expect(await within(form).findByRole("alert")).toHaveTextContent(/Nothing changed\..*16 repositories at most/);
    await user.click(within(form).getByRole("button", { name: "Install" }));
    expect(await screen.findByText("Docker CE, Debian 13 is on its way to web-01.")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "See where it stands" })).toHaveAttribute("href", expect.stringMatching(/^\/servers\/view\/?\?id=v1&tab=updates$/));
    const post = fetchMock.mock.calls.filter(([, init]) => init?.method === "POST").at(-1)!;
    expect(JSON.parse(String(post[1]?.body))).toEqual({ repository_id: DIRECT.id });
  });

  it("installs one on a whole site from its menu", async () => {
    const fetchMock = stubFetch({
      ...list(DIRECT),
      ...mirrors(),
      ...places,
      "POST /api/sites/s1/repositories": { status: 201, body: { repositories: [] } },
    });
    show(single(globalAdmin));
    const user = userEvent.setup();
    await user.click(await screen.findByRole("button", { name: /Actions on/ }));
    await user.click(screen.getByRole("menuitem", { name: "Install on…" }));
    await user.click(screen.getByRole("combobox", { name: "Site or server" }));
    await user.click(await screen.findByRole("option", { name: "paris" }));
    await user.click(screen.getByRole("button", { name: "Install" }));
    expect(await screen.findByRole("link", { name: "See where it stands" })).toHaveAttribute("href", expect.stringMatching(/^\/sites\/view\/?\?id=s1$/));
    expect(fetchMock.mock.calls.some(([url, init]) => init?.method === "POST" && String(url) === "/api/sites/s1/repositories")).toBe(true);
  });

  it("says so when no server can use it", async () => {
    setUrl(`/repositories/?added=${DIRECT.id}`);
    stubFetch({ ...list(DIRECT), ...mirrors(), "GET /api/sites": { status: 200, body: { sites: [] } }, "GET /api/servers": { status: 200, body: { servers: [], next_cursor: null } } });
    show(single(globalAdmin));
    expect(await screen.findByText("No server on Debian or Ubuntu to give it to yet.")).toBeInTheDocument();
  });

  it("filters by name or address, in French too", async () => {
    setActiveLocale("fr");
    setUrl("/repositories/?q=gitlab");
    stubFetch({ ...list(DIRECT, MIRRORED), ...mirrors(mirror()) });
    show(single(globalAdmin));
    expect(await screen.findByText("GitLab CE, Debian 13")).toBeInTheDocument();
    expect(screen.queryByText("Docker CE, Debian 13")).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Dépôts de paquets" })).toBeInTheDocument();
  });

  it("refuses those who administer no customer", () => {
    show(viewer);
    expect(screen.getByText("Package repositories need an administrator role.")).toBeInTheDocument();
  });
});
