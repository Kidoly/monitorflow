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
    expect(within(mirrored).queryByRole("button")).not.toBeInTheDocument();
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
