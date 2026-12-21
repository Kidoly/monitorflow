import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import type { ServerDetail, Site } from "@/lib/api";
import { As, customerAdmin, siteAdmin } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { ServerUpdateExclusions, SiteUpdateExclusions } from "./UpdateExclusions";

vi.mock("next/navigation", () => import("@/test/navigation"));

const SITE = "3c4d5e6f-7a8b-4c9d-8e0f-1a2b3c4d5e6f";
const SERVER = "0b7c5d6e-1f2a-4b3c-8d4e-5f6a7b8c9d0e";
const SITE_PATH = `/api/sites/${SITE}/update-exclusions`;
const SERVER_PATH = `/api/servers/${SERVER}/update-exclusions`;

const site = { id: SITE, name: "paris", customer_id: "c1" } as Site;
const server = { id: SERVER, hostname: "web-01", customer_id: "c1", site_id: SITE, os_family: "debian" } as ServerDetail;
const kernel = { manager: "os", pattern: "linux-image-*" } as const;
const core = { manager: "snap", pattern: "core*" } as const;

const sent = (fetchMock: ReturnType<typeof stubFetch>) =>
  JSON.parse(String(fetchMock.mock.calls.find(([, init]) => init?.method === "PUT")?.[1]?.body));

describe("UpdateExclusions", () => {
  it("lists a site's exclusions and lets a customer administrator add one", async () => {
    const fetchMock = stubFetch({
      [`GET ${SITE_PATH}`]: [
        { status: 200, body: { exclusions: [kernel] } },
        { status: 200, body: { exclusions: [kernel, core] } },
      ],
      [`PUT ${SITE_PATH}`]: { status: 200, body: { exclusions: [kernel, core] } },
    });
    render(
      <As user={customerAdmin}>
        <SiteUpdateExclusions site={site} />
      </As>,
    );
    const table = await screen.findByRole("table", { name: "Exclusions" });
    expect(table).toHaveTextContent("Operating system");
    expect(table).toHaveTextContent("linux-image-*");
    expect(screen.getByText(/leave these alone on every server of paris/)).toBeInTheDocument();

    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Kind" }), "snap");
    await userEvent.type(screen.getByRole("textbox", { name: "Name or pattern" }), " core* ");
    await userEvent.click(screen.getByRole("button", { name: "Add" }));
    expect(sent(fetchMock)).toEqual({ exclusions: [kernel, core] });
    expect(await within(table).findByText("core*")).toBeInTheDocument();
  });

  it("removes one, and says why a change was refused", async () => {
    const fetchMock = stubFetch({
      [`GET ${SITE_PATH}`]: { status: 200, body: { exclusions: [kernel, core] } },
      [`PUT ${SITE_PATH}`]: { status: 400, body: { error: "`core*` matches every package" } },
    });
    render(
      <As user={customerAdmin}>
        <SiteUpdateExclusions site={site} />
      </As>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Remove linux-image-*" }));
    expect(sent(fetchMock)).toEqual({ exclusions: [core] });
    expect(await screen.findByRole("alert")).toHaveTextContent("The exclusions were not saved.");
  });

  it("shows a server's own exclusions and its site's, which only the site changes", async () => {
    stubFetch({
      [`GET ${SERVER_PATH}`]: { status: 200, body: { exclusions: [core], site_exclusions: [kernel] } },
    });
    render(
      <As user={customerAdmin}>
        <ServerUpdateExclusions server={server} />
      </As>,
    );
    const table = await screen.findByRole("table", { name: "Exclusions" });
    expect(table).toHaveTextContent("linux-image-* · From the site");
    expect(screen.getByRole("button", { name: "Remove core*" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Remove linux-image-*" })).toBeNull();
    // A Debian server takes no winget rule.
    const kinds = within(screen.getByRole("combobox", { name: "Kind" })).getAllByRole("option");
    expect(kinds.map((o) => o.textContent)).toEqual(["Operating system", "Flatpak", "Snap"]);
  });

  it("is read only below a customer administrator", async () => {
    stubFetch({ [`GET ${SERVER_PATH}`]: { status: 200, body: { exclusions: [], site_exclusions: [] } } });
    render(
      <As user={siteAdmin}>
        <ServerUpdateExclusions server={server} />
      </As>,
    );
    expect(await screen.findByText("None: updates install everything pending.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add" })).toBeNull();
  });
});
