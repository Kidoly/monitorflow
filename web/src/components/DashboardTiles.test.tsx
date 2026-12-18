import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import type { Panel } from "@/lib/api";
import { NO_SCOPE } from "@/lib/scope";

import { DashboardPanel } from "./DashboardPanel";

vi.mock("next/navigation", () => import("@/test/navigation"));

const WINDOW = { start: 1_800_000_000, end: 1_800_003_600, step: 30, at: 1_800_003_600 };
const LONG = "srv-application-de-production-01";

describe("the state tiles of a dashboard", () => {
  it("show a long server name whole, and spell it out on hover", () => {
    const states: Panel = { id: "s", title: "Server states", kind: "states", width: 1, servers: { kind: "all" } };
    render(
      <DashboardPanel
        panel={states}
        data={{
          id: "s",
          servers: 2,
          unavailable: 0,
          kind: "states",
          cells: [
            { server_id: "s1", hostname: LONG, state: "offline" },
            { server_id: "s2", hostname: "web-01", state: "ok" },
          ],
        }}
        window={WINDOW}
        scope={NO_SCOPE}
      />,
    );
    const tile = screen.getByRole("link", { name: `${LONG}: Offline` });
    // The whole name is in the tile, which wraps it rather than cutting it.
    expect(tile).toHaveTextContent(LONG);
    expect(screen.getByTitle(LONG)).toHaveTextContent(LONG);
    expect(screen.getByTitle("web-01")).toHaveTextContent("web-01");
  });
});
