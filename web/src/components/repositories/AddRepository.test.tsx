import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { As, customerAdmin, me, single, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { router, setUrl } from "@/test/navigation";
import { DOCKER_KEY, dockerRhel, postgres, repository, template } from "@/test/repositories";

import { AddRepositoryPage } from "./AddRepository";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = me({ role: "administrator", customer_id: null, site_id: null });
const enterprise = template({
  key: "enterprise",
  vendor: "Example",
  product: { en: "Enterprise", fr: "Enterprise" },
  credentials: true,
  fingerprint_published: false,
  releases: [template().releases[0]!],
  note: { en: "One per server.", fr: "Un par serveur." },
});

const base = {
  "GET /api/repositories/templates": {
    status: 200,
    body: { templates: [template(), dockerRhel, postgres("18"), postgres("17"), enterprise] },
  },
  "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme" }, { id: "c2", name: "other" }] } },
  "POST /api/repositories/key": { status: 200, body: repository().key },
};

const show = (user: Parameters<typeof As>[0]["user"]) =>
  render(
    <As user={user}>
      <AddRepositoryPage />
    </As>,
  );

const bodies = (fetchMock: ReturnType<typeof stubFetch>, path: string) =>
  fetchMock.mock.calls
    .filter(([url, init]) => String(url) === path && init?.method === "POST")
    .map(([, init]) => JSON.parse(String(init?.body)) as unknown);

describe("AddRepositoryPage", () => {
  beforeEach(() => {
    setUrl("/repositories/new/");
    router.push.mockClear();
  });
  afterEach(() => setActiveLocale("en"));

  it("lists the software and narrows it as one types", async () => {
    stubFetch(base);
    show(single(globalAdmin));
    const docker = await screen.findByRole("link", { name: /Docker CE/ });
    expect(docker).toHaveAttribute("href", expect.stringContaining("?product=docker-ce"));
    await userEvent.type(screen.getByRole("searchbox"), "postgre");
    expect(screen.getByRole("link", { name: /PostgreSQL/ })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: /Docker CE/ })).not.toBeInTheDocument();
  });

  it("adds Docker on Debian 13 from the distribution alone, once its key is trusted", async () => {
    setUrl("/repositories/new/?product=docker-ce");
    const added = repository();
    const fetchMock = stubFetch({ ...base, "POST /api/repositories": { status: 201, body: added } });
    show(single(customerAdmin));
    const user = userEvent.setup();
    await user.selectOptions(await screen.findByRole("combobox", { name: "Distribution of your servers" }), "Debian 13");
    expect(await screen.findByText("9DC8 5822 9FC7 DD38 854A E2D8 8D81 803C 0EBF CD88")).toBeInTheDocument();
    expect(screen.getByText("It is the fingerprint Docker publishes.")).toBeInTheDocument();
    // Only global administrators may use the mirror, and one customer is no question.
    expect(screen.queryByRole("radiogroup")).not.toBeInTheDocument();
    expect(screen.queryByText("Customer")).not.toBeInTheDocument();

    const submit = screen.getByRole("button", { name: "Add the repository" });
    await user.click(submit);
    expect(screen.getByRole("alert")).toHaveTextContent("Check the fingerprint");
    expect(bodies(fetchMock, "/api/repositories")).toHaveLength(0);

    await user.click(screen.getByRole("switch", { name: /I trust this key/ }));
    await user.click(submit);
    await vi.waitFor(() => expect(router.push).toHaveBeenCalledWith(`/repositories/?added=${added.id}`));
    expect(bodies(fetchMock, "/api/repositories/key")).toEqual([{ template: "docker-ce-debian" }]);
    expect(bodies(fetchMock, "/api/repositories")).toEqual([
      {
        delivery: "direct",
        customer_id: "c1",
        name: "Docker CE, Debian 13",
        family: "apt",
        url: "https://download.docker.com/linux/debian",
        suite: "trixie",
        components: ["stable"],
        architectures: [],
        key: { armored: "KEY", fingerprint: DOCKER_KEY },
        template: "docker-ce-debian",
      },
    ]);
  });

  it("asks for the version when the software has several, and copies one release through the mirror", async () => {
    setUrl("/repositories/new/?product=postgresql");
    const fetchMock = stubFetch({
      ...base,
      "POST /api/repositories": [{ status: 409, body: { code: "name_taken", error: "taken" } }],
    });
    show(single(globalAdmin));
    const user = userEvent.setup();
    await user.selectOptions(await screen.findByRole("combobox", { name: "Version" }), "PostgreSQL 17");
    await user.click(screen.getByRole("radio", { name: /Through the mirror/ }));
    await user.click(await screen.findByRole("switch"));
    await user.click(screen.getByRole("button", { name: "Add the repository" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("A repository already has this name.");
    expect(bodies(fetchMock, "/api/repositories")[0]).toMatchObject({
      delivery: "mirror",
      name: "PostgreSQL 17, RHEL 9",
      url: "https://download.postgresql.org/pub/repos/yum/17/redhat/rhel-9-x86_64",
    });
    expect(bodies(fetchMock, "/api/repositories")[0]).not.toHaveProperty("customer_id");
  });

  it("asks for the login and the customer when they matter, and says no fingerprint is published", async () => {
    setUrl("/repositories/new/?product=enterprise");
    stubFetch(base);
    show(globalAdmin);
    const user = userEvent.setup();
    expect(await screen.findByText("One per server.")).toBeInTheDocument();
    expect(await screen.findByText(/Example publishes no fingerprint/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Add the repository" }));
    expect(screen.getByRole("alert")).toHaveTextContent("Choose a customer.");
    await user.selectOptions(screen.getByRole("combobox", { name: "Customer" }), "other");
    await user.click(screen.getByRole("button", { name: "Add the repository" }));
    expect(screen.getByRole("alert")).toHaveTextContent("Give the login and the password.");
  });

  it("says why the key could not be read and tries again", async () => {
    setActiveLocale("fr");
    setUrl("/repositories/new/?product=docker-ce");
    stubFetch({
      ...base,
      "POST /api/repositories/key": [
        { status: 400, body: { code: "invalid", error: "timed out" } },
        { status: 200, body: repository().key },
      ],
    });
    show(single(globalAdmin));
    const user = userEvent.setup();
    await user.selectOptions(await screen.findByRole("combobox", { name: "Distribution de vos serveurs" }), "Debian 13");
    const alert = await screen.findByRole("alert");
    await user.click(within(alert).getByRole("button", { name: "Réessayer" }));
    expect(await screen.findByText("C’est l’empreinte que publie Docker.")).toBeInTheDocument();
  });

  it("refuses those who administer no customer", () => {
    show(viewer);
    expect(screen.getByText("Package repositories need an administrator role.")).toBeInTheDocument();
  });
});
