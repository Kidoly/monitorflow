import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { AssignedRepository, ServerDetail, Site } from "@/lib/api";
import { As, customerAdmin, siteAdmin } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { ServerRepositories, SiteRepositories } from "./AdditionalRepositories";

vi.mock("next/navigation", () => import("@/test/navigation"));

const SITE = "3c4d5e6f-7a8b-4c9d-8e0f-1a2b3c4d5e6f";
const SERVER = "0b7c5d6e-1f2a-4b3c-8d4e-5f6a7b8c9d0e";
const SERVER_PATH = `/api/servers/${SERVER}/repositories`;
const SITE_PATH = `/api/sites/${SITE}/repositories`;
const CHOICES = "GET /api/repositories?customer_id=c1";

const site = { id: SITE, name: "paris", customer_id: "c1" } as Site;
const server = { id: SERVER, hostname: "web-01", customer_id: "c1", site_id: SITE, os_family: "debian" } as ServerDetail;
const docker: AssignedRepository = {
  repository_id: "r1",
  name: "Docker",
  delivery: "direct",
  family: "apt",
  url: "https://download.docker.com/linux/debian",
  suite: "bookworm",
  components: ["stable"],
  key_fingerprint: "9DC858229FC7DD38854AE2D88D81803C0EBFCD88",
  credentials: false,
};
const grafana: AssignedRepository = { ...docker, repository_id: "r2", name: "Grafana", url: "https://apt.grafana.com", suite: "stable" };
const applied = { state: "applied", code: null, message: null } as const;
const sending = { state: "pending", code: "sending", message: "The change is on its way to the server." } as const;
const choices = {
  status: 200,
  body: {
    repositories: [
      { id: "r1", name: "Docker", family: "apt", url: docker.url, suite: "bookworm" },
      { id: "r2", name: "Grafana", family: "apt", url: grafana.url, suite: "stable" },
      { id: "r3", name: "EPEL", family: "dnf", url: "https://epel.example.com", suite: "" },
    ],
  },
};

const show = (user: typeof customerAdmin, section: React.ReactNode) => render(<As user={user}>{section}</As>);
const calls = (fetchMock: ReturnType<typeof stubFetch>, method: string) =>
  fetchMock.mock.calls.filter(([, init]) => init?.method === method).map(([url, init]) => [String(url), init?.body]);

describe("the additional repositories of a server", () => {
  it("adds one that fits the server and is not there yet", async () => {
    const before = { repositories: [{ ...grafana, ...applied, assigned_to: "site" }], leaving: [] };
    const after = { ...before, repositories: [{ ...docker, ...sending, assigned_to: "server" }, ...before.repositories] };
    const fetchMock = stubFetch({
      [`GET ${SERVER_PATH}`]: [{ status: 200, body: before }, { status: 200, body: after }],
      [CHOICES]: choices,
      [`POST ${SERVER_PATH}`]: { status: 201, body: after },
    });
    show(customerAdmin, <ServerRepositories server={server} />);
    const table = await screen.findByRole("table", { name: "Additional repositories" });
    expect(table).toHaveTextContent("Grafana · From the site");
    expect(table).toHaveTextContent("In place");
    // The site's is removed on the site.
    expect(screen.queryByRole("button", { name: "Remove Grafana" })).toBeNull();

    const choice = await screen.findByRole("combobox", { name: "Repository to add" });
    expect(within(choice).getAllByRole("option").map((o) => o.textContent)).toEqual(["Choose a repository", "Docker · bookworm"]);
    expect(screen.getByRole("button", { name: "Add" })).toBeDisabled();
    await userEvent.selectOptions(choice, "r1");
    await userEvent.click(screen.getByRole("button", { name: "Add" }));
    expect(calls(fetchMock, "POST")).toEqual([[SERVER_PATH, JSON.stringify({ repository_id: "r1" })]]);
    expect(await within(table).findByText("On its way")).toBeInTheDocument();
    expect(table).toHaveTextContent("The server gets it at its next contact.");
  });

  it("shows the server's own words when it failed, and tries again", async () => {
    const failed = { ...docker, state: "failed", code: "failed", message: "NO_PUBKEY 8D81803C0EBFCD88", assigned_to: "server" };
    const fetchMock = stubFetch({
      [`GET ${SERVER_PATH}`]: { status: 200, body: { repositories: [failed], leaving: [] } },
      [CHOICES]: choices,
      [`POST ${SERVER_PATH}/apply`]: { status: 200, body: { repositories: [], leaving: [] } },
    });
    show(customerAdmin, <ServerRepositories server={server} />);
    expect(
      await screen.findByText("NO_PUBKEY 8D81803C0EBFCD88. The server's sources were put back as they were."),
    ).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(calls(fetchMock, "POST")[0]![0]).toBe(`${SERVER_PATH}/apply`);
  });

  it("does not claim that the sources are back when they are not", async () => {
    const message = "E: no key; reverting failed too: disk full";
    const failed = { ...docker, state: "failed", code: "failed", message, assigned_to: "server" };
    stubFetch({ [`GET ${SERVER_PATH}`]: { status: 200, body: { repositories: [failed], leaving: [] } }, [CHOICES]: choices });
    show(customerAdmin, <ServerRepositories server={server} />);
    expect(await screen.findByText(message)).toBeInTheDocument();
  });

  it("removes one after a confirmation, and shows it leaving", async () => {
    const fetchMock = stubFetch({
      [`GET ${SERVER_PATH}`]: [
        { status: 200, body: { repositories: [{ ...docker, ...applied, assigned_to: "server" }], leaving: [] } },
        { status: 200, body: { repositories: [], leaving: [{ name: "Docker", ...sending }] } },
      ],
      [CHOICES]: choices,
      [`DELETE ${SERVER_PATH}/r1`]: { status: 204 },
    });
    show(customerAdmin, <ServerRepositories server={server} />);
    await userEvent.click(await screen.findByRole("button", { name: "Remove Docker" }));
    expect(calls(fetchMock, "DELETE")).toEqual([]);
    await userEvent.click(screen.getByRole("button", { name: "Remove" }));
    expect(calls(fetchMock, "DELETE")).toHaveLength(1);
    expect(await screen.findByText("Being removed")).toBeInTheDocument();
  });

  it("is read only below a customer administrator, and says what a waiting one waits for", async () => {
    const waiting = { ...docker, state: "pending", code: "campaign", message: "…", assigned_to: "server" };
    stubFetch({ [`GET ${SERVER_PATH}`]: { status: 200, body: { repositories: [waiting], leaving: [] } } });
    show(siteAdmin, <ServerRepositories server={server} />);
    expect(await screen.findByText("Waiting")).toBeInTheDocument();
    expect(screen.getByText(/An update campaign has the package sources for now/)).toBeInTheDocument();
    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.queryByRole("combobox")).toBeNull();
  });
});

describe("the additional repositories of a site", () => {
  it("sums up its servers and lists those still without one", async () => {
    const servers = [
      { id: "s1", hostname: "old-01", state: "impossible", code: "agent_too_old", message: "too old" },
      { id: "s2", hostname: "rocky-01", state: "impossible", code: "other_family", message: "no" },
      { id: "s3", hostname: "web-01", ...applied },
      { id: "s4", hostname: "web-02", ...applied },
    ];
    stubFetch({
      [`GET ${SITE_PATH}`]: { status: 200, body: { repositories: [{ ...docker, servers }] } },
      [CHOICES]: choices,
    });
    show(customerAdmin, <SiteRepositories site={site} />);
    const table = await screen.findByRole("table", { name: "Additional repositories" });
    expect(table).toHaveTextContent("In place on 2 servers");
    expect(table).toHaveTextContent("2 servers can't use it");
    const missing = screen.getByRole("table", { name: "Servers without it yet" });
    expect(missing).toHaveTextContent("The agent, or its relay, is too old. Update it.");
    expect(within(missing).getByRole("link", { name: "old-01" })).toHaveAttribute("href", expect.stringContaining("s1"));
    // Another package format is not something to fix.
    expect(missing).not.toHaveTextContent("rocky-01");
  });

  it("says that there is nothing to add", async () => {
    stubFetch({
      [`GET ${SITE_PATH}`]: { status: 200, body: { repositories: [] } },
      [CHOICES]: { status: 200, body: { repositories: [] } },
    });
    show(customerAdmin, <SiteRepositories site={site} />);
    expect(await screen.findByText(/No repository to add yet/)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Add a repository…" })).toHaveAttribute("href", expect.stringMatching(/^\/repositories\/new\/?$/));
    expect(screen.getByText("None: only the packages of the distribution.")).toBeInTheDocument();
  });
});
