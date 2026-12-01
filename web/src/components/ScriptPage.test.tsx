import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ScriptDetail } from "@/lib/api";
import { As, me, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { ScriptPage, mayRun } from "./ScriptPage";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ID = "8a1c2a52-3b5e-4c43-9a51-0e7f6d1f1a30";

const detail: ScriptDetail = {
  script: {
    id: ID, customer_id: "c1", name: "clear-cache", description: "", interpreter: "sh", run_role: "operator",
    ai_allowed: false, timeout_s: 600, version: 1, parameters: [], created_at: "2026-12-01T09:00:00Z",
    updated_at: "2026-12-01T09:00:00Z", deleted_at: null, can_manage: false,
  },
  body: "rm -rf /var/cache/app/*",
  versions: [],
};

afterEach(() => vi.unstubAllGlobals());

function page(user: Parameters<typeof As>[0]["user"]) {
  stubFetch({
    [`GET /api/remediation/scripts/${ID}`]: { status: 200, body: detail },
    [`GET /api/remediation/script-runs?script_id=${ID}&limit=50`]: { status: 200, body: { runs: [] } },
  });
  render(
    <As user={user}>
      <ScriptPage id={ID} />
    </As>,
  );
}

describe("ScriptPage", () => {
  it("offers Run to those who hold the script's role", async () => {
    page(me({ role: "operator", customer_id: "c1", site_id: null }));
    expect(await screen.findByRole("button", { name: "Run…" })).toBeInTheDocument();
  });

  it("does not offer Run to a viewer, or on another customer", async () => {
    page(viewer);
    expect(await screen.findByText("rm -rf /var/cache/app/*")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Run…" })).not.toBeInTheDocument();
    expect(mayRun(me({ role: "administrator", customer_id: "c2", site_id: null }), "operator", "c1")).toBe(false);
    expect(mayRun(me({ role: "approver", customer_id: null, site_id: "site-1" }), "approver", "c1")).toBe(true);
    expect(mayRun(me({ role: "operator", customer_id: null, site_id: null }), "administrator", null)).toBe(false);
  });
});
