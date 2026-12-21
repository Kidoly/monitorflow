import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { Server, Tag } from "@/lib/api";
import { stubFetch } from "@/test/fetch";

import { EditServerTags, ServerTagBadges, chosenIds } from "./ServerTags";

const tag = (id: string, name: string): Tag => ({
  id,
  customer_id: null,
  customer_name: null,
  name,
  color: "blue",
  description: "",
  priority: 50,
  rules: null,
  server_count: 0,
  can_change: false,
  created_at: "2026-12-01T09:00:00Z",
  updated_at: "2026-12-01T09:00:00Z",
});

const server = (tags: Server["tags"]) => ({ id: "s1", hostname: "web-1", customer_id: "c1", tags }) as Server;

afterEach(() => {
  vi.unstubAllGlobals();
  setActiveLocale("en");
});

describe("server tags", () => {
  it("send the chosen tags in the list's order, and nothing else", () => {
    const tags = [tag("t1", "a"), tag("t2", "b"), tag("t3", "c")];
    expect(chosenIds(tags, new Set(["t3", "t1", "gone"]))).toEqual(["t1", "t3"]);
  });

  it("show nothing for a server without tags, and how each came otherwise", () => {
    const { container, rerender } = render(<ServerTagBadges tags={[]} />);
    expect(container).toBeEmptyDOMElement();
    rerender(<ServerTagBadges tags={[{ id: "t1", name: "web", color: "blue", by_hand: true, by_rule: false }]} />);
    expect(within(screen.getByRole("list", { name: "Tags" })).getByRole("listitem")).toHaveAttribute("title", "Put by hand");
  });

  it("take a tag off by hand that a rule also puts, leaving it dimmed", async () => {
    const fetchMock = stubFetch({
      "GET /api/tags?customer_id=c1": { status: 200, body: { tags: [tag("t1", "web")] } },
      "PUT /api/servers/s1/tags": { status: 200, body: { tags: [] } },
    });
    const onSaved = vi.fn();
    render(
      <EditServerTags
        server={server([{ id: "t1", name: "web", color: "blue", by_hand: true, by_rule: true }])}
        onClose={() => {}}
        onSaved={onSaved}
      />,
    );
    const web = await screen.findByRole("button", { name: "web" });
    expect(web).toHaveAttribute("aria-pressed", "true");
    await userEvent.click(web);
    expect(web).toBeDisabled();
    expect(web).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText(/A dimmed tag comes from one of its rules/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(JSON.parse(String(fetchMock.mock.calls[1]?.[1]?.body))).toEqual({ tag_ids: [] });
    expect(onSaved).toHaveBeenCalled();
  });

  it("say where tags are made when none may go on the server, in French too", async () => {
    setActiveLocale("fr");
    stubFetch({ "GET /api/tags?customer_id=c1": { status: 200, body: { tags: [] } } });
    render(<EditServerTags server={server(undefined)} onClose={() => {}} onSaved={() => {}} />);
    expect(await screen.findByText(/Paramètres › Étiquettes/)).toBeInTheDocument();
    expect(screen.getByRole("form", { name: "Étiquettes de web-1" })).toBeInTheDocument();
  });
});
