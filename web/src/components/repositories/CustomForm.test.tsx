import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { As, customerAdmin, me, single } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { MIRROR_ID } from "@/test/mirrors";
import { router, setUrl } from "@/test/navigation";
import { DOCKER_KEY, repository } from "@/test/repositories";

import { AddRepositoryPage } from "./AddRepository";
import { EditRepositoryPage } from "./EditRepository";

vi.mock("next/navigation", () => import("@/test/navigation"));

const globalAdmin = single(me({ role: "administrator", customer_id: null, site_id: null }));
const KEY = repository().key;
const base = {
  "GET /api/repositories/templates": { status: 200, body: { templates: [] } },
  "GET /api/customers": { status: 200, body: { customers: [{ id: "c1", name: "acme" }] } },
};
const show = (page: ReactNode, user = globalAdmin) => render(<As user={user}>{page}</As>);

const sent = (fetchMock: ReturnType<typeof stubFetch>, method: string) =>
  fetchMock.mock.calls
    .filter(([url, init]) => init?.method === method && !String(url).endsWith("/key"))
    .map(([, init]) => JSON.parse(String(init?.body)) as Record<string, unknown>);

const field = (name: string) => screen.getByRole("textbox", { name });
const submit = () => screen.getByRole("button", { name: "Add the repository" });

describe("CustomForm", () => {
  beforeEach(() => {
    setUrl("/repositories/new/?custom=1");
    router.push.mockClear();
  });

  it("fills the fields from the vendor's deb line and adds it through the mirror", async () => {
    const fetchMock = stubFetch({
      ...base,
      "POST /api/repositories/key": [{ status: 400, body: { code: "invalid", error: "not a key" } }, { status: 200, body: KEY }],
      "POST /api/repositories": { status: 201, body: repository() },
    });
    show(<AddRepositoryPage />);
    const user = userEvent.setup();
    await screen.findByText("Any apt or dnf repository");
    await user.type(field("Name"), "Tools");
    await user.click(field("Address"));
    await user.paste("deb [arch=amd64] https://packages.example.com/debian trixie main extra");
    expect(field("Address")).toHaveValue("https://packages.example.com/debian");
    expect(field("Suite")).toHaveValue("trixie");
    expect(field("Components")).toHaveValue("main extra");

    await user.click(submit());
    expect(screen.getByRole("alert")).toHaveTextContent("Read the signing key first.");
    await user.type(field("Address of the key"), "https://packages.example.com/key.asc");
    await user.click(screen.getByRole("button", { name: "Read the key" }));
    expect(await screen.findByText(/not a key/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Read the key" }));
    await user.click(await screen.findByRole("switch", { name: /I trust this key/ }));
    await user.click(screen.getByRole("radio", { name: /Through the mirror/ }));
    await user.click(submit());
    await vi.waitFor(() => expect(router.push).toHaveBeenCalled());
    expect(sent(fetchMock, "POST")).toEqual([
      {
        delivery: "mirror",
        mode: "on_demand",
        name: "Tools",
        family: "apt",
        url: "https://packages.example.com/debian",
        suite: "trixie",
        components: ["main", "extra"],
        architectures: ["amd64"],
        key: { armored: "KEY", fingerprint: DOCKER_KEY },
      },
    ]);
  });

  it("asks only for the address with dnf, keeps variables direct and refuses a login in clear", async () => {
    stubFetch(base);
    show(<AddRepositoryPage />);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("radio", { name: /RHEL/ }));
    expect(screen.queryByRole("textbox", { name: "Suite" })).not.toBeInTheDocument();
    await user.type(field("Name"), "Tools");
    await user.type(field("Address"), "http://packages.example.com/el$releasever");
    expect(screen.getByRole("radio", { name: /Through the mirror/ })).toBeDisabled();
    await user.click(screen.getByRole("switch", { name: /asks for a login/ }));
    await user.click(submit());
    expect(screen.getByRole("alert")).toHaveTextContent("A login needs an address in https://");
  });

  it("reads a pasted key", async () => {
    const fetchMock = stubFetch({ ...base, "POST /api/repositories/key": { status: 200, body: KEY } });
    show(<AddRepositoryPage />);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("radio", { name: "Pasted text" }));
    await user.type(field("Text of the key"), "PASTED");
    await user.click(screen.getByRole("button", { name: "Read the key" }));
    expect(await screen.findByText("Compare it with the fingerprint the vendor publishes.")).toBeInTheDocument();
    expect(JSON.parse(String(fetchMock.mock.calls.at(-1)?.[1]?.body))).toEqual({ armored: "PASTED" });
  });
});

describe("EditRepositoryPage", () => {
  const stored = repository({ credentials: true });
  const path = `/api/repositories/${stored.id}`;
  beforeEach(() => {
    setUrl(`/repositories/edit/?id=${stored.id}`);
    router.push.mockClear();
  });

  it("changes a direct repository, keeping its login unless told otherwise", async () => {
    const fetchMock = stubFetch({
      [`GET ${path}`]: { status: 200, body: stored },
      [`PATCH ${path}`]: { status: 200, body: stored },
    });
    show(<EditRepositoryPage />, single(customerAdmin));
    const user = userEvent.setup();
    const suite = await screen.findByRole("textbox", { name: "Suite" });
    await user.clear(suite);
    await user.type(suite, "forky");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await vi.waitFor(() => expect(router.push).toHaveBeenCalledWith("/repositories/"));
    const [first] = sent(fetchMock, "PATCH");
    expect(first).toEqual({
      name: stored.name, url: stored.url, suite: "forky", components: ["stable"], architectures: [],
    });
  });

  it("changes only the name and login of a mirrored one, and removes the login", async () => {
    const mirrored = { ...stored, customer_id: null, delivery: "mirror", mirror_id: MIRROR_ID };
    const fetchMock = stubFetch({
      [`GET ${path}`]: { status: 200, body: mirrored },
      [`PATCH ${path}`]: { status: 200, body: mirrored },
    });
    show(<EditRepositoryPage />);
    const user = userEvent.setup();
    await user.click(await screen.findByRole("switch", { name: /asks for a login/ }));
    expect(screen.queryByRole("textbox", { name: "Address" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save" }));
    await vi.waitFor(() => expect(router.push).toHaveBeenCalled());
    expect(sent(fetchMock, "PATCH")).toEqual([{ name: stored.name, credentials: null }]);
  });

  it("refuses a mirrored one to a customer's administrator, and says when it is gone", async () => {
    stubFetch({ [`GET ${path}`]: { status: 200, body: { ...stored, customer_id: null, delivery: "mirror" } } });
    const { unmount } = show(<EditRepositoryPage />, single(customerAdmin));
    expect(await screen.findByText("Only its administrators change this repository.")).toBeInTheDocument();
    unmount();
    stubFetch({ [`GET ${path}`]: { status: 404, body: { code: "not_found", error: "not found" } } });
    show(<EditRepositoryPage />);
    expect(await screen.findByText("This repository no longer exists.")).toBeInTheDocument();
  });
});
