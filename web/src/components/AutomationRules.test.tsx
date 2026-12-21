import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { AutomationRule, Tag } from "@/lib/api";
import { As, customerAdmin, single } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { AutomationRules } from "./AutomationRules";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ok = (body: unknown) => ({ status: 200, body });
const at = "2026-12-01T09:00:00Z";
const tag = (id: string, name: string, customer: string | null): Tag => ({
  id,
  customer_id: customer,
  customer_name: null,
  name,
  color: "teal",
  description: "",
  priority: 50,
  rules: null,
  server_count: 1,
  can_change: false,
  created_at: at,
  updated_at: at,
});
const rule: AutomationRule = {
  id: "r1",
  name: "Restart nginx",
  customer_id: "c1",
  site_id: null,
  event: "incident_opened",
  metric: null,
  script_id: "x1",
  script_name: "restart-nginx",
  parameters: {},
  enabled: true,
  cooldown_minutes: 60,
  tag_id: "t1",
  created_at: at,
  updated_at: at,
  can_manage: true,
};

afterEach(() => vi.unstubAllGlobals());

describe("automation rules", () => {
  it("name the tag they narrow to, and narrow a new rule to a tag of its customer (ADR-0240)", async () => {
    const fetchMock = stubFetch({
      "GET /api/remediation/automation-rules": ok({ rules: [rule] }),
      "GET /api/tags": ok({ tags: [tag("t1", "web", null), tag("t2", "databases", "c1"), tag("t3", "theirs", "c2")] }),
      "GET /api/remediation/scripts": ok({
        scripts: [
          {
            id: "x1",
            customer_id: null,
            name: "restart-nginx",
            description: "",
            interpreter: "sh",
            run_role: "operator",
            ai_allowed: false,
            timeout_s: 60,
            version: 1,
            parameters: [],
            created_at: at,
            updated_at: at,
            deleted_at: null,
            can_manage: false,
          },
        ],
      }),
      "GET /api/customers": ok({ customers: [{ id: "c1", name: "acme", site_count: 1 }] }),
      "GET /api/sites": ok({ sites: [] }),
      "POST /api/remediation/automation-rules": ok({ rule, firings: [] }),
    });
    render(
      <As user={single(customerAdmin)}>
        <AutomationRules />
      </As>,
    );
    expect(await screen.findByRole("cell", { name: "All sites, tagged web" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "New rule" }));
    const form = await screen.findByRole("form", { name: "New rule" });
    await userEvent.type(within(form).getByLabelText("Name"), "Fix databases");
    const tags = within(form).getByLabelText("Only servers with a tag");
    expect([...tags.querySelectorAll("option")].map((o) => o.textContent)).toEqual(["Any server", "web", "databases"]);
    await userEvent.selectOptions(tags, "t2");
    await userEvent.selectOptions(within(form).getByLabelText("Script"), "x1");
    await userEvent.click(within(form).getByRole("button", { name: "Add the rule" }));
    const call = fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(String(call?.[1]?.body))).toMatchObject({ customer_id: "c1", tag_id: "t2" });
  });
});
