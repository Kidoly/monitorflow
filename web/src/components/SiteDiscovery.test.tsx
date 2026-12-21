import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { Site } from "@/lib/api";
import { As, me, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { SiteDiscovery } from "./SiteDiscovery";

const ID = "6f1c2a52-3b5e-4c43-9a51-0e7f6d1f1a09";
const URI = `/api/sites/${ID}/discovery-interval`;

const paris: Site = {
  id: ID,
  name: "paris",
  server_count: 3,
  relay_count: 1,
  customer_id: "c1",
  customer_name: "acme",
  agent_auto_update: null,
  agent_auto_update_effective: true,
};

const operator = me({ role: "operator", customer_id: null, site_id: ID });

describe("SiteDiscovery", () => {
  it("tells readers how often agents look, without a choice", async () => {
    stubFetch({ [`GET ${URI}`]: { status: 200, body: { interval_s: 300 } } });
    render(
      <As user={viewer}>
        <SiteDiscovery site={paris} />
      </As>,
    );
    expect(await screen.findByText("Agents look for software to check every 5 min on every server of this site.")).toBeInTheDocument();
    expect(screen.getByText(/Agents that are not up to date keep looking every 5 minutes/)).toBeInTheDocument();
    expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
  });

  it("lets operators choose from 1 minute to 24 hours", async () => {
    const user = userEvent.setup();
    const fetchMock = stubFetch({
      [`GET ${URI}`]: [
        { status: 200, body: { interval_s: 300 } },
        { status: 200, body: { interval_s: 3600 } },
      ],
      [`PUT ${URI}`]: { status: 200, body: { interval_s: 3600 } },
    });
    render(
      <As user={operator}>
        <SiteDiscovery site={paris} />
      </As>,
    );
    const select = await screen.findByRole("combobox", { name: "How often agents look for software to check" });
    expect(select).toHaveValue("300");
    // The label sits above the field and the note under it, describing it.
    expect(select).toHaveAccessibleDescription(/Agents that are not up to date keep looking every 5 minutes/);
    expect(screen.getAllByRole("option").map((o) => o.getAttribute("value"))).toEqual(["60", "300", "900", "1800", "3600", "21600", "86400"]);
    await user.selectOptions(select, "3600");
    expect(fetchMock).toHaveBeenCalledWith(URI, expect.objectContaining({ method: "PUT", body: JSON.stringify({ interval_s: 3600 }) }));
    expect(await screen.findByRole("combobox")).toHaveValue("3600");
  });

  it("keeps a value set through the API among the choices, and says when a change fails", async () => {
    const user = userEvent.setup();
    stubFetch({
      [`GET ${URI}`]: { status: 200, body: { interval_s: 120 } },
      [`PUT ${URI}`]: { status: 403, body: { error: "forbidden" } },
    });
    render(
      <As user={operator}>
        <SiteDiscovery site={paris} />
      </As>,
    );
    const select = await screen.findByRole("combobox");
    expect(select).toHaveValue("120");
    await user.selectOptions(select, "60");
    expect(await screen.findByRole("alert")).toHaveTextContent(/^Nothing changed\./);
    expect(select).toHaveValue("120");
  });
});
