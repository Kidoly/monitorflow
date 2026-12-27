import { render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ReloadBanner } from "./Notices";

const path = vi.hoisted(() => ({ now: "/" }));
vi.mock("next/navigation", () => ({ usePathname: () => path.now }));

function serve(body: string, init: ResponseInit = { headers: { "Content-Type": "text/plain" } }) {
  const fetchMock = vi.fn(() => Promise.resolve(new Response(body, init)));
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

afterEach(() => {
  vi.unstubAllGlobals();
  path.now = "/";
});

describe("ReloadBanner", () => {
  it("offers to reload once the server has another build", async () => {
    const fetchMock = serve("new\n");
    render(<ReloadBanner build="old" />);
    expect(await screen.findByRole("status")).toHaveTextContent("MonitorFlow was updated.");
    expect(screen.getByRole("button", { name: "Reload the page" })).toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledWith("/build.txt", expect.objectContaining({ cache: "no-store" }));
  });

  it.each([
    ["the build is the same", "old", undefined, "/"],
    ["the web server restarts", "Bad gateway", { status: 502, headers: { "Content-Type": "text/plain" } }, "/"],
    ["a proxy answers with a page", "<html>", { headers: { "Content-Type": "text/html" } }, "/"],
    ["the server update page says it", "new", undefined, "/settings/server-update/"],
  ])("says nothing when %s", async (_, body, init, at) => {
    path.now = at;
    const fetchMock = serve(body, init);
    render(<ReloadBanner build="old" />);
    await waitFor(() => expect(fetchMock).toHaveBeenCalled());
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });

  it("does not ask when the page does not know its own build", () => {
    const fetchMock = serve("new");
    render(<ReloadBanner build="" />);
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
