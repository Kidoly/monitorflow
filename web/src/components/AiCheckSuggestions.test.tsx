import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { AiCheckSuggestion } from "@/lib/api";
import { stubFetch } from "@/test/fetch";

import { AiCheckSuggestions } from "./AiCheckSuggestions";
import { sentBodies } from "./sentBodies";

vi.mock("next/navigation", () => import("@/test/navigation"));

const ROUTE = "GET /api/servers/srv-1/ai-suggestions";
const nginx: AiCheckSuggestion = {
  id: "sug-1",
  kind: "systemd",
  name: "service_nginx",
  params: { units: "nginx.service" },
  interval_ms: 60_000,
  metric: "monitorflow_service_nginx_active",
  comparison: "<",
  warning: null,
  critical: 1,
  duration_s: 120,
  justification: "nginx serves the web site and <b>nothing</b> checks it.",
  source: "anthropic/claude-opus-5-5",
  asked_by: "alice",
  asked_at: new Date().toISOString(),
};
const list = (suggestions: AiCheckSuggestion[], available = true) => ({
  status: 200,
  body: { available, asking: false, suggestions },
});

describe("AiCheckSuggestions", () => {
  it("asks only on a click, then adds a suggestion as the AI wrote it", async () => {
    const user = userEvent.setup();
    const onAdded = vi.fn();
    const fetchMock = stubFetch({
      [ROUTE]: [list([]), list([nginx]), list([])],
      "POST /api/servers/srv-1/ai-suggestions": { status: 201, body: { suggestions: [nginx], left_out: 0 } },
      "POST /api/servers/srv-1/ai-suggestions/sug-1/accept": { status: 201, body: {} },
    });
    render(<AiCheckSuggestions serverId="srv-1" canEdit onAdded={onAdded} />);

    const box = await screen.findByRole("region", { name: "Checks suggested by the AI" });
    expect(box).toHaveTextContent("Each ask is one paid request to your AI provider.");
    expect(sentBodies(fetchMock, "POST /api/servers/srv-1/ai-suggestions")).toEqual([]);
    await user.click(within(box).getByRole("button", { name: "Ask the AI" }));

    expect(await within(box).findByText("Service nginx.service")).toBeInTheDocument();
    expect(box).toHaveTextContent("Runs every 1 min.");
    // The AI's words stay text: no markup comes through.
    expect(within(box).getByText("The AI says: nginx serves the web site and <b>nothing</b> checks it.")).toBeInTheDocument();
    expect(box.querySelector("b")).toBeNull();
    expect(box).toHaveTextContent("From anthropic/claude-opus-5-5");

    await user.click(within(box).getByRole("button", { name: "Add Service nginx.service" }));
    await vi.waitFor(() => expect(onAdded).toHaveBeenCalled());
    expect(sentBodies(fetchMock, "POST /api/servers/srv-1/ai-suggestions/sug-1/accept")).toEqual([{}]);
  });

  it("changes a suggestion before adding it, and refuses another", async () => {
    const user = userEvent.setup();
    const cron = { ...nginx, id: "sug-2", name: "service_cron", params: { units: "cron.service" } };
    const fetchMock = stubFetch({
      [ROUTE]: list([nginx, cron]),
      "POST /api/servers/srv-1/ai-suggestions/sug-1/accept": { status: 201, body: {} },
      "POST /api/servers/srv-1/ai-suggestions/sug-2/refuse": { status: 204 },
    });
    render(<AiCheckSuggestions serverId="srv-1" canEdit onAdded={vi.fn()} />);

    await user.click(await screen.findByRole("button", { name: "Change Service nginx.service" }));
    const form = screen.getByRole("form", { name: "Change Service nginx.service before adding it" });
    const units = within(form).getByRole("textbox", { name: "Service" });
    await user.clear(units);
    await user.type(units, "apache2.service");
    await user.clear(within(form).getByRole("textbox", { name: "Critical at" }));
    await user.click(within(form).getByRole("button", { name: "Add" }));
    expect(within(form).getByText("Enter a warning or a critical level.")).toBeInTheDocument();
    await user.type(within(form).getByRole("textbox", { name: "Warning at" }), "1");
    await user.click(within(form).getByRole("button", { name: "Add" }));
    await vi.waitFor(() =>
      expect(sentBodies(fetchMock, "POST /api/servers/srv-1/ai-suggestions/sug-1/accept")).toEqual([
        { params: { units: "apache2.service" }, interval_ms: 60_000, levels: { warning: 1, critical: null } },
      ]),
    );

    await user.click(screen.getByRole("button", { name: "Refuse Service cron.service" }));
    await vi.waitFor(() => expect(fetchMock.mock.calls.some(([u, i]) => i?.method === "POST" && String(u).endsWith("/sug-2/refuse"))).toBe(true));
  });

  it("shows nothing while nobody may ask and nothing waits, and no buttons to viewers", async () => {
    stubFetch({ [ROUTE]: list([], false) });
    const { container, unmount } = render(<AiCheckSuggestions serverId="srv-1" canEdit onAdded={vi.fn()} />);
    await vi.waitFor(() => expect(globalThis.fetch).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
    unmount();

    stubFetch({ [ROUTE]: list([nginx]) });
    render(<AiCheckSuggestions serverId="srv-1" canEdit={false} onAdded={vi.fn()} />);
    expect(await screen.findByText("Service nginx.service")).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  it("speaks French", async () => {
    setActiveLocale("fr");
    stubFetch({ [ROUTE]: list([nginx]) });
    render(<AiCheckSuggestions serverId="srv-1" canEdit onAdded={vi.fn()} />);
    expect(await screen.findByRole("heading", { name: "Contrôles suggérés par l’IA" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Demander à l’IA" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Refuser Service nginx.service" })).toBeInTheDocument();
  });
});
