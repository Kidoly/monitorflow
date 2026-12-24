import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { ServerDetail, WazuhServer } from "@/lib/api";
import { As, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";
import { list, row } from "@/test/wazuh";

import { ServerWazuhTab } from "./ServerWazuhTab";

vi.mock("next/navigation", () => import("@/test/navigation"));

const BASE = "/api/servers/id-web-01/wazuh";
const state = (server: WazuhServer, overrides = {}) => {
  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  const { servers, ...reading } = list([], overrides);
  return { status: 200, body: { ...reading, server } };
};
const alerts = { alerts: [{ at: null, severity: "critical", level: 15, title: "File changed", rule_id: "100202", techniques: ["T1565.001"] }], total: 1, days: 7 };
const vulnerability = {
  id: "CVE-2022-1271",
  severity: "high",
  score: 8.8,
  package: "gzip",
  version: "1.10-4",
  condition: "",
  detected_at: "2026-12-24T09:00:00Z",
  published_at: null,
  reference: "https://nvd.nist.gov/vuln/detail/CVE-2022-1271",
};

const tab = () =>
  render(
    <As user={viewer}>
      <ServerWazuhTab server={{ id: "id-web-01" } as ServerDetail} />
    </As>,
  );

describe("ServerWazuhTab", () => {
  beforeEach(() => {
    vi.unstubAllGlobals();
    setActiveLocale("en");
  });

  it("shows the agent, its alerts and its vulnerabilities", async () => {
    stubFetch({
      [`GET ${BASE}`]: state(row("web-01")),
      [`GET ${BASE}/alerts`]: { status: 200, body: alerts },
      [`GET ${BASE}/vulnerabilities`]: { status: 200, body: { vulnerabilities: [vulnerability], total: 212 } },
    });
    tab();
    expect(await screen.findByText("web-01 (no. 001)")).toBeInTheDocument();
    expect(await screen.findByText("Rule 100202, level 15")).toBeInTheDocument();
    expect(await screen.findByRole("link", { name: "CVE-2022-1271" })).toHaveAttribute("rel", "noreferrer");
    expect(screen.getByText("1 of 212")).toBeInTheDocument();
    expect(screen.getByText("24 Dec 2026")).toBeInTheDocument();
  });

  it("asks for no list without an agent, and says why there is none", async () => {
    const fetchMock = stubFetch({ [`GET ${BASE}`]: state(row("web-01", { state: "missing", agent: null, vulnerabilities: null, alerts: null })) });
    tab();
    expect(await screen.findByText("No Wazuh agent was found for this server.")).toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledOnce();
  });

  it("does not call unknown vulnerabilities none, and says when Wazuh did not answer", async () => {
    stubFetch({
      [`GET ${BASE}`]: state(row("web-01", { vulnerabilities: null })),
      [`GET ${BASE}/alerts`]: { status: 502, body: { code: "wazuh_unavailable", error: "no answer" } },
      [`GET ${BASE}/vulnerabilities`]: { status: 200, body: { vulnerabilities: [], total: 0 } },
    });
    tab();
    expect(await screen.findByText(/Check that its vulnerability detection is on/)).toBeInTheDocument();
    expect(await screen.findByText(/Wazuh did not answer/)).toBeInTheDocument();
  });
});
